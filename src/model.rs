//! The merged view of the world that every front end reads.
//!
//! Every field that comes from outside is optional: a source that stops
//! reporting something blanks one cell and never breaks a row.

use serde::Serialize;

/// What a session is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Waiting,
    /// Finished a run while the dashboard watched, and not looked at since.
    /// The agent CLI reports such a session as idle; only the running
    /// dashboard tells the two apart.
    Done,
    Busy,
    Idle,
    Unknown,
}

impl Status {
    /// Map the raw status word from the session list. Anything unrecognised,
    /// including a status added by a newer version, is `Unknown`.
    pub fn parse(raw: Option<&str>) -> Self {
        match raw {
            Some("waiting") => Self::Waiting,
            Some("busy") => Self::Busy,
            Some("idle") => Self::Idle,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Done => "done",
            Self::Busy => "busy",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }
}

/// One row of the session list, as reported by the agent CLI.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AgentEntry {
    pub session_id: Option<String>,
    pub pid: Option<u32>,
    pub name: Option<String>,
    pub cwd: Option<String>,
    /// `interactive` or `background`.
    pub kind: Option<String>,
    /// Raw status word; see [`Status::parse`]. Serialised as `raw_status`
    /// so it cannot collide with the interpreted `status` of a [`Session`].
    #[serde(rename = "raw_status")]
    pub status: Option<String>,
    pub waiting_for: Option<String>,
    /// Unix time in milliseconds.
    pub started_at_ms: Option<u64>,
    pub background_id: Option<String>,
    pub background_state: Option<String>,
}

impl AgentEntry {
    /// Something that names this session across reads of the session list:
    /// its session id, or its process id when it has none.
    pub fn key(&self) -> Option<String> {
        self.session_id
            .clone()
            .or_else(|| self.pid.map(|pid| format!("pid {pid}")))
    }

    /// The session's name, or the start of its id when it has none.
    pub fn display_name(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match &self.session_id {
            Some(id) => id.chars().take(8).collect(),
            None => "(unnamed)".to_string(),
        }
    }
}

/// One rate-limit window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Window {
    pub used_pct: f64,
    /// Unix time in seconds.
    pub resets_at: Option<u64>,
}

/// Length of the five-hour usage window, in seconds.
pub const FIVE_HOUR_SECS: u64 = 5 * 3_600;
/// Length of the weekly usage window, in seconds.
pub const SEVEN_DAY_SECS: u64 = 7 * 86_400;

/// Pace is not worked out until this share of a window has passed: early
/// on, a few requests swing it wildly.
pub const PACE_MIN_ELAPSED: f64 = 0.05;
/// A use within this many points of the time passed is on pace, and no
/// pace is shown.
pub const ON_PACE: f64 = 2.0;

/// How a window's use compares with how much of it has passed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    /// Percentage points used minus percentage of the window passed:
    /// positive when use runs ahead of time, negative when behind.
    pub delta: f64,
    /// When ahead: seconds until use reaches 100% if it goes on at the same
    /// rate, when that comes before the window resets.
    pub full_in: Option<u64>,
}

impl Window {
    /// The window's pace at `now`, for a window `length` seconds long.
    /// `None` when the reset time is not known or has passed, when less
    /// than [`PACE_MIN_ELAPSED`] of the window has passed, and when use is
    /// on pace (within [`ON_PACE`] points).
    pub fn pace(self, length: u64, now: u64) -> Option<Pace> {
        let at = self.resets_at.filter(|&at| at > now)?;
        if length == 0 || !self.used_pct.is_finite() {
            return None;
        }
        let elapsed_secs = length.saturating_sub(at - now);
        let elapsed = (elapsed_secs as f64 / length as f64).clamp(0.0, 1.0);
        if elapsed < PACE_MIN_ELAPSED {
            return None;
        }
        let delta = self.used_pct - elapsed * 100.0;
        if delta.abs() < ON_PACE {
            return None;
        }
        let full_in = (delta > 0.0 && self.used_pct > 0.0 && self.used_pct < 100.0)
            // At `used / elapsed` per second, the rest takes this long.
            .then(|| (100.0 - self.used_pct) * elapsed_secs as f64 / self.used_pct)
            .filter(|&secs| secs < (at - now) as f64)
            .map(|secs| secs as u64);
        Some(Pace { delta, full_in })
    }
}

/// Account-wide usage limits. Absent on plans that do not report them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Quota {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    /// When the payload carrying these numbers was captured, Unix seconds.
    pub captured_at: Option<u64>,
}

impl Quota {
    pub fn is_empty(&self) -> bool {
        self.five_hour.is_none() && self.seven_day.is_none()
    }
}

/// How the tokens of the latest request split up, as the payload's
/// `context_window.current_usage` reports them. Each count is optional.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Tokens {
    pub input: Option<u64>,
    pub output: Option<u64>,
    /// Tokens written to the prompt cache.
    pub cache_write: Option<u64>,
    /// Tokens read from the prompt cache.
    pub cache_read: Option<u64>,
}

impl Tokens {
    pub fn is_empty(&self) -> bool {
        self.input.is_none()
            && self.output.is_none()
            && self.cache_write.is_none()
            && self.cache_read.is_none()
    }
}

/// What a session's status line payload says about it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Usage {
    pub session_id: Option<String>,
    /// Version of the agent CLI running this session. Sessions started at
    /// different times can run different versions side by side.
    pub version: Option<String>,
    /// The session's name as the status line has it: the one given with
    /// `--name` or `/rename`, otherwise the title Claude Code writes from
    /// the first prompt. Absent while the session has neither.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_name: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub context_pct: Option<f64>,
    /// Size of the context window in tokens.
    pub context_window: Option<u64>,
    /// Tokens currently in the context window.
    pub context_tokens: Option<u64>,
    /// The latest request's tokens, split by kind.
    pub tokens: Option<Tokens>,
    pub quota: Option<Quota>,
    /// When the payload was captured, Unix seconds.
    pub captured_at: Option<u64>,
    /// Time the session has spent waiting on API requests, in total,
    /// milliseconds. It only grows.
    pub api_ms: Option<u64>,
    /// Lines of code the session has added and removed, in total.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines_added: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines_removed: Option<u64>,
    /// Whether extended thinking is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    /// Whether fast mode is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    /// The output style's name, such as `default` or `Explanatory`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_style: Option<String>,
}

/// Live facts about a session's process.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct ProcInfo {
    /// Share of one core, 0–100 and above for several cores. `None` until
    /// the process has been sampled twice, since usage is a difference
    /// between two samples.
    pub cpu_pct: Option<f32>,
    /// Resident memory.
    pub mem_bytes: u64,
}

/// A process started, directly or further down, by a session's process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChildProc {
    pub pid: u32,
    pub name: String,
    /// Resident memory.
    pub mem_bytes: u64,
    /// When the process started, Unix seconds.
    pub started_at: u64,
    /// The command line, program name first without its folder, such as
    /// `cargo build --release`. Shown on screen only: arguments can hold
    /// secrets, so it is never written to `--json` output.
    #[serde(skip)]
    pub command: Option<String>,
}

/// A TCP port a session's process, or one of its descendants, listens on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Port {
    pub port: u16,
    pub pid: u32,
    /// The listening program's name, as `lsof` reports it.
    pub command: Option<String>,
}

/// A port still listening after the session that opened it has ended.
///
/// Only ports the dashboard saw under a session while it was running are
/// reported; see [`crate::sources::ports::Tracker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrphanPort {
    pub port: u16,
    pub pid: u32,
    pub command: Option<String>,
    /// The display name of the session it was opened under.
    pub session_name: String,
    /// When that session was first seen missing from the session list,
    /// Unix seconds.
    pub ended_at: u64,
}

/// One session with everything known about it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Session {
    #[serde(flatten)]
    pub entry: AgentEntry,
    pub status: Status,
    pub usage: Option<Usage>,
    pub process: Option<ProcInfo>,
    pub branch: Option<String>,
    /// `main` for a repository's own folder, the worktree's name for a
    /// linked git worktree; `None` outside a repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// Descendant processes, largest memory first.
    pub children: Vec<ChildProc>,
    /// Listening ports of the session's process tree, by port number.
    pub ports: Vec<Port>,
    /// Context percentages, oldest first, one per new payload while the
    /// dashboard has been running. Empty in one-shot output.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<f32>,
    /// The run a `done` session finished. Only the running dashboard
    /// knows it.
    #[serde(skip)]
    pub finish: Option<Finish>,
    /// CPU of the session's process and everything it started, added up,
    /// in percent of one core (so above 100 on several cores). `None`
    /// until the session's process has been sampled twice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_pct: Option<f32>,
    /// Whether the session runs inside the Claude Desktop app rather than
    /// a terminal, as its parent processes show.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub desktop: bool,
}

/// A run, from when the dashboard saw a session go busy to when it went
/// idle again, and the session's totals when it started, to compare with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Finish {
    /// When the session went busy, Unix seconds.
    pub started: u64,
    /// When it went idle again; `None` while it is still busy.
    pub ended: Option<u64>,
    /// Lines added and removed in total when the run started.
    pub lines: Option<(u64, u64)>,
}

impl Finish {
    /// A run starting now, from the session's totals.
    pub fn start(usage: Option<&Usage>, now: u64) -> Self {
        Self {
            started: now,
            ended: None,
            lines: usage.and_then(|u| Some((u.lines_added?, u.lines_removed?))),
        }
    }

    /// `finished 4m ago · worked 6m · +312 −87`: what the
    /// run did, measured against `usage`, the session's totals now. Parts
    /// that are not known, or are zero, are left out.
    pub fn summary(&self, usage: Option<&Usage>, now: u64) -> String {
        let mut parts = Vec::new();
        if let Some(ended) = self.ended {
            parts.push(format!(
                "finished {} ago",
                crate::format::duration(now.saturating_sub(ended))
            ));
            let worked = ended.saturating_sub(self.started);
            if worked > 0 {
                parts.push(format!("worked {}", crate::format::duration(worked)));
            }
        }
        let now_lines = usage.and_then(|u| Some((u.lines_added?, u.lines_removed?)));
        if let (Some((added, removed)), Some((was_added, was_removed))) = (now_lines, self.lines) {
            let added = added.saturating_sub(was_added);
            let removed = removed.saturating_sub(was_removed);
            if added > 0 || removed > 0 {
                parts.push(format!("+{added} \u{2212}{removed}"));
            }
        }
        parts.join(" · ")
    }
}

impl Session {
    /// The word shown in the status column: `waiting`, `busy` or `idle`. A
    /// session whose status is not one we know shows whatever the agent CLI
    /// reported instead.
    pub fn status_text(&self) -> String {
        match self.status {
            Status::Unknown => self
                .entry
                .status
                .clone()
                .or_else(|| self.entry.background_state.clone())
                .unwrap_or_else(|| Status::Unknown.label().to_string()),
            status => status.label().to_string(),
        }
    }

    /// The status with what a waiting session waits for, when that is
    /// known: `waiting: permission prompt`. For the detail panel, which has
    /// room for it. The table shows [`Self::status_text`] in its status
    /// column and what the session waits for on a line under the row.
    pub fn status_detail(&self) -> String {
        match (self.status, &self.entry.waiting_for) {
            (Status::Waiting, Some(what)) => format!("{}: {what}", self.status_text()),
            _ => self.status_text(),
        }
    }

    /// Something that names this session across reads of the session list:
    /// its session id, or its process id when it has none.
    pub fn key(&self) -> Option<String> {
        self.entry.key()
    }

    /// The session's name, or the start of its id when it has none.
    /// The status line's session name when there is one, as it is the
    /// session's own name or a title written from its first prompt;
    /// otherwise the session list's name, which for a session nobody named
    /// is only its folder and a short suffix (`my-app-3f`).
    pub fn display_name(&self) -> String {
        self.usage
            .as_ref()
            .and_then(|usage| usage.session_name.as_deref())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map_or_else(|| self.entry.display_name(), str::to_string)
    }

    /// Last component of the working directory, used as the project name.
    pub fn project(&self) -> Option<&str> {
        let cwd = self.entry.cwd.as_deref()?;
        let trimmed = cwd.trim_end_matches('/');
        let name = trimmed.rsplit('/').next()?;
        (!name.is_empty()).then_some(name)
    }
}

/// Everything the dashboard shows at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub sessions: Vec<Session>,
    pub quota: Option<Quota>,
    /// Ports left listening by sessions that have ended, by port number.
    pub orphan_ports: Vec<OrphanPort>,
    /// Whether listening ports have been read successfully. While false,
    /// an empty `ports` list means "not known", not "none".
    pub ports_known: bool,
    /// How the agent CLI is signed in, when that could be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<Login>,
}

/// How the agent CLI is signed in, from `claude auth status`. Never holds
/// the email address or organisation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Login {
    /// `claude.ai`, `api_key`, `api_key_helper`, `oauth_token`,
    /// `third_party` or `none`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logged_in: Option<bool>,
    /// Who serves the requests, such as `firstParty` or `bedrock`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The subscription, such as `pro`, `max` or `team`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription: Option<String>,
}

impl Login {
    /// Whether the CLI says it is signed out.
    pub fn signed_out(&self) -> bool {
        self.logged_in == Some(false) || self.method.as_deref() == Some("none")
    }

    /// `Claude Team plan`, `API key`, `Bedrock`, `not logged in`: how the
    /// sessions are paid for, in a few words. `None` when the method is
    /// one this version does not know.
    pub fn label(&self) -> Option<String> {
        if self.signed_out() {
            return Some("not logged in".to_string());
        }
        let provider = self.provider.as_deref().map(str::to_ascii_lowercase);
        match provider.as_deref() {
            Some("bedrock") => return Some("Bedrock".to_string()),
            Some("vertex") => return Some("Vertex".to_string()),
            Some("foundry") => return Some("Foundry".to_string()),
            _ => {}
        }
        match self.method.as_deref()? {
            "claude.ai" => Some(match self.subscription.as_deref() {
                Some(plan) => format!("Claude {} plan", capitalised(plan)),
                None => "Claude subscription".to_string(),
            }),
            "api_key" | "api_key_helper" => Some("API key".to_string()),
            "oauth_token" => Some("OAuth token".to_string()),
            "third_party" => Some("cloud provider".to_string()),
            _ => None,
        }
    }
}

/// `team` as `Team`.
fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl Snapshot {
    pub fn count(&self, status: Status) -> usize {
        self.sessions.iter().filter(|s| s.status == status).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_reads_as_how_sessions_are_paid_for() {
        let login = |method: Option<&str>, provider: Option<&str>, plan: Option<&str>| Login {
            method: method.map(str::to_string),
            logged_in: Some(true),
            provider: provider.map(str::to_string),
            subscription: plan.map(str::to_string),
        };
        let cases = [
            (
                login(Some("claude.ai"), Some("firstParty"), Some("team")),
                Some("Claude Team plan"),
            ),
            (
                login(Some("claude.ai"), None, Some("max")),
                Some("Claude Max plan"),
            ),
            (
                login(Some("claude.ai"), None, None),
                Some("Claude subscription"),
            ),
            (login(Some("api_key"), None, None), Some("API key")),
            (login(Some("api_key_helper"), None, None), Some("API key")),
            (login(Some("oauth_token"), None, None), Some("OAuth token")),
            (
                login(Some("third_party"), None, None),
                Some("cloud provider"),
            ),
            (
                login(Some("third_party"), Some("bedrock"), None),
                Some("Bedrock"),
            ),
            (login(Some("none"), None, None), Some("not logged in")),
            (login(Some("something_new"), None, None), None),
            (login(None, None, None), None),
        ];
        for (login, label) in cases {
            assert_eq!(login.label().as_deref(), label, "{login:?}");
        }
        let out = Login {
            logged_in: Some(false),
            ..login(Some("claude.ai"), None, Some("pro"))
        };
        assert!(out.signed_out());
        assert_eq!(out.label().as_deref(), Some("not logged in"));
    }

    #[test]
    fn the_status_line_session_name_wins_over_the_default_name() {
        // Nobody named it: the session list has only the folder and a
        // suffix, the status line the title written from the first prompt.
        let mut s = session("idle", None);
        s.entry.name = Some("demo-app-3f".into());
        assert_eq!(s.display_name(), "demo-app-3f", "no status line data");
        let titled = |name: Option<&str>| Usage {
            session_name: name.map(String::from),
            ..Usage::default()
        };
        s.usage = Some(titled(None));
        assert_eq!(s.display_name(), "demo-app-3f", "no title yet");
        s.usage = Some(titled(Some("Demo login fix")));
        assert_eq!(s.display_name(), "Demo login fix");
        s.usage = Some(titled(Some("  \n ")));
        assert_eq!(s.display_name(), "demo-app-3f", "a blank title is ignored");
        s.usage = Some(titled(Some(" Demo login fix ")));
        assert_eq!(s.display_name(), "Demo login fix");
    }

    fn session(status: &str, waiting_for: Option<&str>) -> Session {
        Session {
            entry: AgentEntry {
                name: Some("demo-one".into()),
                status: Some(status.into()),
                waiting_for: waiting_for.map(String::from),
                ..AgentEntry::default()
            },
            status: Status::parse(Some(status)),
            usage: None,
            process: None,
            branch: None,
            worktree: None,
            children: Vec::new(),
            ports: Vec::new(),
            history: Vec::new(),
            finish: None,
            cpu_pct: None,
            desktop: false,
        }
    }

    const NOW: u64 = 1_700_003_900;

    fn window(used_pct: f64, resets_in: u64) -> Window {
        Window {
            used_pct,
            resets_at: Some(NOW + resets_in),
        }
    }

    #[test]
    fn pace_compares_use_with_the_time_passed() {
        // 3h 20m of 5h passed (two thirds): 35% used is 32 points behind.
        let pace = window(35.0, 6_000).pace(FIVE_HOUR_SECS, NOW).unwrap();
        assert!((pace.delta - (35.0 - 200.0 / 3.0)).abs() < 1e-9, "{pace:?}");
        assert_eq!(pace.full_in, None, "behind never fills early");

        // A quarter of the week passed, 40% used: 15 ahead, and at that
        // rate full in (60 / 40) × 42h = 63h, before the reset in 126h.
        let pace = window(40.0, SEVEN_DAY_SECS * 3 / 4)
            .pace(SEVEN_DAY_SECS, NOW)
            .unwrap();
        assert!((pace.delta - 15.0).abs() < 1e-9, "{pace:?}");
        assert_eq!(pace.full_in, Some(63 * 3_600));
    }

    #[test]
    fn on_pace_is_not_reported() {
        // Half the window passed.
        assert_eq!(window(51.9, 9_000).pace(FIVE_HOUR_SECS, NOW), None);
        assert_eq!(window(48.1, 9_000).pace(FIVE_HOUR_SECS, NOW), None);
        assert!(window(52.0, 9_000).pace(FIVE_HOUR_SECS, NOW).is_some());
        assert!(window(48.0, 9_000).pace(FIVE_HOUR_SECS, NOW).is_some());
    }

    #[test]
    fn pace_needs_a_future_reset_and_enough_time_passed() {
        let unknown = Window {
            used_pct: 50.0,
            resets_at: None,
        };
        assert_eq!(unknown.pace(FIVE_HOUR_SECS, NOW), None);
        // Reset already passed: the figure is from the old window.
        let rolled = Window {
            used_pct: 50.0,
            resets_at: Some(NOW - 1),
        };
        assert_eq!(rolled.pace(FIVE_HOUR_SECS, NOW), None);
        // 4% of the window passed: too early to say.
        assert_eq!(window(30.0, 17_280).pace(FIVE_HOUR_SECS, NOW), None);
        // 5% passed: early, but counted.
        assert!(window(30.0, 17_100).pace(FIVE_HOUR_SECS, NOW).is_some());
        // A reset further off than the window is long clamps to none
        // passed.
        assert_eq!(window(30.0, 20_000).pace(FIVE_HOUR_SECS, NOW), None);
        assert_eq!(window(f64::NAN, 9_000).pace(FIVE_HOUR_SECS, NOW), None);
    }

    #[test]
    fn a_full_or_over_window_has_no_full_in_time() {
        for used in [100.0, 150.0] {
            let pace = window(used, 9_000).pace(FIVE_HOUR_SECS, NOW).unwrap();
            assert!(pace.delta > 0.0);
            assert_eq!(pace.full_in, None, "{used}");
        }
    }

    #[test]
    fn only_the_detail_text_says_what_a_session_waits_for() {
        let waiting = session("waiting", Some("permission prompt"));
        assert_eq!(waiting.status_text(), "waiting");
        assert_eq!(waiting.status_detail(), "waiting: permission prompt");

        for (status, text) in [
            (session("waiting", None), "waiting"),
            (session("busy", None), "busy"),
            (session("idle", None), "idle"),
        ] {
            assert_eq!(status.status_text(), text);
            assert_eq!(status.status_detail(), text);
        }
    }
}
