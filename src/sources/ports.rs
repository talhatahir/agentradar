//! Listening TCP ports, read from `lsof -nP -iTCP -sTCP:LISTEN -F pcn`, and
//! which session each one belongs to.
//!
//! `lsof` is the one outside program here; it ships with macOS and most
//! Linux systems. Without it the ports stay unknown and the column hidden.
//! Which session a port belongs to is worked out by [`Tracker`], a pure
//! state machine over explicit inputs, so it is tested without `lsof`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::procs;
use super::subprocess::{self, RunError};
use crate::model::{AgentEntry, OrphanPort, Port};

/// Where `lsof` is looked for when it is not on `PATH`.
pub const LSOF_FALLBACK: &str = "/usr/sbin/lsof";

/// The arguments: numeric addresses and ports, TCP listeners only, and
/// machine-readable output of the process id, command name and address.
pub const LSOF_ARGS: [&str; 5] = ["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"];

/// One listening socket.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Listener {
    pub pid: u32,
    pub command: Option<String>,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortsError {
    /// `lsof` does not exist. Not retried.
    NotInstalled(PathBuf),
    Spawn(String),
    Failed {
        code: Option<i32>,
        stderr: String,
    },
    TimedOut(Duration),
    /// A saved copy of the output could not be read.
    Unreadable(String),
}

impl fmt::Display for PortsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled(path) => write!(
                f,
                "`lsof` was not found (looked on PATH and at {}), so ports are not shown",
                path.display()
            ),
            Self::Spawn(reason) => write!(f, "could not start `lsof`: {reason}"),
            Self::Failed { code, stderr } => {
                let code = code.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
                write!(f, "`lsof` exited with {code}")?;
                let detail = stderr.lines().next().unwrap_or("").trim();
                if !detail.is_empty() {
                    write!(f, " ({detail})")?;
                }
                Ok(())
            }
            Self::TimedOut(limit) => write!(f, "`lsof` did not finish within {limit:?}"),
            Self::Unreadable(reason) => write!(f, "could not read the ports list: {reason}"),
        }
    }
}

impl std::error::Error for PortsError {}

/// Where the listening ports are read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Run `lsof` at this path (see [`locate`]).
    Lsof(PathBuf),
    /// Read saved `lsof -F pcn` output. Used by tests.
    File(PathBuf),
}

impl Source {
    pub fn read(&self, timeout: Duration) -> Result<Vec<Listener>, PortsError> {
        match self {
            Self::Lsof(binary) => {
                let finished =
                    subprocess::run(binary.as_os_str(), &LSOF_ARGS, timeout).map_err(|error| {
                        match error {
                            RunError::NotFound => PortsError::NotInstalled(binary.clone()),
                            RunError::Spawn(reason) => PortsError::Spawn(reason),
                            RunError::TimedOut => PortsError::TimedOut(timeout),
                        }
                    })?;
                match finished.code {
                    // 1 means nothing matched, or that something could not
                    // be looked at; either way what was printed stands.
                    Some(0 | 1) => Ok(parse(&finished.stdout)),
                    code => Err(PortsError::Failed {
                        code,
                        stderr: finished.stderr,
                    }),
                }
            }
            Self::File(path) => std::fs::read_to_string(path)
                .map(|text| parse(&text))
                .map_err(|e| PortsError::Unreadable(format!("{}: {e}", path.display()))),
        }
    }
}

/// The `lsof` to run: the first `lsof` in the folders of `path_var` (the
/// value of `PATH`), else [`LSOF_FALLBACK`].
pub fn locate(path_var: Option<&OsStr>) -> PathBuf {
    path_var
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join("lsof"))
        .find(|candidate| is_executable(candidate))
        .unwrap_or_else(|| PathBuf::from(LSOF_FALLBACK))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Parse `lsof -F pcn` output.
///
/// Each line starts with a field letter: `p` starts a process, `c` names
/// it, and each `n` is one socket's address, ending in `:port`. Other
/// letters are ignored, as are lines that cannot be read. The same pid and
/// port listed twice (IPv4 and IPv6) count once. Sorted by port, then pid.
pub fn parse(text: &str) -> Vec<Listener> {
    let mut seen_at: HashMap<(u32, u16), Option<String>> = HashMap::new();
    let mut pid: Option<u32> = None;
    let mut command: Option<String> = None;

    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        let mut chars = line.chars();
        let Some(field) = chars.next() else { continue };
        let value = chars.as_str();
        match field {
            'p' => {
                pid = value.trim().parse().ok();
                command = None;
            }
            'c' => {
                let name = value.trim();
                command = (!name.is_empty()).then(|| name.to_string());
            }
            'n' => {
                let (Some(pid), Some(port)) = (pid, port_of(value)) else {
                    continue;
                };
                // The first command seen for a pid and port wins.
                seen_at
                    .entry((pid, port))
                    .or_insert_with(|| command.clone());
            }
            _ => {}
        }
    }
    let mut listeners: Vec<Listener> = seen_at
        .into_iter()
        .map(|((pid, port), command)| Listener { pid, command, port })
        .collect();
    listeners.sort_by_key(|p| (p.port, p.pid));
    listeners
}

/// The local port of an address such as `*:5173`, `127.0.0.1:9229` or
/// `[::1]:3000`. A connection (`local->remote`) gives its local port.
fn port_of(address: &str) -> Option<u16> {
    let local = address.split("->").next()?.trim();
    let (host, port) = local.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    match port.parse::<u16>() {
        Ok(0) | Err(_) => None,
        Ok(port) => Some(port),
    }
}

/// A listed session as the tracker needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession {
    /// `None` for a listed session with no process (a finished background
    /// session): it owns no ports, but it still counts as not ended.
    pub pid: Option<u32>,
    /// What names the session across reads; see
    /// [`crate::model::AgentEntry::key`].
    pub id: String,
    pub name: String,
}

impl LiveSession {
    /// A session from the session list; `None` when nothing names it.
    pub fn from_entry(entry: &AgentEntry) -> Option<Self> {
        Some(Self {
            pid: entry.pid,
            id: entry.key()?,
            name: entry.display_name(),
        })
    }
}

/// Which listeners belong to which session, and which were left behind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attribution {
    /// Session id to its ports, sorted by port.
    pub by_session: HashMap<String, Vec<Port>>,
    /// Sorted by port, then pid.
    pub orphans: Vec<OrphanPort>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Remembered {
    command: Option<String>,
    session_id: String,
    session_name: String,
}

/// Works out which session each listener belongs to, and remembers enough
/// to notice a port left listening after its session ended.
///
/// A listener belongs to the session whose process is the listener's
/// process or one of its ancestors. Every listener found that way is
/// remembered. A later read that still shows the same pid listening on
/// the same port, with the same command, but no longer under any live
/// session, while the remembered session is gone from the session list,
/// reports it as an orphan. It is forgotten once it stops listening.
///
/// A deliberate limit: a listener that was never seen under a session is
/// never reported, even if a session started it before the dashboard did.
/// Without having watched it, there is no telling a session's leftover
/// from any other program's port.
#[derive(Debug, Clone, Default)]
pub struct Tracker {
    remembered: HashMap<(u32, u16), Remembered>,
    /// When each remembered session was first seen missing, Unix seconds.
    ended: HashMap<String, u64>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Note which sessions are listed at `now`, so a session's end is timed
    /// by the session list rather than by the slower ports reads. Call after
    /// each successful read of the session list.
    pub fn sessions_seen<'a>(&mut self, live: impl IntoIterator<Item = &'a str>, now: u64) {
        let live: HashSet<&str> = live.into_iter().collect();
        self.ended.retain(|id, _| !live.contains(id.as_str()));
        for remembered in self.remembered.values() {
            if !live.contains(remembered.session_id.as_str()) {
                self.ended
                    .entry(remembered.session_id.clone())
                    .or_insert(now);
            }
        }
    }

    /// Attribute one read of `listeners`. `parents` maps each pid to its
    /// parent pid, `sessions` are all the sessions listed now (the same set
    /// given to [`Self::sessions_seen`]), and `now` is Unix seconds.
    pub fn update(
        &mut self,
        listeners: &[Listener],
        parents: &HashMap<u32, u32>,
        sessions: &[LiveSession],
        now: u64,
    ) -> Attribution {
        self.sessions_seen(sessions.iter().map(|s| s.id.as_str()), now);
        let by_pid: HashMap<u32, &LiveSession> =
            sessions.iter().filter_map(|s| Some((s.pid?, s))).collect();
        let live: HashSet<&str> = sessions.iter().map(|s| s.id.as_str()).collect();

        let mut attribution = Attribution::default();
        let mut listening: HashSet<(u32, u16)> = HashSet::new();
        for listener in listeners {
            let key = (listener.pid, listener.port);
            listening.insert(key);
            let owner = procs::ancestry(parents, listener.pid)
                .into_iter()
                .find_map(|pid| by_pid.get(&pid).copied());
            if let Some(session) = owner {
                attribution
                    .by_session
                    .entry(session.id.clone())
                    .or_default()
                    .push(Port {
                        port: listener.port,
                        pid: listener.pid,
                        command: listener.command.clone(),
                    });
                self.remembered.insert(
                    key,
                    Remembered {
                        command: listener.command.clone(),
                        session_id: session.id.clone(),
                        session_name: session.name.clone(),
                    },
                );
                continue;
            }
            let Some(remembered) = self.remembered.get(&key) else {
                continue; // never seen under a session: not ours to report
            };
            if remembered.command != listener.command {
                // The pid now belongs to another program.
                self.remembered.remove(&key);
                continue;
            }
            if live.contains(remembered.session_id.as_str()) {
                continue; // moved out from under a session that still runs
            }
            let ended_at = *self
                .ended
                .entry(remembered.session_id.clone())
                .or_insert(now);
            attribution.orphans.push(OrphanPort {
                port: listener.port,
                pid: listener.pid,
                command: listener.command.clone(),
                session_name: remembered.session_name.clone(),
                ended_at,
            });
        }

        self.remembered.retain(|key, _| listening.contains(key));
        let referenced: HashSet<&str> = self
            .remembered
            .values()
            .map(|r| r.session_id.as_str())
            .collect();
        self.ended.retain(|id, _| referenced.contains(id.as_str()));

        for ports in attribution.by_session.values_mut() {
            ports.sort_by_key(|p| (p.port, p.pid));
        }
        attribution.orphans.sort_by_key(|p| (p.port, p.pid));
        attribution
    }

    /// How many listeners are remembered as opened under a session.
    pub fn remembered(&self) -> usize {
        self.remembered.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate_prefers_path_and_falls_back() {
        assert_eq!(locate(None), PathBuf::from(LSOF_FALLBACK));
        assert_eq!(
            locate(Some(OsStr::new("/nonexistent/a:/nonexistent/b"))),
            PathBuf::from(LSOF_FALLBACK)
        );
    }

    #[test]
    fn a_missing_lsof_is_its_own_error() {
        let source = Source::Lsof(PathBuf::from("/nonexistent/lsof"));
        assert!(matches!(
            source.read(Duration::from_secs(3)),
            Err(PortsError::NotInstalled(_))
        ));
    }

    /// Only checks that the real `lsof`, where there is one, runs without
    /// an error. What it finds depends on the machine and is not looked at.
    #[test]
    fn the_real_lsof_runs_without_error_when_present() {
        let binary = locate(std::env::var_os("PATH").as_deref());
        match Source::Lsof(binary).read(Duration::from_secs(10)) {
            Ok(_) | Err(PortsError::NotInstalled(_)) => {}
            Err(other) => panic!("lsof failed: {other}"),
        }
    }

    #[test]
    fn port_of_reads_every_address_form() {
        assert_eq!(port_of("*:5173"), Some(5173));
        assert_eq!(port_of("127.0.0.1:9229"), Some(9229));
        assert_eq!(port_of("[::1]:3000"), Some(3000));
        assert_eq!(port_of("[fe80::1%lo0]:8080"), Some(8080));
        assert_eq!(port_of("127.0.0.1:5000->127.0.0.1:61000"), Some(5000));
        assert_eq!(port_of(":80"), None);
        assert_eq!(port_of("*:0"), None);
        assert_eq!(port_of("*:99999"), None);
        assert_eq!(port_of("*:http"), None);
        assert_eq!(port_of("no port"), None);
    }
}
