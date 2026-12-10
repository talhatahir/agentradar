//! The built binary, run the way a user would run it, against fixtures.
//!
//! Every run goes through `common::Sandbox`, so the real home, settings and
//! state folders are never touched.

mod common;

use std::process::Output;

use common::{fixtures, Sandbox};

/// Run agentradar with the fixture session list and payload folder.
fn run(list: &str, args: &[&str]) -> Output {
    let sandbox = Sandbox::new("cli");
    let output = sandbox
        .agentradar()
        .arg("--agents-file")
        .arg(fixtures().join(list))
        .arg("--status-dir")
        .arg(fixtures().join("demo/status"))
        .args(args)
        .output()
        .expect("the binary runs");
    sandbox.remove();
    output
}

/// Run agentradar in a sandbox with an environment variable set.
fn run_with(name: &str, value: &str, args: &[&str]) -> Output {
    let sandbox = Sandbox::new("cli-env");
    let output = sandbox
        .agentradar()
        .env(name, value)
        .args(args)
        .output()
        .expect("the binary runs");
    sandbox.remove();
    output
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn once_prints_the_table() {
    let output = run("agents/basic.json", &["--once"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.starts_with("4 sessions: 1 waiting, 1 busy, 2 idle\n"),
        "{text}"
    );
    assert!(text.contains("waiting  demo-shop-b2"), "{text}");
    assert!(text.contains("Demo Large"), "{text}");
}

#[test]
fn json_prints_one_object_per_listed_session() {
    let output = run("agents/basic.json", &["--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    let value: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(value["sessions"].as_array().map(Vec::len), Some(4));
    assert_eq!(
        value["sessions"][0]["name"], "demo-api-nightly",
        "newest first"
    );
    assert_eq!(value["quota"]["seven_day"]["used_pct"], 17.0);
    assert_eq!(text.matches("\"status\":").count(), 4);
}

#[test]
fn once_and_json_cannot_be_combined() {
    let output = run("agents/basic.json", &["--once", "--json"]);
    assert_eq!(output.status.code(), Some(2), "a usage error");
}

#[test]
fn doctor_exits_zero_when_all_is_well() {
    let output = run("agents/basic.json", &["doctor"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert!(stdout(&output).ends_with("No problems found.\n"));
}

#[test]
fn doctor_exits_non_zero_and_names_the_field_on_drift() {
    let output = run("agents/renamed_field.json", &["doctor"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(text.contains("`status`"), "{text}");
    assert!(text.contains("activity"), "{text}");
}

#[test]
fn a_missing_agent_cli_is_reported_plainly() {
    let output = run_with("AGENTRADAR_CLAUDE", "/nonexistent/agent-cli", &["--once"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).is_empty());
    assert!(
        stderr(&output).contains("was not found"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_dashboard_does_not_start_without_an_agent_cli() {
    let output = run_with("AGENTRADAR_CLAUDE", "/nonexistent/agent-cli", &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("was not found"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn an_agent_cli_without_the_command_is_reported_plainly() {
    // `false` stands in for a version too old to know `agents --json`.
    let output = run_with("AGENTRADAR_CLAUDE", "false", &["--json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("may be too old"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_dashboard_refuses_to_start_without_a_terminal() {
    // A test's output is captured, so there is no terminal here.
    let output = run("agents/basic.json", &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("needs a terminal"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn doctor_reports_capture_as_not_set_up_without_failing() {
    let output = run("agents/basic.json", &["doctor"]);
    assert!(output.status.success(), "{}", stdout(&output));
    let text = stdout(&output);
    assert!(
        text.contains("Status line capture (~/.claude/settings.json)"),
        "{text}"
    );
    assert!(text.contains("run `agentradar setup`"), "{text}");
}

#[test]
fn the_new_subcommands_are_listed_in_help() {
    let output = run("agents/basic.json", &["--help"]);
    let text = stdout(&output);
    for word in ["statusline", "setup", "uninstall", "doctor"] {
        assert!(text.contains(word), "{text}");
    }
    assert!(!text.contains("bench"), "hidden commands stay hidden");
}

// ------------------------------------------------------------------ ports

#[test]
fn ports_held_by_the_session_process_itself_are_not_shown() {
    // A saved session list has no process tree, so every port in the saved
    // ports list that belongs to a session is held by the session's own
    // process: the agent's own local port, which the table leaves out.
    let ports = fixtures().join("ports/sessions.txt");
    let output = run(
        "agents/basic.json",
        &["--once", "--ports-file", ports.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(!text.contains("PORTS"), "no column for them: {text}");
    for port in ["5173", "9229", "7000"] {
        assert!(!text.contains(port), "{port}: {text}");
    }
}

#[test]
fn the_ports_column_is_hidden_when_no_session_has_a_port() {
    let ports = fixtures().join("ports/empty.txt");
    let output = run(
        "agents/basic.json",
        &["--once", "--ports-file", ports.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(!stdout(&output).contains("PORTS"), "{}", stdout(&output));

    // A saved session list without a saved ports list reads no ports.
    let output = run("agents/basic.json", &["--once"]);
    assert!(!stdout(&output).contains("PORTS"), "{}", stdout(&output));
}

#[test]
fn json_carries_children_ports_and_orphans() {
    let ports = fixtures().join("ports/sessions.txt");
    let output = run(
        "agents/basic.json",
        &["--json", "--ports-file", ports.to_str().unwrap()],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    let value: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(value["ports_known"], true);
    assert_eq!(value["orphan_ports"], serde_json::json!([]));
    for session in value["sessions"].as_array().unwrap() {
        assert!(session["children"].is_array(), "{session}");
        assert!(session["ports"].is_array(), "{session}");
        assert!(
            session.get("history").is_none(),
            "no history in one-shot output"
        );
    }
    let a1 = &value["sessions"][3];
    assert_eq!(a1["name"], "demo-shop-a1");
    assert_eq!(
        a1["ports"],
        serde_json::json!([
            {"port": 5173, "pid": 4101, "command": "demo-devserver"},
            {"port": 9229, "pid": 4101, "command": "demo-devserver"},
        ])
    );
    assert_eq!(text.matches("\"ports_known\":").count(), 1);
    assert_eq!(text.matches("\"orphan_ports\":").count(), 1);
    assert_eq!(text.matches("\"children\":").count(), 4);

    let output = run("agents/basic.json", &["--json"]);
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["ports_known"], false, "no ports were read");
}

#[test]
fn doctor_counts_ports_without_naming_them() {
    let ports = fixtures().join("ports/sessions.txt");
    let output = run(
        "agents/basic.json",
        &["doctor", "--ports-file", ports.to_str().unwrap()],
    );
    let text = stdout(&output);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("Listening ports (saved copy"), "{text}");
    assert!(text.contains("read: 3 listening ports"), "{text}");
    assert!(
        text.contains("2 belong to sessions (1 of 4 sessions listen on a port)"),
        "{text}"
    );
    assert!(text.contains("0 orphan ports"), "{text}");
    for private in ["5173", "9229", "demo-devserver", "demo-unrelated"] {
        assert!(!text.contains(private), "{private}: {text}");
    }

    let output = run("agents/basic.json", &["doctor"]);
    assert!(
        stdout(&output).contains("not checked: the session list is a saved copy"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn bench_costs_times_the_tree_and_the_ports_read() {
    let ports = fixtures().join("ports/sessions.txt");
    let output = run(
        "agents/basic.json",
        &[
            "bench",
            "costs",
            "--rounds",
            "1",
            "--ports-file",
            ports.to_str().unwrap(),
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("process tree sample:   "), "{text}");
    assert!(text.contains(" processes, mean of 1)"), "{text}");
    assert!(
        text.contains("ports read:            ")
            && text.contains("(3 listeners, mean of 1, 0 failed)"),
        "{text}"
    );
}
