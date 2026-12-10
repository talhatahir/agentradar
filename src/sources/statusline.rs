//! Per-session usage, read from saved status line payloads.
//!
//! The agent CLI pipes a JSON payload to the user's status line command on
//! every update. `agentradar statusline` (installed by `agentradar setup`)
//! saves that payload, untouched, to `<state dir>/status/<session id>.json`.
//! This module reads those files and clears out old ones. It is the only
//! documented source for context, cost and quota numbers.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::json;
use crate::model::{Quota, Tokens, Usage, Window};

/// Payload fields the dashboard reads, as dotted paths.
pub const EXPECTED_FIELDS: [&str; 6] = [
    "session_id",
    "version",
    "model.display_name",
    "context_window.used_percentage",
    "context_window.context_window_size",
    "context_window.total_input_tokens",
];

/// Where the latest request's token counts live. Before a session's first
/// request this is `null`, so its fields are expected only when it is an
/// object (see [`missing_fields`]).
pub const CURRENT_USAGE: &str = "context_window.current_usage";

/// Fields expected inside [`CURRENT_USAGE`] when it is an object.
pub const TOKEN_FIELDS: [&str; 4] = [
    "context_window.current_usage.input_tokens",
    "context_window.current_usage.output_tokens",
    "context_window.current_usage.cache_creation_input_tokens",
    "context_window.current_usage.cache_read_input_tokens",
];

/// Payload fields that only some plans report.
pub const PLAN_DEPENDENT_FIELDS: [&str; 2] = [
    "rate_limits.five_hour.used_percentage",
    "rate_limits.seven_day.used_percentage",
];

/// Where agentradar keeps its own state: `$XDG_STATE_HOME/agentradar`, or
/// `~/.local/state/agentradar`.
pub fn state_dir() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?)
            .join(".local")
            .join("state"),
    };
    Some(base.join("agentradar"))
}

/// Where captured status line payloads are saved.
pub fn status_dir() -> Option<PathBuf> {
    Some(state_dir()?.join("status"))
}

/// Parse one status line payload. Only a payload that is not a JSON object
/// is an error; missing or oddly typed fields are simply left empty.
pub fn parse(raw: &str) -> Result<Usage, String> {
    let value: Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("not valid JSON: {e}"))?;
    if !value.is_object() {
        return Err("expected a JSON object".to_string());
    }

    let input = json::uint(&value, "context_window.total_input_tokens");
    let output = json::uint(&value, "context_window.total_output_tokens");
    let context_tokens = match (input, output) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
    };

    let tokens = Tokens {
        input: json::uint(&value, TOKEN_FIELDS[0]),
        output: json::uint(&value, TOKEN_FIELDS[1]),
        cache_write: json::uint(&value, TOKEN_FIELDS[2]),
        cache_read: json::uint(&value, TOKEN_FIELDS[3]),
    };

    let quota = Quota {
        five_hour: window(&value, "rate_limits.five_hour"),
        seven_day: window(&value, "rate_limits.seven_day"),
        captured_at: None,
    };

    Ok(Usage {
        session_id: json::text(&value, "session_id"),
        version: json::text(&value, "version"),
        session_name: json::text(&value, "session_name"),
        model: json::text(&value, "model.display_name").or_else(|| json::text(&value, "model.id")),
        effort: json::text(&value, "effort.level"),
        context_pct: json::float(&value, "context_window.used_percentage"),
        context_window: json::uint(&value, "context_window.context_window_size"),
        context_tokens,
        tokens: (!tokens.is_empty()).then_some(tokens),
        quota: (!quota.is_empty()).then_some(quota),
        captured_at: None,
        api_ms: json::uint(&value, "cost.total_api_duration_ms"),
        lines_added: json::uint(&value, "cost.total_lines_added"),
        lines_removed: json::uint(&value, "cost.total_lines_removed"),
        thinking: json::boolean(&value, "thinking.enabled"),
        fast_mode: json::boolean(&value, "fast_mode"),
        output_style: json::text(&value, "output_style.name"),
    })
}

fn window(value: &Value, path: &str) -> Option<Window> {
    Some(Window {
        used_pct: json::float(value, &format!("{path}.used_percentage"))?,
        resets_at: json::uint(value, &format!("{path}.resets_at")),
    })
}

/// Which expected fields a payload lacks. Used by `doctor`.
///
/// The token breakdown is checked only when [`CURRENT_USAGE`] is an object:
/// it is `null` until a session's first request, so its absence alone says
/// nothing about the format.
pub fn missing_fields(raw: &str) -> Result<Vec<&'static str>, String> {
    let value: Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("not valid JSON: {e}"))?;
    let has_usage = json::lookup(&value, CURRENT_USAGE).is_some_and(Value::is_object);
    let tokens = if has_usage {
        TOKEN_FIELDS.as_slice()
    } else {
        &[]
    };
    Ok(EXPECTED_FIELDS
        .iter()
        .chain(tokens)
        .copied()
        .filter(|path| json::lookup(&value, path).is_none())
        .collect())
}

#[derive(Debug, Clone)]
struct CachedFile {
    modified: SystemTime,
    len: u64,
    usage: Usage,
}

/// What one pass over the status folder found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refresh {
    /// Session ids whose payload is new or has changed.
    pub changed: Vec<String>,
    /// Payload files that have disappeared since the last pass.
    pub removed: usize,
    /// Files that could not be read or parsed.
    pub errors: usize,
}

impl Refresh {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.removed == 0
    }
}

/// The saved payloads, re-read only when a file changes.
#[derive(Debug, Clone)]
pub struct StatusCache {
    dir: PathBuf,
    files: HashMap<String, CachedFile>,
}

impl StatusCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            files: HashMap::new(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn get(&self, session_id: &str) -> Option<&Usage> {
        self.files.get(session_id).map(|file| &file.usage)
    }

    /// All cached payloads, keyed by session id.
    pub fn usages(&self) -> HashMap<String, Usage> {
        self.files
            .iter()
            .map(|(id, file)| (id.clone(), file.usage.clone()))
            .collect()
    }

    /// Look at the folder once. A file is re-read only when its size or
    /// modification time differs from the cached copy. A missing folder is
    /// not an error: it means the capture step is not set up.
    pub fn refresh(&mut self) -> Refresh {
        let mut outcome = Refresh::default();
        let mut present: Vec<String> = Vec::new();

        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Ok(meta) = entry.metadata() else {
                    outcome.errors += 1;
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                present.push(id.to_string());

                let unchanged = self
                    .files
                    .get(id)
                    .is_some_and(|cached| cached.modified == modified && cached.len == meta.len());
                if unchanged {
                    continue;
                }

                match fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|raw| parse(&raw))
                {
                    Ok(mut usage) => {
                        let captured_at = unix_seconds(modified);
                        usage.captured_at = captured_at;
                        if let Some(quota) = usage.quota.as_mut() {
                            quota.captured_at = captured_at;
                        }
                        self.files.insert(
                            id.to_string(),
                            CachedFile {
                                modified,
                                len: meta.len(),
                                usage,
                            },
                        );
                        outcome.changed.push(id.to_string());
                    }
                    // A half-written or foreign file: keep whatever we had.
                    Err(_) => outcome.errors += 1,
                }
            }
        }

        let before = self.files.len();
        self.files.retain(|id, _| present.iter().any(|p| p == id));
        outcome.removed = before - self.files.len();
        outcome.changed.sort();
        outcome
    }
}

/// A payload older than this, from a session that is no longer listed, is
/// deleted by [`prune`].
pub const PAYLOAD_KEEP: Duration = Duration::from_secs(24 * 3_600);
/// A temporary file older than this was left by an interrupted save.
pub const TEMP_KEEP: Duration = Duration::from_secs(3_600);

/// What [`prune`] deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pruned {
    pub payloads: usize,
    pub temporaries: usize,
}

/// Delete old files from the status folder: payloads older than a day whose
/// session is not in `live`, and temporary files older than an hour. The
/// single newest payload is always kept, so the quota stays known.
///
/// Only regular files directly inside `dir` are touched. Symlinks are never
/// followed and subfolders are never entered. Only the running dashboard
/// calls this, and only for the default folder: a folder given with
/// `--status-dir` may hold fixtures.
pub fn prune(dir: &Path, live: &HashSet<String>, now: SystemTime) -> Pruned {
    let mut pruned = Pruned::default();
    let Ok(entries) = fs::read_dir(dir) else {
        return pruned;
    };

    // (path, session id, modified) for payloads; (path, modified) for temps.
    let mut payloads: Vec<(PathBuf, String, SystemTime)> = Vec::new();
    let mut temporaries: Vec<(PathBuf, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        // `DirEntry::file_type` does not follow symlinks.
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(id) = name.strip_suffix(".json") {
            payloads.push((entry.path(), id.to_string(), modified));
        } else if name.contains(".tmp") {
            temporaries.push((entry.path(), modified));
        }
    }

    let age = |modified: SystemTime| now.duration_since(modified).unwrap_or(Duration::ZERO);
    let newest = payloads
        .iter()
        .max_by_key(|(_, _, modified)| *modified)
        .map(|(path, _, _)| path.clone());
    for (path, id, modified) in &payloads {
        if Some(path) == newest.as_ref() || live.contains(id) || age(*modified) <= PAYLOAD_KEEP {
            continue;
        }
        if fs::remove_file(path).is_ok() {
            pruned.payloads += 1;
        }
    }
    for (path, modified) in &temporaries {
        if age(*modified) > TEMP_KEEP && fs::remove_file(path).is_ok() {
            pruned.temporaries += 1;
        }
    }
    pruned
}

/// The modification time of the newest payload in `dir`, if any. Used by
/// `doctor`.
pub fn newest_payload(dir: &Path) -> Option<SystemTime> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|t| t.is_file())
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(".json"))
        })
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max()
}

fn unix_seconds(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}
