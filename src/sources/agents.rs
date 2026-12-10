//! The session list, read from `claude agents --json`.
//!
//! This is the interface the agent CLI documents for reading session state
//! from outside. It is the only source the dashboard cannot do without.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use super::json;
use super::subprocess::{self, RunError};
use crate::model::AgentEntry;

/// Fields every entry is expected to carry.
pub const ALWAYS_FIELDS: [&str; 3] = ["cwd", "kind", "startedAt"];

/// Fields a running session is expected to carry.
pub const LIVE_FIELDS: [&str; 3] = ["pid", "sessionId", "status"];

/// Fields that appear only for some sessions.
pub const OPTIONAL_FIELDS: [&str; 4] = ["id", "name", "state", "waitingFor"];

/// The `kind` of a session attached to a terminal, which is always running.
const INTERACTIVE: &str = "interactive";

/// Environment variable that overrides the CLI binary to run.
pub const BINARY_ENV: &str = "AGENTRADAR_CLAUDE";

const DEFAULT_BINARY: &str = "claude";

/// The parsed session list plus what was seen while parsing it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentsReport {
    pub entries: Vec<AgentEntry>,
    /// How many entries carried each field name. Used to detect drift.
    pub seen_fields: BTreeMap<String, usize>,
    /// The same count over interactive sessions only.
    pub interactive_fields: BTreeMap<String, usize>,
    /// How many entries were interactive sessions.
    pub interactive: usize,
    /// Array elements that were not objects and were ignored.
    pub skipped: usize,
}

impl AgentsReport {
    /// Expected fields that were not seen at all: a sign the format has
    /// changed. A field counts as missing only when some entry should have
    /// carried it, so an empty list proves nothing, and a list without a
    /// running session says nothing about the fields only those carry.
    pub fn missing_core_fields(&self) -> Vec<&'static str> {
        let mut missing: Vec<&'static str> = Vec::new();
        if !self.entries.is_empty() {
            missing.extend(
                ALWAYS_FIELDS
                    .into_iter()
                    .filter(|field| !self.seen_fields.contains_key(*field)),
            );
        }
        if self.interactive > 0 {
            missing.extend(
                LIVE_FIELDS
                    .into_iter()
                    .filter(|field| !self.interactive_fields.contains_key(*field)),
            );
        }
        missing.sort_unstable();
        missing
    }

    /// Field names this version of the dashboard does not know about.
    pub fn unknown_fields(&self) -> Vec<&str> {
        self.seen_fields
            .keys()
            .map(String::as_str)
            .filter(|field| !is_known(field))
            .collect()
    }
}

/// Every field name this version of the dashboard understands.
pub fn known_fields() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = ALWAYS_FIELDS
        .into_iter()
        .chain(LIVE_FIELDS)
        .chain(OPTIONAL_FIELDS)
        .collect();
    all.sort_unstable();
    all
}

fn is_known(field: &str) -> bool {
    ALWAYS_FIELDS.contains(&field)
        || LIVE_FIELDS.contains(&field)
        || OPTIONAL_FIELDS.contains(&field)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentsError {
    /// The CLI binary does not exist where we looked for it.
    NotInstalled(String),
    /// The binary could not be started for another reason.
    Spawn(String),
    /// It ran but exited with an error, as an older version without
    /// `agents --json` would.
    Failed {
        code: Option<i32>,
        stderr: String,
    },
    TimedOut(Duration),
    /// It ran but did not print a JSON array.
    BadOutput(String),
    /// A saved copy of the session list could not be read.
    Unreadable(String),
}

impl fmt::Display for AgentsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled(binary) => {
                write!(f, "the agent CLI (`{binary}`) was not found")
            }
            Self::Spawn(reason) => write!(f, "could not start the agent CLI: {reason}"),
            Self::Failed { code, stderr } => {
                let code = code.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
                let detail = stderr.lines().next().unwrap_or("").trim();
                write!(
                    f,
                    "`agents --json` exited with {code}; this version of the agent CLI may be too old to support it"
                )?;
                if !detail.is_empty() {
                    write!(f, " ({detail})")?;
                }
                Ok(())
            }
            Self::TimedOut(limit) => {
                write!(f, "`agents --json` did not finish within {limit:?}")
            }
            Self::BadOutput(reason) => {
                write!(f, "`agents --json` printed something unexpected: {reason}")
            }
            Self::Unreadable(reason) => write!(f, "could not read the session list: {reason}"),
        }
    }
}

impl std::error::Error for AgentsError {}

/// Parse the output of `claude agents --json`.
///
/// Entries are kept even when fields are missing or oddly typed; only
/// elements that are not JSON objects are dropped.
pub fn parse(raw: &str) -> Result<AgentsReport, AgentsError> {
    let value: Value = serde_json::from_str(raw.trim())
        .map_err(|e| AgentsError::BadOutput(format!("not valid JSON: {e}")))?;
    let Value::Array(items) = value else {
        return Err(AgentsError::BadOutput(
            "expected a JSON array of sessions".to_string(),
        ));
    };

    let mut report = AgentsReport::default();
    for item in &items {
        let Some(object) = item.as_object() else {
            report.skipped += 1;
            continue;
        };
        let interactive = object.get("kind").and_then(Value::as_str) == Some(INTERACTIVE);
        if interactive {
            report.interactive += 1;
        }
        for key in object.keys() {
            *report.seen_fields.entry(key.clone()).or_default() += 1;
            if interactive {
                *report.interactive_fields.entry(key.clone()).or_default() += 1;
            }
        }
        report.entries.push(AgentEntry {
            session_id: json::text(item, "sessionId"),
            pid: json::uint(item, "pid").and_then(|pid| u32::try_from(pid).ok()),
            name: json::text(item, "name"),
            cwd: json::text(item, "cwd"),
            kind: json::text(item, "kind"),
            status: json::text(item, "status"),
            waiting_for: json::text(item, "waitingFor"),
            started_at_ms: json::uint(item, "startedAt"),
            background_id: json::text(item, "id"),
            background_state: json::text(item, "state"),
        });
    }
    Ok(report)
}

/// Where the session list is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Run the agent CLI.
    Cli,
    /// Read a saved copy of its output. Used by tests and demos.
    File(PathBuf),
}

impl Source {
    pub fn read(&self, timeout: Duration) -> Result<AgentsReport, AgentsError> {
        match self {
            Self::Cli => fetch(timeout),
            Self::File(path) => {
                let raw = std::fs::read_to_string(path)
                    .map_err(|e| AgentsError::Unreadable(format!("{}: {e}", path.display())))?;
                parse(&raw)
            }
        }
    }
}

/// Run `claude agents --json` and parse what it prints.
pub fn fetch(timeout: Duration) -> Result<AgentsReport, AgentsError> {
    parse(&run(&["agents", "--json"], timeout)?)
}

/// The version the installed agent CLI reports, such as `1.2.3`.
pub fn cli_version(timeout: Duration) -> Option<String> {
    let printed = run(&["--version"], timeout).ok()?;
    let word = printed.split_whitespace().next()?;
    Some(word.to_string())
}

/// Run the agent CLI with a time limit and return what it printed.
fn run(args: &[&str], timeout: Duration) -> Result<String, AgentsError> {
    let binary = std::env::var(BINARY_ENV).unwrap_or_else(|_| DEFAULT_BINARY.to_string());
    let finished =
        subprocess::run(binary.as_ref(), args, timeout).map_err(|error| match error {
            RunError::NotFound => AgentsError::NotInstalled(binary.clone()),
            RunError::Spawn(reason) => AgentsError::Spawn(reason),
            RunError::TimedOut => AgentsError::TimedOut(timeout),
        })?;
    if !finished.success() {
        return Err(AgentsError::Failed {
            code: finished.code,
            stderr: finished.stderr,
        });
    }
    Ok(finished.stdout)
}
