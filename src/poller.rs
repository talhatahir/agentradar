//! Keeps the snapshot fresh on a background thread, so a front end never
//! waits on a subprocess.
//!
//! Reading the session list means starting the agent CLI, which is by far
//! the most expensive thing the dashboard does. Everything else (payload
//! files, the process table, branches) is cheap and is sampled every tick,
//! except the whole process tree, walked after each read of the session
//! list, and the listening ports, read every minute and on request.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::demo;
use crate::history::History;
use crate::merge::{attach_local, merge};
use crate::model::{AgentEntry, ChildProc, Login, ProcInfo, Snapshot};
use crate::sources::agents::{AgentsError, AgentsReport, Source};
use crate::sources::auth;
use crate::sources::git;
use crate::sources::ports::{self, Attribution, LiveSession, PortsError, Tracker};
use crate::sources::procs::{ProcessTable, ProcessTree};
use crate::sources::statusline::{self, StatusCache};

/// How often the session list is read when nothing prompts an earlier read.
pub const BASELINE: Duration = Duration::from_secs(10);
/// The shortest time between two reads that a local signal can cause.
pub const TRIGGER_GAP: Duration = Duration::from_secs(5);
/// How often the cheap local sources are sampled.
pub const TICK: Duration = Duration::from_secs(1);
/// How long the agent CLI gets to answer.
pub const AGENTS_TIMEOUT: Duration = Duration::from_secs(5);
/// A session using at least this share of one core counts as active.
pub const ACTIVE_CPU_PCT: f32 = 5.0;

/// How often listening ports are read when nothing prompts an earlier read.
pub const PORTS_EVERY: Duration = Duration::from_secs(60);
/// How long `lsof` gets to answer.
pub const PORTS_TIMEOUT: Duration = Duration::from_secs(3);
/// A process tree walk younger than this is fresh enough to attribute
/// ports with, so a ports read straight after a list read does not walk
/// the tree twice.
const TREE_FRESH: Duration = Duration::from_secs(1);

/// The shortest time between two clean-ups of old payload files.
pub const PRUNE_EVERY: Duration = Duration::from_secs(3_600);

/// Two process samples closer together than this cannot give a usable CPU
/// figure, so the second one is skipped.
const PROCESS_SAMPLE_GAP: Duration = Duration::from_millis(250);

/// When the session list is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schedule {
    /// At a fixed interval, and when the user asks.
    Fixed { every: Duration },
    /// At `baseline`, and sooner when a local signal suggests something
    /// changed, but never within `gap` of the previous read.
    Adaptive { baseline: Duration, gap: Duration },
}

impl Schedule {
    pub fn fixed() -> Self {
        Self::Fixed { every: BASELINE }
    }

    pub fn adaptive() -> Self {
        Self::Adaptive {
            baseline: BASELINE,
            gap: TRIGGER_GAP,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollReason {
    First,
    Manual,
    Baseline,
    Trigger,
}

/// Decides when the session list is due. Time is passed in rather than read
/// from a clock, so a recorded run can be replayed through the same logic.
#[derive(Debug, Clone)]
pub struct Scheduler {
    schedule: Schedule,
    last_poll: Option<Duration>,
    trigger_pending: bool,
    manual_pending: bool,
}

impl Scheduler {
    pub fn new(schedule: Schedule) -> Self {
        Self {
            schedule,
            last_poll: None,
            trigger_pending: false,
            manual_pending: false,
        }
    }

    /// A local signal fired. It stays pending until the next read.
    pub fn note_trigger(&mut self) {
        self.trigger_pending = true;
    }

    /// The user asked for a refresh.
    pub fn request_now(&mut self) {
        self.manual_pending = true;
    }

    pub fn due(&self, now: Duration) -> Option<PollReason> {
        let Some(last) = self.last_poll else {
            return Some(PollReason::First);
        };
        if self.manual_pending {
            return Some(PollReason::Manual);
        }
        let waited = now.saturating_sub(last);
        match self.schedule {
            Schedule::Fixed { every } => (waited >= every).then_some(PollReason::Baseline),
            Schedule::Adaptive { baseline, gap } => {
                if waited >= baseline {
                    Some(PollReason::Baseline)
                } else if self.trigger_pending && waited >= gap {
                    Some(PollReason::Trigger)
                } else {
                    None
                }
            }
        }
    }

    /// The session list was read at `now`.
    pub fn polled(&mut self, now: Duration) {
        self.last_poll = Some(now);
        self.trigger_pending = false;
        self.manual_pending = false;
    }
}

/// Cheap local hints that the session list may have changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signals {
    /// Sessions whose saved payload is new or was rewritten.
    pub changed_sessions: Vec<String>,
    /// Session processes that went from quiet to active or back.
    pub switched_pids: Vec<u32>,
    /// Session processes that are no longer running.
    pub exited_pids: Vec<u32>,
}

impl Signals {
    pub fn any(&self) -> bool {
        !(self.changed_sessions.is_empty()
            && self.switched_pids.is_empty()
            && self.exited_pids.is_empty())
    }
}

/// Owns every source and the latest data read from each.
pub struct Collector {
    agents: Source,
    status: Option<StatusCache>,
    procs: Option<ProcessTable>,
    procs_at: Option<Instant>,
    entries: Vec<AgentEntry>,
    /// When the session list was last read successfully, Unix seconds.
    read_at: Option<u64>,
    drift: Vec<&'static str>,
    processes: HashMap<u32, ProcInfo>,
    branches: HashMap<String, String>,
    /// Which checkout each directory is in, by directory.
    worktrees: HashMap<String, String>,
    active: HashMap<u32, bool>,
    exited: HashSet<u32>,
    /// Whether old payload files may be deleted. Off unless asked for.
    prune: bool,
    pruned_at: Option<Instant>,
    tree: Option<ProcessTree>,
    tree_at: Option<Instant>,
    /// Descendants of each session process, from the last tree walk.
    children: HashMap<u32, Vec<ChildProc>>,
    /// Session processes that run inside the Claude Desktop app.
    desktop: HashSet<u32>,
    /// Every process's parent, from the last tree walk.
    parents: HashMap<u32, u32>,
    /// Listening ports. Off unless asked for.
    ports: Option<PortsState>,
    /// Context history. Off unless asked for: one-shot output has none.
    history: Option<History>,
    /// Whether to read how the CLI is signed in. Off unless asked for.
    login_wanted: bool,
    login: Option<Login>,
}

struct PortsState {
    source: ports::Source,
    tracker: Tracker,
    attribution: Attribution,
    /// Whether a read has succeeded.
    known: bool,
    /// When ports were last read successfully, Unix seconds.
    read_at: Option<u64>,
    /// Set once `lsof` turns out not to exist; it is not looked for again.
    missing: Option<PortsError>,
}

impl Collector {
    /// `status_dir` is where captured payloads live; `None` when it cannot
    /// be worked out, in which case the usage columns stay empty.
    pub fn new(agents: Source, status_dir: Option<PathBuf>) -> Self {
        let mut status = status_dir.map(StatusCache::new);
        // Load what is already saved, so only later changes count as signals.
        if let Some(cache) = status.as_mut() {
            cache.refresh();
        }
        Self {
            agents,
            status,
            procs: ProcessTable::new().ok(),
            procs_at: None,
            entries: Vec::new(),
            read_at: None,
            drift: Vec::new(),
            processes: HashMap::new(),
            branches: HashMap::new(),
            worktrees: HashMap::new(),
            active: HashMap::new(),
            exited: HashSet::new(),
            prune: false,
            pruned_at: None,
            tree: ProcessTree::new().ok(),
            tree_at: None,
            children: HashMap::new(),
            desktop: HashSet::new(),
            parents: HashMap::new(),
            ports: None,
            history: None,
            login_wanted: false,
            login: None,
        }
    }

    /// Read how the agent CLI is signed in when [`Self::poll_login`] is
    /// called. Only for the real CLI, never a saved session list.
    pub fn enable_login(&mut self) {
        self.login_wanted = matches!(self.agents, Source::Cli);
    }

    /// Read how the agent CLI is signed in. A failure leaves nothing to
    /// show; it is never an error.
    pub fn poll_login(&mut self) {
        if self.login_wanted {
            self.login = auth::read(auth::TIMEOUT);
        }
    }

    /// Read listening ports from `source` when [`Self::poll_ports`] is
    /// called. Without this, ports stay unknown.
    pub fn enable_ports(&mut self, source: ports::Source) {
        self.ports = Some(PortsState {
            source,
            tracker: Tracker::new(),
            attribution: Attribution::default(),
            known: false,
            read_at: None,
            missing: None,
        });
    }

    pub fn has_ports(&self) -> bool {
        self.ports.is_some()
    }

    /// Keep a context history per session from now on. Only the dashboard
    /// asks for this.
    ///
    /// Payloads already saved count as the starting point, not as changes,
    /// so the history starts empty and grows with each later payload.
    pub fn enable_history(&mut self) {
        let mut history = History::new();
        if let Some(cache) = &self.status {
            for (id, usage) in cache.usages() {
                history.start_from(&id, &usage);
            }
        }
        self.history = Some(history);
    }

    /// When ports were last read successfully, Unix seconds.
    pub fn ports_at(&self) -> Option<u64> {
        self.ports.as_ref().and_then(|p| p.read_at)
    }

    /// Let the poller thread delete old payload files (see
    /// [`statusline::prune`]). Only the dashboard asks for this, and only
    /// when the status folder is the default one: a folder given on the
    /// command line may hold fixtures.
    pub fn enable_pruning(&mut self) {
        self.prune = true;
    }

    /// Delete old payload files if pruning is on and the last clean-up was
    /// over [`PRUNE_EVERY`] ago. Call only after a successful read of the
    /// session list, which says which sessions are live.
    pub fn maybe_prune(&mut self) -> Option<statusline::Pruned> {
        if !self.prune || self.read_at.is_none() {
            return None;
        }
        if self.pruned_at.is_some_and(|at| at.elapsed() < PRUNE_EVERY) {
            return None;
        }
        let dir = self.status.as_ref()?.dir().to_path_buf();
        let live: HashSet<String> = self
            .entries
            .iter()
            .filter_map(|e| e.session_id.clone())
            .collect();
        self.pruned_at = Some(Instant::now());
        Some(statusline::prune(&dir, &live, SystemTime::now()))
    }

    pub fn entries(&self) -> &[AgentEntry] {
        &self.entries
    }

    /// When the session list was last read successfully, Unix seconds.
    pub fn read_at(&self) -> Option<u64> {
        self.read_at
    }

    /// Expected fields the last session list lacked.
    pub fn drift(&self) -> &[&'static str] {
        &self.drift
    }

    /// How many payload files are loaded.
    pub fn payloads(&self) -> usize {
        self.status.as_ref().map_or(0, StatusCache::len)
    }

    /// Read the session list. On failure the previous list is kept.
    pub fn poll_agents(&mut self) -> Result<(), AgentsError> {
        let report = self.agents.read(AGENTS_TIMEOUT)?;
        self.accept(report);
        let now = unix_now();
        self.read_at = Some(now);
        self.sample_tree();
        if let Some(ports) = self.ports.as_mut() {
            let live: Vec<String> = self.entries.iter().filter_map(AgentEntry::key).collect();
            ports
                .tracker
                .sessions_seen(live.iter().map(String::as_str), now);
        }
        Ok(())
    }

    /// Walk the whole process tree to find each session's descendants and
    /// every process's parent.
    pub fn sample_tree(&mut self) {
        let Some(tree) = self.tree.as_mut() else {
            return;
        };
        let roots: Vec<u32> = self.entries.iter().filter_map(|e| e.pid).collect();
        let sample = tree.sample(&roots);
        self.children = sample.descendants;
        self.desktop = sample.desktop;
        self.parents = sample.parents;
        self.tree_at = Some(Instant::now());
    }

    /// Read the listening ports and work out which session each belongs
    /// to. Does nothing unless [`Self::enable_ports`] was called. Once
    /// `lsof` is found missing, it is not looked for again. On any other
    /// failure the previous ports are kept.
    pub fn poll_ports(&mut self) -> Result<(), PortsError> {
        let Some(state) = self.ports.as_ref() else {
            return Ok(());
        };
        if let Some(missing) = &state.missing {
            return Err(missing.clone());
        }
        if !self.tree_at.is_some_and(|at| at.elapsed() < TREE_FRESH) {
            self.sample_tree();
        }
        let sessions: Vec<LiveSession> = self
            .entries
            .iter()
            .filter_map(LiveSession::from_entry)
            .collect();
        let Some(state) = self.ports.as_mut() else {
            return Ok(());
        };
        match state.source.read(PORTS_TIMEOUT) {
            Ok(listeners) => {
                let now = unix_now();
                state.attribution = state
                    .tracker
                    .update(&listeners, &self.parents, &sessions, now);
                state.known = true;
                state.read_at = Some(now);
                Ok(())
            }
            Err(error) => {
                if matches!(error, PortsError::NotInstalled(_)) {
                    state.missing = Some(error.clone());
                    state.known = false;
                    state.attribution = Attribution::default();
                }
                Err(error)
            }
        }
    }

    fn accept(&mut self, report: AgentsReport) {
        self.drift = report.missing_core_fields();
        self.entries = report.entries;

        let pids: HashSet<u32> = self.entries.iter().filter_map(|e| e.pid).collect();
        self.processes.retain(|pid, _| pids.contains(pid));
        self.active.retain(|pid, _| pids.contains(pid));
        self.exited.retain(|pid| pids.contains(pid));
        self.children.retain(|pid, _| pids.contains(pid));
        self.desktop.retain(|pid| pids.contains(pid));
        if let Some(history) = self.history.as_mut() {
            history.retain(&self.entries.iter().filter_map(AgentEntry::key).collect());
        }

        // Reading a branch and a worktree is a few small file reads, so it
        // is simply redone for every directory each time the list arrives.
        let dirs: HashSet<&str> = self
            .entries
            .iter()
            .filter_map(|e| e.cwd.as_deref())
            .collect();
        self.branches = dirs
            .iter()
            .filter_map(|cwd| Some((cwd.to_string(), git::branch(cwd.as_ref())?)))
            .collect();
        self.worktrees = dirs
            .iter()
            .filter_map(|cwd| Some((cwd.to_string(), git::worktree(cwd.as_ref())?)))
            .collect();
    }

    /// Sample the cheap local sources and say what changed since last time.
    pub fn sample_local(&mut self) -> Signals {
        let mut signals = Signals::default();

        if let Some(cache) = self.status.as_mut() {
            signals.changed_sessions = cache.refresh().changed;
            if let Some(history) = self.history.as_mut() {
                for id in self.entries.iter().filter_map(|e| e.session_id.as_deref()) {
                    if let Some(usage) = cache.get(id) {
                        history.observe(id, usage);
                    }
                }
            }
        }

        let too_soon = self
            .procs_at
            .is_some_and(|at| at.elapsed() < PROCESS_SAMPLE_GAP);
        let pids: Vec<u32> = self.entries.iter().filter_map(|e| e.pid).collect();
        if let (Some(table), false) = (self.procs.as_mut(), too_soon) {
            // The programs the sessions started are sampled too, for each
            // session's CPU in total; they are found by the tree walk.
            let mut all = pids.clone();
            all.extend(self.children.values().flatten().map(|child| child.pid));
            let sample = table.sample(&all);
            self.procs_at = Some(Instant::now());

            for &pid in &pids {
                match sample.get(&pid) {
                    Some(info) => {
                        let Some(cpu) = info.cpu_pct else { continue };
                        let now_active = cpu >= ACTIVE_CPU_PCT;
                        if self
                            .active
                            .insert(pid, now_active)
                            .is_some_and(|was| was != now_active)
                        {
                            signals.switched_pids.push(pid);
                        }
                    }
                    // Reported once; the entry goes away with the next list.
                    None => {
                        if self.exited.insert(pid) {
                            signals.exited_pids.push(pid);
                        }
                    }
                }
            }
            self.processes = sample;
        }

        signals
    }

    pub fn snapshot(&self) -> Snapshot {
        let usage = self
            .status
            .as_ref()
            .map(StatusCache::usages)
            .unwrap_or_default();
        let mut snapshot = merge(&self.entries, &usage, &self.processes, &self.branches);
        for session in &mut snapshot.sessions {
            session.worktree = session
                .entry
                .cwd
                .as_ref()
                .and_then(|cwd| self.worktrees.get(cwd))
                .cloned();
        }
        let history: HashMap<String, Vec<f32>> = match &self.history {
            Some(history) => self
                .entries
                .iter()
                .filter_map(|e| e.session_id.as_deref())
                .map(|id| (id.to_string(), history.values(id)))
                .filter(|(_, values)| !values.is_empty())
                .collect(),
            None => HashMap::new(),
        };
        let no_ports = HashMap::new();
        let ports = self
            .ports
            .as_ref()
            .map_or(&no_ports, |p| &p.attribution.by_session);
        attach_local(
            &mut snapshot,
            &self.children,
            &self.processes,
            ports,
            &history,
        );
        for session in &mut snapshot.sessions {
            session.desktop = session
                .entry
                .pid
                .is_some_and(|pid| self.desktop.contains(&pid));
        }
        if let Some(state) = &self.ports {
            snapshot.orphan_ports = state.attribution.orphans.clone();
            snapshot.ports_known = state.known;
        }
        snapshot.login = self.login.clone();
        snapshot
    }
}

/// How the sources are doing, for the footer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health {
    /// When the session list was last read successfully, Unix seconds.
    pub agents_at: Option<u64>,
    /// Why the most recent read failed, if it did.
    pub agents_error: Option<String>,
    /// Expected fields the session list lacked.
    pub drift: Vec<&'static str>,
    /// How many times the session list has been read.
    pub polls: u64,
    pub last_reason: Option<PollReason>,
    /// How many payload files are loaded.
    pub payloads: usize,
    /// When listening ports were last read successfully, Unix seconds.
    pub ports_at: Option<u64>,
    /// Why the most recent ports read failed, if it did. Stays set once
    /// `lsof` is found missing.
    pub ports_error: Option<String>,
    /// How many times a ports read was attempted.
    pub ports_reads: u64,
}

/// One message from the poller to a front end.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Update {
    pub snapshot: Snapshot,
    pub health: Health,
}

enum Request {
    RefreshNow,
    Shutdown,
}

/// A running background poller. Dropping it stops the thread.
pub struct Poller {
    pub updates: Receiver<Update>,
    requests: Sender<Request>,
    thread: Option<JoinHandle<()>>,
}

impl Poller {
    pub fn spawn(collector: Collector, schedule: Schedule) -> std::io::Result<Self> {
        let (update_tx, updates) = mpsc::channel();
        let (requests, request_rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("agentradar-poller".to_string())
            .spawn(move || run(collector, schedule, update_tx, request_rx))?;
        Ok(Self {
            updates,
            requests,
            thread: Some(thread),
        })
    }

    /// A poller that sends the invented data of [`demo::snapshot`] every
    /// tick and reads nothing. A refresh request does nothing.
    pub fn spawn_demo() -> std::io::Result<Self> {
        let (update_tx, updates) = mpsc::channel();
        let (requests, request_rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("agentradar-demo".to_string())
            .spawn(move || run_demo(update_tx, request_rx))?;
        Ok(Self {
            updates,
            requests,
            thread: Some(thread),
        })
    }

    /// Read the session list as soon as possible.
    pub fn refresh_now(&self) {
        let _ = self.requests.send(Request::RefreshNow);
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    mut collector: Collector,
    schedule: Schedule,
    updates: Sender<Update>,
    requests: Receiver<Request>,
) {
    let started = Instant::now();
    let mut scheduler = Scheduler::new(schedule);
    let mut health = Health::default();
    let mut ports_read: Option<Instant> = None;
    // Ports are read at the first pass, then every PORTS_EVERY and on
    // request.
    let mut ports_pending = collector.has_ports();
    collector.enable_history();
    // How the CLI is signed in is read after the first update has gone
    // out, so the screen never waits on it, and again on request.
    let mut login_pending = true;
    if collector.read_at().is_some() {
        // The caller has already read the list once, to find out before
        // taking over the screen whether it can be read at all.
        scheduler.polled(started.elapsed());
        health.agents_at = collector.read_at();
        health.drift = collector.drift().to_vec();
        health.polls = 1;
        health.last_reason = Some(PollReason::First);
        collector.maybe_prune();
    }

    loop {
        if let Some(reason) = scheduler.due(started.elapsed()) {
            if reason == PollReason::Manual {
                ports_pending = collector.has_ports();
                login_pending = true;
            }
            match collector.poll_agents() {
                Ok(()) => {
                    health.agents_at = collector.read_at();
                    health.agents_error = None;
                    health.drift = collector.drift().to_vec();
                    collector.maybe_prune();
                }
                Err(e) => health.agents_error = Some(e.to_string()),
            }
            scheduler.polled(started.elapsed());
            health.polls += 1;
            health.last_reason = Some(reason);
        }

        if ports_read.is_some_and(|at| at.elapsed() >= PORTS_EVERY) {
            ports_pending = collector.has_ports();
        }

        if collector.sample_local().any() {
            scheduler.note_trigger();
        }
        health.payloads = collector.payloads();

        let update = Update {
            snapshot: collector.snapshot(),
            health: health.clone(),
        };
        if updates.send(update).is_err() {
            return; // the front end is gone
        }

        if login_pending {
            collector.poll_login();
            login_pending = false;
        }

        // Ports are read after the update is sent, so the screen never
        // waits on `lsof`; what it finds goes out straight after.
        let ports_now = ports_pending;
        if ports_pending {
            match collector.poll_ports() {
                Ok(()) => {
                    health.ports_at = collector.ports_at();
                    health.ports_error = None;
                }
                Err(e) => health.ports_error = Some(e.to_string()),
            }
            health.ports_reads += 1;
            ports_read = Some(Instant::now());
            ports_pending = false;
        }

        // A signal that may be acted on already does not wait out the tick.
        let wait = if ports_now || scheduler.due(started.elapsed()).is_some() {
            Duration::ZERO
        } else {
            TICK
        };
        match requests.recv_timeout(wait) {
            Ok(Request::RefreshNow) => scheduler.request_now(),
            Ok(Request::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn run_demo(updates: Sender<Update>, requests: Receiver<Request>) {
    loop {
        let now = unix_now();
        let update = Update {
            snapshot: demo::snapshot(now),
            health: demo::health(now),
        };
        if updates.send(update).is_err() {
            return;
        }
        match requests.recv_timeout(TICK) {
            Ok(Request::RefreshNow) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Request::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn the_first_read_is_due_at_once() {
        let scheduler = Scheduler::new(Schedule::fixed());
        assert_eq!(scheduler.due(secs(0)), Some(PollReason::First));
    }

    #[test]
    fn fixed_schedule_ignores_signals() {
        let mut scheduler = Scheduler::new(Schedule::fixed());
        scheduler.polled(secs(0));
        scheduler.note_trigger();
        assert_eq!(scheduler.due(secs(6)), None);
        assert_eq!(scheduler.due(secs(9)), None);
        assert_eq!(scheduler.due(secs(10)), Some(PollReason::Baseline));
    }

    #[test]
    fn adaptive_schedule_reads_early_on_a_signal_but_respects_the_gap() {
        let mut scheduler = Scheduler::new(Schedule::adaptive());
        scheduler.polled(secs(0));
        assert_eq!(scheduler.due(secs(6)), None, "no signal, no early read");

        scheduler.note_trigger();
        assert_eq!(scheduler.due(secs(3)), None, "inside the gap");
        assert_eq!(scheduler.due(secs(5)), Some(PollReason::Trigger));

        scheduler.polled(secs(5));
        assert_eq!(scheduler.due(secs(11)), None, "the signal was used up");
        assert_eq!(scheduler.due(secs(15)), Some(PollReason::Baseline));
    }

    #[test]
    fn a_manual_refresh_is_due_immediately() {
        for schedule in [Schedule::fixed(), Schedule::adaptive()] {
            let mut scheduler = Scheduler::new(schedule);
            scheduler.polled(secs(0));
            scheduler.request_now();
            assert_eq!(scheduler.due(secs(1)), Some(PollReason::Manual));
            scheduler.polled(secs(1));
            assert_eq!(scheduler.due(secs(2)), None);
        }
    }

    #[test]
    fn signals_report_whether_anything_fired() {
        assert!(!Signals::default().any());
        assert!(Signals {
            exited_pids: vec![1],
            ..Signals::default()
        }
        .any());
    }
}
