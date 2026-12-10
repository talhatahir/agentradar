//! `agentradar doctor`: read every source once and say what looks wrong.
//!
//! The sources belong to another program and change between its versions.
//! This is where such a change is reported in words, instead of showing up
//! as a quietly empty column. The report names fields and counts only, never
//! session names or directories, so it is safe to paste into a bug report.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::config;
use crate::format;
use crate::model::Status;
use crate::poller::{unix_now, PORTS_TIMEOUT};
use crate::setup::{self, CaptureState};
use crate::sources::agents::{self, AgentsError, AgentsReport, Source};
use crate::sources::ports::{self, LiveSession, PortsError, Tracker};
use crate::sources::procs::{ProcessTable, ProcessTree};
use crate::sources::statusline;

const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Options {
    pub agents: Source,
    pub status_dir: Option<PathBuf>,
    /// The agent CLI's user settings file; `None` when it cannot be worked
    /// out.
    pub settings: Option<PathBuf>,
    /// The agentradar binary that is running, to compare with the one the
    /// settings run.
    pub binary: Option<PathBuf>,
}

/// The checks [`Options`] does not cover. The default skips them all, so
/// [`run`] reads no ports and no config file.
#[derive(Debug, Clone, Default)]
pub struct Extra {
    pub ports: PortsCheck,
    pub config: ConfigCheck,
}

#[derive(Debug, Clone, Default)]
pub enum PortsCheck {
    #[default]
    Skip,
    /// The session list is a saved copy, so its pids say nothing about
    /// this machine's ports; the section only says so.
    SavedList,
    Read(ports::Source),
}

#[derive(Debug, Clone, Default)]
pub enum ConfigCheck {
    #[default]
    Skip,
    /// The file's place cannot be worked out because HOME is not set.
    NoHome,
    At(PathBuf),
}

/// Payloads newer than this, and newer than the settings file, count as
/// still arriving.
const ARRIVING: Duration = Duration::from_secs(24 * 3_600);

pub struct Outcome {
    pub text: String,
    /// How many checks failed or found drift. Zero means all is well.
    pub problems: usize,
}

struct Report {
    text: String,
    problems: usize,
}

impl Report {
    fn heading(&mut self, title: &str) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        let _ = writeln!(self.text, "{title}");
    }

    fn line(&mut self, mark: &str, message: impl AsRef<str>) {
        // Messages quote field names, status words and error text that come
        // from another program.
        let message = format::printable(message.as_ref());
        let _ = writeln!(self.text, "  {mark:<5} {message}");
    }

    fn ok(&mut self, message: impl AsRef<str>) {
        self.line("ok", message);
    }

    fn note(&mut self, message: impl AsRef<str>) {
        self.line("note", message);
    }

    fn drift(&mut self, message: impl AsRef<str>) {
        self.problems += 1;
        self.line("DRIFT", message);
    }

    fn fail(&mut self, message: impl AsRef<str>) {
        self.problems += 1;
        self.line("FAIL", message);
    }
}

/// Check the session list, capture, payloads and process table.
pub fn run(options: &Options) -> Outcome {
    run_with(options, &Extra::default())
}

/// [`run`], plus the listening ports and the config file as `extra` says.
pub fn run_with(options: &Options, extra: &Extra) -> Outcome {
    let mut report = Report {
        text: String::new(),
        problems: 0,
    };

    let sessions = check_agents(&mut report, &options.agents);
    check_login(&mut report, &options.agents);
    check_capture(&mut report, options, sessions.as_ref());
    check_payloads(
        &mut report,
        options.status_dir.as_deref(),
        sessions.as_ref(),
    );
    check_processes(&mut report, sessions.as_ref());
    check_ports(&mut report, &extra.ports, sessions.as_ref());
    check_config(&mut report, &extra.config);

    report.text.push('\n');
    let _ = match report.problems {
        0 => writeln!(report.text, "No problems found."),
        1 => writeln!(report.text, "1 problem found."),
        n => writeln!(report.text, "{n} problems found."),
    };
    Outcome {
        text: report.text,
        problems: report.problems,
    }
}

/// How the agent CLI is signed in. Only ever notes: the dashboard works
/// the same without it.
fn check_login(report: &mut Report, source: &Source) {
    if !matches!(source, Source::Cli) {
        return;
    }
    report.heading("Login (agent CLI, `auth status --json`)");
    let Some(login) = crate::sources::auth::read(crate::sources::auth::TIMEOUT) else {
        report.note("could not be read; the dashboard shows no login type");
        return;
    };
    match login.label() {
        Some(label) => report.ok(format!("shown as: {label}")),
        None => report.note("a sign-in method this version does not know; nothing is shown"),
    }
    if login.subscription.is_none() && login.method.as_deref() == Some("claude.ai") {
        report.note("no subscription type reported, so the plan is not named");
    }
}

fn check_agents(report: &mut Report, source: &Source) -> Option<AgentsReport> {
    match source {
        Source::Cli => {
            report.heading("Session list (agent CLI, `agents --json`)");
            if let Some(version) = agents::cli_version(TIMEOUT) {
                report.note(format!("agent CLI version {version}"));
            }
        }
        Source::File(path) => {
            report.heading(&format!("Session list (saved copy, {})", tilde(path)));
        }
    }
    let started = Instant::now();
    let result = source.read(TIMEOUT);
    let took = started.elapsed();

    let sessions = match result {
        Ok(sessions) => sessions,
        Err(error) => {
            report.fail(error.to_string());
            if matches!(error, AgentsError::NotInstalled(_)) {
                report.note(format!(
                    "install the agent CLI, or set {} to its path",
                    agents::BINARY_ENV
                ));
            }
            return None;
        }
    };

    let total = sessions.entries.len();
    report.ok(format!(
        "{total} {} ({} interactive), read in {} ms",
        plural(total, "session"),
        sessions.interactive,
        took.as_millis()
    ));
    if sessions.skipped > 0 {
        report.note(format!(
            "{} list {} not objects and were ignored",
            sessions.skipped,
            if sessions.skipped == 1 {
                "entry was"
            } else {
                "entries were"
            }
        ));
    }

    if total == 0 {
        report.note("no sessions are running, so the fields could not be checked");
        return Some(sessions);
    }

    let missing = sessions.missing_core_fields();
    if missing.is_empty() {
        report.ok(format!(
            "expected fields are present ({})",
            checked_fields(&sessions).join(", ")
        ));
    }
    for field in &missing {
        report.drift(format!(
            "expected field `{field}` was not seen on any session"
        ));
    }

    let unknown = sessions.unknown_fields();
    if !unknown.is_empty() {
        report.note(format!(
            "fields this version does not read: {}",
            counted(&sessions, &unknown)
        ));
        if !missing.is_empty() {
            report.note("a missing field next to an unread one often means a rename");
        }
    }

    let optional: Vec<&str> = agents::OPTIONAL_FIELDS
        .into_iter()
        .filter(|field| sessions.seen_fields.contains_key(*field))
        .collect();
    if !optional.is_empty() {
        report.note(format!(
            "optional fields seen: {}",
            counted(&sessions, &optional)
        ));
    }

    let mut odd_statuses: BTreeMap<&str, usize> = BTreeMap::new();
    for entry in &sessions.entries {
        if let Some(word) = entry.status.as_deref() {
            if Status::parse(Some(word)) == Status::Unknown {
                *odd_statuses.entry(word).or_default() += 1;
            }
        }
    }
    if !odd_statuses.is_empty() {
        let words: Vec<String> = odd_statuses
            .iter()
            .map(|(word, n)| format!("{word} ({n})"))
            .collect();
        report.drift(format!(
            "status words this version does not know, shown as they are: {}",
            words.join(", ")
        ));
    }

    Some(sessions)
}

/// The expected fields this particular list allowed us to check.
fn checked_fields(sessions: &AgentsReport) -> Vec<&'static str> {
    let mut fields: Vec<&'static str> = agents::ALWAYS_FIELDS.to_vec();
    if sessions.interactive > 0 {
        fields.extend(agents::LIVE_FIELDS);
    }
    fields.sort_unstable();
    fields
}

fn counted(sessions: &AgentsReport, fields: &[&str]) -> String {
    fields
        .iter()
        .map(|field| {
            let n = sessions.seen_fields.get(*field).copied().unwrap_or(0);
            format!("{field} ({n})")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn check_payloads(report: &mut Report, dir: Option<&Path>, sessions: Option<&AgentsReport>) {
    let Some(dir) = dir else {
        report.heading("Status line payloads");
        report.note("the state folder cannot be worked out because HOME is not set");
        return;
    };
    report.heading(&format!("Status line payloads ({})", tilde(dir)));

    let mut payloads: Vec<(String, String)> = Vec::new(); // (session id, raw text)
    let mut unreadable = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            match fs::read_to_string(&path) {
                Ok(raw) => payloads.push((id.to_string(), raw)),
                Err(_) => unreadable += 1,
            }
        }
    }

    if payloads.is_empty() && unreadable == 0 {
        report.note("no payloads are saved here");
        report.note(
            "the model, context, token, cost and quota figures need the optional \
             status line capture (`agentradar setup`); everything else works without it",
        );
        return;
    }

    // Sessions started at different times can run different versions of the
    // agent CLI side by side, so the fields are checked per version.
    struct Seen {
        payloads: usize,
        missing: BTreeMap<&'static str, usize>,
        with_quota: usize,
    }
    let mut by_version: BTreeMap<String, Seen> = BTreeMap::new();
    let mut invalid = 0;
    for (_, raw) in &payloads {
        let (Ok(usage), Ok(missing)) = (statusline::parse(raw), statusline::missing_fields(raw))
        else {
            invalid += 1;
            continue;
        };
        let version = usage.version.unwrap_or_else(|| "unknown".to_string());
        let seen = by_version.entry(version).or_insert(Seen {
            payloads: 0,
            missing: BTreeMap::new(),
            with_quota: 0,
        });
        seen.payloads += 1;
        if usage.quota.is_some() {
            seen.with_quota += 1;
        }
        for field in missing {
            *seen.missing.entry(field).or_default() += 1;
        }
    }

    let valid = payloads.len() - invalid;
    report.ok(format!("{valid} {} read", plural(valid, "payload")));
    if invalid + unreadable > 0 {
        report.note(format!(
            "{} {} could not be read as a payload",
            invalid + unreadable,
            plural(invalid + unreadable, "file")
        ));
    }

    for (version, seen) in &by_version {
        let n = seen.payloads;
        let quota = match seen.with_quota {
            0 => "quota not reported (this depends on the plan)".to_string(),
            q if q == n => "quota reported".to_string(),
            q => format!("quota reported by {q} of {n}"),
        };
        if seen.missing.is_empty() {
            report.ok(format!(
                "version {version}: {n} {}, expected fields are present, {quota}",
                plural(n, "payload")
            ));
            continue;
        }
        report.note(format!(
            "version {version}: {n} {}, {quota}",
            plural(n, "payload")
        ));
        for (field, count) in &seen.missing {
            if *count == n {
                report.drift(format!(
                    "version {version}: expected field `{field}` is in none of its payloads"
                ));
            } else {
                report.note(format!(
                    "version {version}: `{field}` is missing from {count} of {n} payloads"
                ));
            }
        }
    }

    if let Some(sessions) = sessions {
        let running: Vec<&str> = sessions
            .entries
            .iter()
            .filter_map(|e| e.session_id.as_deref())
            .collect();
        let covered = running
            .iter()
            .filter(|id| payloads.iter().any(|(saved, _)| saved == *id))
            .count();
        if !running.is_empty() && covered < running.len() {
            report.note(format!(
                "{covered} of {} running sessions have a payload; a session saves one \
                 the next time its status line updates",
                running.len()
            ));
        }
    }
}

fn check_capture(report: &mut Report, options: &Options, sessions: Option<&AgentsReport>) {
    let Some(settings) = options.settings.as_deref() else {
        report.heading("Status line capture");
        report.note("the settings file cannot be worked out because HOME is not set");
        return;
    };
    report.heading(&format!("Status line capture ({})", tilde(settings)));

    let state = match fs::read_to_string(settings) {
        Ok(text) => Some(setup::capture_state(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            report.note("the settings file does not exist; run `agentradar setup`");
            None
        }
        Err(error) => {
            report.note(format!(
                "the settings file could not be read: {}",
                error.kind()
            ));
            None
        }
    };
    let ours = match &state {
        Some(CaptureState::Wrapped { bin }) => {
            report.ok("set up: agentradar saves each payload before your status line command runs");
            check_capture_binary(report, Path::new(bin), options.binary.as_deref());
            true
        }
        Some(CaptureState::Render { bin }) => {
            report.ok("set up: agentradar's own status line saves each payload");
            check_capture_binary(report, Path::new(bin), options.binary.as_deref());
            true
        }
        Some(CaptureState::Foreign) => {
            report.note("a status line is set but does not save payloads; run `agentradar setup`");
            false
        }
        Some(CaptureState::None) => {
            report.note("no status line is set; run `agentradar setup`");
            false
        }
        Some(CaptureState::Invalid) => {
            report.note("the settings file is not valid JSON, so its status line is unknown");
            false
        }
        None => false,
    };

    let newest = options
        .status_dir
        .as_deref()
        .and_then(statusline::newest_payload);
    match newest {
        Some(at) => {
            let age = SystemTime::now()
                .duration_since(at)
                .unwrap_or(Duration::ZERO);
            report.note(format!(
                "newest saved payload is {} old",
                format::duration(age.as_secs())
            ));
            // A payload from before the settings last changed proves
            // nothing: it may come from a capture that was just removed.
            let after_settings = fs::metadata(settings)
                .and_then(|m| m.modified())
                .map_or(true, |changed| at > changed);
            if !ours && age <= ARRIVING && after_settings {
                report
                    .note("payloads are arriving, so something other than this setting saves them");
            }
        }
        None => report.note("no payloads are saved yet"),
    }

    if let Some(sessions) = sessions {
        let overridden = sessions_with_own_status_line(sessions, settings);
        if overridden > 0 {
            report.note(format!(
                "{overridden} {} in projects whose own settings set a status line; \
                 those are not captured",
                if overridden == 1 {
                    "session runs"
                } else {
                    "sessions run"
                }
            ));
        }
    }
}

/// Problems with the binary the status line runs.
fn check_capture_binary(report: &mut Report, embedded: &Path, running: Option<&Path>) {
    match fs::metadata(embedded) {
        Ok(meta) if meta.is_file() && meta.permissions().mode() & 0o111 != 0 => {
            let same = running.is_some_and(|running| {
                match (fs::canonicalize(embedded), fs::canonicalize(running)) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                }
            });
            if !same {
                report.note("the status line runs a different agentradar binary from this one");
            }
        }
        Ok(_) => report.fail(
            "the agentradar binary the status line runs is not executable; run `agentradar setup` again",
        ),
        Err(_) => report.fail(
            "the agentradar binary the status line runs no longer exists, so nothing is saved; \
             run `agentradar setup` again",
        ),
    }
}

/// How many listed sessions run in a project whose own settings set
/// `statusLine`, which overrides the user's. Unreadable or invalid files
/// count as not setting it.
fn sessions_with_own_status_line(sessions: &AgentsReport, user_settings: &Path) -> usize {
    let mut by_dir: HashMap<&str, bool> = HashMap::new();
    let mut count = 0;
    for cwd in sessions.entries.iter().filter_map(|e| e.cwd.as_deref()) {
        let overridden = *by_dir.entry(cwd).or_insert_with(|| {
            let folder = Path::new(cwd).join(".claude");
            ["settings.json", "settings.local.json"].iter().any(|name| {
                let path = folder.join(name);
                // A session in the home folder reads the user file here.
                if path == user_settings {
                    return false;
                }
                setup::read_small(&path).is_some_and(|text| setup::has_status_line(&text))
            })
        });
        if overridden {
            count += 1;
        }
    }
    count
}

fn check_processes(report: &mut Report, sessions: Option<&AgentsReport>) {
    report.heading("Process table");
    let mut table = match ProcessTable::new() {
        Ok(table) => table,
        Err(error) => {
            report.fail(format!("could not be opened: {error}"));
            return;
        }
    };
    let pids: Vec<u32> = sessions
        .map(|s| s.entries.iter().filter_map(|e| e.pid).collect())
        .unwrap_or_default();
    if pids.is_empty() {
        // Still prove the table works, on a process we know exists.
        let me = std::process::id();
        if table.sample(&[me]).contains_key(&me) {
            report.ok("readable");
        } else {
            report.fail("this process could not be found in it");
        }
        return;
    }
    let started = Instant::now();
    let found = table.sample(&pids).len();
    report.ok(format!(
        "{found} of {} session processes found, read in {:.1} ms",
        pids.len(),
        started.elapsed().as_secs_f64() * 1_000.0
    ));
}

fn check_ports(report: &mut Report, check: &PortsCheck, sessions: Option<&AgentsReport>) {
    let source = match check {
        PortsCheck::Skip => return,
        PortsCheck::SavedList => {
            report.heading("Listening ports");
            report.note(
                "not checked: the session list is a saved copy, so its processes are not this \
                 machine's",
            );
            return;
        }
        PortsCheck::Read(source) => source,
    };
    match source {
        ports::Source::Lsof(path) => report.heading(&format!("Listening ports ({})", tilde(path))),
        ports::Source::File(path) => {
            report.heading(&format!("Listening ports (saved copy, {})", tilde(path)));
        }
    }

    let started = Instant::now();
    let listeners = match source.read(PORTS_TIMEOUT) {
        Ok(listeners) => listeners,
        Err(error @ PortsError::NotInstalled(_)) => {
            report.note(format!("{error}; everything else works without it"));
            return;
        }
        Err(error) => {
            report.fail(error.to_string());
            return;
        }
    };
    let found = match source {
        ports::Source::Lsof(_) => "`lsof` found",
        ports::Source::File(_) => "read",
    };
    report.ok(format!(
        "{found}: {} listening {}, read in {} ms",
        listeners.len(),
        plural(listeners.len(), "port"),
        started.elapsed().as_millis()
    ));

    let sessions: Vec<LiveSession> = sessions
        .map(|s| {
            s.entries
                .iter()
                .filter_map(LiveSession::from_entry)
                .collect()
        })
        .unwrap_or_default();
    let parents = ProcessTree::new()
        .map(|mut tree| tree.sample(&[]).parents)
        .unwrap_or_default();
    let attribution = Tracker::new().update(&listeners, &parents, &sessions, unix_now());
    let owned: usize = attribution.by_session.values().map(Vec::len).sum();
    report.ok(format!(
        "{owned} {} to sessions ({} of {} sessions listen on a port)",
        if owned == 1 { "belongs" } else { "belong" },
        attribution.by_session.len(),
        sessions.len()
    ));
    report.note(format!(
        "{} orphan ports: only the running dashboard finds these, since it must first see a \
         port open under a session that later ends",
        attribution.orphans.len()
    ));
}

fn check_config(report: &mut Report, check: &ConfigCheck) {
    let path = match check {
        ConfigCheck::Skip => return,
        ConfigCheck::NoHome => {
            report.heading("Config file");
            report
                .note("its place cannot be worked out because HOME is not set; defaults are used");
            return;
        }
        ConfigCheck::At(path) => path,
    };
    report.heading(&format!("Config file ({})", tilde(path)));
    match config::load(path) {
        Ok(None) => report.note("not present; the defaults are used (the file is optional)"),
        Ok(Some(file)) => {
            report.ok("present and valid");
            if let Some(name) = &file.unknown_theme {
                report.note(format!(
                    "theme {name:?} is not one this version knows, so the default is used; \
                     pick one with `t` in the dashboard"
                ));
            }
            if !file.unknown_keys.is_empty() {
                report.note(format!(
                    "keys this version does not read: {}",
                    file.unknown_keys.join(", ")
                ));
            }
        }
        Err(problem) => report.fail(problem),
    }
}

fn plural(n: usize, noun: &'static str) -> String {
    if n == 1 {
        noun.to_string()
    } else {
        format!("{noun}s")
    }
}

/// A path with the home folder written as `~`, so that pasting the report
/// somewhere public does not give away a user name.
pub fn tilde(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        if let Ok(rest) = path.strip_prefix(&home) {
            return if rest.as_os_str().is_empty() {
                "~".to_string()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}
