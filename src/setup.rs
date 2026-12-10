//! `agentradar setup` and `agentradar uninstall`: turn status line capture on
//! and off by changing one value in the agent CLI's settings file.
//!
//! The settings file belongs to the user and to the agent CLI, so the edit is
//! made on the raw text: only the bytes of `statusLine.command` change (or
//! one `statusLine` member is added), and every other byte stays as it was.
//! Anything the edit cannot be sure about is refused, with the manual step
//! printed instead.
//!
//! The user's own status line command keeps running exactly as before. It is
//! wrapped so that `agentradar statusline` sees the payload first:
//!
//! ```text
//! /bin/sh -c '"$0" statusline 2>/dev/null || cat' '<BIN>' | eval '<ORIG>'
//! ```

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::ops::Range;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::doctor::tilde;
use crate::format;

const WRAP_HEAD: &str = r#"/bin/sh -c '"$0" statusline 2>/dev/null || cat' '"#;
const WRAP_MIDDLE: &str = "' | eval '";
const RENDER_HEAD: &str = r#"/bin/sh -c '"$0" statusline --render 2>/dev/null' '"#;

/// How many backups of the settings file are kept.
pub const BACKUPS_KEPT: usize = 10;

// ------------------------------------------------------------ the command

/// Single-quote escaping for the shell: each `'` becomes `'\''`.
fn quote(text: &str) -> String {
    text.replace('\'', r"'\''")
}

/// The command that runs `orig` with agentradar saving each payload first.
pub fn wrap(bin: &str, orig: &str) -> String {
    format!("{WRAP_HEAD}{}{WRAP_MIDDLE}{}'", quote(bin), quote(orig))
}

/// The command installed when there is no status line at all: agentradar
/// saves the payload and prints a short line of its own.
pub fn render_command(bin: &str) -> String {
    format!("{RENDER_HEAD}{}'", quote(bin))
}

/// Read one single-quoted word written by [`quote`], starting just after its
/// opening quote. Returns the text and the rest after the closing quote.
fn unquote(text: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut rest = text;
    loop {
        let at = rest.find('\'')?;
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        match after.strip_prefix(r"\''") {
            Some(more) => {
                out.push('\'');
                rest = more;
            }
            None => return Some((out, after)),
        }
    }
}

/// Recognise a command written by [`wrap`] or [`render_command`] and return
/// the binary and, for the wrapping form, the original command. Anything
/// else, including a hand-edited wrapper that no longer has this exact
/// shape, is `None`.
pub fn parse_command(command: &str) -> Option<(String, Option<String>)> {
    if let Some(rest) = command.strip_prefix(WRAP_HEAD) {
        let (bin, rest) = unquote(rest)?;
        let rest = rest.strip_prefix(&WRAP_MIDDLE[1..])?;
        let (orig, rest) = unquote(rest)?;
        return rest.is_empty().then_some((bin, Some(orig)));
    }
    if let Some(rest) = command.strip_prefix(RENDER_HEAD) {
        let (bin, rest) = unquote(rest)?;
        return rest.is_empty().then_some((bin, None));
    }
    None
}

// ---------------------------------------------------------------- scanner

/// One `"key": value` member of an object, as byte ranges in the text.
#[derive(Debug, Clone)]
struct Member {
    key: String,
    key_range: Range<usize>,
    value: Range<usize>,
}

#[derive(Debug, Clone)]
struct ObjectSpan {
    /// The byte offset of `{`.
    open: usize,
    /// The byte offset of `}`.
    close: usize,
    members: Vec<Member>,
}

/// A small JSON scanner that keeps byte positions. It is only run on text
/// that `serde_json` has already accepted, so it can stay simple; it still
/// fails rather than guesses on anything unexpected.
struct Scanner<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

type Scan<T> = Result<T, String>;

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Scan<()> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected `{}` at byte {}", byte as char, self.pos))
        }
    }

    /// A string literal, quotes included.
    fn string(&mut self) -> Scan<Range<usize>> {
        let start = self.pos;
        self.expect(b'"')?;
        loop {
            match self.peek() {
                None => return Err("unterminated string".to_string()),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(start..self.pos);
                }
                Some(b'\\') => self.pos += 2,
                Some(b) if b < 0x20 => return Err("control character in a string".to_string()),
                Some(_) => self.pos += 1,
            }
        }
    }

    fn value(&mut self, depth: usize) -> Scan<Range<usize>> {
        if depth > 512 {
            return Err("nested too deeply".to_string());
        }
        self.skip_ws();
        let start = self.pos;
        match self.peek() {
            Some(b'{') => {
                self.object(depth)?;
            }
            Some(b'[') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                } else {
                    loop {
                        self.value(depth + 1)?;
                        self.skip_ws();
                        match self.peek() {
                            Some(b',') => self.pos += 1,
                            Some(b']') => {
                                self.pos += 1;
                                break;
                            }
                            _ => return Err(format!("unexpected byte at {}", self.pos)),
                        }
                    }
                }
            }
            Some(b'"') => {
                self.string()?;
            }
            Some(_) => {
                while let Some(b) = self.peek() {
                    if matches!(b, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r') {
                        break;
                    }
                    self.pos += 1;
                }
                if self.pos == start {
                    return Err(format!("expected a value at byte {start}"));
                }
            }
            None => return Err("unexpected end of text".to_string()),
        }
        Ok(start..self.pos)
    }

    fn object(&mut self, depth: usize) -> Scan<ObjectSpan> {
        let open = self.pos;
        self.expect(b'{')?;
        let mut members = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(ObjectSpan {
                open,
                close: self.pos - 1,
                members,
            });
        }
        loop {
            self.skip_ws();
            let key_range = self.string()?;
            let key: String = serde_json::from_str(&self.text[key_range.clone()])
                .map_err(|e| format!("a key could not be read: {e}"))?;
            self.skip_ws();
            self.expect(b':')?;
            let value = self.value(depth + 1)?;
            members.push(Member {
                key,
                key_range,
                value,
            });
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(ObjectSpan {
                        open,
                        close: self.pos - 1,
                        members,
                    });
                }
                _ => return Err(format!("unexpected byte at {}", self.pos)),
            }
        }
    }
}

/// Where the parts of the settings file that matter sit in its text.
#[derive(Debug, Clone)]
struct Layout {
    top: ObjectSpan,
    status_line: Option<StatusLine>,
}

#[derive(Debug, Clone)]
struct StatusLine {
    /// The byte range of the `command` string literal, quotes included.
    command: Range<usize>,
    /// Its decoded value.
    value: String,
}

/// Why a settings file is left alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

fn refuse<T>(reason: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(reason.into()))
}

/// Check the settings text and find `statusLine.command` in it.
fn inspect(text: &str) -> Result<Layout, Refusal> {
    if text.starts_with('\u{feff}') {
        return refuse("it starts with a byte order mark");
    }
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(e) => {
            return refuse(format!(
                "it is not plain JSON ({e}); comments and trailing commas cannot be edited safely"
            ))
        }
    };
    if !value.is_object() {
        return refuse("its top level is not a JSON object");
    }

    let mut scanner = Scanner::new(text);
    scanner.skip_ws();
    let top = scanner
        .object(0)
        .map_err(|e| Refusal(format!("it could not be scanned: {e}")))?;
    scanner.skip_ws();
    if scanner.pos != text.len() {
        return refuse("it has text after the top-level object");
    }

    let found: Vec<&Member> = top
        .members
        .iter()
        .filter(|m| m.key == "statusLine")
        .collect();
    let member = match found.as_slice() {
        [] => {
            return Ok(Layout {
                top,
                status_line: None,
            })
        }
        [one] => (*one).clone(),
        _ => return refuse("`statusLine` appears more than once"),
    };

    if text.as_bytes().get(member.value.start) != Some(&b'{') {
        return refuse("`statusLine` is not an object");
    }
    let mut inner = Scanner::new(text);
    inner.pos = member.value.start;
    let object = inner
        .object(1)
        .map_err(|e| Refusal(format!("it could not be scanned: {e}")))?;

    let mut kind: Option<&Member> = None;
    let mut command: Option<&Member> = None;
    for m in &object.members {
        let slot = match m.key.as_str() {
            "type" => &mut kind,
            "command" => &mut command,
            _ => continue,
        };
        if slot.is_some() {
            return refuse(format!("`statusLine.{}` appears more than once", m.key));
        }
        *slot = Some(m);
    }
    let kind_value = kind.and_then(|m| serde_json::from_str::<String>(&text[m.value.clone()]).ok());
    if kind_value.as_deref() != Some("command") {
        return refuse("`statusLine.type` is not \"command\"");
    }
    let Some(command) = command else {
        return refuse("`statusLine.command` is missing");
    };
    let Ok(value) = serde_json::from_str::<String>(&text[command.value.clone()]) else {
        return refuse("`statusLine.command` is not a string");
    };
    Ok(Layout {
        top,
        status_line: Some(StatusLine {
            command: command.value.clone(),
            value,
        }),
    })
}

// ------------------------------------------------------------------ edits

/// One planned change to the settings text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Edit {
    /// Replace the `command` literal at `range` with `new`.
    Replace {
        range: Range<usize>,
        old: String,
        new: String,
        /// Written verbatim instead of encoding `new`, to restore the exact
        /// bytes the file had before setup.
        literal: Option<String>,
    },
    /// Insert `text`, a new `statusLine` member running `command`, at
    /// byte `at`.
    Insert {
        at: usize,
        text: String,
        command: String,
    },
    /// Remove `range`.
    Remove { range: Range<usize> },
}

fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// The text of a new `statusLine` member, placed right after the top-level
/// `{`, laid out like the members already there.
fn member_insertion(text: &str, top: &ObjectSpan, command: &str) -> (usize, String) {
    let encoded = serde_json::to_string(command).expect("a string always encodes");
    let member = format!(r#""statusLine": {{"type": "command", "command": {encoded}}}"#);
    let newline = newline_of(text);
    let at = top.open + 1;
    let inserted = match top.members.first() {
        Some(first) => {
            let gap = &text[at..first.key_range.start];
            match gap.rfind('\n') {
                Some(nl) => format!("{newline}{}{member},", &gap[nl + 1..]),
                None if gap.is_empty() => format!("{member}, "),
                None => format!("{member},"),
            }
        }
        None => {
            let gap = &text[at..top.close];
            if gap.contains('\n') {
                format!("{newline}  {member}")
            } else {
                format!("{newline}  {member}{newline}")
            }
        }
    };
    (at, inserted)
}

fn apply_edit(text: &str, edit: &Edit) -> (String, Range<usize>, String) {
    let (range, replacement) = match edit {
        Edit::Replace {
            range,
            new,
            literal,
            ..
        } => (
            range.clone(),
            literal
                .clone()
                .unwrap_or_else(|| serde_json::to_string(new).expect("a string always encodes")),
        ),
        Edit::Insert { at, text, .. } => (*at..*at, text.clone()),
        Edit::Remove { range } => (range.clone(), String::new()),
    };
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..range.start]);
    out.push_str(&replacement);
    out.push_str(&text[range.end..]);
    (out, range, replacement)
}

/// Make the edit and prove it did only what it should: the bytes around the
/// edit are the original bytes, and the parsed documents differ only in
/// `statusLine.command` (or only in the presence of `statusLine`).
fn edit_and_verify(text: &str, edit: &Edit) -> Result<String, Refusal> {
    let (new_text, range, replacement) = apply_edit(text, edit);

    let before_ok = new_text.as_bytes()[..range.start] == text.as_bytes()[..range.start];
    let after_ok =
        new_text.as_bytes()[range.start + replacement.len()..] == text.as_bytes()[range.end..];
    if !(before_ok && after_ok) {
        return refuse("the edit would have changed bytes outside the one value");
    }

    let old: Value =
        serde_json::from_str(text).map_err(|e| Refusal(format!("re-reading failed: {e}")))?;
    let new: Value = serde_json::from_str(&new_text)
        .map_err(|e| Refusal(format!("the edited text would not be valid JSON: {e}")))?;
    let mut expected = old.clone();
    let object = expected
        .as_object_mut()
        .ok_or_else(|| Refusal("its top level is not a JSON object".to_string()))?;
    match edit {
        Edit::Replace { new: command, .. } => {
            let Some(Value::Object(status_line)) = object.get_mut("statusLine") else {
                return refuse("`statusLine` is not an object");
            };
            status_line.insert("command".to_string(), Value::String(command.clone()));
        }
        Edit::Insert { command, .. } => {
            if object.contains_key("statusLine") {
                return refuse("`statusLine` is already there");
            }
            object.insert(
                "statusLine".to_string(),
                serde_json::json!({"type": "command", "command": command}),
            );
        }
        Edit::Remove { .. } => {
            object.remove("statusLine");
        }
    }
    if new != expected {
        return refuse("the edited file would differ from the original in more than one value");
    }

    // And the scanner agrees with itself on the result.
    let layout = inspect(&new_text)?;
    let expected_command = match edit {
        Edit::Replace { new, .. } => Some(new.clone()),
        Edit::Insert { command, .. } => Some(command.clone()),
        Edit::Remove { .. } => None,
    };
    if layout.status_line.map(|s| s.value) != expected_command {
        return refuse("the edited file did not read back as expected");
    }
    Ok(new_text)
}

// ------------------------------------------------------------------ files

/// The agent CLI's user settings file: `$CLAUDE_CONFIG_DIR/settings.json`
/// when that is set and non-empty, else `~/.claude/settings.json`. The
/// caller passes the two variables in.
pub fn settings_path(
    config_dir: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    if let Some(dir) = config_dir.filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    let home = home.filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(".claude").join("settings.json"))
}

/// What is known about the settings file before editing it.
struct Target {
    /// The real file to write: the target of a symlink, if it is one.
    real: PathBuf,
    /// The bytes, or `None` when the file does not exist yet.
    original: Option<Vec<u8>>,
    /// Permission bits to give the new file.
    mode: u32,
}

fn open_target(settings: &Path) -> Result<Target, Refusal> {
    let is_link = fs::symlink_metadata(settings).is_ok_and(|m| m.file_type().is_symlink());
    let real = if is_link {
        fs::canonicalize(settings)
            .map_err(|_| Refusal("it is a link to a file that does not exist".to_string()))?
    } else {
        settings.to_path_buf()
    };
    match fs::metadata(&real) {
        Ok(meta) => {
            if !meta.is_file() {
                return refuse("it is not a regular file");
            }
            let original =
                fs::read(&real).map_err(|e| Refusal(format!("it cannot be read: {e}")))?;
            // Opening for writing without truncating proves we may write it
            // and changes nothing.
            if let Err(e) = OpenOptions::new().write(true).open(&real) {
                return refuse(format!("it is not writable: {e}"));
            }
            Ok(Target {
                real,
                original: Some(original),
                mode: meta.permissions().mode() & 0o7777,
            })
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent_ok = real
                .parent()
                .is_some_and(|p| p.as_os_str().is_empty() || p.is_dir());
            if !parent_ok {
                return refuse(
                    "its folder does not exist, so the agent CLI is probably not set up here",
                );
            }
            Ok(Target {
                real,
                original: None,
                mode: 0o600,
            })
        }
        Err(e) => refuse(format!("it cannot be read: {e}")),
    }
}

fn text_of(target: &Target) -> Result<String, Refusal> {
    match &target.original {
        Some(bytes) => String::from_utf8(bytes.clone())
            .map_err(|_| Refusal("it is not plain JSON (it is not UTF-8)".to_string())),
        // A missing file is edited as an empty object.
        None => Ok("{}\n".to_string()),
    }
}

fn private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Write `bytes` to `path` by way of a temporary file in the same folder.
fn write_atomic(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    expect_unchanged: Option<&[u8]>,
) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = dir.join(format!(".{name}.agentradar-{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // Someone else may have saved the file since it was read.
        if let Some(expected) = expect_unchanged {
            let now = fs::read(path)?;
            if now != expected {
                return Err(io::Error::other(
                    "the file changed while agentradar was working; nothing was written",
                ));
            }
        }
        fs::rename(&temp, path)?;
        if let Ok(folder) = fs::File::open(dir) {
            let _ = folder.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Copy the original bytes to `<state>/backup/settings.json.<seconds>` and
/// keep only the newest [`BACKUPS_KEPT`] copies.
fn back_up(state_dir: &Path, bytes: &[u8], now: u64) -> io::Result<PathBuf> {
    let dir = state_dir.join("backup");
    private_dir(&dir)?;
    let mut n = 0u32;
    let path = loop {
        let name = if n == 0 {
            format!("settings.json.{now}")
        } else {
            format!("settings.json.{now}.{n}")
        };
        let path = dir.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(bytes)?;
                file.sync_all()?;
                break path;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    };

    let mut backups: Vec<((u64, u32), PathBuf)> = fs::read_dir(&dir)?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let rest = name.strip_prefix("settings.json.")?;
            let mut parts = rest.split('.');
            let secs = parts.next()?.parse().ok()?;
            let count = parts.next().map_or(Some(0), |p| p.parse().ok())?;
            parts
                .next()
                .is_none()
                .then_some(((secs, count), entry.path()))
        })
        .collect();
    backups.sort();
    let excess = backups.len().saturating_sub(BACKUPS_KEPT);
    for (_, old) in backups.into_iter().take(excess) {
        let _ = fs::remove_file(old);
    }
    Ok(path)
}

/// What `setup` did, kept so `uninstall` can undo it exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub settings_path: PathBuf,
    /// `"wrapped"` or `"added"`.
    pub action: String,
    pub original_command: Option<String>,
    /// The original `command` value exactly as the file spelled it.
    #[serde(default)]
    pub original_literal: Option<String>,
    pub installed_command: String,
    /// For `"added"`: the exact text that was inserted.
    pub inserted_text: Option<String>,
    #[serde(default)]
    pub created_file: bool,
    pub backup_path: Option<PathBuf>,
    pub timestamp: u64,
}

pub fn record_path(state_dir: &Path) -> PathBuf {
    state_dir.join("setup.json")
}

/// The record, if there is one for this settings file.
fn read_record(state_dir: &Path, real: &Path) -> Option<Record> {
    let raw = fs::read_to_string(record_path(state_dir)).ok()?;
    let record: Record = serde_json::from_str(&raw).ok()?;
    (record.settings_path == real).then_some(record)
}

fn write_record(state_dir: &Path, record: &Record) -> io::Result<()> {
    private_dir(state_dir)?;
    let mut text = serde_json::to_string_pretty(record)?;
    text.push('\n');
    write_atomic(&record_path(state_dir), text.as_bytes(), 0o600, None)
}

// ------------------------------------------------------------ interaction

/// Inputs to `setup` and `uninstall`. Every path is given explicitly.
#[derive(Debug, Clone)]
pub struct Options {
    /// The agent CLI's settings file.
    pub settings: PathBuf,
    /// agentradar's state folder (backups and the setup record).
    pub state_dir: PathBuf,
    /// The agentradar binary the status line should run. Used by `setup`.
    pub binary: PathBuf,
    pub dry_run: bool,
    pub yes: bool,
    /// Unix seconds, for backup names and the record.
    pub now: u64,
}

/// Show text from the file or the user safely on a terminal.
fn shown(text: &str) -> String {
    format::printable(text)
}

/// Ask the question; only `y` or `yes` agree. End of input means no.
fn confirm(question: &str, input: &mut dyn BufRead, out: &mut dyn Write) -> io::Result<bool> {
    write!(out, "{question} [y/N] ")?;
    out.flush()?;
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        writeln!(out)?;
        return Ok(false);
    }
    let answer = line.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}

fn print_refusal(
    out: &mut dyn Write,
    shown_path: &str,
    reason: &Refusal,
    manual: &str,
) -> io::Result<bool> {
    writeln!(
        out,
        "agentradar will not change {shown_path}: {}.",
        shown(&reason.0)
    )?;
    writeln!(out, "Nothing was changed.")?;
    writeln!(out)?;
    writeln!(out, "{manual}")?;
    Ok(false)
}

fn binary_text(binary: &Path) -> Result<String, Refusal> {
    if !binary.is_absolute() {
        return refuse("the agentradar binary path is not absolute");
    }
    binary
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| Refusal("the agentradar binary path is not valid UTF-8".to_string()))
}

/// True when a path runs through a `target` folder, which a clean build
/// deletes.
pub fn in_build_folder(binary: &Path) -> bool {
    binary
        .components()
        .any(|c| matches!(c, Component::Normal(name) if name == "target"))
}

/// What `setup` has decided to do.
struct SetupPlan {
    text: String,
    edit: Edit,
    installed: String,
    action: &'static str,
    original_command: Option<String>,
    original_literal: Option<String>,
    inserted_text: Option<String>,
}

/// `agentradar setup`. Returns `Ok(true)` on success, including "already
/// set up", a declined prompt and a dry run, and `Ok(false)` when the file
/// was left alone because it could not be changed safely.
pub fn setup(options: &Options, input: &mut dyn BufRead, out: &mut dyn Write) -> io::Result<bool> {
    let shown_path = tilde(&options.settings);
    let bin = match binary_text(&options.binary) {
        Ok(bin) => bin,
        Err(reason) => {
            writeln!(out, "agentradar setup: {}.", reason.0)?;
            return Ok(false);
        }
    };
    let manual_generic = format!(
        "To set it up by hand, change statusLine.command in that file to\n\n  {}\n\n\
         with your current command in place of ORIGINAL. With no status line, use\n\n  {}",
        shown(&wrap(&bin, "ORIGINAL")),
        shown(&render_command(&bin)),
    );

    if in_build_folder(&options.binary) {
        writeln!(
            out,
            "warning: {} is inside a build folder, and a clean build deletes it.\n\
             The status line keeps working if it does, but nothing is saved.\n\
             Consider installing agentradar somewhere stable first (for example \
             `cargo install --path .`) and running setup from there.\n",
            shown(&tilde(&options.binary))
        )?;
    }

    let target = match open_target(&options.settings) {
        Ok(target) => target,
        Err(reason) => return print_refusal(out, &shown_path, &reason, &manual_generic),
    };
    let text = match text_of(&target) {
        Ok(text) => text,
        Err(reason) => return print_refusal(out, &shown_path, &reason, &manual_generic),
    };
    let layout = match inspect(&text) {
        Ok(layout) => layout,
        Err(reason) => return print_refusal(out, &shown_path, &reason, &manual_generic),
    };
    let record = read_record(&options.state_dir, &target.real);

    let plan = match &layout.status_line {
        Some(status_line) => match parse_command(&status_line.value) {
            // Already ours, wrapping a command: re-wrap with this binary.
            Some((_, Some(orig))) => SetupPlan {
                text: text.clone(),
                edit: Edit::Replace {
                    range: status_line.command.clone(),
                    old: status_line.value.clone(),
                    new: wrap(&bin, &orig),
                    literal: None,
                },
                installed: wrap(&bin, &orig),
                action: "wrapped",
                original_literal: record
                    .as_ref()
                    .filter(|r| r.original_command.as_deref() == Some(orig.as_str()))
                    .and_then(|r| r.original_literal.clone()),
                original_command: Some(orig),
                inserted_text: None,
            },
            // Already ours, our own line: point it at this binary. The
            // recorded inserted text follows, so uninstall still finds it.
            Some((_, None)) => {
                let new = render_command(&bin);
                let inserted = record
                    .as_ref()
                    .filter(|r| r.action == "added")
                    .and_then(|r| r.inserted_text.as_ref())
                    .map(|old| old.replace(&json_string(&status_line.value), &json_string(&new)));
                SetupPlan {
                    text: text.clone(),
                    edit: Edit::Replace {
                        range: status_line.command.clone(),
                        old: status_line.value.clone(),
                        new: new.clone(),
                        literal: None,
                    },
                    installed: new,
                    action: "added",
                    original_command: None,
                    original_literal: None,
                    inserted_text: inserted,
                }
            }
            None => SetupPlan {
                text: text.clone(),
                edit: Edit::Replace {
                    range: status_line.command.clone(),
                    old: status_line.value.clone(),
                    new: wrap(&bin, &status_line.value),
                    literal: None,
                },
                installed: wrap(&bin, &status_line.value),
                action: "wrapped",
                original_command: Some(status_line.value.clone()),
                original_literal: Some(text[status_line.command.clone()].to_string()),
                inserted_text: None,
            },
        },
        None => {
            let installed = render_command(&bin);
            let (at, inserted) = member_insertion(&text, &layout.top, &installed);
            SetupPlan {
                text: text.clone(),
                edit: Edit::Insert {
                    at,
                    text: inserted.clone(),
                    command: installed.clone(),
                },
                installed,
                action: "added",
                original_command: None,
                original_literal: None,
                inserted_text: Some(inserted),
            }
        }
    };

    let manual = match &plan.edit {
        Edit::Insert { .. } => format!(
            "To set it up by hand, add this to the top-level object in that file:\n\n  \
             \"statusLine\": {{\"type\": \"command\", \"command\": {}}}",
            shown(&json_string(&plan.installed))
        ),
        _ => format!(
            "To set it up by hand, change statusLine.command in that file to\n\n  {}",
            shown(&plan.installed)
        ),
    };

    let new_text = match edit_and_verify(&plan.text, &plan.edit) {
        Ok(new_text) => new_text,
        Err(reason) => return print_refusal(out, &shown_path, &reason, &manual),
    };
    if new_text == text && target.original.is_some() {
        writeln!(out, "agentradar is already set up in {shown_path}.")?;
        return Ok(true);
    }

    // Show the change.
    match &plan.edit {
        Edit::Replace { old, new, .. } => {
            writeln!(out, "agentradar will change one setting in {shown_path}:")?;
            writeln!(out)?;
            writeln!(out, "  statusLine.command")?;
            writeln!(out, "  - {}", shown(old))?;
            writeln!(out, "  + {}", shown(new))?;
            writeln!(out)?;
            if parse_command(old).is_some() {
                writeln!(
                    out,
                    "agentradar is already set up here; this points it at {}.",
                    shown(&tilde(&options.binary))
                )?;
            } else {
                writeln!(
                    out,
                    "Your status line command runs exactly as before. agentradar saves each update first."
                )?;
            }
        }
        _ => {
            if target.original.is_some() {
                writeln!(out, "agentradar will add one setting to {shown_path}:")?;
            } else {
                writeln!(out, "agentradar will create {shown_path} with one setting:")?;
            }
            writeln!(out)?;
            writeln!(out, "  statusLine.command")?;
            writeln!(out, "  + {}", shown(&plan.installed))?;
            writeln!(out)?;
            writeln!(
                out,
                "You have no status line, so agentradar adds a short one (model and context use) and saves each update."
            )?;
        }
    }
    if target.original.is_some() {
        writeln!(
            out,
            "A backup goes to {}/. Undo with: agentradar uninstall",
            tilde(&options.state_dir.join("backup"))
        )?;
    } else {
        writeln!(out, "Undo with: agentradar uninstall")?;
    }
    writeln!(out)?;

    if options.dry_run {
        writeln!(out, "Dry run: nothing was changed.")?;
        return Ok(true);
    }
    if !options.yes && !confirm("Apply this change?", input, out)? {
        writeln!(out, "No change made.")?;
        return Ok(true);
    }

    let backup = match &target.original {
        Some(bytes) => Some(back_up(&options.state_dir, bytes, options.now)?),
        None => None,
    };
    write_atomic(
        &target.real,
        new_text.as_bytes(),
        target.mode,
        target.original.as_deref(),
    )?;
    write_record(
        &options.state_dir,
        &Record {
            settings_path: target.real.clone(),
            action: plan.action.to_string(),
            original_command: plan.original_command,
            original_literal: plan.original_literal,
            installed_command: plan.installed,
            inserted_text: plan.inserted_text,
            created_file: target.original.is_none(),
            backup_path: backup.clone(),
            timestamp: options.now,
        },
    )?;

    writeln!(out, "Changed {shown_path}.")?;
    if let Some(backup) = backup {
        writeln!(out, "Backup: {}", tilde(&backup))?;
    }
    writeln!(
        out,
        "A session saves its first payload the next time its status line updates."
    )?;
    Ok(true)
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).expect("a string always encodes")
}

/// `agentradar uninstall`: put back what `setup` changed.
pub fn uninstall(
    options: &Options,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> io::Result<bool> {
    let shown_path = tilde(&options.settings);
    let not_set_up = |out: &mut dyn Write| -> io::Result<bool> {
        writeln!(
            out,
            "agentradar is not set up in {shown_path}; nothing to do."
        )?;
        Ok(true)
    };

    // A file that is plainly not set up needs nothing, even when it could
    // not be edited (read-only, or a status line of another shape).
    match fs::read(&options.settings) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return not_set_up(out),
        Ok(bytes) => {
            let state = std::str::from_utf8(&bytes).map_or(CaptureState::Invalid, capture_state);
            if matches!(state, CaptureState::Foreign | CaptureState::None) {
                return not_set_up(out);
            }
        }
        Err(_) => {}
    }

    let target =
        match open_target(&options.settings) {
            Ok(target) if target.original.is_none() => return not_set_up(out),
            Ok(target) => target,
            Err(reason) => return print_refusal(
                out,
                &shown_path,
                &reason,
                "To undo by hand, set statusLine.command back to the command after `eval` in it, \
                 or remove statusLine if agentradar added it.",
            ),
        };
    let checked = text_of(&target).and_then(|text| inspect(&text).map(|layout| (layout, text)));
    let (layout, text) =
        match checked {
            Ok(found) => found,
            Err(reason) => return print_refusal(
                out,
                &shown_path,
                &reason,
                "To undo by hand, set statusLine.command back to the command after `eval` in it, \
                 or remove statusLine if agentradar added it.",
            ),
        };
    let Some(status_line) = layout.status_line.clone() else {
        return not_set_up(out);
    };
    let Some((_, orig)) = parse_command(&status_line.value) else {
        return not_set_up(out);
    };
    let record = read_record(&options.state_dir, &target.real);

    let (edit, manual) = match orig {
        Some(orig) => {
            let literal = record
                .as_ref()
                .filter(|r| r.original_command.as_deref() == Some(orig.as_str()))
                .and_then(|r| r.original_literal.clone())
                .filter(|lit| {
                    serde_json::from_str::<String>(lit).ok().as_deref() == Some(orig.as_str())
                });
            (
                Edit::Replace {
                    range: status_line.command.clone(),
                    old: status_line.value.clone(),
                    new: orig.clone(),
                    literal,
                },
                format!(
                    "To undo by hand, change statusLine.command in that file to\n\n  {}",
                    shown(&orig)
                ),
            )
        }
        None => {
            let manual =
                "To undo by hand, remove the \"statusLine\" member from that file.".to_string();
            let inserted = record
                .as_ref()
                .filter(|r| r.action == "added")
                .and_then(|r| r.inserted_text.clone());
            let found = inserted
                .as_ref()
                .map(|t| (t, text.matches(t.as_str()).count()));
            match found {
                Some((inserted, 1)) => {
                    let at = text.find(inserted.as_str()).expect("counted once");
                    (
                        Edit::Remove {
                            range: at..at + inserted.len(),
                        },
                        manual,
                    )
                }
                _ => {
                    return print_refusal(
                        out,
                        &shown_path,
                        &Refusal(
                            "the status line agentradar added has been edited since, so it cannot be removed exactly"
                                .to_string(),
                        ),
                        &manual,
                    )
                }
            }
        }
    };

    let new_text = match edit_and_verify(&text, &edit) {
        Ok(new_text) => new_text,
        Err(reason) => return print_refusal(out, &shown_path, &reason, &manual),
    };

    if let Some(record) = &record {
        if record.installed_command != status_line.value {
            writeln!(
                out,
                "Note: the status line command was changed after setup; the version in the file now is the one undone."
            )?;
        }
    }
    match &edit {
        Edit::Replace { old, new, .. } => {
            writeln!(out, "agentradar will change one setting in {shown_path}:")?;
            writeln!(out)?;
            writeln!(out, "  statusLine.command")?;
            writeln!(out, "  - {}", shown(old))?;
            writeln!(out, "  + {}", shown(new))?;
        }
        _ => {
            writeln!(out, "agentradar will remove one setting from {shown_path}:")?;
            writeln!(out)?;
            writeln!(out, "  statusLine.command")?;
            writeln!(out, "  - {}", shown(&status_line.value))?;
        }
    }
    writeln!(out)?;
    writeln!(
        out,
        "A backup goes to {}/.",
        tilde(&options.state_dir.join("backup"))
    )?;
    writeln!(out)?;

    if options.dry_run {
        writeln!(out, "Dry run: nothing was changed.")?;
        return Ok(true);
    }
    if !options.yes && !confirm("Apply this change?", input, out)? {
        writeln!(out, "No change made.")?;
        return Ok(true);
    }

    let original = target.original.as_deref().expect("checked above");
    let backup = back_up(&options.state_dir, original, options.now)?;
    write_atomic(
        &target.real,
        new_text.as_bytes(),
        target.mode,
        Some(original),
    )?;
    if record.is_some() {
        let _ = fs::remove_file(record_path(&options.state_dir));
    }

    writeln!(out, "Changed {shown_path}.")?;
    writeln!(out, "Backup: {}", tilde(&backup))?;
    writeln!(
        out,
        "Saved payloads remain in {}. Delete that folder to remove them.",
        tilde(&options.state_dir.join("status"))
    )?;
    Ok(true)
}

// ----------------------------------------------------------------- doctor

/// Which state a settings file is in, as far as capture is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureState {
    /// `statusLine.command` is agentradar's wrapper around another command.
    Wrapped { bin: String },
    /// `statusLine.command` is agentradar's own short status line.
    Render { bin: String },
    /// A status line is set, but it is not agentradar's.
    Foreign,
    /// No `statusLine` at all.
    None,
    /// The file is not valid JSON or not an object.
    Invalid,
}

/// Classify settings text. Used by `doctor`.
pub fn capture_state(text: &str) -> CaptureState {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return CaptureState::Invalid;
    };
    let Some(object) = value.as_object() else {
        return CaptureState::Invalid;
    };
    let Some(status_line) = object.get("statusLine") else {
        return CaptureState::None;
    };
    match status_line
        .get("command")
        .and_then(Value::as_str)
        .and_then(parse_command)
    {
        Some((bin, Some(_))) => CaptureState::Wrapped { bin },
        Some((bin, None)) => CaptureState::Render { bin },
        None => CaptureState::Foreign,
    }
}

/// Whether the settings text sets `statusLine` at the top level. Used to
/// find projects whose own settings override the user's status line.
pub fn has_status_line(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.as_object().map(|o| o.contains_key("statusLine")))
        .unwrap_or(false)
}

/// Read a whole file, for callers that only need to know whether it parses.
pub fn read_small(path: &Path) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(4 << 20)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_writes_the_documented_shape() {
        assert_eq!(
            wrap(
                "/usr/local/bin/agentradar",
                "bash ~/.claude/statusline-command.sh"
            ),
            r#"/bin/sh -c '"$0" statusline 2>/dev/null || cat' '/usr/local/bin/agentradar' | eval 'bash ~/.claude/statusline-command.sh'"#
        );
        assert_eq!(
            render_command("/opt/demo/agentradar"),
            r#"/bin/sh -c '"$0" statusline --render 2>/dev/null' '/opt/demo/agentradar'"#
        );
    }

    #[test]
    fn quotes_are_escaped_for_the_shell() {
        assert_eq!(
            wrap("/b", "echo 'hi'"),
            r#"/bin/sh -c '"$0" statusline 2>/dev/null || cat' '/b' | eval 'echo '\''hi'\'''"#
        );
    }

    /// A tiny deterministic generator, so the property test needs no crate.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }
    }

    fn awkward(rng: &mut Lcg) -> String {
        const PIECES: [&str; 22] = [
            "'",
            "\"",
            "\\",
            "$",
            "`",
            "\n",
            "\r\n",
            " ",
            "\t",
            "é",
            "日本",
            "🦀",
            "'\\''",
            "' | eval '",
            "|| cat",
            "$0",
            "a",
            "~",
            "\\'",
            "''",
            "\0",
            "/bin/sh -c '",
        ];
        let len = rng.next() % 12;
        (0..len)
            .map(|_| PIECES[(rng.next() as usize) % PIECES.len()])
            .collect()
    }

    #[test]
    fn wrap_and_parse_round_trip_on_awkward_strings() {
        let fixed = [
            "",
            "'",
            "''",
            "'\\''",
            "it's \"quoted\" \\ $HOME `x` \n next line",
            "日本語 🦀 é",
            "' | eval '",
        ];
        for bin in fixed {
            for orig in fixed {
                assert_eq!(
                    parse_command(&wrap(bin, orig)),
                    Some((bin.to_string(), Some(orig.to_string()))),
                    "bin {bin:?} orig {orig:?}"
                );
            }
            assert_eq!(
                parse_command(&render_command(bin)),
                Some((bin.to_string(), None))
            );
        }
        let mut rng = Lcg(7);
        for _ in 0..5_000 {
            let bin = awkward(&mut rng);
            let orig = awkward(&mut rng);
            assert_eq!(
                parse_command(&wrap(&bin, &orig)),
                Some((bin.clone(), Some(orig.clone()))),
                "bin {bin:?} orig {orig:?}"
            );
            assert_eq!(parse_command(&render_command(&bin)), Some((bin, None)));
        }
    }

    #[test]
    fn parse_rejects_anything_else() {
        for text in [
            "",
            "bash ~/.claude/statusline-command.sh",
            r#"/bin/sh -c '"$0" statusline 2>/dev/null || cat' '/b' | eval 'x' extra"#,
            r#"/bin/sh -c '"$0" statusline 2>/dev/null || cat' '/b' | eval 'x"#,
            r#"/bin/sh -c '"$0" statusline 2>/dev/null || cat' '/b'"#,
            r#"/bin/sh -c '"$0" statusline --render 2>/dev/null' '/b' | eval 'x'"#,
        ] {
            assert_eq!(parse_command(text), None, "{text:?}");
        }
    }

    #[test]
    fn inspect_finds_only_the_top_level_command() {
        let text = r#"{
  "note": "\"statusLine\": {\"type\": \"command\", \"command\": \"no\"}",
  "nested": {"statusLine": {"type": "command", "command": "nested"}},
  "statusLine": {"type": "command", "command": "real"}
}"#;
        let layout = inspect(text).unwrap();
        let found = layout.status_line.unwrap();
        assert_eq!(found.value, "real");
        assert_eq!(&text[found.command], "\"real\"");

        let decoy_only = r#"{"nested": {"statusLine": {"type": "command", "command": "x"}}}"#;
        assert!(inspect(decoy_only).unwrap().status_line.is_none());
    }

    #[test]
    fn inspect_sees_an_escaped_key_as_the_same_key() {
        let text = r#"{"statusLine": {"type": "command", "command": "a"},
                       "statusLine": {"type": "command", "command": "b"}}"#;
        assert!(inspect(text).unwrap_err().0.contains("more than once"));
    }

    #[test]
    fn inspect_refuses_what_it_cannot_edit_safely() {
        for (text, why) in [
            ("{\"a\": 1,}", "plain JSON"),
            ("// hi\n{}", "plain JSON"),
            ("\u{feff}{}", "byte order mark"),
            ("[]", "not a JSON object"),
            (r#"{"statusLine": "echo"}"#, "not an object"),
            (
                r#"{"statusLine": {"type": "static", "command": "x"}}"#,
                "type",
            ),
            (r#"{"statusLine": {"type": "command"}}"#, "missing"),
            (
                r#"{"statusLine": {"type": "command", "command": 3}}"#,
                "not a string",
            ),
            (
                r#"{"statusLine": {"type": "command", "command": "a", "command": "b"}}"#,
                "more than once",
            ),
        ] {
            let reason = inspect(text).unwrap_err().0;
            assert!(reason.contains(why), "{text:?}: {reason}");
        }
    }

    #[test]
    fn insertion_follows_the_file_layout() {
        let cases = [
            (
                "{}",
                "{\n  \"statusLine\": {\"type\": \"command\", \"command\": \"c\"}\n}",
            ),
            (
                "{}\r\n",
                "{\r\n  \"statusLine\": {\"type\": \"command\", \"command\": \"c\"}\r\n}\r\n",
            ),
            (
                "{\n}\n",
                "{\n  \"statusLine\": {\"type\": \"command\", \"command\": \"c\"}\n}\n",
            ),
            (
                "{\n\t\"a\": 1\n}",
                "{\n\t\"statusLine\": {\"type\": \"command\", \"command\": \"c\"},\n\t\"a\": 1\n}",
            ),
            (
                "{\"a\": 1}",
                "{\"statusLine\": {\"type\": \"command\", \"command\": \"c\"}, \"a\": 1}",
            ),
            (
                "{ \"a\": 1 }",
                "{\"statusLine\": {\"type\": \"command\", \"command\": \"c\"}, \"a\": 1 }",
            ),
        ];
        for (before, after) in cases {
            let layout = inspect(before).unwrap();
            let (at, inserted) = member_insertion(before, &layout.top, "c");
            let edit = Edit::Insert {
                at,
                text: inserted.clone(),
                command: "c".to_string(),
            };
            let edited = edit_and_verify(before, &edit).unwrap();
            assert_eq!(edited, after, "{before:?}");
            // Removing the inserted text restores the original exactly.
            assert_eq!(edited.replacen(&inserted, "", 1), before);
        }
    }

    #[test]
    fn settings_path_prefers_the_config_folder_variable() {
        assert_eq!(
            settings_path(Some("/home/dev/cfg".into()), Some("/home/dev".into())),
            Some(PathBuf::from("/home/dev/cfg/settings.json"))
        );
        assert_eq!(
            settings_path(Some("".into()), Some("/home/dev".into())),
            Some(PathBuf::from("/home/dev/.claude/settings.json"))
        );
        assert_eq!(settings_path(None, None), None);
    }

    #[test]
    fn capture_state_names_each_case() {
        let wrapped = format!(
            r#"{{"statusLine": {{"type": "command", "command": {}}}}}"#,
            json_string(&wrap("/b", "x"))
        );
        assert_eq!(
            capture_state(&wrapped),
            CaptureState::Wrapped { bin: "/b".into() }
        );
        let render = format!(
            r#"{{"statusLine": {{"type": "command", "command": {}}}}}"#,
            json_string(&render_command("/b"))
        );
        assert_eq!(
            capture_state(&render),
            CaptureState::Render { bin: "/b".into() }
        );
        assert_eq!(
            capture_state(r#"{"statusLine": {"type": "command", "command": "x"}}"#),
            CaptureState::Foreign
        );
        assert_eq!(capture_state("{}"), CaptureState::None);
        assert_eq!(capture_state("{,}"), CaptureState::Invalid);
    }
}
