//! `agentradar statusline`, run the way the agent CLI runs it: through a
//! real shell, with the exact command `setup` writes. Also the clean-up of
//! old payload files.

mod common;

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use agentradar::poller::{Collector, Poller, Schedule};
use agentradar::setup;
use agentradar::sources::agents::Source;
use agentradar::sources::statusline::{self, StatusCache};
use common::{fixture_bytes, scratch, Sandbox, BIN};

const SHOP_A: &str = "00000000-0000-4000-8000-000000000001";

/// Run a command with `input` on its standard input.
fn run_with_input(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the command starts");
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_vec();
    // A command that never reads its input closes the pipe early; that is
    // one of the cases under test, so a write error is fine.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let output = child.wait_with_output().expect("the command finishes");
    writer.join().unwrap();
    output
}

/// The shells to try, skipping any that is not installed.
fn shells() -> Vec<&'static str> {
    let probe = Sandbox::new("probe");
    let found: Vec<&'static str> = ["sh", "bash", "zsh"]
        .into_iter()
        .filter(|shell| {
            let found = probe
                .command(shell)
                .arg("-c")
                .arg("exit 0")
                .output()
                .is_ok_and(|o| o.status.success());
            if !found {
                println!("skipped {shell}: not installed");
            }
            found
        })
        .collect();
    probe.remove();
    found
}

/// Original status line commands of every awkward shape.
fn originals(sandbox: &Sandbox) -> Vec<String> {
    let script = sandbox.root.join("demo status.sh");
    fs::write(
        &script,
        "#!/bin/sh\nprintf 'script saw %s bytes\\n' \"$(wc -c | tr -d ' ')\"\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    vec![
        format!("\"{}\"", script.display()),
        r#"printf '%s|%s\n' "it's" 'say "hi" \ back'"#.to_string(),
        "cat | wc -c | tr -d ' '".to_string(),
        r#"echo ~ "$HOME" $DEMO_VAR"#.to_string(),
        "true && echo second".to_string(),
        "cat > /dev/null; echo failing; exit 3".to_string(),
        r"printf 'one\ntwo\nthree\n'".to_string(),
        "cat > /dev/null".to_string(),
        "echo this one never reads its input".to_string(),
    ]
}

#[test]
fn the_wrapper_changes_nothing_the_status_line_prints() {
    let sandbox = Sandbox::new("shells");
    let payload = fixture_bytes("statusline/full.json");
    let saved = sandbox.status().join(format!("{SHOP_A}.json"));

    for shell in shells() {
        for orig in originals(&sandbox) {
            let alone = run_with_input(
                sandbox
                    .command(shell)
                    .arg("-c")
                    .arg(&orig)
                    .env("DEMO_VAR", "demo value"),
                &payload,
            );
            let wrapped = run_with_input(
                sandbox
                    .command(shell)
                    .arg("-c")
                    .arg(setup::wrap(BIN, &orig))
                    .env("DEMO_VAR", "demo value"),
                &payload,
            );
            assert_eq!(
                String::from_utf8_lossy(&wrapped.stdout),
                String::from_utf8_lossy(&alone.stdout),
                "{shell}: {orig}"
            );
            assert_eq!(wrapped.stdout, alone.stdout, "{shell}: {orig}");
            assert_eq!(
                wrapped.status.code(),
                alone.status.code(),
                "{shell}: {orig}"
            );
            assert_eq!(
                fs::read(&saved).unwrap_or_default(),
                payload,
                "{shell}: {orig}: the payload was saved"
            );
            fs::remove_file(&saved).unwrap();
        }
    }
    sandbox.remove();
}

#[test]
fn the_wrapper_still_works_when_the_binary_is_gone() {
    let sandbox = Sandbox::new("gone");
    let payload = fixture_bytes("statusline/full.json");
    for shell in shells() {
        for orig in originals(&sandbox) {
            let alone = run_with_input(sandbox.command(shell).arg("-c").arg(&orig), &payload);
            let wrapped = run_with_input(
                sandbox
                    .command(shell)
                    .arg("-c")
                    .arg(setup::wrap("/nonexistent/demo/agentradar", &orig)),
                &payload,
            );
            assert_eq!(wrapped.stdout, alone.stdout, "{shell}: {orig}");
            assert_eq!(
                wrapped.status.code(),
                alone.status.code(),
                "{shell}: {orig}"
            );
            assert!(wrapped.stderr.is_empty() || wrapped.stderr == alone.stderr);
        }
    }
    assert!(!sandbox.status().exists(), "nothing was saved");
    sandbox.remove();
}

#[test]
fn the_render_command_prints_a_short_line_through_a_shell() {
    let sandbox = Sandbox::new("render-shell");
    let payload = fixture_bytes("statusline/full.json");
    for shell in shells() {
        let output = run_with_input(
            sandbox
                .command(shell)
                .arg("-c")
                .arg(setup::render_command(BIN)),
            &payload,
        );
        assert!(output.status.success(), "{shell}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "Demo Large · 12% context\n",
            "{shell}"
        );
    }
    let saved = sandbox.status().join(format!("{SHOP_A}.json"));
    assert_eq!(fs::read(saved).unwrap(), payload);
    sandbox.remove();
}

// --------------------------------------------------------- the filter alone

fn statusline(sandbox: &Sandbox, args: &[&str], input: &[u8]) -> Output {
    run_with_input(sandbox.agentradar().arg("statusline").args(args), input)
}

/// Every name in a folder, sorted; empty when the folder is missing.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn a_payload_is_passed_through_and_saved_privately() {
    let sandbox = Sandbox::new("save");
    let payload = fixture_bytes("statusline/full.json");
    let output = statusline(&sandbox, &[], &payload);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, payload);
    assert!(output.stderr.is_empty());

    assert_eq!(names(&sandbox.status()), vec![format!("{SHOP_A}.json")]);
    let file = sandbox.status().join(format!("{SHOP_A}.json"));
    assert_eq!(fs::read(&file).unwrap(), payload);
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&sandbox.status()), 0o700);

    // The reader picks it up, with the file time as the capture time.
    let mut cache = StatusCache::new(sandbox.status());
    cache.refresh();
    assert!(cache.get(SHOP_A).unwrap().captured_at.is_some());
    sandbox.remove();
}

#[test]
fn payloads_that_are_not_worth_saving_are_still_passed_through() {
    let sandbox = Sandbox::new("odd");
    let long = "a".repeat(200);
    let mut inputs: Vec<Vec<u8>> = vec![
        b"not json {".to_vec(),
        Vec::new(),
        b"[1, 2]".to_vec(),
        br#"{"session_id": 12}"#.to_vec(),
    ];
    for id in ["../x", "a/b", "", long.as_str(), "x.y"] {
        inputs.push(format!(r#"{{"session_id": "{id}"}}"#).into_bytes());
    }
    for input in inputs {
        let output = statusline(&sandbox, &[], &input);
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(output.stdout, input);
        assert!(output.stderr.is_empty());
    }
    assert!(names(&sandbox.status()).is_empty());
    assert_eq!(names(&sandbox.state()), Vec::<String>::new());
    assert!(!sandbox.state_home.join("x.json").exists());
    sandbox.remove();
}

#[test]
fn a_one_megabyte_payload_goes_through_byte_for_byte() {
    let sandbox = Sandbox::new("big");
    let filler = "é0".repeat(350_000);
    let payload = format!(r#"{{"session_id": "{SHOP_A}", "filler": "{filler}"}}"#).into_bytes();
    assert!(payload.len() > 1_000_000);
    let output = statusline(&sandbox, &[], &payload);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout == payload);
    let saved = fs::read(sandbox.status().join(format!("{SHOP_A}.json"))).unwrap();
    assert!(saved == payload);
    assert_eq!(names(&sandbox.status()), vec![format!("{SHOP_A}.json")]);
    sandbox.remove();
}

#[test]
fn an_unwritable_folder_costs_the_copy_not_the_status_line() {
    let sandbox = Sandbox::new("unwritable");
    // A file where the folder should be: the folder cannot be made.
    let blocked = sandbox.root.join("blocked");
    fs::write(&blocked, "").unwrap();
    let payload = fixture_bytes("statusline/full.json");
    let output = run_with_input(
        sandbox
            .agentradar()
            .arg("--status-dir")
            .arg(blocked.join("status"))
            .arg("statusline"),
        &payload,
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, payload);
    assert!(output.stderr.is_empty());
    sandbox.remove();
}

#[test]
fn the_status_dir_flag_chooses_where_payloads_go() {
    let sandbox = Sandbox::new("flag");
    let elsewhere = sandbox.root.join("elsewhere");
    let payload = fixture_bytes("statusline/no_quota.json");
    let output = run_with_input(
        sandbox
            .agentradar()
            .arg("statusline")
            .arg("--status-dir")
            .arg(&elsewhere),
        &payload,
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        names(&elsewhere),
        vec!["00000000-0000-4000-8000-000000000002.json".to_string()]
    );
    assert!(!sandbox.status().exists());
    sandbox.remove();
}

#[test]
fn render_prints_one_line_and_saves() {
    let sandbox = Sandbox::new("render");
    let output = statusline(
        &sandbox,
        &["--render"],
        &fixture_bytes("statusline/no_quota.json"),
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Demo Small · 31% context\n"
    );
    assert_eq!(names(&sandbox.status()).len(), 1);

    let bare = statusline(
        &sandbox,
        &["--render"],
        &fixture_bytes("statusline/minimal.json"),
    );
    assert_eq!(String::from_utf8_lossy(&bare.stdout), "\n");
    let junk = statusline(&sandbox, &["--render"], b"junk");
    assert_eq!(String::from_utf8_lossy(&junk.stdout), "\n");
    assert_eq!(junk.status.code(), Some(0));
    sandbox.remove();
}

#[test]
fn a_leftover_temporary_file_is_not_read_as_a_payload() {
    let dir = scratch("leftover");
    // The shape `agentradar statusline` uses for its temporary files.
    fs::write(
        dir.join(format!("{SHOP_A}.4242.123456789.tmp")),
        fixture_bytes("statusline/full.json"),
    )
    .unwrap();
    let mut cache = StatusCache::new(&dir);
    let outcome = cache.refresh();
    assert!(outcome.is_empty());
    assert_eq!(outcome.errors, 0);
    assert!(cache.is_empty());
    fs::remove_dir_all(&dir).unwrap();
}

// ------------------------------------------------------------------- prune

fn age(path: &Path, by: Duration) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - by).unwrap();
}

const HOUR: Duration = Duration::from_secs(3_600);

fn payload_file(dir: &Path, id: &str, old: Duration) -> PathBuf {
    let path = dir.join(format!("{id}.json"));
    fs::write(&path, format!(r#"{{"session_id": "{id}"}}"#)).unwrap();
    age(&path, old);
    path
}

#[test]
fn prune_removes_only_old_files_of_finished_sessions() {
    let dir = scratch("prune");
    let outside = scratch("prune-outside");

    let live_old = payload_file(&dir, "demo-live", 48 * HOUR);
    let gone_old = payload_file(&dir, "demo-gone", 48 * HOUR);
    let gone_fresh = payload_file(&dir, "demo-recent", 2 * HOUR);
    let temp_old = dir.join("demo-gone.1.2.tmp");
    fs::write(&temp_old, "{").unwrap();
    age(&temp_old, 2 * HOUR);
    let temp_fresh = dir.join("demo-gone.3.4.tmp");
    fs::write(&temp_fresh, "{").unwrap();
    age(&temp_fresh, Duration::from_secs(600));

    // A symlink and a subfolder, both old and both left alone.
    let target = payload_file(&outside, "demo-target", 72 * HOUR);
    let link = dir.join("demo-link.json");
    symlink(&target, &link).unwrap();
    let sub = dir.join("demo-sub.json");
    fs::create_dir(&sub).unwrap();
    let inner = payload_file(&sub, "demo-inner", 72 * HOUR);

    let live = HashSet::from(["demo-live".to_string()]);
    let pruned = statusline::prune(&dir, &live, SystemTime::now());
    assert_eq!(pruned.payloads, 1);
    assert_eq!(pruned.temporaries, 1);

    assert!(live_old.exists(), "a live session keeps its payload");
    assert!(!gone_old.exists(), "an old finished one goes");
    assert!(gone_fresh.exists(), "a recent one stays");
    assert!(!temp_old.exists());
    assert!(temp_fresh.exists());
    assert!(link.symlink_metadata().is_ok() && target.exists());
    assert!(sub.is_dir() && inner.exists());

    fs::remove_dir_all(&dir).unwrap();
    fs::remove_dir_all(&outside).unwrap();
}

#[test]
fn prune_always_keeps_the_newest_payload() {
    let dir = scratch("prune-newest");
    let oldest = payload_file(&dir, "demo-a", 72 * HOUR);
    let newest = payload_file(&dir, "demo-b", 30 * HOUR);
    let pruned = statusline::prune(&dir, &HashSet::new(), SystemTime::now());
    assert_eq!(pruned.payloads, 1);
    assert!(!oldest.exists());
    assert!(newest.exists(), "the newest payload carries the quota");

    // Running again changes nothing.
    assert_eq!(
        statusline::prune(&dir, &HashSet::new(), SystemTime::now()),
        statusline::Pruned::default()
    );
    fs::remove_dir_all(&dir).unwrap();
}

fn list_one_session(path: &Path) {
    fs::write(
        path,
        format!(
            r#"[{{"pid": {}, "cwd": "/home/dev/projects/demo-shop", "kind": "interactive",
                 "startedAt": 1700000000000, "sessionId": "demo-live",
                 "name": "demo-shop-1", "status": "idle"}}]"#,
            std::process::id()
        ),
    )
    .unwrap();
}

fn first_update(poller: &Poller) {
    let deadline = Instant::now() + Duration::from_secs(10);
    poller
        .updates
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .expect("the poller sends an update");
}

#[test]
fn the_poller_prunes_only_when_asked() {
    for enabled in [false, true] {
        let dir = scratch("poller-prune");
        let status = dir.join("status");
        fs::create_dir(&status).unwrap();
        let list = dir.join("agents.json");
        list_one_session(&list);
        let old = payload_file(&status, "demo-old", 48 * HOUR);
        let newest = payload_file(&status, "demo-newest", 30 * HOUR);
        let live = payload_file(&status, "demo-live", 48 * HOUR);

        let mut collector = Collector::new(Source::File(list), Some(status.clone()));
        if enabled {
            collector.enable_pruning();
        }
        let poller = Poller::spawn(
            collector,
            Schedule::Fixed {
                every: Duration::from_secs(3_600),
            },
        )
        .unwrap();
        first_update(&poller);
        drop(poller);

        assert_eq!(!old.exists(), enabled, "pruning enabled: {enabled}");
        assert!(newest.exists() && live.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn the_poller_prunes_at_start_after_the_callers_first_read() {
    let dir = scratch("poller-primed");
    let status = dir.join("status");
    fs::create_dir(&status).unwrap();
    let list = dir.join("agents.json");
    list_one_session(&list);
    let old = payload_file(&status, "demo-old", 48 * HOUR);
    payload_file(&status, "demo-newest", 30 * HOUR);

    let mut collector = Collector::new(Source::File(list), Some(status.clone()));
    collector.enable_pruning();
    collector.poll_agents().unwrap();
    let poller = Poller::spawn(
        collector,
        Schedule::Fixed {
            every: Duration::from_secs(3_600),
        },
    )
    .unwrap();
    first_update(&poller);
    drop(poller);
    assert!(!old.exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn once_json_and_doctor_never_delete_payloads() {
    let sandbox = Sandbox::new("no-delete");
    let list = sandbox.root.join("agents.json");
    list_one_session(&list);
    // The default status folder, which is the only one pruning may touch.
    fs::create_dir_all(sandbox.status()).unwrap();
    let old = payload_file(&sandbox.status(), "demo-old", 48 * HOUR);
    payload_file(&sandbox.status(), "demo-newest", 30 * HOUR);
    for args in [&["--once"][..], &["--json"], &["doctor"]] {
        let output = sandbox
            .agentradar()
            .arg("--agents-file")
            .arg(&list)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.code().is_some(), "{args:?}");
        assert!(old.exists(), "{args:?}");
    }
    sandbox.remove();
}
