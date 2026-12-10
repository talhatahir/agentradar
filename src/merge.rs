//! Join the sources into one snapshot.

use std::collections::HashMap;

use crate::model::{
    AgentEntry, ChildProc, Port, ProcInfo, Quota, Session, Snapshot, Status, Usage,
};

/// Build the snapshot the front ends show.
///
/// The session list decides which rows exist. Usage is joined by session id,
/// process facts by pid and the branch by working directory; a row simply
/// lacks whatever could not be joined.
pub fn merge(
    entries: &[AgentEntry],
    usage: &HashMap<String, Usage>,
    processes: &HashMap<u32, ProcInfo>,
    branches: &HashMap<String, String>,
) -> Snapshot {
    let mut sessions: Vec<Session> = entries
        .iter()
        .map(|entry| Session {
            status: Status::parse(entry.status.as_deref()),
            usage: entry
                .session_id
                .as_ref()
                .and_then(|id| usage.get(id))
                .cloned(),
            process: entry.pid.and_then(|pid| processes.get(&pid)).copied(),
            branch: entry
                .cwd
                .as_ref()
                .and_then(|cwd| branches.get(cwd))
                .cloned(),
            // Filled in afterwards by the poller, from the same directory.
            worktree: None,
            entry: entry.clone(),
            children: Vec::new(),
            ports: Vec::new(),
            history: Vec::new(),
            finish: None,
            cpu_pct: None,
            // Filled in afterwards by the poller, from the process tree.
            desktop: false,
        })
        .collect();

    // Newest first, whatever the status, so a row keeps its place for the
    // session's whole life. Sessions without a start time go last; the id
    // breaks ties.
    sessions.sort_by_cached_key(|session| {
        (
            std::cmp::Reverse(session.entry.started_at_ms),
            session.entry.session_id.clone().unwrap_or_default(),
        )
    });

    Snapshot {
        sessions,
        quota: freshest_quota(usage.values()),
        ..Snapshot::default()
    }
}

/// Quota is account-wide, so the most recently captured payload wins, even
/// when it belongs to a session that has since ended.
fn freshest_quota<'a>(usage: impl Iterator<Item = &'a Usage>) -> Option<Quota> {
    usage
        .filter_map(|u| u.quota)
        .max_by_key(|quota| quota.captured_at)
}

/// Add the slower local facts to a merged snapshot: descendant processes by
/// session pid, listening ports and context history by session key (see
/// [`AgentEntry::key`]). A session missing from a map gets an empty list.
/// Each session's CPU is its own process's plus that of every descendant
/// in `processes` with a figure.
pub fn attach_local(
    snapshot: &mut Snapshot,
    children: &HashMap<u32, Vec<ChildProc>>,
    processes: &HashMap<u32, ProcInfo>,
    ports: &HashMap<String, Vec<Port>>,
    history: &HashMap<String, Vec<f32>>,
) {
    for session in &mut snapshot.sessions {
        if let Some(found) = session.entry.pid.and_then(|pid| children.get(&pid)) {
            session.children = found.clone();
        }
        session.cpu_pct = session.process.and_then(|own| own.cpu_pct).map(|own| {
            own + session
                .children
                .iter()
                .filter_map(|child| processes.get(&child.pid)?.cpu_pct)
                .sum::<f32>()
        });
        let Some(key) = session.key() else { continue };
        if let Some(found) = ports.get(&key) {
            session.ports = found.clone();
        }
        if let Some(found) = history.get(&key) {
            session.history = found.clone();
        }
    }
}
