//! Parsing and joining, exercised against hand-written fixtures.
//!
//! The fixtures mirror the structure of real payloads but every value in
//! them is invented. `fixtures_contain_only_invented_values` enforces that.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use agentradar::merge::merge;
use agentradar::model::{ProcInfo, Quota, Status, Tokens, Usage, Window};
use agentradar::sources::agents::{self, AgentsError};
use agentradar::sources::statusline::{self, StatusCache};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(relative: &str) -> String {
    let path = fixtures().join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

// ---------------------------------------------------------------- agents

#[test]
fn agents_basic_list_parses_every_field() {
    let report = agents::parse(&fixture("agents/basic.json")).unwrap();
    assert_eq!(report.entries.len(), 4);
    assert_eq!(report.skipped, 0);

    let docs = &report.entries[0];
    assert_eq!(docs.name.as_deref(), Some("demo-docs-c3"));
    assert_eq!(docs.pid, Some(4103));
    assert_eq!(docs.cwd.as_deref(), Some("/home/dev/projects/demo-docs"));
    assert_eq!(docs.kind.as_deref(), Some("interactive"));
    assert_eq!(docs.status.as_deref(), Some("idle"));
    assert_eq!(docs.started_at_ms, Some(1_700_000_200_000));
    assert_eq!(
        docs.session_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000003")
    );
    assert_eq!(docs.waiting_for, None);

    let waiting = &report.entries[2];
    assert_eq!(waiting.waiting_for.as_deref(), Some("permission prompt"));

    let background = &report.entries[3];
    assert_eq!(background.kind.as_deref(), Some("background"));
    assert_eq!(background.background_id.as_deref(), Some("bg01"));
    assert_eq!(background.background_state.as_deref(), Some("done"));

    assert!(report.missing_core_fields().is_empty());
    assert!(report.unknown_fields().is_empty());
    assert_eq!(report.seen_fields.get("status"), Some(&4));
    assert_eq!(report.seen_fields.get("waitingFor"), Some(&1));
}

#[test]
fn agents_renamed_field_is_reported_as_drift() {
    let report = agents::parse(&fixture("agents/renamed_field.json")).unwrap();
    assert_eq!(report.entries.len(), 2);
    assert_eq!(report.missing_core_fields(), vec!["status"]);
    assert_eq!(report.unknown_fields(), vec!["activity"]);
    // The rows survive; they just have no status.
    assert!(report.entries.iter().all(|e| e.status.is_none()));
    assert!(report.entries.iter().all(|e| e.name.is_some()));
}

#[test]
fn agents_wrong_types_cost_a_field_not_a_row() {
    let report = agents::parse(&fixture("agents/wrong_types.json")).unwrap();
    assert_eq!(report.entries.len(), 2, "both objects are kept");
    assert_eq!(report.skipped, 2, "the string and the number are dropped");

    let first = &report.entries[0];
    assert_eq!(first.pid, Some(4101), "numeric string is accepted");
    assert_eq!(
        first.started_at_ms,
        Some(1_700_000_000_000),
        "float is accepted"
    );
    assert_eq!(first.name, None, "a number is not a name");
    assert_eq!(first.status, None, "null is absent");
    assert!(first.session_id.is_some());

    let second = &report.entries[1];
    assert_eq!(second.pid, None, "negative pid is rejected");
    assert_eq!(second.session_id, None, "empty string is absent");
    assert_eq!(second.cwd, None);
    assert_eq!(second.status.as_deref(), Some("paused"));
    assert_eq!(Status::parse(second.status.as_deref()), Status::Unknown);
    assert!(report.unknown_fields().contains(&"extraFieldFromTheFuture"));
}

#[test]
fn agents_output_that_is_not_a_list_is_an_error() {
    assert!(matches!(
        agents::parse("{}"),
        Err(AgentsError::BadOutput(_))
    ));
    assert!(matches!(
        agents::parse("command not recognised"),
        Err(AgentsError::BadOutput(_))
    ));
}

#[test]
fn agents_empty_list_is_valid_and_proves_nothing_about_drift() {
    let report = agents::parse("[]\n").unwrap();
    assert!(report.entries.is_empty());
    assert!(report.missing_core_fields().is_empty());
}

// ------------------------------------------------------------ statusline

#[test]
fn statusline_full_payload_parses_every_field() {
    let usage = statusline::parse(&fixture("statusline/full.json")).unwrap();
    assert_eq!(
        usage.session_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000001")
    );
    assert_eq!(usage.version.as_deref(), Some("9.1.0"));
    assert_eq!(usage.session_name.as_deref(), Some("demo-shop-a1"));
    assert_eq!(usage.model.as_deref(), Some("Demo Large"));
    assert_eq!(usage.effort.as_deref(), Some("high"));
    assert_eq!(usage.context_pct, Some(12.0));
    assert_eq!(usage.context_window, Some(1_000_000));
    assert_eq!(usage.context_tokens, Some(120_800));
    assert_eq!(usage.lines_added, Some(10));
    assert_eq!(usage.lines_removed, Some(2));
    assert_eq!(usage.captured_at, None, "set by the cache, not the parser");
    assert_eq!(usage.thinking, Some(true));
    assert_eq!(usage.fast_mode, Some(false));
    assert_eq!(usage.output_style.as_deref(), Some("default"));

    let quota = usage.quota.expect("quota is present");
    assert_eq!(
        quota.five_hour,
        Some(Window {
            used_pct: 35.0,
            resets_at: Some(1_700_010_000)
        })
    );
    assert_eq!(
        quota.seven_day,
        Some(Window {
            used_pct: 17.0,
            resets_at: Some(1_700_500_000)
        })
    );
}

#[test]
fn statusline_without_rate_limits_has_no_quota() {
    let usage = statusline::parse(&fixture("statusline/no_quota.json")).unwrap();
    assert_eq!(usage.quota, None);
    assert_eq!(usage.model.as_deref(), Some("Demo Small"));
    assert_eq!(usage.context_pct, Some(30.75));
    assert_eq!(usage.context_window, Some(200_000));
    assert_eq!(usage.context_tokens, Some(61_500));
}

#[test]
fn statusline_minimal_payload_leaves_everything_else_empty() {
    let usage = statusline::parse(&fixture("statusline/minimal.json")).unwrap();
    assert_eq!(
        usage,
        Usage {
            session_id: Some("00000000-0000-4000-8000-000000000003".to_string()),
            ..Usage::default()
        }
    );
}

#[test]
fn statusline_wrong_types_cost_a_field_not_the_payload() {
    let usage = statusline::parse(&fixture("statusline/wrong_types.json")).unwrap();
    assert!(usage.session_id.is_some());
    assert_eq!(usage.version, None, "a number is not a version string");
    assert_eq!(usage.model, None, "model is expected to be an object");
    assert_eq!(usage.effort, None);
    assert_eq!(usage.context_pct, Some(45.5), "numeric string is accepted");
    assert_eq!(usage.context_window, Some(200_000), "float is accepted");
    assert_eq!(usage.context_tokens, Some(90_000));
    assert_eq!(usage.quota, None, "rate_limits is expected to be an object");
    assert_eq!(usage.thinking, None, "thinking is expected to be an object");
    assert_eq!(usage.fast_mode, None, "a word is not a boolean");
    assert_eq!(usage.output_style, None, "output_style is an object");
}

#[test]
fn statusline_payload_that_is_not_an_object_is_an_error() {
    assert!(statusline::parse("[]").is_err());
    assert!(statusline::parse("").is_err());
    assert!(statusline::parse("{\"session_id\": ").is_err());
}

#[test]
fn statusline_missing_fields_are_named() {
    assert!(statusline::missing_fields(&fixture("statusline/full.json"))
        .unwrap()
        .is_empty());

    let missing = statusline::missing_fields(&fixture("statusline/minimal.json")).unwrap();
    assert_eq!(missing.len(), statusline::EXPECTED_FIELDS.len() - 1);
    assert!(!missing.contains(&"session_id"));
    assert!(missing.contains(&"context_window.used_percentage"));
}

#[test]
fn statusline_token_breakdown_is_read_in_full() {
    let usage = statusline::parse(&fixture("statusline/full.json")).unwrap();
    assert_eq!(
        usage.tokens,
        Some(Tokens {
            input: Some(400),
            output: Some(800),
            cache_write: Some(1_600),
            cache_read: Some(118_000),
        })
    );
}

#[test]
fn statusline_token_breakdown_can_be_partial_or_missing() {
    let partial = r#"{"session_id": "00000000-0000-4000-8000-000000000001",
        "context_window": {"current_usage": {"input_tokens": 12, "output_tokens": "34",
                                             "cache_read_input_tokens": -1}}}"#;
    let usage = statusline::parse(partial).unwrap();
    assert_eq!(
        usage.tokens,
        Some(Tokens {
            input: Some(12),
            output: Some(34),
            cache_write: None,
            cache_read: None,
        })
    );

    // Before a session's first request the breakdown is null.
    let before = r#"{"context_window": {"current_usage": null}}"#;
    assert_eq!(statusline::parse(before).unwrap().tokens, None);
    assert_eq!(
        statusline::parse(&fixture("statusline/no_quota.json"))
            .unwrap()
            .tokens,
        None
    );
}

#[test]
fn statusline_token_fields_are_expected_only_when_the_breakdown_is_there() {
    // No breakdown at all: nothing about it is missing.
    let missing = statusline::missing_fields(&fixture("statusline/no_quota.json")).unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    let null = r#"{"context_window": {"current_usage": null}}"#;
    let missing = statusline::missing_fields(null).unwrap();
    assert!(
        !missing.iter().any(|f| f.contains("current_usage")),
        "{missing:?}"
    );

    // A breakdown with a renamed field: the old name is reported.
    let renamed = r#"{"context_window": {"current_usage": {"input_tokens": 1,
        "output_tokens": 2, "cache_creation_input_tokens": 3, "cache_read_tokens": 4}}}"#;
    let missing = statusline::missing_fields(renamed).unwrap();
    assert!(missing.contains(&"context_window.current_usage.cache_read_input_tokens"));
    assert!(!missing.contains(&"context_window.current_usage.input_tokens"));
}

#[test]
fn doctor_reports_drift_in_the_token_breakdown() {
    let dir = scratch("token-drift");
    let renamed = fixture("statusline/full.json")
        .replace("\"cache_read_input_tokens\"", "\"cache_read_tokens\"");
    fs::write(
        dir.join("00000000-0000-4000-8000-000000000001.json"),
        renamed,
    )
    .unwrap();
    let outcome = agentradar::doctor::run(&agentradar::doctor::Options {
        agents: agents::Source::File(fixtures().join("agents/basic.json")),
        status_dir: Some(dir.clone()),
        settings: Some(dir.join("no-settings.json")),
        binary: None,
    });
    assert!(
        outcome.text.contains(
            "version 9.1.0: expected field `context_window.current_usage.cache_read_input_tokens` \
             is in none of its payloads"
        ),
        "{}",
        outcome.text
    );
    assert_eq!(outcome.problems, 1, "{}", outcome.text);
    fs::remove_dir_all(&dir).unwrap();
}

// ----------------------------------------------------------- status cache

/// A fresh empty directory under the system temp folder.
fn scratch(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "agentradar-test-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn status_cache_tracks_new_changed_and_removed_files() {
    let dir = scratch("cache");
    let id = "00000000-0000-4000-8000-000000000001";
    let file = dir.join(format!("{id}.json"));
    fs::write(&file, fixture("statusline/full.json")).unwrap();
    // Neither of these is a saved payload.
    fs::write(dir.join(format!("{id}.4242.tmp")), "{").unwrap();
    fs::write(dir.join("notes.txt"), "hello").unwrap();

    let mut cache = StatusCache::new(&dir);
    let first = cache.refresh();
    assert_eq!(first.changed, vec![id.to_string()]);
    assert_eq!(first.errors, 0);
    assert_eq!(cache.len(), 1);

    let usage = cache.get(id).expect("payload is cached");
    assert!(
        usage.captured_at.is_some(),
        "capture time comes from the file"
    );
    assert_eq!(
        usage.quota.and_then(|q| q.captured_at),
        usage.captured_at,
        "quota carries the same capture time"
    );

    assert!(
        cache.refresh().is_empty(),
        "an untouched file is not re-read"
    );

    fs::write(&file, fixture("statusline/no_quota.json")).unwrap();
    let second = cache.refresh();
    assert_eq!(second.changed, vec![id.to_string()]);
    assert_eq!(cache.get(id).unwrap().model.as_deref(), Some("Demo Small"));

    fs::remove_file(&file).unwrap();
    let third = cache.refresh();
    assert_eq!(third.removed, 1);
    assert!(cache.is_empty());

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn status_cache_keeps_the_last_good_copy_of_a_broken_file() {
    let dir = scratch("broken");
    let id = "00000000-0000-4000-8000-000000000002";
    let file = dir.join(format!("{id}.json"));
    fs::write(&file, fixture("statusline/no_quota.json")).unwrap();

    let mut cache = StatusCache::new(&dir);
    cache.refresh();
    assert_eq!(cache.get(id).unwrap().model.as_deref(), Some("Demo Small"));

    fs::write(&file, "{ half written").unwrap();
    let outcome = cache.refresh();
    assert_eq!(outcome.errors, 1);
    assert!(outcome.changed.is_empty());
    assert_eq!(
        cache.get(id).unwrap().model.as_deref(),
        Some("Demo Small"),
        "the earlier payload is still shown"
    );

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn status_cache_with_no_folder_is_simply_empty() {
    let mut cache = StatusCache::new(scratch("gone").join("does-not-exist"));
    let outcome = cache.refresh();
    assert!(outcome.is_empty());
    assert_eq!(outcome.errors, 0);
    assert!(cache.is_empty());
}

// ------------------------------------------------------------------ merge

fn usage_with_quota(session: &str, captured_at: u64, five_hour_pct: f64) -> Usage {
    Usage {
        session_id: Some(session.to_string()),
        captured_at: Some(captured_at),
        quota: Some(Quota {
            five_hour: Some(Window {
                used_pct: five_hour_pct,
                resets_at: None,
            }),
            seven_day: None,
            captured_at: Some(captured_at),
        }),
        ..Usage::default()
    }
}

#[test]
fn merge_joins_sources_and_sorts_newest_first() {
    let report = agents::parse(&fixture("agents/basic.json")).unwrap();
    let shop_a = "00000000-0000-4000-8000-000000000001";
    let shop_b = "00000000-0000-4000-8000-000000000002";

    let mut usage = HashMap::new();
    usage.insert(
        shop_a.to_string(),
        statusline::parse(&fixture("statusline/full.json")).unwrap(),
    );
    usage.insert(
        shop_b.to_string(),
        statusline::parse(&fixture("statusline/no_quota.json")).unwrap(),
    );
    let processes = HashMap::from([(
        4101,
        ProcInfo {
            cpu_pct: Some(12.5),
            mem_bytes: 300_000_000,
        },
    )]);
    let branches = HashMap::from([(
        "/home/dev/projects/demo-shop".to_string(),
        "main".to_string(),
    )]);

    let snapshot = merge(&report.entries, &usage, &processes, &branches);

    let names: Vec<_> = snapshot
        .sessions
        .iter()
        .map(|s| s.entry.name.as_deref().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "demo-api-nightly", // started last, idle
            "demo-docs-c3",     // idle
            "demo-shop-b2",     // waiting: status does not move it up
            "demo-shop-a1",     // busy, started first
        ]
    );
    assert_eq!(snapshot.count(Status::Waiting), 1);
    assert_eq!(snapshot.count(Status::Busy), 1);
    assert_eq!(snapshot.count(Status::Idle), 2);

    let busy = &snapshot.sessions[3];
    assert_eq!(
        busy.usage.as_ref().unwrap().model.as_deref(),
        Some("Demo Large")
    );
    assert_eq!(busy.process.unwrap().mem_bytes, 300_000_000);
    assert_eq!(busy.branch.as_deref(), Some("main"));
    assert_eq!(busy.project(), Some("demo-shop"));

    let waiting = &snapshot.sessions[2];
    assert_eq!(waiting.branch.as_deref(), Some("main"));
    assert_eq!(waiting.process, None, "no process facts for this pid");

    let docs = &snapshot.sessions[1];
    assert_eq!(docs.usage, None, "no payload was captured for this session");
    assert_eq!(docs.branch, None);

    assert_eq!(
        snapshot.quota.and_then(|q| q.five_hour).map(|w| w.used_pct),
        Some(35.0)
    );
}

#[test]
fn merge_takes_quota_from_the_most_recent_payload() {
    let mut usage = HashMap::new();
    usage.insert("old".to_string(), usage_with_quota("old", 100, 10.0));
    usage.insert("new".to_string(), usage_with_quota("new", 300, 40.0));
    usage.insert("mid".to_string(), usage_with_quota("mid", 200, 25.0));

    // No session is listed: quota is account-wide and still reported.
    let snapshot = merge(&[], &usage, &HashMap::new(), &HashMap::new());
    assert!(snapshot.sessions.is_empty());
    assert_eq!(
        snapshot.quota.and_then(|q| q.five_hour).map(|w| w.used_pct),
        Some(40.0)
    );
    assert_eq!(snapshot.quota.and_then(|q| q.captured_at), Some(300));
}

fn quota_usage(
    session: &str,
    captured_at: u64,
    five_hour: Option<(f64, u64)>,
    seven_day: Option<(f64, u64)>,
) -> Usage {
    let window = |(used_pct, resets_at): (f64, u64)| Window {
        used_pct,
        resets_at: Some(resets_at),
    };
    Usage {
        session_id: Some(session.to_string()),
        captured_at: Some(captured_at),
        quota: Some(Quota {
            five_hour: five_hour.map(window),
            seven_day: seven_day.map(window),
            captured_at: Some(captured_at),
        }),
        ..Usage::default()
    }
}

fn merged_quota(usages: Vec<Usage>) -> Quota {
    let usage: HashMap<String, Usage> = usages
        .into_iter()
        .map(|u| (u.session_id.clone().unwrap(), u))
        .collect();
    merge(&[], &usage, &HashMap::new(), &HashMap::new())
        .quota
        .expect("a quota")
}

#[test]
fn a_newer_payload_without_the_five_hour_window_does_not_hide_it() {
    let quota = merged_quota(vec![
        quota_usage("both", 100, Some((12.0, 5_000)), Some((30.0, 90_000))),
        quota_usage("weekly-only", 200, None, Some((30.0, 90_000))),
    ]);
    assert_eq!(quota.five_hour.map(|w| w.used_pct), Some(12.0));
    assert_eq!(quota.seven_day.map(|w| w.used_pct), Some(30.0));
    assert_eq!(quota.captured_at, Some(200));
}

#[test]
fn a_stale_lower_figure_saved_later_loses_to_the_higher_one() {
    // An idle session re-saves the figure from its last request, days old.
    let quota = merged_quota(vec![
        quota_usage("active", 100, None, Some((33.0, 90_000))),
        quota_usage("idle", 300, None, Some((7.0, 90_000))),
    ]);
    assert_eq!(quota.seven_day.map(|w| w.used_pct), Some(33.0));
}

#[test]
fn a_newer_window_wins_over_an_old_one_with_more_use() {
    let quota = merged_quota(vec![
        quota_usage("before-reset", 300, Some((80.0, 5_000)), None),
        quota_usage("after-reset", 100, Some((3.0, 23_000)), None),
    ]);
    let five_hour = quota.five_hour.unwrap();
    assert_eq!(five_hour.used_pct, 3.0);
    assert_eq!(five_hour.resets_at, Some(23_000));
}

#[test]
fn merge_keeps_rows_that_cannot_be_joined() {
    let report = agents::parse(&fixture("agents/wrong_types.json")).unwrap();
    let snapshot = merge(
        &report.entries,
        &HashMap::new(),
        &HashMap::new(),
        &HashMap::new(),
    );
    assert_eq!(snapshot.sessions.len(), 2);
    assert!(snapshot
        .sessions
        .iter()
        .all(|s| s.status == Status::Unknown));
    assert_eq!(snapshot.quota, None);
}

// -------------------------------------------------------- fixture hygiene

const INVENTED_ID_PREFIX: &str = "00000000-0000-4000-8000-";
const INVENTED_HOME: &str = "/home/dev/";
const INVENTED_NAME_PREFIX: &str = "demo-";

/// Every fixture folder. Each must hold at least one file, so a folder
/// cannot silently drop out of the checks below.
const FIXTURE_FOLDERS: [&str; 5] = ["agents", "demo", "ports", "settings", "statusline"];

/// Fixture folders that hold text other than JSON (`lsof` output). Their
/// files get every check except the JSON ones.
const TEXT_FOLDERS: [&str; 1] = ["ports"];

/// Settings fixtures that are deliberately not plain JSON, to check that
/// `setup` refuses them. They get every check except the JSON parse.
const INVALID_PREFIX: &str = "invalid_";

fn fixture_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            fixture_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Every substring shaped like a UUID (8-4-4-4-12 hex digits).
fn uuid_like(text: &str) -> Vec<&str> {
    const LEN: usize = 36;
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut start = 0;
    while start + LEN <= bytes.len() {
        let window = &bytes[start..start + LEN];
        let shaped = window.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
        if shaped {
            found.push(&text[start..start + LEN]);
            start += LEN;
        } else {
            start += 1;
        }
    }
    found
}

/// Real captures carry session names, directory names and ids from the
/// machine they came from, and git history keeps whatever is committed.
/// Fixtures must therefore be written by hand with invented values.
#[test]
fn fixtures_contain_only_invented_values() {
    let mut files = Vec::new();
    fixture_files(&fixtures(), &mut files);
    assert!(!files.is_empty(), "no fixtures found");
    for folder in FIXTURE_FOLDERS {
        let root = fixtures().join(folder);
        assert!(
            files.iter().any(|f| f.starts_with(&root)),
            "no fixtures checked in {folder}"
        );
    }
    for path in &files {
        let top = path
            .strip_prefix(fixtures())
            .ok()
            .and_then(|p| p.components().next())
            .map(|c| c.as_os_str().to_string_lossy().into_owned());
        assert!(
            top.as_deref().is_some_and(|t| FIXTURE_FOLDERS.contains(&t)),
            "{}: add its folder to FIXTURE_FOLDERS",
            path.display()
        );
    }

    for path in files {
        let shown = path.display();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("/private/var/") && !text.contains("/var/folders/"),
            "{shown}: contains a machine temp path"
        );

        assert!(
            !text.contains("/Users/"),
            "{shown}: contains a macOS home path"
        );
        for (at, _) in text.match_indices("/home/") {
            assert!(
                text[at..].starts_with(INVENTED_HOME),
                "{shown}: home path is not under {INVENTED_HOME}"
            );
        }
        for id in uuid_like(&text) {
            assert!(
                id.starts_with(INVENTED_ID_PREFIX),
                "{shown}: id {id} does not start with {INVENTED_ID_PREFIX}"
            );
        }

        if TEXT_FOLDERS
            .iter()
            .any(|folder| path.starts_with(fixtures().join(folder)))
        {
            assert!(
                path.extension().is_some_and(|e| e == "txt"),
                "{shown}: text fixtures end in .txt"
            );
            continue;
        }

        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with(INVALID_PREFIX) {
            assert!(
                path.starts_with(fixtures().join("settings")),
                "{shown}: only settings fixtures may be invalid"
            );
            assert!(
                serde_json::from_str::<serde_json::Value>(&text).is_err(),
                "{shown}: named invalid but parses"
            );
            continue;
        }
        let value: serde_json::Value =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{shown}: not JSON: {e}"));
        let records: Vec<&serde_json::Value> = match &value {
            serde_json::Value::Array(items) => items.iter().collect(),
            other => vec![other],
        };
        for record in records {
            for key in ["name", "session_name"] {
                if let Some(name) = record.get(key).and_then(|v| v.as_str()) {
                    assert!(
                        name.starts_with(INVENTED_NAME_PREFIX),
                        "{shown}: {key} {name:?} does not start with {INVENTED_NAME_PREFIX}"
                    );
                }
            }
            if let Some(cwd) = record.get("cwd").and_then(|v| v.as_str()) {
                assert!(
                    cwd.starts_with(INVENTED_HOME),
                    "{shown}: cwd {cwd:?} is not under {INVENTED_HOME}"
                );
            }
        }
    }
}

#[test]
fn uuid_detector_finds_ids_inside_longer_text() {
    let text = "path/00000000-0000-4000-8000-000000000001.jsonl and abc";
    assert_eq!(
        uuid_like(text),
        vec!["00000000-0000-4000-8000-000000000001"]
    );
    assert!(uuid_like("no ids here").is_empty());
}

#[test]
fn a_sessions_cpu_adds_up_everything_it_started() {
    use agentradar::merge::attach_local;
    use agentradar::model::ChildProc;

    let report = agents::parse(&fixture("agents/basic.json")).unwrap();
    let info = |cpu: Option<f32>| ProcInfo {
        cpu_pct: cpu,
        mem_bytes: 1,
    };
    let child = |pid: u32| ChildProc {
        pid,
        name: "demo".to_string(),
        mem_bytes: 1,
        started_at: 0,
        command: None,
    };
    // demo-shop-a1 runs as 4101; a test run under it is busy, another
    // program has no figure yet.
    let processes = HashMap::from([
        (4101, info(Some(12.5))),
        (5001, info(Some(380.0))),
        (5002, info(None)),
        (4102, info(None)),
    ]);
    let mut snapshot = merge(
        &report.entries,
        &HashMap::new(),
        &processes,
        &HashMap::new(),
    );
    let children = HashMap::from([(4101, vec![child(5001), child(5002)])]);
    attach_local(
        &mut snapshot,
        &children,
        &processes,
        &HashMap::new(),
        &HashMap::new(),
    );
    let cpu = |name: &str| {
        snapshot
            .sessions
            .iter()
            .find(|s| s.entry.name.as_deref() == Some(name))
            .unwrap()
            .cpu_pct
    };
    assert_eq!(cpu("demo-shop-a1"), Some(392.5));
    assert_eq!(
        cpu("demo-shop-b2"),
        None,
        "its own process has no figure yet"
    );
}
