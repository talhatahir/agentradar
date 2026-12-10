//! The optional config file, `$XDG_CONFIG_HOME/agentradar/config.toml` or
//! `~/.config/agentradar/config.toml`.
//!
//! ```toml
//! interval = 10          # seconds, 2 to 3600
//! theme = "default"      # or dracula, gruvbox, nord, vice, kanagawa,
//!                        # ayu, phosphor, terminal
//!
//! [panels]
//! detail = true
//! quota = true
//! ports = true
//! ```
//!
//! Every key is optional. Command-line flags win over the file, and the
//! file over the defaults. A missing file is normal. A file that cannot be
//! read as above is an error, but keys this version does not know are
//! tolerated (and named by `doctor`), so a file written for a newer
//! version still works.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

/// Seconds between reads of the session list, unless set otherwise.
pub const DEFAULT_INTERVAL: u64 = 10;
/// The intervals allowed, in seconds, by the flag and the file alike.
pub const INTERVAL_RANGE: RangeInclusive<u64> = 2..=3600;

/// How the dashboard is coloured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Theme {
    /// Near-black, with red accents.
    #[default]
    Standard,
    Dracula,
    /// Monokai's colours under the gruvbox name: warm near-black with
    /// orange, lime and hot pink.
    Gruvbox,
    Nord,
    /// A Vice City sunset: near-black plum, coral pink and a warm
    /// yellow-to-magenta ramp.
    Vice,
    /// Kanagawa: dark ink-blue with muted wave blue and old gold.
    Kanagawa,
    /// Ayu Dark: very dark navy with bright orange and yellow.
    Ayu,
    /// An old green-screen monitor: green on black.
    Phosphor,
    /// Only the terminal's own named colours, so it follows the terminal's
    /// theme.
    Terminal,
}

impl Theme {
    /// Every theme, in the order the picker lists them.
    pub const ALL: [Theme; 9] = [
        Self::Standard,
        Self::Dracula,
        Self::Gruvbox,
        Self::Nord,
        Self::Vice,
        Self::Kanagawa,
        Self::Ayu,
        Self::Phosphor,
        Self::Terminal,
    ];

    pub const NAMES: [&'static str; 9] = [
        "default", "dracula", "gruvbox", "nord", "vice", "kanagawa", "ayu", "phosphor", "terminal",
    ];

    pub fn parse(name: &str) -> Option<Self> {
        let index = Self::NAMES.iter().position(|n| *n == name)?;
        Some(Self::ALL[index])
    }

    pub fn name(self) -> &'static str {
        let index = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::NAMES[index]
    }

    /// Where this theme sits in [`Theme::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }
}

impl fmt::Display for Theme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Which dashboard panels are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panels {
    pub detail: bool,
    pub quota: bool,
    pub ports: bool,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            detail: true,
            quota: true,
            ports: true,
        }
    }
}

/// What the dashboard runs with, once flags, file and defaults are
/// combined. Worked out once, in `main`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Seconds between reads of the session list.
    pub interval: u64,
    pub theme: Theme,
    pub panels: Panels,
    /// Ring the terminal bell when a session is done or starts waiting.
    pub bell: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval: DEFAULT_INTERVAL,
            theme: Theme::default(),
            panels: Panels::default(),
            bell: true,
        }
    }
}

/// What the file says. `None` is a key the file does not set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileConfig {
    pub interval: Option<u64>,
    pub theme: Option<Theme>,
    pub detail: Option<bool>,
    pub quota: Option<bool>,
    pub ports: Option<bool>,
    pub bell: Option<bool>,
    /// Keys this version does not read, such as `colour` or
    /// `panels.graph`, sorted.
    pub unknown_keys: Vec<String>,
    /// A `theme` name this version does not know, such as one renamed
    /// since; the default theme is used instead.
    pub unknown_theme: Option<String>,
}

/// Whether `COLORTERM` says the terminal shows 24-bit colour.
pub fn truecolor(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| v == "truecolor" || v == "24bit")
}

/// Whether the `NO_COLOR` environment variable, given as `value`, asks for
/// no colour: set and not empty (<https://no-color.org>).
pub fn no_color(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

/// Where the config file is: under `xdg_config_home` when it is set and
/// not empty, else under `home`. `None` when neither is set.
pub fn path(xdg_config_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let base = match xdg_config_home.filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(home.filter(|v| !v.is_empty())?).join(".config"),
    };
    Some(base.join("agentradar").join("config.toml"))
}

/// Read the file at `path`. A missing file is `Ok(None)`. The error is one
/// line saying what is wrong, without the path.
pub fn load(path: &Path) -> Result<Option<FileConfig>, String> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("could not be read: {}", error.kind())),
    }
}

/// Parse the text of a config file. The error is one line.
pub fn parse(text: &str) -> Result<FileConfig, String> {
    let table: Table = text.parse().map_err(|error: toml::de::Error| {
        let line = error
            .span()
            .map(|span| text[..span.start.min(text.len())].matches('\n').count() + 1);
        let message = one_line(error.message());
        match line {
            Some(line) => format!("not valid TOML (line {line}: {message})"),
            None => format!("not valid TOML ({message})"),
        }
    })?;

    let mut config = FileConfig::default();
    for (key, value) in &table {
        match key.as_str() {
            "interval" => {
                let seconds = value
                    .as_integer()
                    .and_then(|n| u64::try_from(n).ok())
                    .filter(|n| INTERVAL_RANGE.contains(n))
                    .ok_or_else(|| {
                        format!(
                            "`interval` must be a whole number of seconds from {} to {}",
                            INTERVAL_RANGE.start(),
                            INTERVAL_RANGE.end()
                        )
                    })?;
                config.interval = Some(seconds);
            }
            "theme" => {
                let name = value.as_str().ok_or_else(|| {
                    format!("`theme` must be one of \"{}\"", Theme::NAMES.join("\", \""))
                })?;
                // A name from another version is not worth refusing to
                // start over: the default is used, and the dashboard says so.
                match Theme::parse(name) {
                    Some(theme) => config.theme = Some(theme),
                    None => config.unknown_theme = Some(name.to_string()),
                }
            }
            "bell" => {
                let on = value
                    .as_bool()
                    .ok_or_else(|| "`bell` must be true or false".to_string())?;
                config.bell = Some(on);
            }
            "panels" => {
                let Value::Table(panels) = value else {
                    return Err("`panels` must be a table, written `[panels]`".to_string());
                };
                for (name, value) in panels {
                    let slot = match name.as_str() {
                        "detail" => &mut config.detail,
                        "quota" => &mut config.quota,
                        "ports" => &mut config.ports,
                        _ => {
                            config.unknown_keys.push(format!("panels.{name}"));
                            continue;
                        }
                    };
                    let on = value
                        .as_bool()
                        .ok_or_else(|| format!("`panels.{name}` must be true or false"))?;
                    *slot = Some(on);
                }
            }
            _ => config.unknown_keys.push(key.clone()),
        }
    }
    config.unknown_keys.sort();
    Ok(config)
}

/// Set `theme` in the config file at `path`; see [`save_key`].
pub fn save_theme(path: &Path, theme: Theme) -> Result<(), String> {
    save_key(path, "theme", &format!("\"{}\"", theme.name()))
}

/// Set `bell` in the config file at `path`; see [`save_key`].
pub fn save_bell(path: &Path, on: bool) -> Result<(), String> {
    save_key(path, "bell", if on { "true" } else { "false" })
}

/// Set the top-level `key` in the config file at `path` to `value`, written
/// as TOML, keeping every other line as it is. The top-level `key = …`
/// line (one before any `[section]`) is replaced, or added at the top when
/// there is none; a missing file or folder is created. The new file
/// replaces the old one in one step.
fn save_key(path: &Path, key: &str, value: &str) -> Result<(), String> {
    let old = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(one_line(&error.to_string())),
    };
    let text = with_key(&old, key, value);
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(folder).map_err(|e| one_line(&e.to_string()))?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, text).map_err(|e| one_line(&e.to_string()))?;
    fs::rename(&temporary, path).map_err(|e| {
        let _ = fs::remove_file(&temporary);
        one_line(&e.to_string())
    })
}

/// `text` with its top-level `theme` line set to `theme`.
pub fn with_theme(text: &str, theme: Theme) -> String {
    with_key(text, "theme", &format!("\"{}\"", theme.name()))
}

/// `text` with its top-level `key` line set to `value`.
fn with_key(text: &str, key: &str, value: &str) -> String {
    let wanted = format!("{key} = {value}");
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let is_key = |line: &str| {
        line.trim_start()
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    };
    let top_level = lines
        .iter()
        .position(|line| line.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    match lines[..top_level].iter().position(|line| is_key(line)) {
        Some(at) => lines[at] = wanted,
        None => lines.insert(0, wanted),
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Combine flags, file and defaults: a flag wins over the file, the file
/// over the default.
pub fn resolve(file: Option<&FileConfig>, interval: Option<u64>, theme: Option<Theme>) -> Settings {
    let defaults = Settings::default();
    let file = file.cloned().unwrap_or_default();
    Settings {
        interval: interval.or(file.interval).unwrap_or(defaults.interval),
        theme: theme.or(file.theme).unwrap_or(defaults.theme),
        panels: Panels {
            detail: file.detail.unwrap_or(defaults.panels.detail),
            quota: file.quota.unwrap_or(defaults.panels.quota),
            ports: file.ports.unwrap_or(defaults.panels.ports),
        },
        bell: file.bell.unwrap_or(defaults.bell),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_follows_xdg_then_home() {
        assert_eq!(
            path(
                Some(OsStr::new("/home/dev/.cfg")),
                Some(OsStr::new("/home/dev"))
            ),
            Some(PathBuf::from("/home/dev/.cfg/agentradar/config.toml"))
        );
        assert_eq!(
            path(Some(OsStr::new("")), Some(OsStr::new("/home/dev"))),
            Some(PathBuf::from("/home/dev/.config/agentradar/config.toml"))
        );
        assert_eq!(path(None, None), None);
    }

    #[test]
    fn every_key_is_read() {
        let config = parse(
            "interval = 30\ntheme = \"nord\"\nbell = false\n\n[panels]\ndetail = false\nquota = true\nports = false\n",
        )
        .unwrap();
        assert_eq!(
            config,
            FileConfig {
                interval: Some(30),
                theme: Some(Theme::Nord),
                detail: Some(false),
                quota: Some(true),
                ports: Some(false),
                bell: Some(false),
                unknown_keys: vec![],
                unknown_theme: None,
            }
        );
    }

    #[test]
    fn an_empty_file_sets_nothing() {
        assert_eq!(parse("").unwrap(), FileConfig::default());
        assert_eq!(parse("# only a comment\n").unwrap(), FileConfig::default());
        assert_eq!(
            resolve(Some(&FileConfig::default()), None, None),
            Settings::default()
        );
    }

    #[test]
    fn bad_syntax_names_the_line() {
        let error = parse("interval = 10\ntheme = \n").unwrap_err();
        assert!(error.starts_with("not valid TOML (line 2"), "{error}");
        assert!(!error.contains('\n'), "one line: {error}");
    }

    #[test]
    fn wrong_types_and_ranges_are_errors() {
        for (text, wanted) in [
            ("interval = \"10\"", "`interval` must be a whole number"),
            ("interval = 1", "from 2 to 3600"),
            ("interval = 3601", "from 2 to 3600"),
            ("interval = -5", "from 2 to 3600"),
            ("interval = 2.5", "`interval` must be"),
            (
                "theme = 1",
                "`theme` must be one of \"default\", \"dracula\"",
            ),
            ("panels = true", "`panels` must be a table"),
            (
                "[panels]\nports = \"yes\"",
                "`panels.ports` must be true or false",
            ),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(wanted), "{text:?}: {error}");
        }
        assert_eq!(parse("interval = 2").unwrap().interval, Some(2));
        assert_eq!(parse("interval = 3600").unwrap().interval, Some(3600));
    }

    #[test]
    fn unknown_keys_are_tolerated_and_named() {
        let config =
            parse("colour = \"red\"\ninterval = 5\n[panels]\ngraph = true\n[extra]\na = 1\n")
                .unwrap();
        assert_eq!(config.interval, Some(5));
        assert_eq!(config.unknown_keys, vec!["colour", "extra", "panels.graph"]);
    }

    #[test]
    fn flags_win_over_the_file_which_wins_over_defaults() {
        let file = parse("interval = 30\ntheme = \"nord\"\n[panels]\nquota = false\n").unwrap();
        let from_file = resolve(Some(&file), None, None);
        assert_eq!(from_file.interval, 30);
        assert_eq!(from_file.theme, Theme::Nord);
        assert_eq!(
            from_file.panels,
            Panels {
                detail: true,
                quota: false,
                ports: true
            }
        );

        let from_flags = resolve(Some(&file), Some(5), Some(Theme::Terminal));
        assert_eq!(from_flags.interval, 5);
        assert_eq!(from_flags.theme, Theme::Terminal);

        let defaults = resolve(None, None, None);
        assert_eq!(defaults, Settings::default());
        assert_eq!(defaults.interval, DEFAULT_INTERVAL);
    }

    #[test]
    fn no_color_needs_a_value_that_is_not_empty() {
        assert!(!no_color(None));
        assert!(!no_color(Some(OsStr::new(""))));
        assert!(no_color(Some(OsStr::new("1"))));
        assert!(no_color(Some(OsStr::new("0"))), "any value counts");
    }

    #[test]
    fn a_missing_file_is_not_an_error() {
        let missing = std::env::temp_dir().join("agentradar-no-such-folder/config.toml");
        assert_eq!(load(&missing), Ok(None));
    }

    #[test]
    fn every_theme_name_parses_and_default_is_the_default() {
        for (theme, name) in Theme::ALL.iter().zip(Theme::NAMES) {
            assert_eq!(Theme::parse(name), Some(*theme));
            assert_eq!(theme.name(), name);
            assert_eq!(Theme::ALL[theme.index()], *theme);
        }
        assert_eq!(Theme::parse("Gruvbox"), None);
        assert_eq!(Settings::default().theme, Theme::Standard);
    }

    #[test]
    fn the_newer_themes_parse_round_trip_and_sit_before_terminal() {
        assert_eq!(Theme::parse("vice"), Some(Theme::Vice));
        assert_eq!(Theme::Vice.name(), "vice");
        assert_eq!(Theme::Vice.to_string(), "vice");
        assert_eq!(Theme::ALL[Theme::Nord.index() + 1], Theme::Vice);
        assert_eq!(Theme::ALL[Theme::Vice.index() + 1], Theme::Kanagawa);
        assert_eq!(Theme::ALL[Theme::Phosphor.index() + 1], Theme::Terminal);
        assert_eq!(Theme::parse("phosphor"), Some(Theme::Phosphor));
        assert_eq!(Theme::Kanagawa.to_string(), "kanagawa");
        assert_eq!(Theme::parse("monokai"), None, "it is gruvbox now");
        assert_eq!(Theme::parse("tokyo-night"), None, "removed");
        assert_eq!(
            with_theme("theme = \"vice\"\n", Theme::Kanagawa),
            "theme = \"kanagawa\"\n"
        );
        let file = parse("theme = \"vice\"\n").unwrap();
        assert_eq!(file.theme, Some(Theme::Vice));
        assert_eq!(
            with_theme("theme = \"nord\"\n", Theme::Vice),
            "theme = \"vice\"\n"
        );
        let error = parse("theme = 1").unwrap_err();
        assert!(
            error.contains("\"nord\", \"vice\", \"kanagawa\""),
            "{error}"
        );
    }

    #[test]
    fn the_theme_line_is_replaced_and_everything_else_kept() {
        let text = "# my settings\ninterval = 30\ntheme = \"terminal\"  # old\n\n[panels]\ndetail = false\n";
        assert_eq!(
            with_theme(text, Theme::Nord),
            "# my settings\ninterval = 30\ntheme = \"nord\"\n\n[panels]\ndetail = false\n"
        );
        assert_eq!(with_theme("", Theme::Standard), "theme = \"default\"\n");
        // A `theme` key inside a section is not the top-level one.
        assert_eq!(
            with_theme("interval = 5\n[panels]\ntheme = 1\n", Theme::Dracula),
            "theme = \"dracula\"\ninterval = 5\n[panels]\ntheme = 1\n"
        );
        // The bell is saved the same way, and read back.
        assert_eq!(
            with_key("theme = \"nord\"\n", "bell", "false"),
            "bell = false\ntheme = \"nord\"\n"
        );
        assert_eq!(
            with_key("bell = false\n[panels]\nbell = 1\n", "bell", "true"),
            "bell = true\n[panels]\nbell = 1\n"
        );
        assert_eq!(parse("bell = false\n").unwrap().bell, Some(false));
        assert!(parse("bell = \"no\"\n").is_err());
        assert!(resolve(None, None, None).bell, "the bell is on by default");
        // `themes` is another key.
        assert!(with_theme("themes = 2\n", Theme::Nord).starts_with("theme = \"nord\"\nthemes"));
    }

    #[test]
    fn a_saved_theme_is_read_back() {
        let folder =
            std::env::temp_dir().join(format!("agentradar-save-theme-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let path = folder.join("agentradar").join("config.toml");
        save_theme(&path, Theme::Nord).unwrap();
        assert_eq!(load(&path).unwrap().unwrap().theme, Some(Theme::Nord));

        fs::write(
            &path,
            "interval = 30\ntheme = \"nord\"\n[panels]\nquota = false\n",
        )
        .unwrap();
        save_theme(&path, Theme::Nord).unwrap();
        let file = load(&path).unwrap().unwrap();
        assert_eq!(file.theme, Some(Theme::Nord));
        assert_eq!(file.interval, Some(30));
        assert_eq!(file.quota, Some(false));
        // No temporary file is left behind.
        let left: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert_eq!(left.len(), 1);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn colorterm_says_whether_24_bit_colour_is_shown() {
        assert!(truecolor(Some(OsStr::new("truecolor"))));
        assert!(truecolor(Some(OsStr::new("24bit"))));
        assert!(!truecolor(Some(OsStr::new(""))));
        assert!(!truecolor(None));
    }

    #[test]
    fn an_unknown_theme_name_is_noted_not_refused() {
        let file = parse("theme = \"retro\"\ninterval = 30\n").unwrap();
        assert_eq!(file.theme, None);
        assert_eq!(file.unknown_theme.as_deref(), Some("retro"));
        assert_eq!(file.interval, Some(30), "the rest is still read");
        assert_eq!(resolve(Some(&file), None, None).theme, Theme::default());
    }
}
