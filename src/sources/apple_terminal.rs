//! macOS Terminal's part of going to a session's tab: an AppleScript that
//! finds the tab on the session's device, selects it and raises its window.
//! See [`super::terminal`].

use super::terminal::valid_tty;

/// The script that brings the Terminal tab on `tty` to the front. Prints
/// `ok`, `none` when no tab matches, or `not running`.
pub fn script(tty: &str) -> Option<String> {
    valid_tty(tty).then(|| {
        format!(
            "if application id \"com.apple.Terminal\" is not running then return \"not running\"\n\
             tell application id \"com.apple.Terminal\"\n\
             \trepeat with w in windows\n\
             \t\trepeat with t in tabs of w\n\
             \t\t\tif tty of t is \"{tty}\" then\n\
             \t\t\t\tset selected of t to true\n\
             \t\t\t\tset index of w to 1\n\
             \t\t\t\tactivate\n\
             \t\t\t\treturn \"ok\"\n\
             \t\t\tend if\n\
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
    fn the_script_names_the_device_and_never_starts_terminal() {
        let text = script("/dev/ttys023").unwrap();
        assert!(text.starts_with(
            "if application id \"com.apple.Terminal\" is not running then return \"not running\""
        ));
        assert!(text.contains("if tty of t is \"/dev/ttys023\" then"));
        assert!(text.contains("set selected of t to true"));
        assert!(text.ends_with("return \"none\""));
        assert_eq!(script("/dev/ttys023\" & quit"), None);
    }
}
