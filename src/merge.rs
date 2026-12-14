//! Join the sources into one snapshot.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::model::{
    AgentEntry, ChildProc, Port, ProcInfo, Quota, Session, Snapshot, Status, Usage, Window,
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

/// Quota is account-wide, so every session's payload counts, even one that
/// has since ended. Each window is picked on its own: many payloads carry
/// the weekly window without the five-hour one, and that must not hide a
/// five-hour figure another session knows.
///
/// Idle sessions keep saving the figures from their last request, so the
/// newest save is not the newest figure. Within one window (one reset time)
/// use only goes up, so the latest reset time wins, then the highest use.
/// Without a reset time, the most recent capture wins.
fn freshest_quota<'a>(usage: impl Iterator<Item = &'a Usage>) -> Option<Quota> {
    let quotas: Vec<Quota> = usage.filter_map(|u| u.quota).collect();
    let pick = |window: fn(&Quota) -> Option<Window>| {
        quotas
            .iter()
            .filter_map(|quota| Some((window(quota)?, quota.captured_at)))
            .max_by(|a, b| newer_window(*a, *b))
            .map(|(found, _)| found)
    };
    let quota = Quota {
        five_hour: pick(|q| q.five_hour),
        seven_day: pick(|q| q.seven_day),
        captured_at: quotas.iter().filter_map(|q| q.captured_at).max(),
    };
    (!quota.is_empty()).then_some(quota)
}

/// Orders two sightings of a window, each with when it was captured, so
/// that the more current figure is greater.
fn newer_window(a: (Window, Option<u64>), b: (Window, Option<u64>)) -> Ordering {
    let ((a, a_at), (b, b_at)) = (a, b);
    a.resets_at.cmp(&b.resets_at).then_with(|| {
        if a.resets_at.is_some() {
            a.used_pct.total_cmp(&b.used_pct).then(a_at.cmp(&b_at))
        } else {
            a_at.cmp(&b_at).then(a.used_pct.total_cmp(&b.used_pct))
        }
    })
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
