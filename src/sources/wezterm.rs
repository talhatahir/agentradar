//! WezTerm's part of going to a session's tab, through its command line:
//! `wezterm cli list --format json` names each pane's terminal device, and
//! `wezterm cli activate-pane` brings one forward. `--no-auto-start` keeps
//! the command from starting WezTerm when it is not running. See
//! [`super::terminal`].

use std::ffi::OsStr;

use serde_json::Value;

use super::subprocess::{self, Finished, RunError};
use super::terminal::{run_error, run_script, valid_tty, JumpError, Terminal, TIMEOUT};

/// Where `wezterm` is looked for: on `PATH`, then inside the app.
const BINARIES: [&str; 2] = [
    "wezterm",
    "/Applications/WezTerm.app/Contents/MacOS/wezterm",
];

/// The pane on `tty` in what `wezterm cli list --format json` printed, as
/// `(pane id, tab id)`. `None` when no pane matches or the text is not
/// such a list.
pub fn pane_on(list: &str, tty: &str) -> Option<(u64, Option<u64>)> {
    if !valid_tty(tty) {
        return None;
    }
    let value: Value = serde_json::from_str(list).ok()?;
    value.as_array()?.iter().find_map(|pane| {
        (pane.get("tty_name")?.as_str()? == tty).then(|| {
            Some((
                pane.get("pane_id")?.as_u64()?,
                pane.get("tab_id").and_then(Value::as_u64),
            ))
        })?
    })
}

/// Run `wezterm cli --no-auto-start …` with the first binary that exists.
fn cli(args: &[&str]) -> Result<Finished, JumpError> {
    let mut full = vec!["cli", "--no-auto-start"];
    full.extend_from_slice(args);
    for binary in BINARIES {
        match subprocess::run(OsStr::new(binary), &full, TIMEOUT) {
            Err(RunError::NotFound) => continue,
            other => return other.map_err(|e| run_error(e, "wezterm")),
        }
    }
    Err(JumpError::Failed(
        "the wezterm command was not found".into(),
    ))
}

/// Bring the WezTerm pane on `tty` to the front.
pub fn jump(tty: &str) -> Result<(), JumpError> {
    let listed = cli(&["list", "--format", "json"])?;
    if !listed.success() {
        // With --no-auto-start, a WezTerm that is not running makes the
        // list fail.
        return Err(JumpError::NotRunning(Terminal::WezTerm));
    }
    let (pane, tab) = pane_on(&listed.stdout, tty).ok_or(JumpError::NotFound(Terminal::WezTerm))?;
    if let Some(tab) = tab {
        // Best effort: activating the pane below matters, this only helps
        // older versions show the right tab.
        let _ = cli(&["activate-tab", "--tab-id", &tab.to_string()]);
    }
    let activated = cli(&["activate-pane", "--pane-id", &pane.to_string()])?;
    if !activated.success() {
        let reason = activated.stderr.lines().last().unwrap_or("").trim();
        return Err(JumpError::Failed(format!(
            "WezTerm did not switch: {}",
            reason.chars().take(120).collect::<String>()
        )));
    }
    // Bring the app itself forward; a refusal here still leaves the right
    // tab chosen inside WezTerm.
    let raise =
        "if application id \"com.github.wez.wezterm\" is not running then return \"not running\"\n\
                 tell application id \"com.github.wez.wezterm\" to activate\n\
                 return \"ok\""
            .to_string();
    run_script(Terminal::WezTerm, Some(raise))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"[
        {"window_id": 0, "tab_id": 0, "pane_id": 0, "workspace": "default",
         "title": "zsh", "cwd": "file:///home/dev/demo-shop", "tty_name": "/dev/ttys003"},
        {"window_id": 0, "tab_id": 1, "pane_id": 4, "workspace": "default",
         "title": "claude", "cwd": "file:///home/dev/demo-api", "tty_name": "/dev/ttys011"},
        {"window_id": 1, "tab_id": 2, "pane_id": 5, "title": "ssh", "tty_name": null}
    ]"#;

    #[test]
    fn the_pane_is_picked_by_its_device() {
        assert_eq!(pane_on(LIST, "/dev/ttys011"), Some((4, Some(1))));
        assert_eq!(pane_on(LIST, "/dev/ttys003"), Some((0, Some(0))));
        assert_eq!(pane_on(LIST, "/dev/ttys999"), None);
    }

    #[test]
    fn anything_unreadable_is_no_pane() {
        for list in [
            "",
            "not json",
            "{}",
            "[1, 2]",
            r#"[{"tty_name": "/dev/ttys011"}]"#,
        ] {
            assert_eq!(pane_on(list, "/dev/ttys011"), None, "{list:?}");
        }
        assert_eq!(pane_on(LIST, "/dev/ttys011\" x"), None, "bad device");
        // No tab id is fine; the pane is what matters.
        assert_eq!(
            pane_on(
                r#"[{"pane_id": 7, "tty_name": "/dev/ttys012"}]"#,
                "/dev/ttys012"
            ),
            Some((7, None))
        );
    }
}
