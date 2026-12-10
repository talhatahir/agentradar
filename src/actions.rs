//! Stopping sessions and orphan ports, after checking that the process is
//! still the one the user picked.
//!
//! Every signal goes through [`Processes`], so tests can use a fake and the
//! real one is the only code that touches other processes.

use std::fmt;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::model::OrphanPort;
use crate::sources::ports::Listener;

/// How a process is asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// A normal request to stop (`SIGTERM`), the same as closing its tab.
    Term,
    /// Ends it at once (`SIGKILL`). Offered only when `Term` did not work.
    Kill,
}

impl Signal {
    pub fn name(self) -> &'static str {
        match self {
            Signal::Term => "SIGTERM",
            Signal::Kill => "SIGKILL",
        }
    }
}

/// The processes of this machine, as far as stopping one needs.
pub trait Processes {
    /// When `pid` started, Unix seconds, or `None` when it is not running.
    fn start_time(&mut self, pid: u32) -> Option<u64>;
    /// Send `signal` to `pid`.
    fn signal(&mut self, pid: u32, signal: Signal) -> Result<(), String>;
}

/// The real processes, read through sysinfo.
pub struct RealProcesses {
    system: System,
}

impl RealProcesses {
    pub fn new() -> Result<Self, String> {
        System::new()
            .map(|system| Self { system })
            .map_err(|e| e.to_string())
    }

    fn refresh(&mut self, pid: u32) {
        let pids = [Pid::from_u32(pid)];
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            true,
            ProcessRefreshKind::nothing(),
        );
    }
}

impl Processes for RealProcesses {
    fn start_time(&mut self, pid: u32) -> Option<u64> {
        self.refresh(pid);
        self.system
            .process(Pid::from_u32(pid))
            .map(|process| process.start_time())
    }

    fn signal(&mut self, pid: u32, signal: Signal) -> Result<(), String> {
        self.refresh(pid);
        let process = self
            .system
            .process(Pid::from_u32(pid))
            .ok_or_else(|| "it is no longer running".to_string())?;
        let sent = process.kill_with(match signal {
            Signal::Term => sysinfo::Signal::Term,
            Signal::Kill => sysinfo::Signal::Kill,
        });
        match sent {
            Some(true) => Ok(()),
            Some(false) => Err(format!("{} could not be sent", signal.name())),
            None => Err(format!("{} does not exist here", signal.name())),
        }
    }
}

/// Why nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Process 0 or 1, this dashboard, or the process that started it.
    Protected,
    /// The process has ended.
    Gone,
    /// A process with that id runs, but it started at another time than
    /// the session: the id was reused.
    Reused,
    /// The port is no longer listening, or another process has it.
    PortMoved,
    /// The signal could not be sent.
    Failed(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protected => write!(f, "that process is never stopped from here"),
            Self::Gone => write!(f, "it is no longer running"),
            Self::Reused => write!(
                f,
                "its process id now belongs to another program, so nothing was sent"
            ),
            Self::PortMoved => write!(
                f,
                "the port is no longer held by that program, so nothing was sent"
            ),
            Self::Failed(reason) => write!(f, "{reason}"),
        }
    }
}

/// A session's process may have started this long before the session list
/// says the session did (it reports a moment after start-up)...
pub const START_LEAD: u64 = 120;
/// ...and this long after, to allow for rounding.
pub const START_LAG: u64 = 2;

fn protected(pid: u32) -> bool {
    pid <= 1 || pid == std::process::id() || Some(pid) == parent_of_this()
}

fn parent_of_this() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(std::os::unix::process::parent_id())
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Whether a process that started at `process_start` (Unix seconds) can be
/// the session that the list says started at `session_start_ms`.
pub fn same_start(process_start: u64, session_start_ms: u64) -> bool {
    let session = session_start_ms / 1_000;
    process_start <= session + START_LAG && session <= process_start + START_LEAD
}

/// Check that `pid` is still the session that started at
/// `session_start_ms`, and return its process start time.
pub fn check_session(
    processes: &mut dyn Processes,
    pid: u32,
    session_start_ms: Option<u64>,
) -> Result<u64, Refusal> {
    if protected(pid) {
        return Err(Refusal::Protected);
    }
    let started = processes.start_time(pid).ok_or(Refusal::Gone)?;
    // Without a start time in the list there is nothing to compare; the
    // list was read seconds ago, so the process is taken as the session.
    if let Some(ms) = session_start_ms {
        if !same_start(started, ms) {
            return Err(Refusal::Reused);
        }
    }
    Ok(started)
}

/// Stop a session's process. For [`Signal::Kill`], `expected_start` is the
/// start time recorded when `Term` was sent; the process must still have it.
pub fn stop_session(
    processes: &mut dyn Processes,
    pid: u32,
    session_start_ms: Option<u64>,
    signal: Signal,
    expected_start: Option<u64>,
) -> Result<u64, Refusal> {
    let started = check_session(processes, pid, session_start_ms)?;
    if expected_start.is_some_and(|expected| expected != started) {
        return Err(Refusal::Reused);
    }
    processes.signal(pid, signal).map_err(Refusal::Failed)?;
    Ok(started)
}

/// Check, against a fresh read of the listening ports, that `orphan`'s port
/// is still held by the same process and program.
pub fn check_port(listeners: &[Listener], orphan: &OrphanPort) -> Result<(), Refusal> {
    if protected(orphan.pid) {
        return Err(Refusal::Protected);
    }
    let held = listeners.iter().any(|listener| {
        listener.port == orphan.port
            && listener.pid == orphan.pid
            && (orphan.command.is_none() || listener.command == orphan.command)
    });
    if held {
        Ok(())
    } else {
        Err(Refusal::PortMoved)
    }
}

/// Stop the process holding an orphan port, after [`check_port`].
pub fn stop_port(
    processes: &mut dyn Processes,
    listeners: &[Listener],
    orphan: &OrphanPort,
    signal: Signal,
) -> Result<(), Refusal> {
    check_port(listeners, orphan)?;
    if processes.start_time(orphan.pid).is_none() {
        return Err(Refusal::Gone);
    }
    processes
        .signal(orphan.pid, signal)
        .map_err(Refusal::Failed)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// Processes that exist only in a map; signals are recorded, not sent.
    #[derive(Default)]
    struct Fake {
        started: HashMap<u32, u64>,
        sent: Vec<(u32, Signal)>,
    }

    impl Processes for Fake {
        fn start_time(&mut self, pid: u32) -> Option<u64> {
            self.started.get(&pid).copied()
        }

        fn signal(&mut self, pid: u32, signal: Signal) -> Result<(), String> {
            self.sent.push((pid, signal));
            Ok(())
        }
    }

    const PID: u32 = 4_000_101;
    const STARTED: u64 = 1_700_000_000;

    fn fake() -> Fake {
        Fake {
            started: HashMap::from([(PID, STARTED)]),
            ..Fake::default()
        }
    }

    #[test]
    fn the_session_start_must_match_the_process_start() {
        // The list reports a moment after the process starts.
        assert!(same_start(STARTED, (STARTED + 8) * 1_000));
        assert!(same_start(STARTED, STARTED * 1_000));
        assert!(same_start(STARTED + 1, STARTED * 1_000), "rounding");
        assert!(!same_start(STARTED + 600, STARTED * 1_000), "started later");
        assert!(
            !same_start(STARTED, (STARTED + 3_600) * 1_000),
            "far earlier"
        );
    }

    #[test]
    fn a_matching_session_gets_the_signal() {
        let mut processes = fake();
        let started = stop_session(
            &mut processes,
            PID,
            Some((STARTED + 2) * 1_000),
            Signal::Term,
            None,
        );
        assert_eq!(started, Ok(STARTED));
        assert_eq!(processes.sent, vec![(PID, Signal::Term)]);
    }

    #[test]
    fn a_reused_pid_gets_nothing() {
        let mut processes = fake();
        let result = stop_session(
            &mut processes,
            PID,
            Some((STARTED - 86_400) * 1_000),
            Signal::Term,
            None,
        );
        assert_eq!(result, Err(Refusal::Reused));
        assert!(processes.sent.is_empty());
    }

    #[test]
    fn force_needs_the_same_process_that_was_asked_first() {
        let mut processes = fake();
        let ms = Some(STARTED * 1_000);
        let result = stop_session(&mut processes, PID, ms, Signal::Kill, Some(STARTED - 5));
        assert_eq!(result, Err(Refusal::Reused));
        assert!(processes.sent.is_empty());
        let result = stop_session(&mut processes, PID, ms, Signal::Kill, Some(STARTED));
        assert_eq!(result, Ok(STARTED));
        assert_eq!(processes.sent, vec![(PID, Signal::Kill)]);
    }

    #[test]
    fn an_ended_or_protected_process_gets_nothing() {
        let mut processes = fake();
        assert_eq!(
            stop_session(&mut processes, PID + 1, None, Signal::Term, None),
            Err(Refusal::Gone)
        );
        for pid in [0, 1, std::process::id()] {
            processes.started.insert(pid, STARTED);
            assert_eq!(
                stop_session(&mut processes, pid, None, Signal::Term, None),
                Err(Refusal::Protected),
                "{pid}"
            );
        }
        assert!(processes.sent.is_empty());
    }

    fn orphan(port: u16, pid: u32, command: &str) -> OrphanPort {
        OrphanPort {
            port,
            pid,
            command: Some(command.to_string()),
            session_name: "demo-api-old".to_string(),
            ended_at: STARTED,
        }
    }

    fn listener(port: u16, pid: u32, command: &str) -> Listener {
        Listener {
            pid,
            command: Some(command.to_string()),
            port,
        }
    }

    #[test]
    fn a_port_is_stopped_only_while_the_same_program_holds_it() {
        let target = orphan(8080, PID, "python3");
        let mut processes = fake();

        let moved = [listener(8080, PID + 7, "python3")];
        assert_eq!(
            stop_port(&mut processes, &moved, &target, Signal::Term),
            Err(Refusal::PortMoved),
            "another process has the port"
        );
        let renamed = [listener(8080, PID, "node")];
        assert_eq!(
            stop_port(&mut processes, &renamed, &target, Signal::Term),
            Err(Refusal::PortMoved),
            "the pid now runs another program"
        );
        assert_eq!(
            stop_port(&mut processes, &[], &target, Signal::Term),
            Err(Refusal::PortMoved),
            "nothing listens any more"
        );
        assert!(processes.sent.is_empty());

        let held = [listener(8080, PID, "python3"), listener(9000, 42, "other")];
        assert_eq!(
            stop_port(&mut processes, &held, &target, Signal::Term),
            Ok(())
        );
        assert_eq!(processes.sent, vec![(PID, Signal::Term)]);
    }

    #[test]
    fn the_real_processes_stop_a_child_of_this_test() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let pid = child.id();
        let mut processes = RealProcesses::new().expect("process table");
        let started = processes.start_time(pid).expect("the child runs");
        let session_ms = started * 1_000 + 500;

        // A start time far from the child's is refused, and nothing is sent.
        assert_eq!(
            stop_session(
                &mut processes,
                pid,
                Some(session_ms - 3_600_000),
                Signal::Term,
                None
            ),
            Err(Refusal::Reused)
        );
        assert_eq!(child.try_wait().unwrap(), None, "still running");

        assert_eq!(
            stop_session(&mut processes, pid, Some(session_ms), Signal::Term, None),
            Ok(started)
        );
        let status = child.wait().unwrap();
        assert!(!status.success(), "ended by the signal");
    }
}
