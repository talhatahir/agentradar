//! `agentradar setup` and `uninstall` against hand-written settings files,
//! and the capture section of `doctor`.
//!
//! The binary runs inside `common::Sandbox`; every settings file is copied
//! into the sandbox first, so the fixtures and the real settings file are
//! never written.

mod common;

use std::fs;
use std::io::Write;
use std::ops::Range;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use agentradar::doctor;
use agentradar::setup::{self, Record};
use agentradar::sources::agents::Source;
use common::{fixture_bytes, fixtures, scratch, Sandbox, BIN};

/// A binary path for the wrapper; it does not need to exist.
const DEMO_BIN: &str = "/opt/demo/bin/agentradar";
const OTHER_BIN: &str = "/opt/demo/other/agentradar";

fn run(sandbox: &Sandbox, args: &[&str], input: &[u8]) -> Output {
    let mut child = sandbox
        .agentradar()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn setup_yes(sandbox: &Sandbox, bin: &str) -> Output {
    run(sandbox, &["setup", "--yes", "--binary", bin], b"")
}

fn uninstall_yes(sandbox: &Sandbox) -> Output {
    run(sandbox, &["uninstall", "--yes"], b"")
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn ok(output: &Output) -> String {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}{}",
        text(output),
        String::from_utf8_lossy(&output.stderr)
    );
    text(output)
}

/// A sandbox whose settings file holds `bytes`.
fn with_settings(label: &str, bytes: &[u8]) -> Sandbox {
    let sandbox = Sandbox::new(label);
    fs::write(sandbox.settings(), bytes).unwrap();
    sandbox
}

fn settings_bytes(sandbox: &Sandbox) -> Vec<u8> {
    fs::read(sandbox.settings()).unwrap()
}

fn record(sandbox: &Sandbox) -> Record {
    serde_json::from_str(&fs::read_to_string(sandbox.state().join("setup.json")).unwrap()).unwrap()
}

fn command_of(bytes: &[u8]) -> String {
    let value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    value["statusLine"]["command"].as_str().unwrap().to_string()
}

/// The byte range of the one string literal that is a `"command"` value
/// decoding to `value`. Written independently of the scanner under test.
fn command_literal(text: &str, value: &str) -> Range<usize> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices("\"command\"") {
        let rest = &text[at + "\"command\"".len()..];
        let trimmed = rest.trim_start();
        let Some(after_colon) = trimmed.strip_prefix(':') else {
            continue;
        };
        let literal = after_colon.trim_start();
        let start = text.len() - literal.len();
        if !literal.starts_with('"') {
            continue;
        }
        let bytes = literal.as_bytes();
        let mut i = 1;
        while bytes[i] != b'"' {
            i += if bytes[i] == b'\\' { 2 } else { 1 };
        }
        let range = start..start + i + 1;
        if serde_json::from_str::<String>(&text[range.clone()])
            .ok()
            .as_deref()
            == Some(value)
        {
            found.push(range);
        }
    }
    assert_eq!(found.len(), 1, "{value:?} in {text}");
    found.remove(0)
}

/// Settings fixtures that `setup` wraps, plus variants made at test time.
fn wrap_cases() -> Vec<(String, Vec<u8>)> {
    let mut cases: Vec<(String, Vec<u8>)> = [
        "two_space",
        "four_space",
        "tabs",
        "extra_keys",
        "decoy",
        "escaped_command",
    ]
    .iter()
    .map(|name| {
        (
            name.to_string(),
            fixture_bytes(&format!("settings/{name}.json")),
        )
    })
    .collect();
    let two = String::from_utf8(fixture_bytes("settings/two_space.json")).unwrap();
    cases.push(("crlf".into(), two.replace('\n', "\r\n").into_bytes()));
    cases.push((
        "no_trailing_newline".into(),
        two.trim_end().as_bytes().to_vec(),
    ));
    cases
}

/// Settings fixtures without a top-level `statusLine`.
fn add_cases() -> Vec<(String, Vec<u8>)> {
    let mut cases: Vec<(String, Vec<u8>)> = ["no_status_line", "empty_object", "decoy_only"]
        .iter()
        .map(|name| {
            (
                name.to_string(),
                fixture_bytes(&format!("settings/{name}.json")),
            )
        })
        .collect();
    let plain = String::from_utf8(fixture_bytes("settings/no_status_line.json")).unwrap();
    cases.push(("crlf_add".into(), plain.replace('\n', "\r\n").into_bytes()));
    cases.push((
        "compact".into(),
        br#"{"model":"demo-model-large"}"#.to_vec(),
    ));
    cases.push(("bare_empty".into(), b"{}".to_vec()));
    cases
}

// ------------------------------------------------------------ the edit

#[test]
fn setup_changes_only_the_command_value() {
    for (name, original) in wrap_cases() {
        let sandbox = with_settings(&name, &original);
        let before = String::from_utf8(original.clone()).unwrap();
        let orig = command_of(&original);

        ok(&setup_yes(&sandbox, DEMO_BIN));

        let after = String::from_utf8(settings_bytes(&sandbox)).unwrap();
        let range = command_literal(&before, &orig);
        let expected = format!(
            "{}{}{}",
            &before[..range.start],
            serde_json::to_string(&setup::wrap(DEMO_BIN, &orig)).unwrap(),
            &before[range.end..]
        );
        assert_eq!(after, expected, "{name}");
        assert_eq!(command_of(after.as_bytes()), setup::wrap(DEMO_BIN, &orig));
        sandbox.remove();
    }
}

#[test]
fn setup_adds_one_member_when_there_is_no_status_line() {
    for (name, original) in add_cases() {
        let sandbox = with_settings(&name, &original);
        let before = String::from_utf8(original.clone()).unwrap();
        ok(&setup_yes(&sandbox, DEMO_BIN));
        let after = String::from_utf8(settings_bytes(&sandbox)).unwrap();

        let inserted = record(&sandbox)
            .inserted_text
            .expect("an added member is recorded");
        let at = before.find('{').unwrap() + 1;
        assert_eq!(
            after,
            format!("{}{inserted}{}", &before[..at], &before[at..]),
            "{name}"
        );
        let value: serde_json::Value = serde_json::from_str(&after).unwrap();
        assert_eq!(
            value["statusLine"],
            serde_json::json!({"type": "command", "command": setup::render_command(DEMO_BIN)})
        );
        if before.contains("\r\n") {
            assert!(
                !after.replace("\r\n", "").contains('\n'),
                "{name}: CRLF kept"
            );
        }
        sandbox.remove();
    }
}

#[test]
fn an_added_member_is_laid_out_like_the_file() {
    let sandbox = with_settings("layout", &fixture_bytes("settings/no_status_line.json"));
    ok(&setup_yes(&sandbox, DEMO_BIN));
    let after = String::from_utf8(settings_bytes(&sandbox)).unwrap();
    assert!(
        after.starts_with("{\n  \"statusLine\": {\"type\": \"command\", \"command\": "),
        "{after}"
    );
    assert!(after.contains("'\"},\n  \"model\""), "{after}");
    sandbox.remove();

    let sandbox = with_settings("layout-empty", b"{}\n");
    ok(&setup_yes(&sandbox, DEMO_BIN));
    let after = String::from_utf8(settings_bytes(&sandbox)).unwrap();
    assert_eq!(
        after,
        format!(
            "{{\n  \"statusLine\": {{\"type\": \"command\", \"command\": {}}}\n}}\n",
            serde_json::to_string(&setup::render_command(DEMO_BIN)).unwrap()
        )
    );
    sandbox.remove();
}

#[test]
fn setup_prints_the_change_and_asks_first() {
    let sandbox = with_settings(
        "prompt",
        br#"{
  "statusLine": {"type": "command", "command": "bash ~/.claude/statusline-command.sh"}
}
"#,
    );
    let output = run(
        &sandbox,
        &["setup", "--binary", "/usr/local/bin/agentradar"],
        b"n\n",
    );
    let expected = "\
agentradar will change one setting in ~/.claude/settings.json:

  statusLine.command
  - bash ~/.claude/statusline-command.sh
  + /bin/sh -c '\"$0\" statusline 2>/dev/null || cat' '/usr/local/bin/agentradar' | eval 'bash ~/.claude/statusline-command.sh'

Your status line command runs exactly as before. agentradar saves each update first.
A backup goes to ~/.local/state/agentradar/backup/. Undo with: agentradar uninstall

Apply this change? [y/N] No change made.
";
    assert_eq!(ok(&output), expected);
    sandbox.remove();
}

#[test]
fn only_yes_applies_the_change() {
    let original = fixture_bytes("settings/two_space.json");
    for (answer, applies) in [
        (&b"y\n"[..], true),
        (b"YES\n", true),
        (b"Yes", true),
        (b"n\n", false),
        (b"yep\n", false),
        (b"\n", false),
        (b"", false),
    ] {
        let sandbox = with_settings("answer", &original);
        let output = run(&sandbox, &["setup", "--binary", DEMO_BIN], answer);
        let shown = ok(&output);
        assert_eq!(
            settings_bytes(&sandbox) != original,
            applies,
            "{answer:?}: {shown}"
        );
        if !applies {
            assert!(shown.ends_with("No change made.\n"), "{shown}");
            assert!(!sandbox.state().exists(), "no backup, no record");
        }
        sandbox.remove();
    }
}

#[test]
fn dry_run_writes_nothing_at_all() {
    for (name, original) in wrap_cases().into_iter().chain(add_cases()) {
        let sandbox = with_settings(&name, &original);
        let shown = ok(&run(
            &sandbox,
            &["setup", "--dry-run", "--binary", DEMO_BIN],
            b"y\n",
        ));
        assert!(shown.contains("Dry run: nothing was changed."), "{shown}");
        assert!(!shown.contains("[y/N]"), "a dry run does not ask");
        assert_eq!(settings_bytes(&sandbox), original);
        assert!(!sandbox.state().exists());

        // And the same for uninstall, once set up.
        ok(&setup_yes(&sandbox, DEMO_BIN));
        let installed = settings_bytes(&sandbox);
        let state_before = names_under(&sandbox.state());
        ok(&run(&sandbox, &["uninstall", "--dry-run"], b"y\n"));
        assert_eq!(settings_bytes(&sandbox), installed);
        assert_eq!(names_under(&sandbox.state()), state_before);
        sandbox.remove();
    }
}

fn names_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            out.push(entry.path());
            if entry.path().is_dir() {
                out.extend(names_under(&entry.path()));
            }
        }
    }
    out.sort();
    out
}

// --------------------------------------------------------------- refusals

fn assert_refused(sandbox: &Sandbox, args: &[&str], original: Option<&[u8]>) -> String {
    let output = run(sandbox, args, b"y\n");
    let shown = text(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("Nothing was changed."), "{shown}");
    if let Some(original) = original {
        assert_eq!(fs::read(sandbox.settings()).unwrap(), original);
    }
    assert!(!sandbox.state().join("backup").exists(), "no backup");
    assert!(!sandbox.state().join("setup.json").exists(), "no record");
    shown
}

#[test]
fn files_that_cannot_be_edited_safely_are_refused() {
    let mut cases: Vec<(String, Vec<u8>)> = [
        "invalid_comment",
        "invalid_trailing_comma",
        "duplicate_status_line",
        "duplicate_command",
        "not_command_type",
        "status_line_string",
    ]
    .iter()
    .map(|name| {
        (
            name.to_string(),
            fixture_bytes(&format!("settings/{name}.json")),
        )
    })
    .collect();
    let mut bom = "\u{feff}".as_bytes().to_vec();
    bom.extend(fixture_bytes("settings/two_space.json"));
    cases.push(("bom".into(), bom));
    cases.push(("array".into(), b"[]\n".to_vec()));
    cases.push(("empty_file".into(), Vec::new()));
    cases.push(("not_utf8".into(), b"{\"a\": \"\xff\"}".to_vec()));

    for (name, original) in cases {
        let sandbox = with_settings(&name, &original);
        let shown = assert_refused(&sandbox, &["setup", "--binary", DEMO_BIN], Some(&original));
        assert!(shown.contains("by hand"), "{name}: {shown}");
        sandbox.remove();
    }
}

#[test]
fn a_read_only_file_is_refused_and_not_replaced() {
    let original = fixture_bytes("settings/two_space.json");
    let sandbox = with_settings("readonly", &original);
    fs::set_permissions(sandbox.settings(), fs::Permissions::from_mode(0o444)).unwrap();
    let shown = assert_refused(&sandbox, &["setup", "--binary", DEMO_BIN], Some(&original));
    assert!(shown.contains("not writable"), "{shown}");
    let mode = fs::metadata(sandbox.settings())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o444);
    sandbox.remove();
}

#[test]
fn a_missing_settings_folder_is_refused() {
    let sandbox = Sandbox::new("no-folder");
    let missing = sandbox.root.join("missing-config");
    let output = sandbox
        .agentradar()
        .env("CLAUDE_CONFIG_DIR", &missing)
        .args(["setup", "--yes", "--binary", DEMO_BIN])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output).contains("folder does not exist"),
        "{}",
        text(&output)
    );
    assert!(!missing.exists());
    assert!(!sandbox.state().exists());
    sandbox.remove();
}

// ------------------------------------------------------------ round trips

#[test]
fn setup_then_uninstall_restores_the_file_byte_for_byte() {
    for (name, original) in wrap_cases().into_iter().chain(add_cases()) {
        let sandbox = with_settings(&name, &original);
        ok(&setup_yes(&sandbox, DEMO_BIN));
        assert_ne!(settings_bytes(&sandbox), original, "{name}");
        let shown = ok(&uninstall_yes(&sandbox));
        assert!(shown.contains("Saved payloads remain in"), "{shown}");
        assert_eq!(
            String::from_utf8_lossy(&settings_bytes(&sandbox)),
            String::from_utf8_lossy(&original),
            "{name}"
        );
        assert!(
            !sandbox.state().join("setup.json").exists(),
            "record removed"
        );
        sandbox.remove();
    }
}

#[test]
fn setup_twice_does_not_nest() {
    for (name, original) in [
        ("wrap", fixture_bytes("settings/two_space.json")),
        ("add", fixture_bytes("settings/no_status_line.json")),
    ] {
        let sandbox = with_settings(name, &original);
        ok(&setup_yes(&sandbox, DEMO_BIN));
        let once = settings_bytes(&sandbox);
        let again = ok(&setup_yes(&sandbox, DEMO_BIN));
        assert!(again.contains("already set up"), "{again}");
        assert_eq!(settings_bytes(&sandbox), once);
        assert_eq!(command_of(&once).matches("statusline").count(), 1);
        sandbox.remove();
    }
}

#[test]
fn setup_with_another_binary_updates_the_path_without_nesting() {
    for (name, original) in [
        ("wrap", fixture_bytes("settings/escaped_command.json")),
        ("add", fixture_bytes("settings/no_status_line.json")),
    ] {
        let sandbox = with_settings(name, &original);
        ok(&setup_yes(&sandbox, DEMO_BIN));
        ok(&setup_yes(&sandbox, OTHER_BIN));
        let command = command_of(&settings_bytes(&sandbox));
        let (bin, _) = setup::parse_command(&command).expect("still ours");
        assert_eq!(bin, OTHER_BIN);
        assert!(!command.contains(DEMO_BIN), "{command}");
        assert_eq!(command.matches("statusline").count(), 1);

        ok(&uninstall_yes(&sandbox));
        assert_eq!(settings_bytes(&sandbox), original, "{name}");
        sandbox.remove();
    }
}

#[test]
fn a_hand_edited_original_survives_uninstall() {
    let original = fixture_bytes("settings/two_space.json");
    let sandbox = with_settings("hand-edit", &original);
    ok(&setup_yes(&sandbox, DEMO_BIN));

    let installed = String::from_utf8(settings_bytes(&sandbox)).unwrap();
    let edited = installed.replace(
        &serde_json::to_string(&command_of(installed.as_bytes())).unwrap(),
        &serde_json::to_string(&setup::wrap(DEMO_BIN, "echo edited by hand")).unwrap(),
    );
    fs::write(sandbox.settings(), &edited).unwrap();

    let shown = ok(&uninstall_yes(&sandbox));
    assert!(shown.contains("changed after setup"), "{shown}");
    let after = settings_bytes(&sandbox);
    assert_eq!(command_of(&after), "echo edited by hand");
    let expected = String::from_utf8(original).unwrap().replace(
        "bash /home/dev/.claude/demo-status.sh",
        "echo edited by hand",
    );
    assert_eq!(String::from_utf8(after).unwrap(), expected);
    sandbox.remove();
}

#[test]
fn an_edited_added_member_is_not_removed_blindly() {
    let original = fixture_bytes("settings/no_status_line.json");
    let sandbox = with_settings("edited-add", &original);
    ok(&setup_yes(&sandbox, DEMO_BIN));
    let installed = String::from_utf8(settings_bytes(&sandbox)).unwrap();
    // The user adds a key inside the member agentradar added.
    let edited = installed.replace(
        "{\"type\": \"command\",",
        "{\"type\": \"command\", \"padding\": 1,",
    );
    assert_ne!(edited, installed);
    fs::write(sandbox.settings(), &edited).unwrap();
    let output = uninstall_yes(&sandbox);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("remove the \"statusLine\" member"));
    assert_eq!(settings_bytes(&sandbox), edited.as_bytes());
    sandbox.remove();
}

#[test]
fn uninstall_without_a_record_refuses_to_guess_for_an_added_member() {
    let sandbox = with_settings("no-record", &fixture_bytes("settings/empty_object.json"));
    ok(&setup_yes(&sandbox, DEMO_BIN));
    fs::remove_file(sandbox.state().join("setup.json")).unwrap();
    let installed = settings_bytes(&sandbox);
    let output = uninstall_yes(&sandbox);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(settings_bytes(&sandbox), installed);
    sandbox.remove();
}

#[test]
fn uninstall_does_nothing_where_agentradar_is_not_set_up() {
    for (name, original) in [
        ("foreign", fixture_bytes("settings/two_space.json")),
        ("none", fixture_bytes("settings/no_status_line.json")),
        ("string", fixture_bytes("settings/status_line_string.json")),
        ("static", fixture_bytes("settings/not_command_type.json")),
        ("readonly", fixture_bytes("settings/four_space.json")),
    ] {
        let sandbox = with_settings(name, &original);
        if name == "readonly" {
            fs::set_permissions(sandbox.settings(), fs::Permissions::from_mode(0o444)).unwrap();
        }
        let shown = ok(&uninstall_yes(&sandbox));
        assert!(
            shown.contains("not set up in ~/.claude/settings.json; nothing to do"),
            "{shown}"
        );
        assert_eq!(settings_bytes(&sandbox), original);
        assert!(!sandbox.state().exists());
        sandbox.remove();
    }
    let sandbox = Sandbox::new("uninstall-missing");
    ok(&uninstall_yes(&sandbox));
    assert!(!sandbox.settings().exists());
    sandbox.remove();
}

// ---------------------------------------------------------- files and modes

#[test]
fn a_symlinked_settings_file_is_edited_through_the_link() {
    let original = fixture_bytes("settings/tabs.json");
    let sandbox = Sandbox::new("symlink");
    let real_dir = sandbox.root.join("dotfiles");
    fs::create_dir(&real_dir).unwrap();
    let real = real_dir.join("demo-settings.json");
    fs::write(&real, &original).unwrap();
    symlink(&real, sandbox.settings()).unwrap();

    ok(&setup_yes(&sandbox, DEMO_BIN));
    assert!(fs::symlink_metadata(sandbox.settings())
        .unwrap()
        .file_type()
        .is_symlink());
    assert_ne!(fs::read(&real).unwrap(), original);
    ok(&uninstall_yes(&sandbox));
    assert!(fs::symlink_metadata(sandbox.settings())
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(&real).unwrap(), original);
    sandbox.remove();
}

#[test]
fn permissions_backups_and_the_record() {
    let original = fixture_bytes("settings/four_space.json");
    let sandbox = with_settings("modes", &original);
    fs::set_permissions(sandbox.settings(), fs::Permissions::from_mode(0o640)).unwrap();
    let shown = ok(&setup_yes(&sandbox, DEMO_BIN));
    assert!(shown.contains("Backup: ~/"), "{shown}");

    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&sandbox.settings()), 0o640, "the file keeps its mode");

    let saved = record(&sandbox);
    assert_eq!(saved.action, "wrapped");
    assert_eq!(saved.settings_path, sandbox.settings());
    assert_eq!(
        saved.original_command.as_deref(),
        Some("printf '%s' \"demo\" | cat")
    );
    assert_eq!(
        saved.installed_command,
        command_of(&settings_bytes(&sandbox))
    );
    assert_eq!(saved.inserted_text, None);
    let backup = saved.backup_path.expect("a backup was made");
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert_eq!(mode(&backup), 0o600);
    assert_eq!(mode(backup.parent().unwrap()), 0o700);
    assert_eq!(mode(&sandbox.state().join("setup.json")), 0o600);

    // No temporary file is left next to the settings file.
    let left: Vec<_> = fs::read_dir(&sandbox.config)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left, vec![std::ffi::OsString::from("settings.json")]);
    sandbox.remove();
}

#[test]
fn only_the_ten_newest_backups_are_kept() {
    let original = fixture_bytes("settings/two_space.json");
    let sandbox = with_settings("backups", &original);
    for _ in 0..7 {
        ok(&setup_yes(&sandbox, DEMO_BIN));
        ok(&uninstall_yes(&sandbox));
    }
    let backups = fs::read_dir(sandbox.state().join("backup"))
        .unwrap()
        .count();
    assert_eq!(backups, 10);
    assert_eq!(settings_bytes(&sandbox), original);
    sandbox.remove();
}

#[test]
fn a_missing_settings_file_is_created_privately() {
    let sandbox = Sandbox::new("create");
    let shown = ok(&setup_yes(&sandbox, DEMO_BIN));
    assert!(
        shown.contains("will create ~/.claude/settings.json"),
        "{shown}"
    );
    assert!(!shown.contains("A backup goes to"), "{shown}");
    let mode = fs::metadata(sandbox.settings())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(
        command_of(&settings_bytes(&sandbox)),
        setup::render_command(DEMO_BIN)
    );
    assert!(record(&sandbox).created_file);

    // Uninstall leaves an empty object rather than deleting a settings file.
    ok(&uninstall_yes(&sandbox));
    assert_eq!(settings_bytes(&sandbox), b"{}\n");
    sandbox.remove();
}

#[test]
fn the_settings_file_follows_the_config_folder_variable() {
    let original = fixture_bytes("settings/two_space.json");

    // Unset: the file under the home folder.
    let sandbox = with_settings("home-fallback", &original);
    let output = sandbox
        .agentradar()
        .env_remove("CLAUDE_CONFIG_DIR")
        .args(["setup", "--yes", "--binary", DEMO_BIN])
        .output()
        .unwrap();
    ok(&output);
    assert_ne!(settings_bytes(&sandbox), original);
    sandbox.remove();

    // Set: that folder instead.
    let sandbox = with_settings("config-dir", &original);
    let other = sandbox.root.join("other-config");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("settings.json"), &original).unwrap();
    let output = sandbox
        .agentradar()
        .env("CLAUDE_CONFIG_DIR", &other)
        .args(["setup", "--yes", "--binary", DEMO_BIN])
        .output()
        .unwrap();
    ok(&output);
    assert_eq!(
        settings_bytes(&sandbox),
        original,
        "the home file is untouched"
    );
    assert_ne!(fs::read(other.join("settings.json")).unwrap(), original);
    sandbox.remove();
}

#[test]
fn a_binary_in_a_build_folder_gets_a_warning_but_still_works() {
    let sandbox = with_settings("target", &fixture_bytes("settings/two_space.json"));
    let shown = ok(&setup_yes(
        &sandbox,
        "/home/dev/src/agentradar/target/release/agentradar",
    ));
    assert!(shown.starts_with("warning:"), "{shown}");
    assert!(shown.contains("clean build deletes it"), "{shown}");
    assert!(
        shown.contains("Changed ~/.claude/settings.json."),
        "{shown}"
    );
    sandbox.remove();
}

#[test]
fn setup_writes_exactly_the_documented_wrapper() {
    let sandbox = with_settings("exact", &fixture_bytes("settings/two_space.json"));
    ok(&setup_yes(&sandbox, BIN));
    assert_eq!(
        command_of(&settings_bytes(&sandbox)),
        setup::wrap(BIN, "bash /home/dev/.claude/demo-status.sh")
    );
    sandbox.remove();
}

#[test]
fn without_a_binary_flag_setup_uses_the_running_binary() {
    let sandbox = with_settings("self", &fixture_bytes("settings/two_space.json"));
    ok(&run(&sandbox, &["setup", "--yes"], b""));
    let command = command_of(&settings_bytes(&sandbox));
    let (bin, _) = setup::parse_command(&command).unwrap();
    assert_eq!(Path::new(&bin), fs::canonicalize(BIN).unwrap());
    sandbox.remove();
}

// ------------------------------------------------------------------ doctor

fn settings_with_command(dir: &Path, command: &str) -> PathBuf {
    let path = dir.join("settings.json");
    fs::write(
        &path,
        format!(
            r#"{{"statusLine": {{"type": "command", "command": {}}}}}"#,
            serde_json::to_string(command).unwrap()
        ),
    )
    .unwrap();
    path
}

fn doctor_with(settings: PathBuf, status_dir: PathBuf, binary: Option<PathBuf>) -> doctor::Outcome {
    doctor::run(&doctor::Options {
        agents: Source::File(fixtures().join("agents/basic.json")),
        status_dir: Some(status_dir),
        settings: Some(settings),
        binary,
    })
}

#[test]
fn doctor_names_each_capture_state() {
    let dir = scratch("doctor-states");
    let empty_status = dir.join("status");
    let bin = PathBuf::from(BIN);

    let wrapped = settings_with_command(&dir, &setup::wrap(BIN, "echo demo"));
    let outcome = doctor_with(wrapped.clone(), empty_status.clone(), Some(bin.clone()));
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(
        outcome
            .text
            .contains("ok    set up: agentradar saves each payload"),
        "{}",
        outcome.text
    );
    assert!(
        !outcome.text.contains("different agentradar binary"),
        "{}",
        outcome.text
    );
    assert!(
        outcome.text.contains("no payloads are saved yet"),
        "{}",
        outcome.text
    );

    let outcome = doctor_with(wrapped, empty_status.clone(), Some(dir.join("elsewhere")));
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(outcome
        .text
        .contains("note  the status line runs a different agentradar binary"));

    let render = settings_with_command(&dir, &setup::render_command(BIN));
    let outcome = doctor_with(render, empty_status.clone(), Some(bin.clone()));
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(
        outcome.text.contains("agentradar's own status line"),
        "{}",
        outcome.text
    );

    let foreign = settings_with_command(&dir, "echo demo");
    let outcome = doctor_with(foreign, empty_status.clone(), None);
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(outcome
        .text
        .contains("does not save payloads; run `agentradar setup`"));

    let none = dir.join("none.json");
    fs::write(&none, "{}").unwrap();
    let outcome = doctor_with(none, empty_status.clone(), None);
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(outcome
        .text
        .contains("no status line is set; run `agentradar setup`"));

    let outcome = doctor_with(dir.join("missing.json"), empty_status.clone(), None);
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(outcome.text.contains("the settings file does not exist"));

    // A folder where the file should be cannot be read.
    let outcome = doctor_with(dir.clone(), empty_status.clone(), None);
    assert_eq!(outcome.problems, 0, "{}", outcome.text);
    assert!(
        outcome.text.contains("could not be read"),
        "{}",
        outcome.text
    );

    let invalid = dir.join("invalid.json");
    fs::write(&invalid, "{ // no").unwrap();
    let outcome = doctor_with(invalid, empty_status, None);
    assert!(outcome.text.contains("not valid JSON"), "{}", outcome.text);

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn doctor_fails_when_the_wrapped_binary_is_gone() {
    let dir = scratch("doctor-gone");
    let settings = settings_with_command(
        &dir,
        &setup::wrap("/nonexistent/demo/agentradar", "echo demo"),
    );
    let outcome = doctor_with(settings, dir.join("status"), None);
    assert_eq!(outcome.problems, 1, "{}", outcome.text);
    assert!(outcome
        .text
        .contains("FAIL  the agentradar binary the status line runs no longer exists"));
    assert!(outcome.text.ends_with("1 problem found.\n"));

    let not_executable = dir.join("agentradar");
    fs::write(&not_executable, "").unwrap();
    let settings = settings_with_command(
        &dir,
        &setup::render_command(not_executable.to_str().unwrap()),
    );
    let outcome = doctor_with(settings, dir.join("status"), None);
    assert_eq!(outcome.problems, 1, "{}", outcome.text);
    assert!(outcome.text.contains("not executable"), "{}", outcome.text);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn doctor_reports_payload_age_and_payloads_from_elsewhere() {
    let dir = scratch("doctor-age");
    let status = dir.join("status");
    fs::create_dir(&status).unwrap();
    fs::write(
        status.join("00000000-0000-4000-8000-000000000001.json"),
        fixture_bytes("statusline/full.json"),
    )
    .unwrap();

    // Just after an uninstall: the settings changed after the newest
    // payload, which proves nothing about other capture.
    let foreign = settings_with_command(&dir, "echo demo");
    let outcome = doctor_with(foreign.clone(), status.clone(), None);
    assert!(
        outcome.text.contains("newest saved payload is "),
        "{}",
        outcome.text
    );
    assert!(
        !outcome.text.contains("something other than"),
        "{}",
        outcome.text
    );

    // A payload saved after the settings last changed does.
    fs::File::options()
        .write(true)
        .open(&foreign)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(600))
        .unwrap();
    let outcome = doctor_with(foreign, status.clone(), None);
    assert!(
        outcome
            .text
            .contains("something other than this setting saves them"),
        "{}",
        outcome.text
    );

    let ours = settings_with_command(&dir, &setup::wrap(BIN, "echo demo"));
    let outcome = doctor_with(ours, status, Some(PathBuf::from(BIN)));
    assert!(
        !outcome.text.contains("something other than"),
        "{}",
        outcome.text
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn doctor_counts_sessions_whose_project_overrides_the_status_line() {
    let dir = scratch("doctor-projects");
    let project = |name: &str, file: Option<(&str, &str)>| {
        let path = dir.join(name);
        fs::create_dir_all(path.join(".claude")).unwrap();
        if let Some((file, body)) = file {
            fs::write(path.join(".claude").join(file), body).unwrap();
        }
        path
    };
    let a = project(
        "demo-a",
        Some((
            "settings.json",
            r#"{"statusLine": {"type": "command", "command": "x"}}"#,
        )),
    );
    let b = project(
        "demo-b",
        Some((
            "settings.local.json",
            r#"{"statusLine": {"type": "command", "command": "x"}}"#,
        )),
    );
    let c = project("demo-c", Some(("settings.json", "{ not json")));
    let d = project("demo-d", Some(("settings.json", r#"{"model": "x"}"#)));
    let e = project("demo-e", None);

    let entries: Vec<String> = [&a, &a, &b, &c, &d, &e]
        .iter()
        .enumerate()
        .map(|(i, cwd)| {
            format!(
                r#"{{"pid": {}, "cwd": {}, "kind": "interactive", "startedAt": 1700000000000,
                    "sessionId": "00000000-0000-4000-8000-00000000000{}", "name": "demo-{i}",
                    "status": "idle"}}"#,
                4100 + i,
                serde_json::to_string(&cwd.display().to_string()).unwrap(),
                i + 1
            )
        })
        .collect();
    let list = dir.join("agents.json");
    fs::write(&list, format!("[{}]", entries.join(","))).unwrap();

    let outcome = doctor::run(&doctor::Options {
        agents: Source::File(list),
        status_dir: Some(dir.join("status")),
        settings: Some(dir.join("user-settings.json")),
        binary: None,
    });
    assert!(
        outcome
            .text
            .contains("3 sessions run in projects whose own settings set a status line"),
        "{}",
        outcome.text
    );
    for name in ["demo-a", "demo-b", "demo-c"] {
        assert!(
            !outcome.text.contains(name),
            "never the paths: {}",
            outcome.text
        );
    }
    fs::remove_dir_all(&dir).unwrap();
}
