//! Bringing a session's tab to the front in the terminal it runs in:
//! Ghostty, iTerm2, Terminal or WezTerm. A session that runs inside the
//! Claude Desktop app brings that app to the front instead: there is no
//! documented way to open one of its sessions from outside, so the
//! session itself is left for the user to pick.
//!
//! The terminal is found by walking up the session's parent processes to
//! one of those programs. A session is then matched to its tab by the
//! terminal device its process runs on (`/dev/ttys007`), which each of the
//! four reports. No terminal is ever started for this.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use super::subprocess::{self, RunError};
use super::{apple_terminal, ghostty, iterm, wezterm};

/// How long each `osascript`, `ps` or `wezterm` run may take.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// The terminals whose tabs can be brought to the front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminal {
    Ghostty,
    ITerm,
    AppleTerminal,
    WezTerm,
}

impl Terminal {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ghostty => "Ghostty",
            Self::ITerm => "iTerm2",
            Self::AppleTerminal => "Terminal",
            Self::WezTerm => "WezTerm",
        }
    }
}

/// Where a jump went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Jumped {
    /// The session's own tab is in front.
    Tab,
    /// The Claude Desktop app is in front; the session is not picked.
    Desktop,
}

/// Why a jump did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JumpError {
    /// The session's process has no terminal (it runs in the background).
    NoTerminal,
    /// The terminal is not running. It is never started just for this.
    NotRunning(Terminal),
    /// No tab of the terminal runs on the session's device.
    NotFound(Terminal),
    /// macOS did not allow controlling the terminal.
    Denied(Terminal),
    Failed(String),
}

impl fmt::Display for JumpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTerminal => write!(f, "it runs without a terminal"),
            Self::NotRunning(terminal) => write!(f, "{} is not running", terminal.name()),
            Self::NotFound(Terminal::Ghostty) => write!(
                f,
                "no tab runs it in Ghostty, iTerm2, Terminal or WezTerm (another terminal, or tmux?)"
            ),
            Self::NotFound(terminal) => write!(f, "no {} tab runs it", terminal.name()),
            Self::Denied(terminal) => write!(
                f,
                "macOS did not allow controlling {}; allow it in System Settings, Privacy & Security, Automation",
                terminal.name()
            ),
            Self::Failed(reason) => write!(f, "{reason}"),
        }
    }
}

/// Whether `tty` is a terminal device path that may be put into a script
/// or compared: `/dev/ttys` and up to four digits, nothing else.
pub fn valid_tty(tty: &str) -> bool {
    tty.strip_prefix("/dev/ttys")
        .is_some_and(|n| (1..=4).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `/dev/ttys007` from what `ps -o tty=` prints (`ttys007`), or `None` for
/// a process without a terminal (`??`).
pub fn device(ps_tty: &str) -> Option<String> {
    let path = format!("/dev/{}", ps_tty.trim());
    valid_tty(&path).then_some(path)
}

/// The terminal device `pid` runs on.
pub fn tty_of(pid: u32) -> Result<String, JumpError> {
    let pid = pid.to_string();
    let finished = subprocess::run(OsStr::new("/bin/ps"), &["-o", "tty=", "-p", &pid], TIMEOUT)
        .map_err(|e| run_error(e, "ps"))?;
    if !finished.success() {
        return Err(JumpError::Failed("the session's process has ended".into()));
    }
    device(&finished.stdout).ok_or(JumpError::NoTerminal)
}

/// Which terminal a process is, from its name and the path of its program.
/// iTerm2 can run its sessions under a helper (`iTermServer-…`), and
/// WezTerm under its multiplexer, so those count too.
pub fn classify(name: &str, exe: &str) -> Option<Terminal> {
    let file = Path::new(exe)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(name);
    let in_bundle = |bundle: &str| exe.contains(&format!("/{bundle}/Contents/MacOS/"));
    if (in_bundle("Ghostty.app") && file == "ghostty") || (exe.is_empty() && name == "ghostty") {
        Some(Terminal::Ghostty)
    } else if (in_bundle("iTerm.app") && file == "iTerm2") || file.starts_with("iTermServer") {
        Some(Terminal::ITerm)
    } else if in_bundle("Terminal.app") && file == "Terminal" {
        Some(Terminal::AppleTerminal)
    } else if matches!(file, "wezterm-gui" | "wezterm-mux-server") {
        Some(Terminal::WezTerm)
    } else {
        None
    }
}

/// The first terminal among a session's ancestors, given as
/// `(name, program path)` from the session's process upward.
pub fn find(ancestors: &[(String, String)]) -> Option<Terminal> {
    ancestors.iter().find_map(|(name, exe)| classify(name, exe))
}

/// Parse `ps -axo pid=,ppid=,comm=` (on macOS `comm` is the program's full
/// path, which may hold spaces) into process id to `(parent, program)`.
pub fn parse_ps(text: &str) -> HashMap<u32, (u32, String)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.trim_start().splitn(2, char::is_whitespace);
            let pid = fields.next()?.parse().ok()?;
            let rest = fields.next()?.trim_start();
            let mut fields = rest.splitn(2, char::is_whitespace);
            let parent = fields.next()?.parse().ok()?;
            let program = fields.next().unwrap_or("").trim().to_string();
            Some((pid, (parent, program)))
        })
        .collect()
}

/// `pid`'s ancestors, from itself upward, as `(name, program path)`. Safe
/// on a table that holds a loop.
pub fn walk_up(table: &HashMap<u32, (u32, String)>, pid: u32) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut current = pid;
    while seen.insert(current) {
        let Some((parent, program)) = table.get(&current) else {
            break;
        };
        // A login shell shows as `-zsh`.
        let program = program.trim_start_matches('-');
        let name = Path::new(program)
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(program)
            .to_string();
        let exe = if program.starts_with('/') {
            program.to_string()
        } else {
            String::new()
        };
        out.push((name, exe));
        current = *parent;
    }
    out
}

/// The session's ancestors, read with one `ps` run. The process table this
/// program reads elsewhere cannot see some helpers (such as iTerm2's
/// `iTermServer`), so `ps` is asked instead. Empty when it fails.
fn ancestors_of(pid: u32) -> Vec<(String, String)> {
    match subprocess::run(
        OsStr::new("/bin/ps"),
        &["-axo", "pid=,ppid=,comm="],
        TIMEOUT,
    ) {
        Ok(finished) if finished.success() => walk_up(&parse_ps(&finished.stdout), pid),
        _ => Vec::new(),
    }
}

/// The Claude Desktop app among a session's ancestors, as the path of its
/// bundle (`/Applications/Claude.app`), when the session runs inside it.
pub fn desktop_app(ancestors: &[(String, String)]) -> Option<String> {
    ancestors.iter().find_map(|(_, exe)| {
        let (bundle, program) = exe.split_once("/Claude.app/Contents/MacOS/")?;
        let path = format!("{bundle}/Claude.app");
        let plain = path.starts_with('/') && !path.chars().any(char::is_control);
        (program == "Claude" && plain).then_some(path)
    })
}

/// Bring the Claude Desktop app at `path` to the front with macOS `open`.
/// The path is one argument, never read by a shell.
fn open_app(path: &str) -> Result<(), JumpError> {
    let finished = subprocess::run(OsStr::new("/usr/bin/open"), &["-a", path], TIMEOUT)
        .map_err(|e| run_error(e, "open"))?;
    if finished.success() {
        return Ok(());
    }
    let reason = finished
        .stderr
        .lines()
        .last()
        .unwrap_or("open failed")
        .trim();
    Err(JumpError::Failed(reason.chars().take(160).collect()))
}

/// Bring the tab of the process `pid` to the front in its terminal, or
/// the Claude Desktop app it runs in. A terminal that is not one of the
/// four is tried as Ghostty, as before.
pub fn jump(pid: u32) -> Result<Jumped, JumpError> {
    let ancestors = ancestors_of(pid);
    if let Some(app) = desktop_app(&ancestors) {
        return open_app(&app).map(|()| Jumped::Desktop);
    }
    let tty = tty_of(pid)?;
    let terminal = find(&ancestors).unwrap_or(Terminal::Ghostty);
    match terminal {
        Terminal::Ghostty => run_script(terminal, ghostty::script(&tty)),
        Terminal::ITerm => run_script(terminal, iterm::script(&tty)),
        Terminal::AppleTerminal => run_script(terminal, apple_terminal::script(&tty)),
        Terminal::WezTerm => wezterm::jump(&tty),
    }
    .map(|()| Jumped::Tab)
}

/// Run an AppleScript that prints `ok`, `none` or `not running`.
pub fn run_script(terminal: Terminal, script: Option<String>) -> Result<(), JumpError> {
    let script = script.ok_or(JumpError::NoTerminal)?;
    let finished = subprocess::run(OsStr::new("/usr/bin/osascript"), &["-e", &script], TIMEOUT)
        .map_err(|e| run_error(e, terminal.name()))?;
    outcome(
        terminal,
        &finished.stdout,
        &finished.stderr,
        finished.success(),
    )
}

/// Read what `osascript` reported.
pub fn outcome(
    terminal: Terminal,
    stdout: &str,
    stderr: &str,
    success: bool,
) -> Result<(), JumpError> {
    if success {
        return match stdout.trim() {
            "ok" => Ok(()),
            "none" => Err(JumpError::NotFound(terminal)),
            "not running" => Err(JumpError::NotRunning(terminal)),
            other => Err(JumpError::Failed(format!("unexpected answer {other:?}"))),
        };
    }
    // -1743: not authorised to send Apple events.
    if stderr.contains("-1743") || stderr.contains("Not authori") {
        return Err(JumpError::Denied(terminal));
    }
    let reason = stderr.lines().last().unwrap_or("osascript failed").trim();
    Err(JumpError::Failed(reason.chars().take(160).collect()))
}

pub fn run_error(error: RunError, what: &str) -> JumpError {
    match error {
        RunError::NotFound => JumpError::Failed(format!("{what} could not be run")),
        RunError::Spawn(reason) => JumpError::Failed(reason),
        RunError::TimedOut => JumpError::Failed(format!("{what} did not answer in time")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(n, e)| (n.to_string(), e.to_string()))
            .collect()
    }

    #[test]
    fn only_plain_terminal_devices_are_accepted() {
        assert!(valid_tty("/dev/ttys007"));
        assert!(valid_tty("/dev/ttys1"));
        for bad in [
            "/dev/ttys",
            "/dev/ttys00000",
            "/dev/ttys007\" & do shell script \"x",
            "/dev/tty.usb",
            "ttys007",
            "",
        ] {
            assert!(!valid_tty(bad), "{bad:?}");
        }
    }

    #[test]
    fn ps_output_becomes_a_device_path() {
        assert_eq!(device("ttys007\n").as_deref(), Some("/dev/ttys007"));
        assert_eq!(device("??\n"), None, "no terminal");
        assert_eq!(device(""), None);
    }

    #[test]
    fn each_terminal_is_found_above_the_session() {
        let session = ("claude", "/opt/demo/bin/claude");
        let shell = ("zsh", "/bin/zsh");
        let login = ("login", "/usr/bin/login");
        for (terminal, top) in [
            (
                Terminal::Ghostty,
                (
                    "ghostty",
                    "/Applications/Ghostty.app/Contents/MacOS/ghostty",
                ),
            ),
            (
                Terminal::ITerm,
                ("iTerm2", "/Applications/iTerm.app/Contents/MacOS/iTerm2"),
            ),
            (
                Terminal::ITerm,
                (
                    "iTermServer-3.5.0",
                    "/home/dev/Library/Application Support/iTerm2/iTermServer-3.5.0",
                ),
            ),
            (
                Terminal::AppleTerminal,
                (
                    "Terminal",
                    "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
                ),
            ),
            (
                Terminal::WezTerm,
                (
                    "wezterm-gui",
                    "/Applications/WezTerm.app/Contents/MacOS/wezterm-gui",
                ),
            ),
            (Terminal::WezTerm, ("wezterm-mux-server", "")),
        ] {
            let ancestors = chain(&[session, shell, login, top, ("launchd", "/sbin/launchd")]);
            assert_eq!(find(&ancestors), Some(terminal), "{top:?}");
        }
    }

    #[test]
    fn the_nearest_terminal_wins_and_others_are_none() {
        // A session in Terminal started from a shell in Ghostty: the tab is
        // Terminal's.
        let ancestors = chain(&[
            ("zsh", "/bin/zsh"),
            (
                "Terminal",
                "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
            ),
            (
                "ghostty",
                "/Applications/Ghostty.app/Contents/MacOS/ghostty",
            ),
        ]);
        assert_eq!(find(&ancestors), Some(Terminal::AppleTerminal));
        for (name, exe) in [
            ("Terminal", "/opt/demo/bin/Terminal"),
            ("ghostty", "/opt/demo/bin/ghostty"),
            (
                "alacritty",
                "/Applications/Alacritty.app/Contents/MacOS/alacritty",
            ),
            ("tmux", "/opt/homebrew/bin/tmux"),
            ("launchd", "/sbin/launchd"),
        ] {
            assert_eq!(classify(name, exe), None, "{exe}");
        }
        assert_eq!(find(&[]), None);
    }

    #[test]
    fn a_session_inside_claude_desktop_finds_the_app() {
        // The Desktop app starts Claude Code under a helper of its own.
        let ancestors = chain(&[
            (
                "claude",
                "/home/dev/Library/Application Support/Claude/claude-code/9.1.0/demo/claude.app/Contents/MacOS/claude",
            ),
            (
                "disclaimer",
                "/Applications/Claude.app/Contents/Helpers/disclaimer",
            ),
            ("Claude", "/Applications/Claude.app/Contents/MacOS/Claude"),
        ]);
        assert_eq!(
            desktop_app(&ancestors).as_deref(),
            Some("/Applications/Claude.app")
        );
        assert_eq!(find(&ancestors), None, "no terminal");

        // A terminal session is not one, nor is Claude Code's own program.
        let terminal = chain(&[
            ("claude", "/home/dev/.local/bin/claude"),
            ("zsh", ""),
            (
                "ghostty",
                "/Applications/Ghostty.app/Contents/MacOS/ghostty",
            ),
        ]);
        assert_eq!(desktop_app(&terminal), None);
        let helper_only = chain(&[(
            "disclaimer",
            "/Applications/Claude.app/Contents/Helpers/disclaimer",
        )]);
        assert_eq!(desktop_app(&helper_only), None);
        let relative = chain(&[("Claude", "Claude.app/Contents/MacOS/Claude")]);
        assert_eq!(desktop_app(&relative), None);
    }

    #[test]
    fn ps_output_is_walked_up_to_the_terminal() {
        // As `ps -axo pid=,ppid=,comm=` prints it on macOS: right-aligned
        // ids, full paths with spaces, a login shell as `-zsh`.
        let text = "    1     0 /sbin/launchd
  700     1 /Applications/iTerm.app/Contents/MacOS/iTerm2
  701   700 /home/dev/Library/Application Support/iTerm2/iTermServer-3.6.11
  702   701 /usr/bin/login
  703   702 -zsh
  704   703 /home/dev/.local/bin/claude
  800   800 /opt/demo/loop
";
        let table = parse_ps(text);
        assert_eq!(table.len(), 7);
        let ancestors = walk_up(&table, 704);
        let names: Vec<&str> = ancestors.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "claude",
                "zsh",
                "login",
                "iTermServer-3.6.11",
                "iTerm2",
                "launchd"
            ]
        );
        assert_eq!(find(&ancestors), Some(Terminal::ITerm));
        // A loop ends the walk; an unknown pid gives nothing.
        assert_eq!(walk_up(&table, 800).len(), 1);
        assert!(walk_up(&table, 42).is_empty());
        assert!(parse_ps("garbage\n\n  x y z").is_empty());
    }

    #[test]
    fn answers_are_read() {
        let t = Terminal::ITerm;
        assert_eq!(outcome(t, "ok\n", "", true), Ok(()));
        assert_eq!(outcome(t, "none\n", "", true), Err(JumpError::NotFound(t)));
        assert_eq!(
            outcome(t, "not running\n", "", true),
            Err(JumpError::NotRunning(t))
        );
        assert_eq!(
            outcome(
                t,
                "",
                "execution error: Not authorized to send Apple events to iTerm2. (-1743)",
                false
            ),
            Err(JumpError::Denied(t))
        );
        assert!(matches!(
            outcome(t, "", "boom", false),
            Err(JumpError::Failed(_))
        ));
    }

    #[test]
    fn messages_name_the_terminal() {
        assert_eq!(
            JumpError::NotRunning(Terminal::AppleTerminal).to_string(),
            "Terminal is not running"
        );
        assert_eq!(
            JumpError::NotFound(Terminal::WezTerm).to_string(),
            "no WezTerm tab runs it"
        );
        assert!(JumpError::NotFound(Terminal::Ghostty)
            .to_string()
            .contains("Ghostty, iTerm2, Terminal or WezTerm"));
        assert!(JumpError::Denied(Terminal::ITerm)
            .to_string()
            .contains("controlling iTerm2"));
    }

    #[test]
    fn this_test_process_has_a_terminal_or_says_it_has_none() {
        // Under `cargo test` in a terminal there is one; under CI there may
        // not be. Either answer is fine, a panic or a bad path is not.
        match tty_of(std::process::id()) {
            Ok(tty) => assert!(valid_tty(&tty), "{tty}"),
            Err(error) => assert!(
                matches!(error, JumpError::NoTerminal | JumpError::Failed(_)),
                "{error:?}"
            ),
        }
        // Reading this process's ancestors never panics.
        let _ = ancestors_of(std::process::id());
    }
}
