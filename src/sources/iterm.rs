//! iTerm2's part of going to a session's tab: an AppleScript that finds the
//! iTerm2 session on the session's device and selects its window, tab and
//! pane. See [`super::terminal`].

use super::terminal::valid_tty;

/// The script that brings the iTerm2 session on `tty` to the front. Prints
/// `ok`, `none` when no session matches, or `not running`. iTerm2 is named
/// by its bundle id, which stays the same whatever the app is called.
pub fn script(tty: &str) -> Option<String> {
    valid_tty(tty).then(|| {
        format!(
            "if application id \"com.googlecode.iterm2\" is not running then return \"not running\"\n\
             tell application id \"com.googlecode.iterm2\"\n\
             \trepeat with w in windows\n\
             \t\trepeat with t in tabs of w\n\
             \t\t\trepeat with s in sessions of t\n\
             \t\t\t\tif tty of s is \"{tty}\" then\n\
             \t\t\t\t\tselect w\n\
             \t\t\t\t\tselect t\n\
             \t\t\t\t\tselect s\n\
             \t\t\t\t\tactivate\n\
             \t\t\t\t\treturn \"ok\"\n\
             \t\t\t\tend if\n\
             \t\t\tend repeat\n\
             \t\tend repeat\n\
             \tend repeat\n\
             end tell\n\
             return \"none\""
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_names_the_device_and_never_starts_iterm() {
        let text = script("/dev/ttys023").unwrap();
        assert!(text.starts_with(
            "if application id \"com.googlecode.iterm2\" is not running then return \"not running\""
        ));
        assert!(text.contains("if tty of s is \"/dev/ttys023\" then"));
        assert!(text.contains("select s"));
        assert!(text.ends_with("return \"none\""));
        assert_eq!(script("/dev/ttys023\" & quit"), None);
        assert_eq!(script(""), None);
    }
}
