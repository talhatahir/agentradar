//! The sessions table as text.
//!
//! The plain `--once` output and the dashboard both build their cells here,
//! so the two can never disagree about what a row says.

use crate::format;
use crate::model::{
    Pace, Port, Quota, Session, Snapshot, Status, Window, FIVE_HOUR_SECS, SEVEN_DAY_SECS,
};

/// Shown in a cell that has no value.
pub const BLANK: &str = "-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Status,
    Name,
    /// The last part of the session's directory.
    Project,
    Worktree,
    Branch,
    Model,
    Context,
    Tokens,
    Memory,
    /// CPU of the session and everything it started.
    Cpu,
    Ports,
}

impl Column {
    pub const ALL: [Column; 11] = [
        Column::Status,
        Column::Name,
        Column::Project,
        Column::Worktree,
        Column::Branch,
        Column::Model,
        Column::Context,
        Column::Tokens,
        Column::Memory,
        Column::Cpu,
        Column::Ports,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Column::Status => "Status",
            Column::Name => "Name",
            Column::Project => "Folder",
            Column::Worktree => "Worktree",
            Column::Branch => "Branch",
            Column::Model => "Model",
            Column::Context => "Context",
            Column::Tokens => "Tokens",
            Column::Memory => "Mem",
            Column::Cpu => "CPU",
            Column::Ports => "Ports",
        }
    }

    pub fn right_aligned(self) -> bool {
        matches!(
            self,
            Column::Context | Column::Tokens | Column::Memory | Column::Cpu
        )
    }

    /// Whether the column comes from the optional status line capture, and
    /// is missing only because that is off.
    pub fn needs_capture(self) -> bool {
        matches!(self, Column::Model | Column::Context | Column::Tokens)
    }

    /// The cell for one session, or `None` when there is nothing to show.
    pub fn cell(self, session: &Session) -> Option<String> {
        // Names, directories and model names come from outside, and both
        // front ends print what this returns.
        self.raw_cell(session).map(|text| format::printable(&text))
    }

    fn raw_cell(self, session: &Session) -> Option<String> {
        let usage = session.usage.as_ref();
        match self {
            Column::Status => Some(session.status_text()),
            Column::Name => Some(session.display_name()),
            Column::Project => session.project().map(str::to_string),
            Column::Worktree => session.worktree.clone(),
            Column::Branch => session.branch.clone(),
            Column::Model => usage?.model.clone(),
            Column::Context => usage?.context_pct.map(format::percent),
            Column::Tokens => usage?.context_tokens.map(format::tokens),
            Column::Memory => session.process.map(|p| format::bytes(p.mem_bytes)),
            Column::Cpu => session.cpu_pct.map(|pct| format!("{:.0}%", pct.max(0.0))),
            Column::Ports => ports_text(session),
        }
    }
}

/// A session's age, such as `30d 2h`, from when it started.
pub fn age_text(session: &Session, now: u64) -> Option<String> {
    session
        .entry
        .started_at_ms
        .map(|ms| format::duration(format::elapsed(now, ms / 1_000)))
}

/// The ports worth showing for a session: all but those its own process
/// holds, which are the agent's own local port (named after its version
/// by `lsof`), not something the session started. `--json` keeps them.
pub fn shown_ports(session: &Session) -> impl Iterator<Item = &Port> {
    let own = session.entry.pid;
    session
        .ports
        .iter()
        .filter(move |port| Some(port.pid) != own)
}

/// A session's listening ports, such as `5173 9229`, or `None` when it has
/// none (or they are not known). The session's own port is left out.
fn ports_text(session: &Session) -> Option<String> {
    let mut numbers: Vec<u16> = shown_ports(session).map(|p| p.port).collect();
    numbers.sort_unstable();
    numbers.dedup();
    let words: Vec<String> = numbers.iter().map(u16::to_string).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// The columns worth showing: status and name always, the rest only when
/// at least one session has a value for them.
pub fn visible_columns(snapshot: &Snapshot) -> Vec<Column> {
    Column::ALL
        .into_iter()
        .filter(|column| {
            matches!(column, Column::Status | Column::Name)
                || snapshot
                    .sessions
                    .iter()
                    .any(|session| column.cell(session).is_some())
        })
        .collect()
}

/// Says why columns are missing, when the reason is that the optional
/// status line capture is not feeding any data.
pub fn capture_hint(snapshot: &Snapshot, visible: &[Column]) -> Option<String> {
    if snapshot.sessions.is_empty() {
        return None;
    }
    let hidden: Vec<String> = Column::ALL
        .into_iter()
        .filter(|column| column.needs_capture() && !visible.contains(column))
        .map(|column| column.title().to_lowercase())
        .collect();
    (!hidden.is_empty()).then(|| {
        format!(
            "not shown, no data: {}. These come from the optional status line capture; run `agentradar setup`.",
            hidden.join(", ")
        )
    })
}

/// One line saying how many sessions there are and what they are doing.
pub fn summary(snapshot: &Snapshot) -> String {
    let total = snapshot.sessions.len();
    if total == 0 {
        return "no sessions are running".to_string();
    }
    let parts: Vec<String> = [
        (Status::Waiting, "waiting"),
        (Status::Done, "done"),
        (Status::Busy, "busy"),
        (Status::Idle, "idle"),
        (Status::Unknown, "other"),
    ]
    .into_iter()
    .filter_map(|(status, word)| {
        let n = snapshot.count(status);
        (n > 0).then(|| format!("{n} {word}"))
    })
    .collect();
    let noun = if total == 1 { "session" } else { "sessions" };
    format!("{total} {noun}: {}", parts.join(", "))
}

/// The usage limits in words, such as `5h 35% ⇣31%, resets in 1h 41m ·
/// 7d 26% ⇡8%, full in 3d 13h, resets in 5d 17h · read 12s ago`.
pub fn quota_text(quota: &Quota, now: u64) -> Option<String> {
    let mut parts: Vec<String> = quota_windows(quota)
        .into_iter()
        .filter_map(|(label, window, length)| Some(window_text(label, window?, length, now)))
        .collect();
    if parts.is_empty() {
        return None;
    }
    if let Some(at) = quota.captured_at {
        parts.push(format!(
            "read {} ago",
            format::duration(format::elapsed(now, at))
        ));
    }
    Some(parts.join(" · "))
}

/// The two quota windows with their short labels and lengths in seconds.
pub fn quota_windows(quota: &Quota) -> [(&'static str, Option<Window>, u64); 2] {
    [
        ("5h", quota.five_hour, FIVE_HOUR_SECS),
        ("7d", quota.seven_day, SEVEN_DAY_SECS),
    ]
}

/// A pace as an arrow and the points between use and time passed: `⇡8%`
/// when use runs ahead of time, `⇣31%` when behind.
pub fn pace_text(pace: Pace) -> String {
    let arrow = if pace.delta > 0.0 { '⇡' } else { '⇣' };
    format!("{arrow}{}", format::percent(pace.delta.abs()))
}

/// When a window fills at the rate so far: `full in 3d 13h`.
pub fn full_in_text(seconds: u64) -> String {
    format!("full in {}", format::duration(seconds))
}

fn window_text(label: &str, window: Window, length: u64, now: u64) -> String {
    let used = format::percent(window.used_pct);
    match window.resets_at {
        Some(at) if at > now => {
            let mut text = format!("{label} {used}");
            if let Some(pace) = window.pace(length, now) {
                text.push(' ');
                text.push_str(&pace_text(pace));
                if let Some(secs) = pace.full_in {
                    text.push_str(", ");
                    text.push_str(&full_in_text(secs));
                }
            }
            text.push_str(&format!(", resets in {}", format::duration(at - now)));
            text
        }
        // The window has rolled over since the figure was captured, so the
        // figure no longer describes the current window.
        Some(at) => format!(
            "{label} reset {} ago (was {used})",
            format::duration(now - at)
        ),
        None => format!("{label} {used}"),
    }
}

/// The whole table as plain text, for `--once`. `now` is Unix seconds.
pub fn render_plain(snapshot: &Snapshot, now: u64) -> String {
    let mut out = String::new();
    out.push_str(&summary(snapshot));
    out.push('\n');
    if let Some(quota) = snapshot.quota.as_ref().and_then(|q| quota_text(q, now)) {
        out.push_str("quota: ");
        out.push_str(&quota);
        out.push('\n');
    }
    if let Some(label) = snapshot.login.as_ref().and_then(|l| l.label()) {
        out.push_str("login: ");
        out.push_str(&label);
        out.push('\n');
    }
    if snapshot.sessions.is_empty() {
        return out;
    }

    let columns = visible_columns(snapshot);
    let rows: Vec<Vec<String>> = snapshot
        .sessions
        .iter()
        .map(|session| {
            columns
                .iter()
                .map(|column| column.cell(session).unwrap_or_else(|| BLANK.to_string()))
                .collect()
        })
        .collect();
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(i, column)| {
            rows.iter()
                .map(|row| row[i].chars().count())
                .chain([column.title().chars().count()])
                .max()
                .unwrap_or(0)
        })
        .collect();

    out.push('\n');
    let titles: Vec<String> = columns
        .iter()
        .map(|column| column.title().to_uppercase())
        .collect();
    push_row(&mut out, &columns, &widths, &titles);
    for row in &rows {
        push_row(&mut out, &columns, &widths, row);
    }

    if let Some(hint) = capture_hint(snapshot, &columns) {
        out.push('\n');
        out.push_str(&hint);
        out.push('\n');
    }
    out
}

fn push_row(out: &mut String, columns: &[Column], widths: &[usize], cells: &[String]) {
    let mut line = String::new();
    for ((column, width), cell) in columns.iter().zip(widths).zip(cells) {
        if !line.is_empty() {
            line.push_str("  ");
        }
        let pad = " ".repeat(width.saturating_sub(cell.chars().count()));
        if column.right_aligned() {
            line.push_str(&pad);
            line.push_str(cell);
        } else {
            line.push_str(cell);
            line.push_str(&pad);
        }
    }
    out.push_str(line.trim_end());
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_003_900;

    fn demo(name: &str) -> Session {
        crate::demo::snapshot(NOW)
            .sessions
            .into_iter()
            .find(|s| s.display_name() == name)
            .unwrap()
    }

    #[test]
    fn the_sessions_own_port_is_left_out_of_the_ports_cell() {
        let a1 = demo("demo-shop-a1");
        assert!(a1.ports.iter().any(|p| Some(p.pid) == a1.entry.pid));
        assert_eq!(Column::Ports.cell(&a1).as_deref(), Some("5173 9229"));

        // Its only port is its own: nothing to show.
        let b2 = demo("demo-shop-b2");
        assert_eq!(b2.ports.len(), 1);
        assert_eq!(Column::Ports.cell(&b2), None);
    }

    #[test]
    fn no_shown_port_anywhere_hides_the_ports_column() {
        let mut snapshot = crate::demo::snapshot(NOW);
        for session in &mut snapshot.sessions {
            let own = session.entry.pid;
            session.ports.retain(|p| Some(p.pid) == own);
        }
        assert!(snapshot.sessions.iter().any(|s| !s.ports.is_empty()));
        assert!(!visible_columns(&snapshot).contains(&Column::Ports));
    }

    #[test]
    fn plain_text_keeps_the_percentage_and_draws_no_bars_or_notes() {
        let text = render_plain(&crate::demo::snapshot(NOW), NOW);
        assert!(!text.contains(['█', '░']), "{text}");
        assert!(!text.contains('└'), "{text}");
        let b2 = text.lines().find(|l| l.contains("demo-shop-b2")).unwrap();
        assert!(b2.contains("  31%  "), "{b2}");
        assert_eq!(Column::Context.cell(&demo("demo-docs-c3")), None);
    }
}
