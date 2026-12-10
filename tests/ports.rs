//! Listening ports: parsing `lsof -F pcn` output from hand-written fixtures,
//! and working out which session each port belongs to.
//!
//! Nothing here runs `lsof` or depends on what listens on this machine.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use agentradar::model::{OrphanPort, Port};
use agentradar::sources::ports::{self, Listener, LiveSession, Tracker};

fn fixture(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ports")
        .join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

fn listener(pid: u32, command: &str, port: u16) -> Listener {
    Listener {
        pid,
        command: Some(command.to_string()),
        port,
    }
}

// ---------------------------------------------------------------- parsing

#[test]
fn every_address_form_parses_and_duplicates_collapse() {
    let found = ports::parse(&fixture("forms.txt"));
    assert_eq!(
        found,
        vec![
            // 127.0.0.1:3000 and [::1]:3000 from one process count once.
            listener(4202, "Demo Helper App", 3000),
            listener(4202, "Demo Helper App", 3001),
            // So do [::]:4173 and *:4173.
            listener(4303, "vite", 4173),
            listener(4101, "node", 5173),
            listener(4101, "node", 9229),
        ]
    );
}

#[test]
fn unknown_and_malformed_lines_are_skipped() {
    let found = ports::parse(&fixture("messy.txt"));
    assert_eq!(
        found,
        vec![
            listener(4101, "node", 5173),
            listener(4102, "python3", 8081)
        ]
    );
}

#[test]
fn empty_input_has_no_listeners() {
    assert!(ports::parse(&fixture("empty.txt")).is_empty());
    assert!(ports::parse("").is_empty());
    assert!(ports::parse("\n\n").is_empty());
}

#[test]
fn a_listener_before_any_command_has_none() {
    assert_eq!(
        ports::parse("p77\nn*:8000\n"),
        vec![Listener {
            pid: 77,
            command: None,
            port: 8000
        }]
    );
}

#[test]
fn arbitrary_bytes_never_panic() {
    for text in [
        "p",
        "n",
        "c",
        "p-1\nn*:1",
        "p4294967296\nn*:1",
        "p1\nn[::1]",
        "p1\nn]:",
        "ñ:ñ",
    ] {
        let _ = ports::parse(text);
    }
}

#[test]
fn a_saved_ports_list_is_read_from_its_file() {
    let source = ports::Source::File(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ports/forms.txt"),
    );
    assert_eq!(
        source
            .read(std::time::Duration::from_secs(3))
            .unwrap()
            .len(),
        5
    );
    let missing = ports::Source::File(PathBuf::from("/nonexistent/ports.txt"));
    assert!(matches!(
        missing.read(std::time::Duration::from_secs(3)),
        Err(ports::PortsError::Unreadable(_))
    ));
}

// ------------------------------------------------------------ attribution

const SHOP: &str = "00000000-0000-4000-8000-000000000001";
const DOCS: &str = "00000000-0000-4000-8000-000000000002";

fn session(pid: u32, id: &str, name: &str) -> LiveSession {
    LiveSession {
        pid: Some(pid),
        id: id.to_string(),
        name: name.to_string(),
    }
}

fn port(port: u16, pid: u32, command: &str) -> Port {
    Port {
        port,
        pid,
        command: Some(command.to_string()),
    }
}

/// Session 100 (demo-shop) has a child 110 (node) and a grandchild 111
/// (vite); session 200 (demo-docs) has a child 210; 900 is unrelated.
fn tree() -> HashMap<u32, u32> {
    HashMap::from([
        (100, 1),
        (110, 100),
        (111, 110),
        (200, 1),
        (210, 200),
        (900, 1),
    ])
}

fn both_sessions() -> Vec<LiveSession> {
    vec![
        session(100, SHOP, "demo-shop-a1"),
        session(200, DOCS, "demo-docs-c3"),
    ]
}

#[test]
fn children_grandchildren_and_two_sessions_are_attributed() {
    let mut tracker = Tracker::new();
    let listeners = vec![
        listener(110, "node", 9229),
        listener(111, "vite", 5173),
        listener(210, "python3", 8000),
        listener(900, "demo-unrelated", 7000),
        listener(100, "demo-agent", 4000),
    ];
    let found = tracker.update(&listeners, &tree(), &both_sessions(), 1_000);
    assert_eq!(
        found.by_session.get(SHOP),
        Some(&vec![
            port(4000, 100, "demo-agent"),
            port(5173, 111, "vite"),
            port(9229, 110, "node"),
        ])
    );
    assert_eq!(
        found.by_session.get(DOCS),
        Some(&vec![port(8000, 210, "python3")])
    );
    assert_eq!(found.by_session.len(), 2, "the unrelated port is nobody's");
    assert!(found.orphans.is_empty());
}

#[test]
fn an_orphan_is_reported_from_the_session_end_until_the_port_closes() {
    let mut tracker = Tracker::new();
    let parents = tree();
    let listening = vec![listener(111, "vite", 5173), listener(210, "python3", 8000)];

    // Seen under demo-shop-a1.
    let first = tracker.update(&listening, &parents, &both_sessions(), 1_000);
    assert_eq!(first.by_session[SHOP], vec![port(5173, 111, "vite")]);
    assert!(first.orphans.is_empty());

    // demo-shop-a1 leaves the session list at 1 010. Its process is gone,
    // and vite has been taken over by pid 1.
    let docs_only = vec![session(200, DOCS, "demo-docs-c3")];
    tracker.sessions_seen([DOCS], 1_010);
    let mut reparented = parents.clone();
    reparented.remove(&100);
    reparented.remove(&110);
    reparented.insert(111, 1);

    // A ports read at 1 060 still sees vite listening.
    let later = tracker.update(&listening, &reparented, &docs_only, 1_060);
    assert_eq!(
        later.orphans,
        vec![OrphanPort {
            port: 5173,
            pid: 111,
            command: Some("vite".to_string()),
            session_name: "demo-shop-a1".to_string(),
            ended_at: 1_010,
        }],
        "ended_at is when the session was first seen missing"
    );
    assert!(!later.by_session.contains_key(SHOP));
    assert_eq!(later.by_session[DOCS], vec![port(8000, 210, "python3")]);

    // Still there a minute on: same end time.
    let still = tracker.update(&listening, &reparented, &docs_only, 1_120);
    assert_eq!(still.orphans.len(), 1);
    assert_eq!(still.orphans[0].ended_at, 1_010);

    // vite stops listening: forgotten, and not reported if the port opens
    // again later under nobody.
    let closed = vec![listener(210, "python3", 8000)];
    let gone = tracker.update(&closed, &reparented, &docs_only, 1_180);
    assert!(gone.orphans.is_empty());
    assert_eq!(
        tracker.remembered(),
        1,
        "only the python3 port is remembered"
    );
    let reopened = tracker.update(&listening, &reparented, &docs_only, 1_240);
    assert!(reopened.orphans.is_empty());
}

#[test]
fn without_a_session_list_update_the_end_is_timed_by_the_ports_read() {
    let mut tracker = Tracker::new();
    let listening = vec![listener(110, "node", 9229)];
    tracker.update(&listening, &tree(), &both_sessions(), 1_000);
    let mut orphaned = tree();
    orphaned.insert(110, 1);
    let later = tracker.update(
        &listening,
        &orphaned,
        &[session(200, DOCS, "demo-docs-c3")],
        1_060,
    );
    assert_eq!(later.orphans[0].ended_at, 1_060);
}

#[test]
fn a_listener_never_seen_under_a_session_is_never_reported() {
    let mut tracker = Tracker::new();
    let listening = vec![listener(900, "demo-unrelated", 7000)];
    for now in [1_000, 1_060, 1_120] {
        let found = tracker.update(&listening, &tree(), &both_sessions(), now);
        assert!(found.orphans.is_empty());
        assert!(found.by_session.is_empty());
    }
    // Even once every session has ended.
    let found = tracker.update(&listening, &tree(), &[], 1_180);
    assert!(found.orphans.is_empty());
    assert_eq!(tracker.remembered(), 0);
}

#[test]
fn a_pid_reused_by_another_program_is_not_an_orphan() {
    let mut tracker = Tracker::new();
    tracker.update(
        &[listener(110, "node", 9229)],
        &tree(),
        &both_sessions(),
        1_000,
    );

    // demo-shop-a1 ends, and pid 110 now belongs to something else that
    // happens to listen on the same port.
    let mut reused = tree();
    reused.insert(110, 1);
    let docs_only = vec![session(200, DOCS, "demo-docs-c3")];
    let found = tracker.update(
        &[listener(110, "demo-other", 9229)],
        &reused,
        &docs_only,
        1_060,
    );
    assert!(found.orphans.is_empty());
    assert_eq!(tracker.remembered(), 0, "the old memory is dropped");

    // Nor does it become one later.
    let again = tracker.update(
        &[listener(110, "demo-other", 9229)],
        &reused,
        &docs_only,
        1_120,
    );
    assert!(again.orphans.is_empty());
}

#[test]
fn a_port_moved_out_from_a_running_session_is_not_an_orphan_yet() {
    let mut tracker = Tracker::new();
    let listening = vec![listener(111, "vite", 5173)];
    tracker.update(&listening, &tree(), &both_sessions(), 1_000);
    let mut moved = tree();
    moved.insert(111, 1);
    let found = tracker.update(&listening, &moved, &both_sessions(), 1_060);
    assert!(found.orphans.is_empty(), "demo-shop-a1 still runs");

    // Once that session ends, it is.
    let found = tracker.update(
        &listening,
        &moved,
        &[session(200, DOCS, "demo-docs-c3")],
        1_120,
    );
    assert_eq!(found.orphans.len(), 1);
    assert_eq!(found.orphans[0].session_name, "demo-shop-a1");
}

#[test]
fn a_session_that_comes_back_clears_its_end_time() {
    let mut tracker = Tracker::new();
    let listening = vec![listener(110, "node", 9229)];
    tracker.update(&listening, &tree(), &both_sessions(), 1_000);
    tracker.sessions_seen([DOCS], 1_010);
    tracker.sessions_seen([SHOP, DOCS], 1_020);
    let found = tracker.update(&listening, &tree(), &both_sessions(), 1_060);
    assert!(found.orphans.is_empty());
    assert_eq!(found.by_session[SHOP], vec![port(9229, 110, "node")]);
}

#[test]
fn a_listed_session_without_a_process_has_not_ended() {
    let mut tracker = Tracker::new();
    let listening = vec![listener(110, "node", 9229)];
    tracker.update(&listening, &tree(), &both_sessions(), 1_000);

    // demo-shop-a1 is still listed, but without a pid (as a finished
    // background session is), and node now sits under pid 1.
    let mut moved = tree();
    moved.insert(110, 1);
    let listed = vec![
        LiveSession {
            pid: None,
            id: SHOP.to_string(),
            name: "demo-shop-a1".to_string(),
        },
        session(200, DOCS, "demo-docs-c3"),
    ];
    tracker.sessions_seen([SHOP, DOCS], 1_010);
    let found = tracker.update(&listening, &moved, &listed, 1_060);
    assert!(found.orphans.is_empty(), "still listed, so not ended");
    assert!(found.by_session.is_empty());

    // Once it leaves the list, the end is timed from then.
    tracker.sessions_seen([DOCS], 1_070);
    let found = tracker.update(&listening, &moved, &listed[1..], 1_120);
    assert_eq!(found.orphans.len(), 1);
    assert_eq!(found.orphans[0].ended_at, 1_070);
}
