//! Live process facts, read in-process from the operating system.
//!
//! No `ps` is started: the kernel is asked directly. [`ProcessTable`] asks
//! only about the session processes, every second; [`ProcessTree`] walks
//! every process, less often, to find what the sessions started.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

use sysinfo::{
    Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, MINIMUM_CPU_UPDATE_INTERVAL,
};

use crate::model::{ChildProc, ProcInfo};

pub struct ProcessTable {
    system: System,
    /// When the previous sample was taken and which processes it covered.
    previous: Option<(Instant, HashSet<u32>)>,
}

impl ProcessTable {
    pub fn new() -> Result<Self, String> {
        System::new()
            .map(|system| Self {
                system,
                previous: None,
            })
            .map_err(|e| e.to_string())
    }

    /// Sample the given processes. A process that no longer exists is
    /// simply absent from the result.
    ///
    /// CPU usage is the change since the previous sample, so it is reported
    /// only for a process that sample also covered.
    pub fn sample(&mut self, pids: &[u32]) -> HashMap<u32, ProcInfo> {
        let targets: Vec<Pid> = pids.iter().copied().map(Pid::from_u32).collect();
        let now = Instant::now();
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::Some(&targets), true, wanted());

        let (spaced, before) = match &self.previous {
            Some((at, covered)) => (
                now.duration_since(*at) >= MINIMUM_CPU_UPDATE_INTERVAL,
                Some(covered),
            ),
            None => (false, None),
        };

        let mut found = HashMap::with_capacity(pids.len());
        for &pid in pids {
            let Some(process) = self.system.process(Pid::from_u32(pid)) else {
                continue;
            };
            let comparable = spaced && before.is_some_and(|covered| covered.contains(&pid));
            found.insert(
                pid,
                ProcInfo {
                    cpu_pct: comparable.then(|| process.cpu_usage()),
                    mem_bytes: process.memory(),
                },
            );
        }

        // A sample taken too soon after the last one does not move sysinfo's
        // own baseline, so it must not move ours either.
        if spaced || self.previous.is_none() {
            self.previous = Some((now, found.keys().copied().collect()));
        }
        found
    }

    /// Sample every process on the machine and return how many there are.
    /// The dashboard does not need this yet; it exists so its cost can be
    /// measured before anything is built on it.
    pub fn sample_all(&mut self) -> usize {
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, wanted())
    }
}

fn wanted() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing().with_cpu().with_memory()
}

/// Every process's parent, and the descendants of some of them.
///
/// It has its own `System`, separate from [`ProcessTable`]'s: sysinfo
/// works out CPU from a clock shared by the whole `System`, so refreshing
/// every process through the table's instance would spoil the CPU figures
/// it takes of the session processes each second. This one never reads
/// CPU at all.
pub struct ProcessTree {
    system: System,
}

/// What one walk of the process tree found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeSample {
    /// Process id to parent process id, for every process that has one.
    pub parents: HashMap<u32, u32>,
    /// For each root asked about, its descendants (children,
    /// grandchildren, ...), largest memory first. A root that is not
    /// running has no entry.
    pub descendants: HashMap<u32, Vec<ChildProc>>,
    /// How many processes are running.
    pub processes: usize,
    /// The roots asked about that run inside the Claude Desktop app: one
    /// of their ancestors is named [`DESKTOP_APP`].
    pub desktop: HashSet<u32>,
}

/// The process name of the Claude Desktop app, `/Applications/Claude.app`.
/// Claude Code itself runs as `claude`, in lower case.
pub const DESKTOP_APP: &str = "Claude";

impl ProcessTree {
    pub fn new() -> Result<Self, String> {
        System::new()
            .map(|system| Self { system })
            .map_err(|e| e.to_string())
    }

    /// Read every process (memory, name and parent only) and find the
    /// descendants of each of `roots`. The command line is read only for
    /// those descendants, and only once per process.
    pub fn sample(&mut self, roots: &[u32]) -> TreeSample {
        // Threads are not processes of their own here.
        let kind = ProcessRefreshKind::nothing().with_memory().without_tasks();
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, kind);

        let mut parents = HashMap::new();
        let mut info: HashMap<u32, (String, u64, u64)> = HashMap::new();
        for (pid, process) in self.system.processes() {
            let pid = pid.as_u32();
            if let Some(parent) = process.parent() {
                parents.insert(pid, parent.as_u32());
            }
            info.insert(
                pid,
                (
                    process.name().to_string_lossy().into_owned(),
                    process.memory(),
                    process.start_time(),
                ),
            );
        }

        let children = children_map(&parents);
        let found: Vec<(u32, Vec<u32>)> = roots
            .iter()
            .filter(|root| info.contains_key(root))
            .map(|&root| (root, descendants_in(&children, root)))
            .collect();

        // A process's command line does not change, so it is read once.
        let wanted: Vec<Pid> = found
            .iter()
            .flat_map(|(_, pids)| pids.iter().copied().map(Pid::from_u32))
            .collect();
        if !wanted.is_empty() {
            let kind = ProcessRefreshKind::nothing()
                .with_cmd(UpdateKind::OnlyIfNotSet)
                .without_tasks();
            self.system
                .refresh_processes_specifics(ProcessesToUpdate::Some(&wanted), false, kind);
        }

        let descendants = found
            .into_iter()
            .map(|(root, pids)| {
                let mut found: Vec<ChildProc> = pids
                    .into_iter()
                    .filter_map(|pid| {
                        let (name, mem_bytes, started_at) = info.get(&pid)?.clone();
                        let command = self
                            .system
                            .process(Pid::from_u32(pid))
                            .and_then(|process| command_line(process.cmd()));
                        Some(ChildProc {
                            pid,
                            name,
                            mem_bytes,
                            started_at,
                            command,
                        })
                    })
                    .collect();
                found.sort_by(|a, b| b.mem_bytes.cmp(&a.mem_bytes).then(a.pid.cmp(&b.pid)));
                (root, found)
            })
            .collect();

        let desktop = roots
            .iter()
            .copied()
            .filter(|&root| {
                in_desktop(&parents, root, |pid| {
                    info.get(&pid).map(|(name, ..)| name.as_str())
                })
            })
            .collect();

        TreeSample {
            processes: info.len(),
            parents,
            descendants,
            desktop,
        }
    }
}

/// `cargo build --release` from `/home/dev/.cargo/bin/cargo build
/// --release`: the program without its folder, then the arguments. `None`
/// when the command line could not be read.
pub fn command_line(argv: &[std::ffi::OsString]) -> Option<String> {
    let (program, args) = argv.split_first()?;
    let program = program.to_string_lossy();
    let program = program.rsplit('/').next().unwrap_or(&program);
    if program.is_empty() {
        return None;
    }
    let mut words = vec![program.to_string()];
    words.extend(args.iter().map(|arg| arg.to_string_lossy().into_owned()));
    Some(words.join(" "))
}

/// Parent to children, from a child-to-parent map.
fn children_map(parents: &HashMap<u32, u32>) -> HashMap<u32, Vec<u32>> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&child, &parent) in parents {
        children.entry(parent).or_default().push(child);
    }
    children
}

fn descendants_in(children: &HashMap<u32, Vec<u32>>, root: u32) -> Vec<u32> {
    // A process table read while processes come and go can, in principle,
    // hold a loop (and pid 0 can be its own parent), so each pid is visited
    // once and the root is never its own descendant.
    let mut seen: HashSet<u32> = HashSet::from([root]);
    let mut queue: VecDeque<u32> = VecDeque::from([root]);
    let mut found = Vec::new();
    while let Some(pid) = queue.pop_front() {
        for &child in children.get(&pid).map_or(&[][..], Vec::as_slice) {
            if seen.insert(child) {
                found.push(child);
                queue.push_back(child);
            }
        }
    }
    found
}

/// Whether one of `pid`'s ancestors, not `pid` itself, is named
/// [`DESKTOP_APP`].
fn in_desktop<'a>(
    parents: &HashMap<u32, u32>,
    pid: u32,
    name_of: impl Fn(u32) -> Option<&'a str>,
) -> bool {
    ancestry(parents, pid)
        .into_iter()
        .skip(1)
        .any(|ancestor| name_of(ancestor) == Some(DESKTOP_APP))
}

/// The descendants of `root` in a child-to-parent map, nearest first.
/// Safe on maps that contain loops.
pub fn descendants(parents: &HashMap<u32, u32>, root: u32) -> Vec<u32> {
    descendants_in(&children_map(parents), root)
}

/// `pid` followed by its parent, grandparent, and so on. Safe on maps that
/// contain loops.
pub fn ancestry(parents: &HashMap<u32, u32>, pid: u32) -> Vec<u32> {
    let mut seen = HashSet::new();
    let mut chain = Vec::new();
    let mut current = Some(pid);
    while let Some(pid) = current {
        if !seen.insert(pid) {
            break;
        }
        chain.push(pid);
        current = parents.get(&pid).copied();
    }
    chain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_process_has_memory_and_then_cpu() {
        let mut table = ProcessTable::new().expect("process table is available");
        let me = std::process::id();

        let first = table.sample(&[me]);
        let info = first.get(&me).expect("this process exists");
        assert!(info.mem_bytes > 0);
        assert_eq!(info.cpu_pct, None, "one sample cannot give a rate");

        std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL * 2);
        let second = table.sample(&[me]);
        assert!(second.get(&me).expect("still running").cpu_pct.is_some());
    }

    #[test]
    fn a_child_process_is_found_with_its_name_and_memory() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let me = std::process::id();
        let mut tree = ProcessTree::new().expect("process table is available");
        let sample = tree.sample(&[me]);
        let _ = child.kill();
        let _ = child.wait();

        assert_eq!(sample.parents.get(&child.id()), Some(&me));
        let found = sample
            .descendants
            .get(&me)
            .and_then(|list| list.iter().find(|c| c.pid == child.id()))
            .expect("the child is a descendant of this process");
        assert_eq!(found.name, "sleep");
        assert_eq!(found.command.as_deref(), Some("sleep 30"), "no folder");
        assert!(found.mem_bytes > 0);
        assert!(sample.processes > 1);
    }

    #[test]
    fn a_session_under_the_desktop_app_is_found() {
        // 30 Claude (the app) -> 20 disclaimer -> 10 claude (the session);
        // 11 claude runs in a shell (12 zsh) in 13 ghostty.
        let parents = HashMap::from([(10, 20), (20, 30), (30, 1), (11, 12), (12, 13), (13, 1)]);
        let names = HashMap::from([
            (10, "claude"),
            (20, "disclaimer"),
            (30, "Claude"),
            (11, "claude"),
            (12, "zsh"),
            (13, "ghostty"),
        ]);
        let name_of = |pid: u32| names.get(&pid).copied();
        assert!(in_desktop(&parents, 10, name_of));
        assert!(!in_desktop(&parents, 11, name_of));
        assert!(!in_desktop(&parents, 30, name_of), "not the app itself");
        assert!(!in_desktop(&parents, 99, name_of), "unknown");
    }

    #[test]
    fn descendants_go_all_the_way_down_and_survive_loops() {
        // 1 -> 2 -> 3 -> 4, 5 unrelated, and 7 <-> 8 a loop through 6.
        let parents = HashMap::from([(2, 1), (3, 2), (4, 3), (5, 9), (6, 7), (7, 8), (8, 7)]);
        let mut below_one = descendants(&parents, 1);
        below_one.sort_unstable();
        assert_eq!(below_one, vec![2, 3, 4]);

        let mut below_seven = descendants(&parents, 7);
        below_seven.sort_unstable();
        assert_eq!(below_seven, vec![6, 8], "7 is not its own descendant");

        let own_parent = HashMap::from([(0, 0), (1, 0)]);
        assert_eq!(descendants(&own_parent, 0), vec![1]);

        assert_eq!(ancestry(&parents, 4), vec![4, 3, 2, 1]);
        assert_eq!(ancestry(&parents, 6), vec![6, 7, 8]);
        assert_eq!(ancestry(&parents, 42), vec![42]);
    }

    #[test]
    fn a_command_line_drops_the_program_folder() {
        let argv = |words: &[&str]| -> Vec<std::ffi::OsString> {
            words.iter().map(|w| w.into()).collect()
        };
        assert_eq!(
            command_line(&argv(&["/home/dev/.cargo/bin/cargo", "build", "--release"])).as_deref(),
            Some("cargo build --release")
        );
        assert_eq!(command_line(&argv(&["node"])).as_deref(), Some("node"));
        assert_eq!(command_line(&argv(&[])), None);
        assert_eq!(command_line(&argv(&["/"])), None);
    }

    #[test]
    fn a_process_that_does_not_exist_is_absent() {
        let mut table = ProcessTable::new().expect("process table is available");
        // Far above any real process id on the systems we run on.
        let nobody = 4_000_000_000;
        assert!(table.sample(&[nobody]).is_empty());
    }
}
