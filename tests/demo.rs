//! `--demo`: invented data that touches nothing outside the process.
//!
//! Every run goes through `common::Sandbox`.

mod common;

use std::process::Output;

use common::Sandbox;

fn run(args: &[&str]) -> Output {
    let sandbox = Sandbox::new("demo");
    let output = sandbox
        .agentradar()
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

const DEMO_TABLE: &str = "\
7 sessions: 1 waiting, 1 done, 2 busy, 2 idle, 1 other
quota: 5h 35% ⇣31%, resets in 1h 41m · 7d 26% ⇡8%, full in 3d 13h, resets in 5d 17h · read 12s ago
login: Claude Max plan

STATUS   NAME              FOLDER     WORKTREE   BRANCH         MODEL       CONTEXT  TOKENS   MEM   CPU  PORTS
waiting  demo-shop-b2      demo-shop  login-fix  feature/login  Demo Small      31%     62k  280M    0%  -
busy     demo-shop-a1      demo-shop  main       main           Demo Large      12%    121k  312M  412%  5173 9229
idle     demo-api-nightly  demo-api   -          -              -                 -       -  190M    0%  -
idle     demo-docs-c3      demo-docs  -          -              -                 -       -  150M    0%  -
done     demo-web-e5       demo-web   main       fix/header     Demo Large      64%    128k  240M    0%  -
busy     demo-ml-f6        demo-ml    main       experiment     Demo Large      87%    174k  260M  105%  8888
paused   demo-ops-g7       demo-ops   -          -              -                 -       -  120M    2%  -
";

#[test]
fn demo_once_prints_the_expected_table() {
    let output = run(&["--demo", "--once"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), DEMO_TABLE);
}

#[test]
fn demo_json_has_every_new_key_once_per_object() {
    let output = run(&["--demo", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    let value: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");

    // A repeated key would vanish when parsed, so count in the text.
    let sessions = value["sessions"].as_array().unwrap().len();
    assert_eq!(sessions, 7);
    assert_eq!(text.matches("\"children\":").count(), sessions);
    assert_eq!(text.matches("\"ports\":").count(), sessions);
    assert_eq!(text.matches("\"usage\": {").count(), 5);
    assert_eq!(
        text.matches("\"tokens\":").count(),
        5,
        "one per usage, null where unknown"
    );
    assert_eq!(text.matches("\"api_ms\":").count(), 5);
    assert!(!text.contains("spend_per_hour"), "no spend rate any more");
    assert!(!text.contains("cost_usd"), "no cost any more");
    assert!(
        !text.contains("--inspect"),
        "command lines never reach the JSON output"
    );
    assert_eq!(text.matches("\"orphan_ports\":").count(), 1);
    assert_eq!(text.matches("\"ports_known\":").count(), 1);
    assert_eq!(
        text.matches("\"history\":").count(),
        1,
        "only the session with a history carries the key"
    );

    assert_eq!(value["ports_known"], true);
    let orphan = &value["orphan_ports"][0];
    assert_eq!(orphan["port"], 8080);
    assert_eq!(orphan["command"], "python3");
    assert_eq!(orphan["session_name"], "demo-api-old");

    let a1 = &value["sessions"][1];
    assert_eq!(a1["name"], "demo-shop-a1");
    assert_eq!(a1["cwd"], "/home/dev/demo-shop");
    assert_eq!(a1["usage"]["tokens"]["cache_read"], 118_000);
    assert_eq!(a1["usage"]["tokens"]["cache_write"], 1_600);
    assert_eq!(a1["children"][0]["name"], "node");
    assert_eq!(a1["children"].as_array().unwrap().len(), 4);
    assert!(a1["children"][3]["started_at"].is_u64());
    assert!(a1["children"][3].get("command").is_none());
    assert_eq!(a1["ports"][0]["port"], 5173);
    assert_eq!(a1["ports"][0]["command"], "vite");
    // The session's own port is in the full record, though not on screen.
    assert_eq!(a1["ports"][2]["port"], 50101);
    assert_eq!(a1["ports"][2]["pid"], 4101);
    assert_eq!(value["sessions"][0]["name"], "demo-shop-b2");
    assert_eq!(value["sessions"][0]["ports"][0]["port"], 50102);
    assert_eq!(a1["usage"]["thinking"], true);
    assert_eq!(a1["usage"]["fast_mode"], false);
    assert_eq!(a1["usage"]["output_style"], "default");
    let b2 = &value["sessions"][0]["usage"];
    assert_eq!(b2["fast_mode"], true);
    assert_eq!(b2["output_style"], "Explanatory");
    // Not known for the session with only a save time: no keys at all.
    assert!(value["sessions"][3]["usage"].get("thinking").is_none());
    assert_eq!(a1["usage"]["lines_added"], 312);
    assert_eq!(a1["usage"]["lines_removed"], 87);
    assert!(value["sessions"][0]["usage"].get("lines_added").is_none());
    assert!(!text.contains("cargo test"), "no command lines");
    assert_eq!(a1["history"].as_array().unwrap().last().unwrap(), 12.0);
    assert_eq!(
        value["sessions"][0]["usage"]["tokens"],
        serde_json::Value::Null
    );
}

#[test]
fn demo_starts_no_program() {
    // With PATH empty, neither the agent CLI nor `lsof` could be found by
    // name, so success proves neither was looked for.
    for args in [&["--demo", "--once"][..], &["--demo", "--json"][..]] {
        let sandbox = Sandbox::new("demo-no-path");
        let output = sandbox
            .agentradar()
            .env("PATH", "")
            .args(args)
            .output()
            .expect("the binary runs");
        sandbox.remove();
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
    }
    let sandbox = Sandbox::new("demo-no-path-once");
    let output = sandbox
        .agentradar()
        .env("PATH", "")
        .args(["--demo", "--once"])
        .output()
        .unwrap();
    sandbox.remove();
    assert_eq!(stdout(&output), DEMO_TABLE);
}

#[test]
fn demo_writes_nothing() {
    let sandbox = Sandbox::new("demo-writes");
    let output = sandbox
        .agentradar()
        .args(["--demo", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!sandbox.state().exists(), "no state folder was made");
    assert!(
        !sandbox.config_home.join("agentradar").exists(),
        "no config folder was made"
    );
    sandbox.remove();
}

#[test]
fn demo_conflicts_with_the_saved_source_flags() {
    for flag in ["--agents-file", "--ports-file", "--status-dir"] {
        let output = run(&["--demo", "--once", flag, "/home/dev/demo-input"]);
        assert_eq!(output.status.code(), Some(2), "{flag}: a usage error");
        assert!(stderr(&output).contains("cannot be used with"), "{flag}");
    }
}

#[test]
fn demo_does_not_go_with_a_subcommand() {
    let output = run(&["--demo", "doctor"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("--demo works only with"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_demo_dashboard_still_needs_a_terminal() {
    let output = run(&["--demo"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("needs a terminal"),
        "{}",
        stderr(&output)
    );
}
