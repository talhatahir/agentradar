//! Ghostty's part of going to a session's tab: an AppleScript that focuses
//! the Ghostty terminal on the session's device. See [`super::terminal`].

use super::terminal::valid_tty;

/// The script that focuses the Ghostty terminal on `tty`. Prints `ok`,
/// `none` when no terminal matches, or `not running`.
pub fn script(tty: &str) -> Option<String> {
    valid_tty(tty).then(|| {
        format!(
            "if application \"Ghostty\" is not running then return \"not running\"\n\
             tell application \"Ghostty\"\n\
             \tset found to (terminals whose tty is \"{tty}\")\n\
             \tif (count of found) is 0 then return \"none\"\n\
             \tfocus (item 1 of found)\n\
             end tell\n\
             return \"ok\""
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_names_the_device_and_never_starts_ghostty() {
        let text = script("/dev/ttys023").unwrap();
        assert!(text.contains("terminals whose tty is \"/dev/ttys023\""));
        assert!(text.starts_with("if application \"Ghostty\" is not running"));
        assert!(text.contains("focus (item 1 of found)"));
        assert_eq!(script("/dev/ttys023\" & quit"), None);
    }
}
