//! `agentradar statusline`: save each status line payload on its way past.
//!
//! The agent CLI pipes a JSON payload to the user's status line command on
//! every update. `agentradar setup` puts this command in front of the user's
//! own, like `tee`: the payload goes through to standard output untouched,
//! and a copy is saved to `<status dir>/<session id>.json` for the dashboard.
//!
//! The status line must never break because of agentradar, so this path
//! always exits 0, prints nothing on standard error, and does only what it
//! needs: no process table, no agent CLI, no terminal setup.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::format;
use crate::sources::statusline;

/// Whether `id` is safe to use as a file name: 1 to 128 characters, each a
/// letter, digit, `_` or `-`.
pub fn valid_session_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The session id of a payload worth saving, or `None`.
pub fn session_id(payload: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(payload).ok()?;
    let id = value.as_object()?.get("session_id")?.as_str()?;
    valid_session_id(id).then(|| id.to_string())
}

/// A name for the temporary file. It contains `.tmp` and does not end in
/// `.json`, so the reader never picks it up.
fn temp_name(id: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{id}.{}.{nanos}.tmp", std::process::id())
}

/// Save `payload` to `<dir>/<session id>.json`, unchanged, by writing a
/// temporary file and renaming it. Returns the saved path, or `None` when
/// the payload is not one to save.
///
/// The file is not synced to disk: a payload lost to a crash is replaced by
/// the next update a few seconds later, and the rename alone keeps readers
/// from seeing half a file. A fresh write also gives the file a new
/// modification time, which is what the reader uses as the capture time.
pub fn save(dir: &Path, payload: &[u8]) -> io::Result<Option<PathBuf>> {
    let Some(id) = session_id(payload) else {
        return Ok(None);
    };
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let temp = dir.join(temp_name(&id));
    let target = dir.join(format!("{id}.json"));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(payload)?;
        drop(file);
        fs::rename(&temp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map(|()| Some(target))
}

/// The short line `--render` prints: model and context use, such as
/// `Demo Large · 12% context`. Empty when neither is known.
pub fn render_line(payload: &[u8]) -> String {
    let Ok(usage) = std::str::from_utf8(payload)
        .map_err(|_| String::new())
        .and_then(statusline::parse)
    else {
        return String::new();
    };
    let parts: Vec<String> = [
        usage.model.map(|m| format::printable(&m)),
        usage
            .context_pct
            .map(|p| format!("{} context", format::percent(p))),
    ]
    .into_iter()
    .flatten()
    .collect();
    parts.join(" · ")
}

/// Run the filter: read all of `input`, pass it to `output` (or, with
/// `render`, print the short line instead), then save it under `dir`.
/// Every failure is swallowed, including a panic.
pub fn run(dir: Option<&Path>, render: bool, input: &mut dyn Read, output: &mut dyn Write) {
    let mut payload = Vec::new();
    // Whatever arrived before an error is still passed on.
    let _ = input.read_to_end(&mut payload);

    let shown = if render {
        let mut line = render_line(&payload);
        line.push('\n');
        line.into_bytes()
    } else {
        payload.clone()
    };
    // A reader that has gone away (a broken pipe) is not our problem; the
    // payload is still saved.
    let _ = output.write_all(&shown).and_then(|()| output.flush());

    if let Some(dir) = dir {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| save(dir, &payload)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_session_ids_are_accepted() {
        assert!(valid_session_id("00000000-0000-4000-8000-000000000001"));
        assert!(valid_session_id("demo_1"));
        assert!(valid_session_id(&"a".repeat(128)));
        for bad in ["", "../x", "a/b", "a.b", "a b", "é", &"a".repeat(129)] {
            assert!(!valid_session_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn session_id_needs_an_object_with_a_string_id() {
        assert_eq!(
            session_id(br#"{"session_id": "demo-1"}"#).as_deref(),
            Some("demo-1")
        );
        assert_eq!(session_id(br#"{"session_id": 1}"#), None);
        assert_eq!(session_id(br#"["demo-1"]"#), None);
        assert_eq!(session_id(b"not json"), None);
        assert_eq!(session_id(b""), None);
    }

    #[test]
    fn temp_names_are_never_read_as_payloads() {
        let name = temp_name("demo-1");
        assert!(name.contains(".tmp"));
        assert!(!name.ends_with(".json"));
    }

    #[test]
    fn render_line_shows_what_is_known() {
        assert_eq!(
            render_line(
                br#"{"model": {"display_name": "Demo Large"},
                     "context_window": {"used_percentage": 12}}"#
            ),
            "Demo Large · 12% context"
        );
        assert_eq!(
            render_line(br#"{"model": {"display_name": "Demo Small"}}"#),
            "Demo Small"
        );
        assert_eq!(
            render_line(br#"{"context_window": {"used_percentage": 40.4}}"#),
            "40% context"
        );
        assert_eq!(render_line(b"{}"), "");
        assert_eq!(render_line(b"garbage"), "");
    }

    #[test]
    fn a_failing_writer_still_saves() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        let dir = std::env::temp_dir().join(format!(
            "agentradar-capture-unit-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let payload = br#"{"session_id": "demo-1"}"#;
        run(Some(&dir), false, &mut &payload[..], &mut Broken);
        assert_eq!(fs::read(dir.join("demo-1.json")).unwrap(), payload);
        fs::remove_dir_all(&dir).unwrap();
    }
}
