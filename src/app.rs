//! The dashboard: what is on screen, what a key does, and the loop that
//! ties the poller, the keyboard and the screen together.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use ratatui::widgets::TableState;
use ratatui::DefaultTerminal;

use crate::actions::{self, Processes, RealProcesses, Signal};
use crate::config::{self, Settings, Theme};
use crate::model::{Finish, OrphanPort, Session, Status};
use crate::poller::{unix_now, Poller, Schedule, Update, PORTS_TIMEOUT};
use crate::sources::{ports, terminal};
use crate::ui;

/// How long to wait for a key before looking for new data again.
const INPUT_WAIT: Duration = Duration::from_millis(200);
/// Ages on screen count in seconds, so an idle screen is redrawn this often.
const REDRAW_EVERY: Duration = Duration::from_secs(1);

/// How long a message about an action stays in the bottom line.
pub const NOTICE_FOR: Duration = Duration::from_secs(8);
/// How long a stopped process has to end before forcing it is offered.
pub const GRACE: Duration = Duration::from_secs(5);

/// What a key press asks the loop to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    Refresh,
    Quit,
    /// Bring the session's tab to the front in its terminal.
    Jump {
        pid: u32,
        name: String,
    },
    /// Stop something; the user has already said yes.
    Stop(Request),
    /// Remember this theme in the config file.
    SaveTheme(Theme),
    /// Remember whether the bell is on in the config file.
    SaveBell(bool),
}

/// The theme picker while it is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picker {
    /// The highlighted row of [`Theme::ALL`], already applied.
    pub index: usize,
    /// The theme from before the picker opened, for `Esc`.
    pub before: Theme,
}

/// What a stop is aimed at.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Session {
        name: String,
        pid: u32,
        started_at_ms: Option<u64>,
        status: Status,
    },
    Port(OrphanPort),
    /// Every orphan port at the time `a` was pressed.
    Ports(Vec<OrphanPort>),
}

/// A stop the user is asked about, then the loop carries out.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub target: Target,
    pub signal: Signal,
}

pub struct App {
    /// The latest data, every session in status order. `None` before the
    /// first read has finished.
    pub update: Option<Update>,
    pub table: TableState,
    /// The selected session, remembered by identity so the highlight
    /// follows it when rows change order.
    selected: Option<String>,
    pub show_help: bool,
    pub schedule: Schedule,
    /// Theme and panel choices, from flags, the config file and defaults.
    pub settings: Settings,
    /// Whether the detail panel is wanted; `d` switches it.
    pub show_detail: bool,
    /// No colour at all, only attributes such as bold (`NO_COLOR`).
    pub no_color: bool,
    /// Invented data: actions say so and do nothing.
    pub demo: bool,
    /// The stop waiting for `Enter` or `Esc`.
    pub prompt: Option<Request>,
    /// The theme picker (`t`), when open.
    pub picker: Option<Picker>,
    /// Whether the terminal shows 24-bit colour.
    pub truecolor: bool,
    /// The orphan ports list (`X`) and its selected row, when open.
    pub orphan_list: Option<usize>,
    /// The latest message about an action, and when it was set.
    pub notice: Option<(String, Instant)>,
    /// Processes asked to stop that had not ended after [`GRACE`], with
    /// their start times: pressing the key again offers to force them.
    pub forceable: HashMap<u32, u64>,
    /// The box asking to switch the bell (`b`), when open.
    pub bell_prompt: bool,
    /// Each session's status at the last read, as the agent CLI reported
    /// it, by identity.
    last_status: HashMap<String, Status>,
    /// Runs under way or finished and not looked at yet, by identity.
    runs: HashMap<String, Finish>,
    /// Whether the bell should ring at the next chance.
    ring: bool,
    /// Where the sessions table was last drawn, header included, for
    /// mouse clicks.
    pub table_area: Rect,
}

impl App {
    pub fn new(schedule: Schedule) -> Self {
        Self {
            update: None,
            table: TableState::default(),
            selected: None,
            show_help: false,
            schedule,
            settings: Settings::default(),
            show_detail: Settings::default().panels.detail,
            no_color: false,
            demo: false,
            prompt: None,
            picker: None,
            truecolor: true,
            orphan_list: None,
            notice: None,
            forceable: HashMap::new(),
            bell_prompt: false,
            last_status: HashMap::new(),
            runs: HashMap::new(),
            ring: false,
            table_area: Rect::default(),
        }
    }

    /// The session drawn at screen row `y`, column `x`, if any: the table
    /// as last drawn, from its first visible row, a waiting or done
    /// session's note line counting as its own.
    fn row_at(&self, x: u16, y: u16) -> Option<usize> {
        let area = self.table_area;
        let first = area.y.saturating_add(1);
        if x < area.x || x >= area.right() || y < first || y >= area.bottom() {
            return None;
        }
        let mut top = first;
        for (i, session) in self.sessions().iter().enumerate().skip(self.table.offset()) {
            top = top.saturating_add(ui::sessions::row_height(session, true));
            if y < top {
                return Some(i);
            }
        }
        None
    }

    /// A mouse event: a left click on a session's row selects it and goes
    /// to its tab, as `Enter` does; the wheel moves the selection. Ignored
    /// while a box is open.
    pub fn on_mouse(&mut self, mouse: MouseEvent) -> Action {
        let boxed = self.prompt.is_some()
            || self.bell_prompt
            || self.show_help
            || self.orphan_list.is_some()
            || self.picker.is_some();
        if boxed {
            return Action::None;
        }
        match mouse.kind {
            MouseEventKind::ScrollDown => self.move_by(1),
            MouseEventKind::ScrollUp => self.move_by(-1),
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(index) = self.row_at(mouse.column, mouse.row) else {
                    return Action::None;
                };
                self.select(index);
                if self.demo {
                    self.say("demo data: there is no tab to go to");
                    return Action::None;
                }
                return self.jump();
            }
            _ => {}
        }
        Action::None
    }

    /// Whether the bell should ring now; asking resets it.
    pub fn take_ring(&mut self) -> bool {
        std::mem::take(&mut self.ring)
    }

    /// Show `text` in the bottom line for a while.
    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    /// The message to show now, if one is recent.
    pub fn current_notice(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(_, at)| at.elapsed() < NOTICE_FOR)
            .map(|(text, _)| text.as_str())
    }

    /// Ports left listening by ended sessions, from the latest data.
    pub fn orphans(&self) -> &[OrphanPort] {
        self.update
            .as_ref()
            .map_or(&[], |update| update.snapshot.orphan_ports.as_slice())
    }

    fn signal_for(&self, pid: u32) -> Signal {
        if self.forceable.contains_key(&pid) {
            Signal::Kill
        } else {
            Signal::Term
        }
    }

    /// `x`: ask about stopping the selected session.
    fn ask_stop_session(&mut self) {
        let Some(session) = self.selected_session() else {
            return;
        };
        let name = session.display_name();
        let Some(pid) = session.entry.pid else {
            self.say(format!("{name} has no process to stop"));
            return;
        };
        let request = Request {
            target: Target::Session {
                name,
                pid,
                started_at_ms: session.entry.started_at_ms,
                status: session.status,
            },
            signal: self.signal_for(pid),
        };
        self.prompt = Some(request);
    }

    /// A `done` session has been looked at: it reads as idle again.
    fn seen(&mut self, index: usize) {
        let Some(session) = self
            .update
            .as_mut()
            .and_then(|update| update.snapshot.sessions.get_mut(index))
        else {
            return;
        };
        if session.status == Status::Done {
            self.runs.remove(&identity(session));
            session.status = Status::Idle;
            session.finish = None;
        }
    }

    /// `Enter` in the sessions table.
    fn jump(&mut self) -> Action {
        if let Some(index) = self.table.selected() {
            self.seen(index);
        }
        let Some(session) = self.selected_session() else {
            return Action::None;
        };
        let name = session.display_name();
        match session.entry.pid {
            Some(pid) => Action::Jump { pid, name },
            None => {
                self.say(format!("{name} has no process, so no tab to go to"));
                Action::None
            }
        }
    }

    /// A key while the orphan ports list is open.
    fn on_orphan_key(&mut self, code: KeyCode) -> Action {
        let count = self.orphans().len();
        let Some(index) = self.orphan_list else {
            return Action::None;
        };
        if count == 0 {
            self.orphan_list = None;
            self.say("no orphan ports are left");
            return Action::None;
        }
        let index = index.min(count - 1);
        match code {
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Esc | KeyCode::Char('X') => self.orphan_list = None,
            KeyCode::Char('j') | KeyCode::Down => {
                self.orphan_list = Some((index + 1).min(count - 1))
            }
            KeyCode::Char('k') | KeyCode::Up => self.orphan_list = Some(index.saturating_sub(1)),
            KeyCode::Enter => {
                let orphan = self.orphans()[index].clone();
                let signal = self.signal_for(orphan.pid);
                self.prompt = Some(Request {
                    target: Target::Port(orphan),
                    signal,
                });
            }
            KeyCode::Char('a') => {
                self.prompt = Some(Request {
                    target: Target::Ports(self.orphans().to_vec()),
                    signal: Signal::Term,
                });
            }
            _ => self.orphan_list = Some(index),
        }
        Action::None
    }

    /// A key while the theme picker is open: moving applies the theme at
    /// once, `Enter` keeps it, `Esc` goes back to the one from before.
    fn on_picker_key(&mut self, code: KeyCode) -> Action {
        let Some(mut picker) = self.picker else {
            return Action::None;
        };
        let last = Theme::ALL.len() - 1;
        match code {
            KeyCode::Char('j') | KeyCode::Down => picker.index = (picker.index + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => picker.index = picker.index.saturating_sub(1),
            KeyCode::Char('g') | KeyCode::Home => picker.index = 0,
            KeyCode::Char('G') | KeyCode::End => picker.index = last,
            KeyCode::Esc => {
                self.settings.theme = picker.before;
                self.picker = None;
                return Action::None;
            }
            KeyCode::Enter => {
                self.picker = None;
                let theme = self.settings.theme;
                if self.demo {
                    self.say(format!(
                        "demo data: theme {theme} is used until you quit, not saved"
                    ));
                    return Action::None;
                }
                return Action::SaveTheme(theme);
            }
            _ => return Action::None,
        }
        self.settings.theme = Theme::ALL[picker.index];
        self.picker = Some(picker);
        Action::None
    }

    /// A key while the box asks before a stop: `Enter` stops, `Esc`
    /// cancels, and any other key leaves the box open.
    fn on_prompt_key(&mut self, code: KeyCode) -> Action {
        match code {
            KeyCode::Enter => {}
            KeyCode::Esc => {
                self.prompt = None;
                self.say("cancelled; nothing was stopped");
                return Action::None;
            }
            _ => return Action::None,
        }
        let Some(request) = self.prompt.take() else {
            return Action::None;
        };
        if self.demo {
            self.say("demo data: nothing was stopped");
            return Action::None;
        }
        Action::Stop(request)
    }

    /// A key while the box asks to switch the bell: `Enter` switches it,
    /// `Esc` cancels, and any other key leaves the box open.
    fn on_bell_key(&mut self, code: KeyCode) -> Action {
        match code {
            KeyCode::Enter => {}
            KeyCode::Esc => {
                self.bell_prompt = false;
                return Action::None;
            }
            _ => return Action::None,
        }
        self.bell_prompt = false;
        self.settings.bell = !self.settings.bell;
        let word = if self.settings.bell { "on" } else { "off" };
        if self.demo {
            self.say(format!("demo data: bell {word} until you quit, not saved"));
            return Action::None;
        }
        Action::SaveBell(self.settings.bell)
    }

    /// Use `settings`; the detail panel starts as they say.
    pub fn with_settings(mut self, settings: Settings) -> Self {
        self.settings = settings;
        self.show_detail = settings.panels.detail;
        self
    }

    /// Every session, in status order.
    pub fn sessions(&self) -> &[Session] {
        self.update
            .as_ref()
            .map_or(&[], |update| update.snapshot.sessions.as_slice())
    }

    /// The session the highlight is on.
    pub fn selected_session(&self) -> Option<&Session> {
        self.sessions().get(self.table.selected()?)
    }

    /// Take in new data and keep the highlight on the same session.
    pub fn apply(&mut self, update: Update) {
        self.apply_at(update, unix_now());
    }

    /// [`Self::apply`] at `now`, Unix seconds.
    pub fn apply_at(&mut self, mut update: Update, now: u64) {
        self.watch(&mut update.snapshot.sessions, now);
        self.update = Some(update);
        self.reselect();
    }

    /// Compare each session's status with the last read's: a session that
    /// went from busy to idle is `done` until it is looked at (`Enter`) or
    /// works or waits again. The bell is due when a session becomes done,
    /// or starts waiting; never for what was already so at the first read.
    fn watch(&mut self, sessions: &mut [Session], now: u64) {
        let mut seen = HashMap::new();
        for session in sessions.iter_mut() {
            let id = identity(session);
            let status = session.status;
            let before = self.last_status.get(&id).copied();
            match status {
                Status::Busy => {
                    if before != Some(Status::Busy) || !self.runs.contains_key(&id) {
                        self.runs
                            .insert(id.clone(), Finish::start(session.usage.as_ref(), now));
                    }
                }
                Status::Idle => match self.runs.get_mut(&id) {
                    Some(run) if run.ended.is_none() => {
                        if before == Some(Status::Busy) {
                            run.ended = Some(now);
                            self.ring = true;
                        } else {
                            self.runs.remove(&id);
                        }
                    }
                    _ => {}
                },
                Status::Waiting => {
                    self.runs.remove(&id);
                    if before.is_some_and(|b| b != Status::Waiting) {
                        self.ring = true;
                    }
                }
                Status::Done | Status::Unknown => {
                    self.runs.remove(&id);
                }
            }
            if status == Status::Idle {
                if let Some(run) = self.runs.get(&id).filter(|r| r.ended.is_some()) {
                    session.status = Status::Done;
                    session.finish = Some(run.clone());
                }
            }
            seen.insert(id, status);
        }
        self.runs.retain(|id, _| seen.contains_key(id));
        self.last_status = seen;
        if !self.settings.bell {
            self.ring = false;
        }
    }

    fn reselect(&mut self) {
        let position = self
            .selected
            .as_ref()
            .and_then(|key| self.sessions().iter().position(|s| identity(s) == *key))
            .or(self.table.selected())
            .unwrap_or(0);
        self.select(position);
    }

    fn select(&mut self, index: usize) {
        let count = self.sessions().len();
        if count == 0 {
            self.table.select(None);
            self.selected = None;
            return;
        }
        let index = index.min(count - 1);
        self.selected = Some(identity(&self.sessions()[index]));
        self.table.select(Some(index));
    }

    fn move_by(&mut self, step: isize) {
        let current = self.table.selected().unwrap_or(0);
        self.select(current.saturating_add_signed(step));
    }

    fn move_to(&mut self, index: usize) {
        self.select(index);
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if key.kind != KeyEventKind::Press {
            return Action::None;
        }
        // The terminal is in raw mode, so Ctrl-C arrives as a key.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Action::Quit;
        }
        if self.prompt.is_some() {
            return self.on_prompt_key(key.code);
        }
        if self.bell_prompt {
            return self.on_bell_key(key.code);
        }
        // Any key closes help, Esc included; only `q` also quits.
        if self.show_help {
            return match key.code {
                KeyCode::Char('q') => Action::Quit,
                _ => {
                    self.show_help = false;
                    Action::None
                }
            };
        }
        if self.orphan_list.is_some() {
            return self.on_orphan_key(key.code);
        }
        if self.picker.is_some() {
            return self.on_picker_key(key.code);
        }
        match key.code {
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('x') => self.ask_stop_session(),
            KeyCode::Char('X') => {
                if self.orphans().is_empty() {
                    self.say("no orphan ports: none of the ports seen under a session outlived it");
                } else {
                    self.orphan_list = Some(0);
                }
            }
            KeyCode::Enter => {
                if self.demo {
                    self.say("demo data: there is no tab to go to");
                } else {
                    return self.jump();
                }
            }
            KeyCode::Esc => return Action::Quit,
            KeyCode::Char('t') => {
                self.picker = Some(Picker {
                    index: self.settings.theme.index(),
                    before: self.settings.theme,
                });
            }
            KeyCode::Char('b') => self.bell_prompt = true,
            KeyCode::Char('r') => return Action::Refresh,
            KeyCode::Char('?') => self.show_help = true,
            KeyCode::Char('d') => self.show_detail = !self.show_detail,
            KeyCode::Char('j') | KeyCode::Down => self.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_by(-1),
            KeyCode::Char('g') | KeyCode::Home => self.move_to(0),
            KeyCode::Char('G') | KeyCode::End => self.move_to(usize::MAX),
            _ => {}
        }
        Action::None
    }
}

/// Something that stays the same for a session from one read to the next.
fn identity(session: &Session) -> String {
    let entry = &session.entry;
    entry
        .session_id
        .clone()
        .or_else(|| entry.pid.map(|pid| format!("pid {pid}")))
        .or_else(|| entry.name.clone())
        .unwrap_or_default()
}

/// Run the dashboard on the data `poller` sends until the user quits.
/// `schedule` is how the poller reads the session list, for the help text;
/// `settings` holds the theme and panel choices; `no_color` turns colour
/// off entirely.
/// How the dashboard runs, besides its data.
pub struct Options {
    /// How the poller reads the session list, for the help text.
    pub schedule: Schedule,
    /// Theme and panel choices.
    pub settings: Settings,
    /// Turns colour off entirely.
    pub no_color: bool,
    /// Where orphan ports are checked again before one is stopped; `None`
    /// when ports are not read.
    pub ports: Option<ports::Source>,
    /// Invented data: nothing is stopped and no tab is jumped to.
    pub demo: bool,
    /// The config file a theme picked with `t` is saved to; `None` when
    /// there is nowhere to save it.
    pub config: Option<PathBuf>,
    /// Whether the terminal shows 24-bit colour.
    pub truecolor: bool,
    /// A line to show in the bottom line at the start.
    pub notice: Option<String>,
}

pub fn run(poller: Poller, options: Options) -> io::Result<()> {
    let mut app = App::new(options.schedule).with_settings(options.settings);
    app.no_color = options.no_color;
    app.demo = options.demo;
    app.truecolor = options.truecolor;
    if let Some(text) = options.notice {
        app.say(text);
    }
    let mut doer = Doer {
        processes: None,
        ports: options.ports,
        pending: Vec::new(),
        config: options.config,
    };
    // `init` also arranges for the terminal to be restored if we panic.
    let mut terminal = ratatui::try_init()?;
    // Clicks and the wheel come in as events. Mouse reporting is switched
    // off again on the way out, a panic included; capturing is best
    // effort, and the keys work without it.
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = ratatui::crossterm::execute!(io::stdout(), DisableMouseCapture);
        previous(info);
    }));
    let _ = ratatui::crossterm::execute!(io::stdout(), EnableMouseCapture);
    let result = event_loop(&mut terminal, &poller, app, &mut doer);
    let _ = ratatui::crossterm::execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

/// A process asked to stop, watched until it ends or [`GRACE`] runs out.
struct Pending {
    pid: u32,
    started: u64,
    label: String,
    asked_at: Instant,
}

/// Carries out the actions the user said yes to.
struct Doer {
    /// Opened at the first action, so a dashboard that never acts never
    /// reads other processes for it.
    processes: Option<RealProcesses>,
    ports: Option<ports::Source>,
    pending: Vec<Pending>,
    /// Where a picked theme is saved.
    config: Option<PathBuf>,
}

impl Doer {
    /// Save `theme` to the config file, and say how that went.
    fn save_theme(&self, app: &mut App, theme: Theme) {
        let Some(path) = &self.config else {
            app.say(format!(
                "theme {theme} is used until you quit: there is no config folder to save it in"
            ));
            return;
        };
        match config::save_theme(path, theme) {
            Ok(()) => app.say(format!("theme {theme} saved; it is used from now on")),
            Err(problem) => app.say(format!(
                "theme {theme} is used until you quit; saving it failed: {problem}"
            )),
        }
    }

    /// Save whether the bell is on to the config file, and say how that
    /// went.
    fn save_bell(&self, app: &mut App, on: bool) {
        let word = if on { "on" } else { "off" };
        let Some(path) = &self.config else {
            app.say(format!(
                "bell {word} until you quit: there is no config folder to save it in"
            ));
            return;
        };
        match config::save_bell(path, on) {
            Ok(()) => app.say(format!("bell {word}; saved")),
            Err(problem) => app.say(format!(
                "bell {word} until you quit; saving it failed: {problem}"
            )),
        }
    }

    fn processes(&mut self) -> Result<&mut RealProcesses, String> {
        if self.processes.is_none() {
            self.processes = Some(RealProcesses::new()?);
        }
        self.processes
            .as_mut()
            .ok_or_else(|| "the process table cannot be read".to_string())
    }

    fn jump(&mut self, app: &mut App, pid: u32, name: &str) {
        match terminal::jump(pid) {
            Ok(terminal::Jumped::Tab) => app.say(format!("went to {name}'s tab")),
            Ok(terminal::Jumped::Desktop) => {
                app.say(format!("Claude Desktop is in front; pick {name} there"))
            }
            Err(error) => app.say(format!("could not go to {name}'s tab: {error}")),
        }
    }

    fn stop(&mut self, app: &mut App, request: Request) {
        let signal = request.signal;
        match request.target {
            Target::Session {
                name,
                pid,
                started_at_ms,
                ..
            } => {
                let expected = app.forceable.get(&pid).copied();
                let result =
                    self.processes()
                        .map_err(actions::Refusal::Failed)
                        .and_then(|processes| {
                            actions::stop_session(processes, pid, started_at_ms, signal, expected)
                        });
                self.after(app, result, pid, &name, signal);
            }
            Target::Port(orphan) => {
                let Some(listeners) = self.listeners(app) else {
                    return;
                };
                self.stop_port(app, &listeners, &orphan, signal);
            }
            Target::Ports(orphans) => {
                let Some(listeners) = self.listeners(app) else {
                    return;
                };
                for orphan in &orphans {
                    self.stop_port(app, &listeners, orphan, signal);
                }
                if orphans.len() > 1 {
                    app.say(format!(
                        "asked {} orphan ports' programs to stop; any still running after {} s can be forced from X",
                        orphans.len(),
                        GRACE.as_secs()
                    ));
                }
            }
        }
    }

    /// A fresh read of the listening ports, or `None` after saying why
    /// there is none.
    fn listeners(&mut self, app: &mut App) -> Option<Vec<ports::Listener>> {
        let Some(source) = &self.ports else {
            app.say("ports are not read, so a port cannot be checked; nothing was stopped");
            return None;
        };
        match source.read(PORTS_TIMEOUT) {
            Ok(listeners) => Some(listeners),
            Err(error) => {
                app.say(format!(
                    "could not check the port ({error}); nothing was stopped"
                ));
                None
            }
        }
    }

    fn stop_port(
        &mut self,
        app: &mut App,
        listeners: &[ports::Listener],
        orphan: &OrphanPort,
        signal: Signal,
    ) {
        let label = format!("port {}", orphan.port);
        let result = self
            .processes()
            .map_err(actions::Refusal::Failed)
            .and_then(|processes| {
                let started = processes.start_time(orphan.pid);
                actions::stop_port(processes, listeners, orphan, signal)
                    .and(started.ok_or(actions::Refusal::Gone))
            });
        self.after(app, result, orphan.pid, &label, signal);
    }

    fn after(
        &mut self,
        app: &mut App,
        result: Result<u64, actions::Refusal>,
        pid: u32,
        label: &str,
        signal: Signal,
    ) {
        match (result, signal) {
            (Ok(started), Signal::Term) => {
                app.say(format!("asked {label} to stop ({})", signal.name()));
                self.pending.push(Pending {
                    pid,
                    started,
                    label: label.to_string(),
                    asked_at: Instant::now(),
                });
            }
            (Ok(_), Signal::Kill) => {
                app.forceable.remove(&pid);
                app.say(format!("forced {label} to stop ({})", signal.name()));
            }
            (Err(refusal), _) => app.say(format!("{label} was not stopped: {refusal}")),
        }
    }

    /// Look at processes asked to stop whose grace time is up. Returns
    /// whether anything changed.
    fn check_pending(&mut self, app: &mut App) -> bool {
        let (due, waiting): (Vec<Pending>, Vec<Pending>) = self
            .pending
            .drain(..)
            .partition(|pending| pending.asked_at.elapsed() >= GRACE);
        self.pending = waiting;
        if due.is_empty() {
            return false;
        }
        for pending in due {
            let still = self
                .processes()
                .ok()
                .and_then(|processes| processes.start_time(pending.pid));
            if still == Some(pending.started) {
                app.forceable.insert(pending.pid, pending.started);
                app.say(format!(
                    "{} is still running after {} s; press the key again to force it",
                    pending.label,
                    GRACE.as_secs()
                ));
            } else {
                app.forceable.remove(&pending.pid);
                app.say(format!("{} has stopped", pending.label));
            }
        }
        true
    }
}

/// The terminal bell: what it does (a sound, a flash, a notification) is
/// up to the terminal's own settings.
fn ring_bell() -> io::Result<()> {
    use std::io::Write;
    let mut out = io::stdout();
    out.write_all(b"\x07")?;
    out.flush()
}

fn event_loop(
    terminal: &mut DefaultTerminal,
    poller: &Poller,
    mut app: App,
    doer: &mut Doer,
) -> io::Result<()> {
    let mut dirty = true;
    let mut drawn = Instant::now();
    loop {
        // Only the newest data matters.
        // Each update is watched for sessions that finish or start waiting,
        // so none is skipped.
        for update in poller.updates.try_iter() {
            app.apply(update);
            dirty = true;
        }
        if app.take_ring() {
            ring_bell()?;
        }
        if doer.check_pending(&mut app) {
            poller.refresh_now();
            dirty = true;
        }

        if dirty || drawn.elapsed() >= REDRAW_EVERY {
            let now = unix_now();
            terminal.draw(|frame| ui::draw(frame, &mut app, now))?;
            drawn = Instant::now();
            dirty = false;
        }

        if event::poll(INPUT_WAIT)? {
            let action = match event::read()? {
                Event::Key(key) => Some(app.on_key(key)),
                Event::Mouse(mouse) => Some(app.on_mouse(mouse)),
                Event::Resize(..) => {
                    dirty = true;
                    None
                }
                _ => None,
            };
            if let Some(action) = action {
                match action {
                    Action::Quit => return Ok(()),
                    Action::Refresh => poller.refresh_now(),
                    Action::Jump { pid, name } => doer.jump(&mut app, pid, &name),
                    Action::Stop(request) => {
                        doer.stop(&mut app, request);
                        poller.refresh_now();
                    }
                    Action::SaveTheme(theme) => doer.save_theme(&mut app, theme),
                    Action::SaveBell(on) => doer.save_bell(&mut app, on),
                    Action::None => {}
                }
                dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AgentEntry, Snapshot, Status};
    use crate::poller::Health;

    fn session(id: &str, status: Status) -> Session {
        Session {
            entry: AgentEntry {
                session_id: Some(id.to_string()),
                name: Some(format!("demo-{id}")),
                ..AgentEntry::default()
            },
            status,
            usage: None,
            process: None,
            branch: None,
            worktree: None,
            children: Vec::new(),
            ports: Vec::new(),
            history: Vec::new(),
            finish: None,
            cpu_pct: None,
            desktop: false,
        }
    }

    fn update(ids: &[&str]) -> Update {
        Update {
            snapshot: Snapshot {
                sessions: ids.iter().map(|id| session(id, Status::Idle)).collect(),
                quota: None,
                ..Snapshot::default()
            },
            health: Health::default(),
        }
    }

    fn press(app: &mut App, code: KeyCode) -> Action {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn selection_moves_and_stops_at_the_ends() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a", "b", "c"]));
        assert_eq!(app.table.selected(), Some(0));

        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.table.selected(), Some(0), "already at the top");
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.table.selected(), Some(2), "stops at the bottom");
        press(&mut app, KeyCode::Char('g'));
        assert_eq!(app.table.selected(), Some(0));
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(app.table.selected(), Some(2));
    }

    #[test]
    fn selection_follows_a_session_when_rows_reorder() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a", "b", "c"]));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.table.selected(), Some(1), "b is selected");

        app.apply(update(&["b", "c", "a"]));
        assert_eq!(app.table.selected(), Some(0), "still b");

        // The selected session ends: the highlight keeps its place.
        app.apply(update(&["c", "a"]));
        assert_eq!(app.table.selected(), Some(0));

        app.apply(update(&[]));
        assert_eq!(app.table.selected(), None);
    }

    #[test]
    fn a_new_session_on_top_does_not_move_the_selection() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["b", "a"]));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(
            app.selected_session().unwrap().entry.name.as_deref(),
            Some("demo-a")
        );

        // Newest first: a new session pushes every row down one.
        app.apply(update(&["c", "b", "a"]));
        assert_eq!(app.table.selected(), Some(2));
        assert_eq!(
            app.selected_session().unwrap().entry.name.as_deref(),
            Some("demo-a")
        );
    }

    fn statuses(ids: &[(&str, Status)]) -> Update {
        let mut update = update(&[]);
        update.snapshot.sessions = ids
            .iter()
            .map(|(id, status)| session(id, *status))
            .collect();
        update
    }

    fn status_of(app: &App, id: &str) -> Status {
        app.sessions()
            .iter()
            .find(|s| s.entry.session_id.as_deref() == Some(id))
            .unwrap()
            .status
    }

    #[test]
    fn busy_then_idle_is_done_until_looked_at_or_busy_again() {
        let mut app = App::new(Schedule::fixed());
        app.apply_at(statuses(&[("a", Status::Busy), ("b", Status::Idle)]), 100);
        assert!(!app.take_ring(), "nothing rings at the first read");

        app.apply_at(statuses(&[("a", Status::Idle), ("b", Status::Idle)]), 460);
        assert_eq!(status_of(&app, "a"), Status::Done);
        assert_eq!(status_of(&app, "b"), Status::Idle, "never seen busy");
        assert!(app.take_ring());
        let finish = app.sessions()[0].finish.clone().unwrap();
        assert_eq!(finish.summary(None, 700), "finished 4m ago · worked 6m");

        // Still done at the next read, and no second ring.
        app.apply_at(statuses(&[("a", Status::Idle), ("b", Status::Idle)]), 470);
        assert_eq!(status_of(&app, "a"), Status::Done);
        assert!(!app.take_ring());

        // Working again clears it; finishing again makes it done again.
        app.apply_at(statuses(&[("a", Status::Busy), ("b", Status::Idle)]), 480);
        assert_eq!(status_of(&app, "a"), Status::Busy);
        app.apply_at(statuses(&[("a", Status::Idle), ("b", Status::Idle)]), 490);
        assert_eq!(status_of(&app, "a"), Status::Done);

        // Enter on it: it has been looked at, now and at later reads.
        app.demo = false;
        assert_eq!(app.table.selected(), Some(0));
        press(&mut app, KeyCode::Enter);
        assert_eq!(status_of(&app, "a"), Status::Idle);
        app.apply_at(statuses(&[("a", Status::Idle), ("b", Status::Idle)]), 500);
        assert_eq!(status_of(&app, "a"), Status::Idle);
    }

    #[test]
    fn waiting_rings_and_clears_done() {
        let mut app = App::new(Schedule::fixed());
        app.apply_at(statuses(&[("a", Status::Waiting)]), 100);
        assert!(!app.take_ring(), "already waiting at the first read");
        app.apply_at(statuses(&[("a", Status::Busy)]), 110);
        app.apply_at(statuses(&[("a", Status::Idle)]), 120);
        assert!(app.take_ring());
        app.apply_at(statuses(&[("a", Status::Waiting)]), 130);
        assert_eq!(status_of(&app, "a"), Status::Waiting);
        assert!(app.take_ring(), "starting to wait rings");
        // Waiting then idle is not a finished run.
        app.apply_at(statuses(&[("a", Status::Idle)]), 140);
        assert_eq!(status_of(&app, "a"), Status::Idle);
        assert!(!app.take_ring());
    }

    #[test]
    fn a_bell_that_is_off_never_rings() {
        let mut app = App::new(Schedule::fixed());
        app.settings.bell = false;
        app.apply_at(statuses(&[("a", Status::Busy)]), 100);
        app.apply_at(statuses(&[("a", Status::Idle)]), 110);
        assert_eq!(status_of(&app, "a"), Status::Done, "still marked");
        assert!(!app.take_ring());
    }

    #[test]
    fn b_asks_before_switching_the_bell() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a"]));
        assert!(app.settings.bell, "on by default");
        assert_eq!(press(&mut app, KeyCode::Char('b')), Action::None);
        assert!(app.bell_prompt);
        // Other keys leave the box open; Esc cancels.
        assert_eq!(press(&mut app, KeyCode::Char('q')), Action::None);
        assert!(app.bell_prompt);
        press(&mut app, KeyCode::Esc);
        assert!(!app.bell_prompt);
        assert!(app.settings.bell);
        // Enter switches it and asks to save.
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(press(&mut app, KeyCode::Enter), Action::SaveBell(false));
        assert!(!app.settings.bell);
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(press(&mut app, KeyCode::Enter), Action::SaveBell(true));
        // The demo switches it without saving.
        app.demo = true;
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(press(&mut app, KeyCode::Enter), Action::None);
        assert!(!app.settings.bell);
    }

    fn click(app: &mut App, column: u16, row: u16) -> Action {
        app.on_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[test]
    fn a_click_on_a_row_selects_it_and_goes_to_its_tab() {
        let mut app = App::new(Schedule::fixed());
        let mut update = statuses(&[
            ("a", Status::Idle),
            ("b", Status::Waiting),
            ("c", Status::Idle),
        ]);
        update.snapshot.sessions[1].entry.waiting_for = Some("permission prompt".to_string());
        for (pid, session) in update.snapshot.sessions.iter_mut().enumerate() {
            session.entry.pid = Some(4100 + pid as u32);
        }
        app.apply(update);
        // The table drawn from row 3: its header there, then a (row 4), b
        // with its note line (rows 5 and 6), c (row 7).
        app.table_area = Rect::new(0, 3, 80, 10);
        let jump = |name: &str, pid: u32| Action::Jump {
            pid,
            name: name.to_string(),
        };
        assert_eq!(click(&mut app, 10, 4), jump("demo-a", 4100));
        assert_eq!(
            click(&mut app, 10, 6),
            jump("demo-b", 4101),
            "the note line"
        );
        assert_eq!(app.table.selected(), Some(1));
        assert_eq!(click(&mut app, 10, 7), jump("demo-c", 4102));
        // The header, below the rows and outside the table do nothing.
        for (x, y) in [(10, 3), (10, 8), (10, 1), (90, 4)] {
            assert_eq!(click(&mut app, x, y), Action::None, "{x},{y}");
        }
        assert_eq!(app.table.selected(), Some(2));
        // The wheel moves the selection.
        app.on_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.table.selected(), Some(1));
        // While a box is open, clicks are ignored.
        app.show_help = true;
        assert_eq!(click(&mut app, 10, 4), Action::None);
        assert_eq!(app.table.selected(), Some(1));
    }

    #[test]
    fn keys_map_to_actions() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a"]));
        assert_eq!(press(&mut app, KeyCode::Char('r')), Action::Refresh);
        assert_eq!(press(&mut app, KeyCode::Char('x')), Action::None);
        assert_eq!(press(&mut app, KeyCode::Char('q')), Action::Quit);
        assert_eq!(press(&mut app, KeyCode::Esc), Action::Quit);
        assert_eq!(
            app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::Quit
        );
    }

    #[test]
    fn help_opens_and_any_key_closes_it() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a", "b"]));
        press(&mut app, KeyCode::Char('?'));
        assert!(app.show_help);

        assert_eq!(press(&mut app, KeyCode::Char('j')), Action::None);
        assert!(!app.show_help);
        assert_eq!(app.table.selected(), Some(0), "the key only closed help");

        press(&mut app, KeyCode::Char('?'));
        assert_eq!(press(&mut app, KeyCode::Char('q')), Action::Quit);
    }

    #[test]
    fn d_shows_and_hides_the_detail_panel() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a"]));
        assert!(app.show_detail, "on by default");
        assert_eq!(press(&mut app, KeyCode::Char('d')), Action::None);
        assert!(!app.show_detail);
        press(&mut app, KeyCode::Char('d'));
        assert!(app.show_detail);

        let mut settings = Settings::default();
        settings.panels.detail = false;
        let app = App::new(Schedule::fixed()).with_settings(settings);
        assert!(!app.show_detail, "the config file can start it hidden");
    }

    #[test]
    fn esc_closes_help_then_quits() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a"]));
        press(&mut app, KeyCode::Char('?'));
        assert_eq!(press(&mut app, KeyCode::Esc), Action::None);
        assert!(!app.show_help, "only help closed");
        assert_eq!(press(&mut app, KeyCode::Esc), Action::Quit);
    }

    #[test]
    fn keys_in_help_only_close_it() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a", "b"]));
        for key in [KeyCode::Char('d'), KeyCode::Char('x'), KeyCode::Enter] {
            press(&mut app, KeyCode::Char('?'));
            assert_eq!(press(&mut app, key), Action::None);
            assert!(!app.show_help, "{key:?}");
            assert!(app.show_detail, "{key:?}");
            assert!(app.prompt.is_none(), "{key:?}");
        }
    }

    #[test]
    fn p_is_not_a_key() {
        let mut app = App::new(Schedule::fixed());
        app.apply(update(&["a"]));
        assert_eq!(press(&mut app, KeyCode::Char('p')), Action::None);
        assert_eq!(press(&mut app, KeyCode::Char('q')), Action::Quit);
    }
}
