//! What the front ends print, checked against hand-written fixtures.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agentradar::doctor;
use agentradar::merge::merge;
use agentradar::model::{ProcInfo, Snapshot, Status};
use agentradar::poller::{Collector, PollReason, Poller, Schedule, Update};
use agentradar::sources::agents::{self, Source};
use agentradar::sources::statusline;
use agentradar::table::{self, Column};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(relative: &str) -> String {
    let path = fixtures().join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// A fresh empty directory under the system temp folder.
fn scratch(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "agentradar-out-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

const SHOP_A: &str = "00000000-0000-4000-8000-000000000001";
const SHOP_B: &str = "00000000-0000-4000-8000-000000000002";

/// 65 minutes after the first fixture session started.
const NOW: u64 = 1_700_003_900;

/// The four fixture sessions, two of them with usage figures.
fn demo_snapshot() -> Snapshot {
    let report = agents::parse(&fixture("agents/basic.json")).unwrap();

    let mut full = statusline::parse(&fixture("statusline/full.json")).unwrap();
    full.captured_at = Some(NOW - 12);
    if let Some(quota) = full.quota.as_mut() {
        quota.captured_at = Some(NOW - 12);
    }
    let usage = HashMap::from([
        (SHOP_A.to_string(), full),
        (
            SHOP_B.to_string(),
            statusline::parse(&fixture("statusline/no_quota.json")).unwrap(),
        ),
    ]);
    let processes = HashMap::from([(
        4101,
        ProcInfo {
            cpu_pct: None,
            mem_bytes: 312 * 1024 * 1024,
        },
    )]);
    let branches = HashMap::from([(
        "/home/dev/projects/demo-shop".to_string(),
        "main".to_string(),
    )]);
    merge(&report.entries, &usage, &processes, &branches)
}

// ------------------------------------------------------------------ table

#[test]
fn plain_table_matches_the_expected_layout() {
    let expected = "\
4 sessions: 1 waiting, 1 busy, 2 idle
quota: 5h 35% ⇣31%, resets in 1h 41m · 7d 17%, resets in 5d 17h · read 12s ago

STATUS   NAME              FOLDER     BRANCH  MODEL       CONTEXT  TOKENS   MEM
idle     demo-api-nightly  demo-api   -       -                 -       -     -
idle     demo-docs-c3      demo-docs  -       -                 -       -     -
waiting  demo-shop-b2      demo-shop  main    Demo Small      31%     62k     -
busy     demo-shop-a1      demo-shop  main    Demo Large      12%    121k  312M
";
    assert_eq!(table::render_plain(&demo_snapshot(), NOW), expected);
}

#[test]
fn columns_without_data_are_hidden_and_explained() {
    let report = agents::parse(&fixture("agents/basic.json")).unwrap();
    let bare = merge(
        &report.entries,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
    );

    let visible = table::visible_columns(&bare);
    assert_eq!(visible, vec![Column::Status, Column::Name, Column::Project]);

    let text = table::render_plain(&bare, NOW);
    assert!(!text.contains("quota:"), "no quota line without quota data");
    assert!(
        text.contains("not shown, no data: model, context, tokens."),
        "{text}"
    );
}

#[test]
fn an_empty_list_says_so() {
    let text = table::render_plain(&Snapshot::default(), NOW);
    assert_eq!(text, "no sessions are running\n");
}

#[test]
fn a_quota_window_that_has_rolled_over_is_not_shown_as_current() {
    let snapshot = demo_snapshot();
    let quota = snapshot.quota.expect("fixture has quota");
    // Two hours after the five-hour window in the fixture reset.
    let later = 1_700_010_000 + 2 * 3_600;
    let text = table::quota_text(&quota, later).unwrap();
    assert!(text.starts_with("5h reset 2h 0m ago (was 35%)"), "{text}");
    // The week, still running, has fallen a little behind pace.
    assert!(text.contains("7d 17% ⇣3%, resets in 5d 14h"), "{text}");
}

#[test]
fn a_session_with_an_unfamiliar_status_shows_the_word_it_was_given() {
    let report = agents::parse(&fixture("agents/wrong_types.json")).unwrap();
    let snapshot = merge(
        &report.entries,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
    );
    let words: Vec<String> = snapshot.sessions.iter().map(|s| s.status_text()).collect();
    assert!(words.contains(&"paused".to_string()), "{words:?}");
    assert!(words.contains(&"unknown".to_string()), "{words:?}");

    // One has no name: the start of its session id stands in.
    let names: Vec<String> = snapshot.sessions.iter().map(|s| s.display_name()).collect();
    assert!(names.contains(&"00000000".to_string()), "{names:?}");
    assert!(table::summary(&snapshot).contains("2 other"));
}

#[test]
fn control_characters_in_outside_text_never_reach_the_terminal() {
    let list = r#"[{"pid": 1, "cwd": "/home/dev/projects/demo\u001b[2Jshop",
                    "kind": "interactive", "startedAt": 1700000000000,
                    "sessionId": "00000000-0000-4000-8000-000000000001",
                    "name": "demo-\u001b[31mred\u0007", "status": "idle"}]"#;
    let report = agents::parse(list).unwrap();
    let snapshot = merge(
        &report.entries,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
    );
    let text = table::render_plain(&snapshot, NOW);
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!text.contains('\u{7}'), "{text:?}");
    assert!(text.contains("demo-?[31mred?"), "{text:?}");
    assert!(text.contains("demo?[2Jshop"), "{text:?}");
}

// ------------------------------------------------------------------- json

#[test]
fn json_output_has_each_key_once() {
    let snapshot = demo_snapshot();
    let text = serde_json::to_string(&snapshot).unwrap();

    // A repeated key would survive in the text but vanish when parsed, so
    // count in the text.
    let sessions = snapshot.sessions.len();
    assert_eq!(text.matches("\"status\":").count(), sessions);
    assert_eq!(text.matches("\"raw_status\":").count(), sessions);

    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let first = value["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["status"] == "waiting")
        .unwrap()
        .as_object()
        .unwrap();
    let mut keys: Vec<&str> = first.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "background_id",
            "background_state",
            "branch",
            "children",
            "cwd",
            "kind",
            "name",
            "pid",
            "ports",
            "process",
            "raw_status",
            "session_id",
            "started_at_ms",
            "status",
            "usage",
            "waiting_for",
        ]
    );
    assert_eq!(first["status"], "waiting");
    assert_eq!(first["raw_status"], "waiting");
    assert_eq!(value["quota"]["five_hour"]["used_pct"], 35.0);
}

// -------------------------------------------------------------- collector

fn write_list(path: &Path, pids: &[u32]) {
    write_list_with_status(path, pids, "idle");
}

fn write_list_with_status(path: &Path, pids: &[u32], status: &str) {
    let entries: Vec<String> = pids
        .iter()
        .enumerate()
        .map(|(i, pid)| {
            format!(
                r#"{{"pid": {pid}, "cwd": "/home/dev/projects/demo-shop", "kind": "interactive",
                    "startedAt": 1700000000000,
                    "sessionId": "00000000-0000-4000-8000-00000000000{}",
                    "name": "demo-shop-{i}", "status": "{status}"}}"#,
                i + 1
            )
        })
        .collect();
    fs::write(path, format!("[{}]", entries.join(","))).unwrap();
}

#[test]
fn collector_joins_sources_and_reports_local_signals() {
    let dir = scratch("collector");
    let list = dir.join("agents.json");
    let status = dir.join("status");
    fs::create_dir_all(&status).unwrap();
    fs::write(
        status.join(format!("{SHOP_A}.json")),
        fixture("statusline/full.json"),
    )
    .unwrap();

    let me = std::process::id();
    // Far above any real process id on the systems we run on.
    let nobody = 4_000_000_000;
    write_list(&list, &[me, nobody]);

    let mut collector = Collector::new(Source::File(list.clone()), Some(status.clone()));
    collector.poll_agents().expect("the list is readable");
    assert!(collector.drift().is_empty());
    assert_eq!(collector.payloads(), 1);

    let first = collector.sample_local();
    assert!(
        first.changed_sessions.is_empty(),
        "payloads present at start-up are not a signal"
    );
    assert_eq!(first.exited_pids, vec![nobody]);

    let snapshot = collector.snapshot();
    assert_eq!(snapshot.sessions.len(), 2);
    let mine = snapshot
        .sessions
        .iter()
        .find(|s| s.entry.pid == Some(me))
        .unwrap();
    assert!(mine.process.expect("this process is running").mem_bytes > 0);
    assert_eq!(
        mine.usage.as_ref().and_then(|u| u.model.as_deref()),
        Some("Demo Large")
    );
    let gone = snapshot
        .sessions
        .iter()
        .find(|s| s.entry.pid == Some(nobody))
        .unwrap();
    assert_eq!(gone.process, None);

    // A payload appearing later is a signal; an exit is reported only once.
    fs::write(
        status.join(format!("{SHOP_B}.json")),
        fixture("statusline/no_quota.json"),
    )
    .unwrap();
    let second = collector.sample_local();
    assert_eq!(second.changed_sessions, vec![SHOP_B.to_string()]);
    assert!(second.exited_pids.is_empty());

    // A failed read keeps the last list on screen.
    fs::remove_file(&list).unwrap();
    assert!(collector.poll_agents().is_err());
    assert_eq!(collector.entries().len(), 2);

    fs::remove_dir_all(&dir).unwrap();
}

// ----------------------------------------------------------------- poller

/// Wait for the first update that satisfies `wanted`.
fn await_update(poller: &Poller, wanted: impl Fn(&Update) -> bool) -> Update {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let update = poller
            .updates
            .recv_timeout(left)
            .expect("the poller sends an update in time");
        if wanted(&update) {
            return update;
        }
    }
}

#[test]
fn poller_reads_on_request_and_survives_a_failed_read() {
    let dir = scratch("poller");
    let list = dir.join("agents.json");
    let me = std::process::id();
    write_list_with_status(&list, &[me], "idle");

    // An hour between reads: only a request can cause the second one.
    let schedule = Schedule::Fixed {
        every: Duration::from_secs(3_600),
    };
    let collector = Collector::new(Source::File(list.clone()), Some(dir.join("status")));
    let poller = Poller::spawn(collector, schedule).expect("the thread starts");

    let first = await_update(&poller, |u| u.health.polls == 1);
    assert_eq!(first.health.last_reason, Some(PollReason::First));
    assert_eq!(first.health.agents_error, None);
    assert!(first.health.agents_at.is_some());
    assert_eq!(first.snapshot.sessions.len(), 1);
    assert_eq!(first.snapshot.sessions[0].status, Status::Idle);

    write_list_with_status(&list, &[me], "busy");
    let asked = Instant::now();
    poller.refresh_now();
    let second = await_update(&poller, |u| u.health.polls == 2);
    assert_eq!(second.health.last_reason, Some(PollReason::Manual));
    assert_eq!(second.snapshot.sessions[0].status, Status::Busy);
    assert!(
        asked.elapsed() < Duration::from_millis(900),
        "a requested read does not wait for the next tick"
    );

    // The list becomes unreadable: the error is reported and the last good
    // list stays on screen.
    fs::remove_file(&list).unwrap();
    poller.refresh_now();
    let third = await_update(&poller, |u| u.health.polls == 3);
    assert!(third.health.agents_error.is_some());
    assert_eq!(third.snapshot.sessions.len(), 1);
    assert_eq!(third.snapshot.sessions[0].status, Status::Busy);

    drop(poller); // stops and joins the thread
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn poller_does_not_repeat_a_read_the_caller_already_made() {
    let dir = scratch("primed");
    let list = dir.join("agents.json");
    write_list_with_status(&list, &[std::process::id()], "idle");

    let mut collector = Collector::new(Source::File(list.clone()), None);
    collector.poll_agents().expect("the list is readable");
    assert!(collector.read_at().is_some());

    // If the poller read the list again it would now fail and say so.
    fs::remove_file(&list).unwrap();
    let schedule = Schedule::Fixed {
        every: Duration::from_secs(3_600),
    };
    let poller = Poller::spawn(collector, schedule).expect("the thread starts");
    let first = await_update(&poller, |_| true);
    assert_eq!(first.health.polls, 1);
    assert_eq!(first.health.agents_error, None);
    assert_eq!(first.snapshot.sessions.len(), 1);

    drop(poller);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_demo_poller_sends_demo_data_and_ignores_refresh() {
    let poller = Poller::spawn_demo().expect("the thread starts");
    let first = await_update(&poller, |_| true);
    assert_eq!(first.snapshot.sessions.len(), 7);
    assert!(first.snapshot.ports_known);
    poller.refresh_now();
    let second = await_update(&poller, |_| true);
    assert_eq!(second.snapshot.sessions.len(), 7);
    assert_eq!(second.health.polls, 1, "a refresh reads nothing");
    drop(poller); // stops and joins the thread
}

#[test]
fn poller_reads_ports_at_the_first_poll_and_on_request() {
    let dir = scratch("poller-ports");
    let list = dir.join("agents.json");
    let ports = dir.join("ports.txt");
    let me = std::process::id();
    write_list_with_status(&list, &[me], "idle");
    fs::write(&ports, format!("p{me}\ncdemo-test\nf3\nn*:5173\n")).unwrap();

    // An hour between reads: only the first poll and a request read ports.
    let schedule = Schedule::Fixed {
        every: Duration::from_secs(3_600),
    };
    let mut collector = Collector::new(Source::File(list.clone()), Some(dir.join("status")));
    collector.enable_ports(agentradar::sources::ports::Source::File(ports.clone()));
    let poller = Poller::spawn(collector, schedule).expect("the thread starts");

    let first = await_update(&poller, |u| u.health.ports_reads == 1);
    assert!(first.health.ports_at.is_some());
    assert_eq!(first.health.ports_error, None);
    assert!(first.snapshot.ports_known);
    let session = &first.snapshot.sessions[0];
    assert_eq!(session.ports.len(), 1);
    assert_eq!(session.ports[0].port, 5173);

    fs::write(&ports, format!("p{me}\ncdemo-test\nf3\nn*:9229\n")).unwrap();
    poller.refresh_now();
    let second = await_update(&poller, |u| u.health.ports_reads == 2);
    assert_eq!(second.health.polls, 2, "the session list was read too");
    assert_eq!(second.snapshot.sessions[0].ports[0].port, 9229);

    // A failed read is reported and the last ports are kept.
    fs::remove_file(&ports).unwrap();
    poller.refresh_now();
    let third = await_update(&poller, |u| u.health.ports_reads == 3);
    assert!(third.health.ports_error.is_some());
    assert!(third.snapshot.ports_known);
    assert_eq!(third.snapshot.sessions[0].ports[0].port, 9229);

    drop(poller);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_dashboard_poller_keeps_a_history_but_one_shot_output_does_not() {
    let dir = scratch("history");
    let list = dir.join("agents.json");
    let status = dir.join("status");
    fs::create_dir_all(&status).unwrap();
    fs::write(
        status.join(format!("{SHOP_A}.json")),
        fixture("statusline/full.json"),
    )
    .unwrap();
    write_list_with_status(&list, &[std::process::id()], "idle");

    let mut collector = Collector::new(Source::File(list.clone()), Some(status.clone()));
    collector.poll_agents().unwrap();
    collector.sample_local();
    assert!(collector.snapshot().sessions[0].history.is_empty());

    let poller = Poller::spawn(
        Collector::new(Source::File(list), Some(status.clone())),
        Schedule::Fixed {
            every: Duration::from_secs(3_600),
        },
    )
    .expect("the thread starts");
    let first = await_update(&poller, |u| !u.snapshot.sessions.is_empty());
    assert!(
        first.snapshot.sessions[0].history.is_empty(),
        "a payload saved before the start is not a change"
    );

    // A new payload, captured a minute later: one value.
    let file = status.join(format!("{SHOP_A}.json"));
    fs::write(
        &file,
        fixture("statusline/full.json")
            .replace("\"used_percentage\": 12", "\"used_percentage\": 14"),
    )
    .unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(later)
        .unwrap();
    let update = await_update(&poller, |u| !u.snapshot.sessions[0].history.is_empty());
    assert_eq!(update.snapshot.sessions[0].history, vec![14.0]);
    drop(poller);
    fs::remove_dir_all(&dir).unwrap();
}

// ----------------------------------------------------------------- doctor

/// A settings path in a fresh scratch folder that does not exist, so the
/// capture section never looks at the real one.
fn no_settings() -> Option<PathBuf> {
    Some(scratch("settings").join("settings.json"))
}

fn doctor_on(list: &str, status: &str) -> doctor::Outcome {
    doctor::run(&doctor::Options {
        agents: Source::File(fixtures().join(list)),
        status_dir: Some(fixtures().join(status)),
        settings: no_settings(),
        binary: None,
    })
}

#[test]
fn doctor_finds_nothing_wrong_with_healthy_sources() {
    let outcome = doctor_on("agents/basic.json", "demo/status");
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(outcome.text.contains("4 sessions (3 interactive)"));
    assert!(outcome.text.contains("version 9.1.0: 1 payload"));
    assert!(outcome
        .text
        .contains("2 of 4 running sessions have a payload"));
    assert!(outcome.text.ends_with("No problems found.\n"));
}

#[test]
fn doctor_names_a_renamed_field() {
    let outcome = doctor_on("agents/renamed_field.json", "demo/status");
    assert_eq!(outcome.problems, 1, "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("DRIFT expected field `status` was not seen on any session"),
        "{}",
        outcome.text
    );
    assert!(outcome.text.contains("activity (2)"), "{}", outcome.text);
    assert!(outcome.text.ends_with("1 problem found.\n"));
}

#[test]
fn doctor_reports_unfamiliar_status_words_and_payload_drift() {
    let outcome = doctor_on("agents/wrong_types.json", "statusline");
    assert!(outcome.text.contains("paused (1)"), "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("expected field `model.display_name` is in none of its payloads"),
        "{}",
        outcome.text
    );
    assert_eq!(outcome.problems, 2, "{}", outcome.text);
}

#[test]
fn doctor_treats_missing_payloads_as_optional() {
    let outcome = doctor::run(&doctor::Options {
        agents: Source::File(fixtures().join("agents/basic.json")),
        status_dir: Some(scratch("empty")),
        settings: no_settings(),
        binary: None,
    });
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(outcome.text.contains("no payloads are saved here"));
}

#[test]
fn doctor_fails_when_the_session_list_cannot_be_read() {
    let outcome = doctor::run(&doctor::Options {
        agents: Source::File(fixtures().join("agents/does-not-exist.json")),
        status_dir: None,
        settings: no_settings(),
        binary: None,
    });
    assert_eq!(outcome.problems, 1, "{}", outcome.text);
    assert!(outcome.text.contains("FAIL"));
}

#[test]
fn doctor_never_prints_session_names_or_directories() {
    let outcome = doctor_on("agents/basic.json", "demo/status");
    for private in ["demo-shop-a1", "demo-docs-c3", "/home/dev/projects"] {
        assert!(!outcome.text.contains(private), "{}", outcome.text);
    }
}
