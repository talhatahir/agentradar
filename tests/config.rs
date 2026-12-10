//! The config file, through the built binary.
//!
//! Every run goes through `common::Sandbox`, whose `XDG_CONFIG_HOME` is a
//! fresh folder, so the real config file is never read.

mod common;

use std::fs;
use std::process::Output;

use common::{fixtures, Sandbox};

/// Write `config` (if any) to the sandbox's config file, then run
/// agentradar on the fixture session list with `args`.
fn run(config: Option<&str>, args: &[&str]) -> Output {
    let sandbox = Sandbox::new("config");
    if let Some(text) = config {
        fs::create_dir_all(sandbox.config_file().parent().unwrap()).unwrap();
        fs::write(sandbox.config_file(), text).unwrap();
    }
    let output = sandbox
        .agentradar()
        .arg("--agents-file")
        .arg(fixtures().join("agents/basic.json"))
        .arg("--status-dir")
        .arg(fixtures().join("demo/status"))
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

const PLACE: &str = "config file ~/.config/agentradar/config.toml";

/// A run that stopped on the config file, with one line naming it.
fn assert_stopped(output: &Output, problem: &str) {
    assert_eq!(output.status.code(), Some(1), "{}", stderr(output));
    assert!(stdout(output).is_empty());
    let text = stderr(output);
    assert_eq!(text.lines().count(), 1, "one line: {text}");
    assert!(
        text.starts_with(&format!("agentradar: {PLACE}: ")),
        "names the file: {text}"
    );
    assert!(text.contains(problem), "{text}");
}

#[test]
fn a_missing_file_is_silent() {
    let output = run(None, &["--once"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stderr(&output).is_empty());
}

#[test]
fn a_valid_file_is_accepted() {
    let text =
        "interval = 30\ntheme = \"nord\"\n\n[panels]\ndetail = true\nquota = false\nports = true\n";
    let output = run(Some(text), &["--once"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("demo-shop-a1"));
}

#[test]
fn bad_syntax_stops_the_program() {
    let output = run(Some("interval = 10\ntheme = \n"), &["--once"]);
    assert_stopped(&output, "not valid TOML (line 2");
}

#[test]
fn a_wrong_type_stops_the_program() {
    assert_stopped(
        &run(Some("theme = 3\n"), &["--json"]),
        "`theme` must be one of \"default\", \"dracula\"",
    );
    assert_stopped(
        &run(Some("[panels]\nquota = \"no\"\n"), &["--once"]),
        "`panels.quota` must be true or false",
    );
}

#[test]
fn an_interval_out_of_range_stops_the_program() {
    assert_stopped(
        &run(Some("interval = 1\n"), &["--once"]),
        "`interval` must be a whole number of seconds from 2 to 3600",
    );
}

#[test]
fn the_demo_reads_the_config_file_too() {
    let sandbox = Sandbox::new("config-demo");
    fs::create_dir_all(sandbox.config_file().parent().unwrap()).unwrap();
    fs::write(sandbox.config_file(), "interval = 99999\n").unwrap();
    let output = sandbox
        .agentradar()
        .args(["--demo", "--once"])
        .output()
        .unwrap();
    sandbox.remove();
    assert_stopped(&output, "from 2 to 3600");
}

#[test]
fn unknown_keys_are_tolerated_and_doctor_names_them() {
    let text = "colour = \"red\"\n[panels]\ngraph = true\n";
    let output = run(Some(text), &["--once"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = run(Some(text), &["doctor"]);
    let report = stdout(&output);
    assert!(output.status.success(), "{report}");
    assert!(
        report.contains("Config file (~/.config/agentradar/config.toml)"),
        "{report}"
    );
    assert!(report.contains("present and valid"), "{report}");
    assert!(
        report.contains("keys this version does not read: colour, panels.graph"),
        "{report}"
    );
}

#[test]
fn doctor_reports_a_missing_and_a_broken_file() {
    let output = run(None, &["doctor"]);
    assert!(output.status.success(), "{}", stdout(&output));
    assert!(stdout(&output).contains("not present; the defaults are used"));

    let output = run(Some("interval = [\n"), &["doctor"]);
    assert_eq!(output.status.code(), Some(1), "a broken file is a problem");
    let report = stdout(&output);
    assert!(report.contains("FAIL  not valid TOML"), "{report}");
}

#[test]
fn a_config_flag_names_another_file_which_must_exist() {
    let sandbox = Sandbox::new("config-flag");
    let other = sandbox.root.join("other.toml");
    fs::write(&other, "theme = 3\n").unwrap();
    let output = sandbox
        .agentradar()
        .args(["--demo", "--once", "--config"])
        .arg(&other)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("other.toml: `theme` must be"),
        "{}",
        stderr(&output)
    );

    let missing = sandbox.root.join("missing.toml");
    let output = sandbox
        .agentradar()
        .args(["--demo", "--once", "--config"])
        .arg(&missing)
        .output()
        .unwrap();
    sandbox.remove();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("missing.toml does not exist"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_theme_flag_takes_known_names_only() {
    let output = run(None, &["--once", "--theme", "kanagawa"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run(None, &["--once", "--theme", "neon"]);
    assert_eq!(output.status.code(), Some(2), "a usage error");
}

#[test]
fn the_status_line_filter_never_reads_the_config_file() {
    use std::io::Write;
    use std::process::Stdio;

    let sandbox = Sandbox::new("config-statusline");
    fs::create_dir_all(sandbox.config_file().parent().unwrap()).unwrap();
    fs::write(sandbox.config_file(), "this is not toml [[[\n").unwrap();
    let payload = common::fixture_bytes("statusline/minimal.json");
    let mut child = sandbox
        .agentradar()
        .arg("statusline")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&payload).unwrap();
    let output = child.wait_with_output().unwrap();
    sandbox.remove();
    assert!(output.status.success());
    assert_eq!(output.stdout, payload, "passed through untouched");
    assert!(output.stderr.is_empty());
}

#[test]
fn ports_switched_off_are_not_read() {
    let saved = fixtures().join("ports/sessions.txt");
    let saved = saved.to_str().expect("a plain path");
    let header = |output: &Output| {
        stdout(output)
            .lines()
            .find(|line| line.starts_with("STATUS") && line.contains("NAME"))
            .unwrap_or_else(|| panic!("no table header:\n{}", stdout(output)))
            .to_string()
    };

    // By default the saved ports list is read. (Its ports are held by the
    // session processes themselves, so the table leaves them out.)
    let json = run(None, &["--json", "--ports-file", saved]);
    assert!(json.status.success(), "{}", stderr(&json));
    assert!(stdout(&json).contains("\"ports_known\": true"));
    assert!(
        stdout(&json).contains("\"port\": 5173"),
        "{}",
        stdout(&json)
    );

    // Switched off, nothing is read: ports stay unknown and no session
    // has any.
    let off = "[panels]\nports = false\n";
    let json = run(Some(off), &["--json", "--ports-file", saved]);
    assert!(json.status.success(), "{}", stderr(&json));
    let text = stdout(&json);
    assert!(text.contains("\"ports_known\": false"), "{text}");
    assert!(!text.contains("\"port\":"), "{text}");
    let table = run(Some(off), &["--once", "--ports-file", saved]);
    assert!(table.status.success(), "{}", stderr(&table));
    assert!(!header(&table).contains("PORTS"), "{}", stdout(&table));
}
