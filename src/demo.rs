//! Invented data for `--demo`: seven sessions covering every status
//! (busy, waiting, done, idle and one the dashboard does not know), context
//! from low to nearly full, their processes, ports, quota, and one port
//! left behind by an ended session.
//!
//! Nothing outside the process is read or started. Every time is relative
//! to `now`, so the same `now` always gives the same snapshot and the
//! printed table is stable.

use std::collections::HashMap;

use crate::merge::{attach_local, merge};
use crate::model::{
    AgentEntry, ChildProc, Finish, Login, OrphanPort, Port, ProcInfo, Quota, Snapshot, Status,
    Tokens, Usage, Window,
};
use crate::poller::Health;

const MIB: u64 = 1024 * 1024;

const SHOP_A: &str = "00000000-0000-4000-8000-000000000001";
const SHOP_B: &str = "00000000-0000-4000-8000-000000000002";
const DOCS: &str = "00000000-0000-4000-8000-000000000003";
const API: &str = "00000000-0000-4000-8000-000000000004";
const WEB: &str = "00000000-0000-4000-8000-000000000005";
const ML: &str = "00000000-0000-4000-8000-000000000006";
const OPS: &str = "00000000-0000-4000-8000-000000000007";

/// demo-shop-a1's context percentage at each of its recent payloads.
const SHOP_A_HISTORY: [f32; 12] = [
    2.0, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.5, 10.0, 11.0, 12.0,
];

#[allow(clippy::too_many_arguments)]
fn entry(
    id: &str,
    pid: u32,
    name: &str,
    project: &str,
    kind: &str,
    status: &str,
    waiting_for: Option<&str>,
    age_secs: u64,
    now: u64,
) -> AgentEntry {
    AgentEntry {
        session_id: Some(id.to_string()),
        pid: Some(pid),
        name: Some(name.to_string()),
        cwd: Some(format!("/home/dev/{project}")),
        kind: Some(kind.to_string()),
        status: Some(status.to_string()),
        waiting_for: waiting_for.map(str::to_string),
        started_at_ms: Some(now.saturating_sub(age_secs) * 1_000),
        ..AgentEntry::default()
    }
}

/// The demo data as it stands at `now`, Unix seconds.
pub fn snapshot(now: u64) -> Snapshot {
    let entries = [
        entry(
            DOCS,
            4103,
            "demo-docs-c3",
            "demo-docs",
            "interactive",
            "idle",
            None,
            4_100,
            now,
        ),
        entry(
            SHOP_A,
            4101,
            "demo-shop-a1",
            "demo-shop",
            "interactive",
            "busy",
            None,
            3_900,
            now,
        ),
        entry(
            SHOP_B,
            4102,
            "demo-shop-b2",
            "demo-shop",
            "interactive",
            "waiting",
            Some("permission prompt"),
            3_800,
            now,
        ),
        entry(
            API,
            4104,
            "demo-api-nightly",
            "demo-api",
            "background",
            "idle",
            None,
            4_000,
            now,
        ),
        // Older sessions, below the first four.
        entry(
            WEB,
            4105,
            "demo-web-e5",
            "demo-web",
            "interactive",
            "idle",
            None,
            4_300,
            now,
        ),
        entry(
            ML,
            4106,
            "demo-ml-f6",
            "demo-ml",
            "interactive",
            "busy",
            None,
            4_500,
            now,
        ),
        // A status word this version does not know, shown as given.
        entry(
            OPS,
            4107,
            "demo-ops-g7",
            "demo-ops",
            "interactive",
            "paused",
            None,
            4_700,
            now,
        ),
    ];

    let captured_at = now.saturating_sub(12);
    // The five-hour window is behind pace (35% used, two thirds of it
    // gone); the week is ahead (26% used, under a fifth of it gone).
    let quota = Quota {
        five_hour: Some(Window {
            used_pct: 35.0,
            resets_at: Some(now + 6_100),
        }),
        seven_day: Some(Window {
            used_pct: 26.0,
            resets_at: Some(now + 496_100),
        }),
        captured_at: Some(captured_at),
    };
    let usage = HashMap::from([
        (
            SHOP_A.to_string(),
            Usage {
                session_id: Some(SHOP_A.to_string()),
                version: Some("9.1.0".to_string()),
                session_name: None,
                model: Some("Demo Large".to_string()),
                effort: Some("high".to_string()),
                context_pct: Some(12.0),
                context_window: Some(1_000_000),
                context_tokens: Some(120_800),
                tokens: Some(Tokens {
                    input: Some(400),
                    output: Some(800),
                    cache_write: Some(1_600),
                    cache_read: Some(118_000),
                }),
                quota: Some(quota),
                captured_at: Some(captured_at),
                api_ms: Some(1_840_000),
                lines_added: Some(312),
                lines_removed: Some(87),
                thinking: Some(true),
                fast_mode: Some(false),
                output_style: Some("default".to_string()),
            },
        ),
        (
            SHOP_B.to_string(),
            Usage {
                session_id: Some(SHOP_B.to_string()),
                version: Some("9.0.4".to_string()),
                session_name: None,
                model: Some("Demo Small".to_string()),
                effort: Some("medium".to_string()),
                context_pct: Some(30.75),
                context_window: Some(200_000),
                context_tokens: Some(61_500),
                tokens: None,
                quota: None,
                captured_at: Some(now.saturating_sub(40)),
                api_ms: Some(212_000),
                lines_added: None,
                lines_removed: None,
                thinking: Some(false),
                fast_mode: Some(true),
                output_style: Some("Explanatory".to_string()),
            },
        ),
        // demo-web-e5 finished a run four minutes ago; its context is past
        // the yellow mark.
        (
            WEB.to_string(),
            Usage {
                session_id: Some(WEB.to_string()),
                version: Some("9.1.0".to_string()),
                model: Some("Demo Large".to_string()),
                context_pct: Some(64.0),
                context_window: Some(200_000),
                context_tokens: Some(128_000),
                captured_at: Some(now.saturating_sub(240)),
                api_ms: Some(960_000),
                lines_added: Some(168),
                lines_removed: Some(16),
                ..Usage::default()
            },
        ),
        // demo-ml-f6 has nearly filled its context: red.
        (
            ML.to_string(),
            Usage {
                session_id: Some(ML.to_string()),
                version: Some("9.1.0".to_string()),
                model: Some("Demo Large".to_string()),
                context_pct: Some(87.0),
                context_window: Some(200_000),
                context_tokens: Some(174_000),
                captured_at: Some(now.saturating_sub(5)),
                api_ms: Some(2_700_000),
                lines_added: Some(54),
                lines_removed: Some(9),
                ..Usage::default()
            },
        ),
        // demo-docs-c3 saved one payload before going quiet: only its save
        // time is known.
        (
            DOCS.to_string(),
            Usage {
                session_id: Some(DOCS.to_string()),
                captured_at: Some(now.saturating_sub(2_520)),
                ..Usage::default()
            },
        ),
    ]);

    let process = |cpu: f32, mem: u64| ProcInfo {
        cpu_pct: Some(cpu),
        mem_bytes: mem * MIB,
    };
    let mut processes = HashMap::from([
        (4101, process(14.0, 312)),
        (4102, process(0.0, 280)),
        (4103, process(0.0, 150)),
        (4104, process(0.0, 190)),
        (4105, process(0.0, 240)),
        (4106, process(9.0, 260)),
        (4107, process(2.0, 120)),
    ]);
    let branches = HashMap::from([
        ("/home/dev/demo-shop".to_string(), "main".to_string()),
        ("/home/dev/demo-web".to_string(), "fix/header".to_string()),
        ("/home/dev/demo-ml".to_string(), "experiment".to_string()),
    ]);

    let mut snapshot = merge(&entries, &usage, &processes, &branches);
    // One shop session works in the repository's own folder, the other in a
    // linked worktree on its own branch.
    for session in &mut snapshot.sessions {
        match session.entry.name.as_deref() {
            Some("demo-shop-a1") => session.worktree = Some("main".to_string()),
            Some("demo-shop-b2") => {
                session.worktree = Some("login-fix".to_string());
                session.branch = Some("feature/login".to_string());
            }
            Some("demo-web-e5" | "demo-ml-f6") => session.worktree = Some("main".to_string()),
            _ => {}
        }
    }
    // demo-web-e5 is `done`: the dashboard saw it work for six minutes and
    // stop four minutes ago, and it has not been looked at since.
    if let Some(web) = snapshot
        .sessions
        .iter_mut()
        .find(|s| s.entry.name.as_deref() == Some("demo-web-e5"))
    {
        web.status = Status::Done;
        web.finish = Some(Finish {
            started: now.saturating_sub(600),
            ended: Some(now.saturating_sub(240)),
            lines: Some((40, 2)),
        });
    }

    // The dev servers have run for most of the hour; the test run started
    // after demo-shop-a1's last payload, so it is what the session is
    // running now.
    let child = |pid: u32, name: &str, mem: u64, age_secs: u64, command: &str| ChildProc {
        pid,
        name: name.to_string(),
        mem_bytes: mem * MIB,
        started_at: now.saturating_sub(age_secs),
        command: Some(command.to_string()),
    };
    let children = HashMap::from([
        (
            4106,
            vec![
                child(4211, "python3", 1_400, 900, "python3 train.py --epochs 20"),
                child(4212, "jupyter", 110, 4_400, "jupyter lab --port 8888"),
            ],
        ),
        (
            4101,
            vec![
                child(4201, "node", 312, 3_500, "node --inspect server.js"),
                child(4202, "vite", 96, 3_400, "vite --port 5173"),
                child(
                    4203,
                    "esbuild",
                    24,
                    3_400,
                    "esbuild --service=0.25.0 --ping",
                ),
                child(4204, "cargo", 18, 8, "cargo test --release"),
            ],
        ),
    ]);
    let port = |port: u16, pid: u32, command: &str| Port {
        port,
        pid,
        command: Some(command.to_string()),
    };
    // Each session's own process holds a local port, named after the
    // agent's version; only the ports of what it started are shown.
    let ports = HashMap::from([
        (
            SHOP_A.to_string(),
            vec![
                port(5173, 4202, "vite"),
                port(9229, 4201, "node"),
                port(50101, 4101, "9.1.0"),
            ],
        ),
        (SHOP_B.to_string(), vec![port(50102, 4102, "9.0.4")]),
        (ML.to_string(), vec![port(8888, 4212, "jupyter")]),
    ]);
    let history = HashMap::from([(SHOP_A.to_string(), SHOP_A_HISTORY.to_vec())]);
    // The test run is what keeps the busy session's CPU high.
    processes.insert(4201, process(18.0, 312));
    processes.insert(4204, process(380.0, 18));
    processes.insert(4211, process(95.0, 1_400));
    processes.insert(4212, process(1.0, 110));
    attach_local(&mut snapshot, &children, &processes, &ports, &history);

    snapshot.orphan_ports = vec![OrphanPort {
        port: 8080,
        pid: 4301,
        command: Some("python3".to_string()),
        session_name: "demo-api-old".to_string(),
        ended_at: now.saturating_sub(240),
    }];
    snapshot.ports_known = true;
    snapshot.login = Some(Login {
        method: Some("claude.ai".to_string()),
        logged_in: Some(true),
        provider: Some("firstParty".to_string()),
        subscription: Some("max".to_string()),
    });
    snapshot
}

/// Source health to go with [`snapshot`]: everything read just now.
pub fn health(now: u64) -> Health {
    Health {
        agents_at: Some(now),
        polls: 1,
        payloads: 5,
        ports_at: Some(now),
        ports_reads: 1,
        ..Health::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_003_900;

    #[test]
    fn the_same_time_gives_the_same_snapshot() {
        assert_eq!(snapshot(NOW), snapshot(NOW));
    }

    #[test]
    fn the_busy_session_carries_every_detail() {
        let snapshot = snapshot(NOW);
        let a1 = snapshot
            .sessions
            .iter()
            .find(|s| s.display_name() == "demo-shop-a1")
            .unwrap();
        let names: Vec<&str> = a1.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["node", "vite", "esbuild", "cargo"]);
        let ports: Vec<u16> = a1.ports.iter().map(|p| p.port).collect();
        assert_eq!(ports, vec![5173, 9229, 50101]);
        assert_eq!(a1.history.len(), SHOP_A_HISTORY.len());
        assert_eq!(a1.history.last(), Some(&12.0));
        assert!(a1.history.windows(2).all(|w| w[0] <= w[1]), "rising");
        let tokens = a1.usage.as_ref().and_then(|u| u.tokens).unwrap();
        assert_eq!(tokens.cache_read, Some(118_000));
        assert_eq!(snapshot.orphan_ports[0].ended_at, NOW - 240);
        assert!(snapshot.ports_known);
    }
}
