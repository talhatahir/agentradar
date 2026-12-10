//! The detail panel: everything known about the selected session, in a box
//! under the table.
//!
//! Each line is left out when it has nothing to say, and the panel is as
//! tall as its lines.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Padding, Paragraph};
use ratatui::Frame;

use super::bars;
use super::text;
use super::theme::Palette;
use crate::config::Settings;
use crate::format;
use crate::model::{Session, Snapshot, Status, Usage};
use crate::table;

/// Columns taken by the label at the start of each line.
const LABEL: usize = 11;
/// Cells in the context gauge when there is room.
const GAUGE: usize = 30;
/// The history line is never squeezed below this many cells to keep its
/// explanation.
const NARROWEST_SPARK: usize = 8;
/// Columns taken by the border and the padding inside it.
const FRAME: usize = 4;

const NO_PAYLOAD: &str = "no status line data for this session; run agentradar setup";
/// Claude Desktop runs no status line, so `setup` cannot help there.
const NO_PAYLOAD_DESKTOP: &str = "Claude Desktop sends no status line data";
const NOTHING: &str = "nothing more is known about this session";
const HISTORY_NOTE: &str = "context since the dashboard started";
const HISTORY_EMPTY: &str = "fills in as the session works";

/// The panel for one session, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub title: Line<'static>,
    pub lines: Vec<Line<'static>>,
}

impl Panel {
    /// Rows the panel takes, border included.
    pub fn height(&self) -> u16 {
        self.lines.len().min(1_000) as u16 + 2
    }
}

fn labelled(label: &str, mut content: Vec<Span<'static>>, palette: Palette) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("{label:<LABEL$}"), palette.dim())];
    spans.append(&mut content);
    Line::from(spans)
}

/// `121k of 1.0M`, or as much of it as is known.
fn amount(usage: &Usage) -> Option<String> {
    match (usage.context_tokens, usage.context_window) {
        (Some(used), Some(window)) => Some(format!(
            "{} of {}",
            format::tokens(used),
            format::tokens(window)
        )),
        (Some(used), None) => Some(format::tokens(used)),
        (None, Some(window)) => Some(format!("{} window", format::tokens(window))),
        (None, None) => None,
    }
}

fn context_line(usage: &Usage, room: usize, palette: Palette) -> Option<Line<'static>> {
    let pct = usage.context_pct.or_else(|| {
        let (used, window) = (usage.context_tokens?, usage.context_window?);
        (window > 0).then(|| used as f64 / window as f64 * 100.0)
    });
    let amount = amount(usage);
    let Some(pct) = pct else {
        return amount.map(|amount| labelled("context", vec![amount.into()], palette));
    };

    let figure = format::percent(pct);
    let tail = amount.as_ref().map_or(0, |a| 3 + text::width(a));
    let after_gauge = 1 + text::width(&figure);
    // Give the gauge up to 30 cells, keeping the amount while the gauge
    // can still have eight.
    let (cells, amount) = if room >= NARROWEST_SPARK + after_gauge + tail {
        ((room - after_gauge - tail).min(GAUGE), amount)
    } else {
        (room.saturating_sub(after_gauge).min(GAUGE), None)
    };
    let mut content = bars::bar(pct, cells, palette);
    if cells > 0 {
        content.push(" ".into());
    }
    content.push(Span::styled(figure, palette.level(pct)));
    if let Some(amount) = amount {
        content.push("   ".into());
        content.push(amount.into());
    }
    Some(labelled("context", content, palette))
}

/// Cut `spans` to `max` columns, ending in an ellipsis when cut, keeping
/// each part's style.
fn shorten_spans(spans: Vec<Span<'static>>, max: usize) -> Vec<Span<'static>> {
    let whole: usize = spans.iter().map(|s| text::width(&s.content)).sum();
    if whole <= max {
        return spans;
    }
    if max == 0 {
        return Vec::new();
    }
    let mut left = max - 1;
    let mut kept = Vec::new();
    for span in spans {
        let width = text::width(&span.content);
        if width <= left {
            left -= width;
            kept.push(span);
            continue;
        }
        let mut part = String::new();
        for ch in span.content.chars() {
            let mut longer = part.clone();
            longer.push(ch);
            if text::width(&longer) > left {
                break;
            }
            part = longer;
        }
        let part = part.trim_end();
        if !part.is_empty() {
            kept.push(Span::styled(part.to_string(), span.style));
        }
        break;
    }
    kept.push("…".into());
    kept
}

/// How the latest request's tokens split up, on one line:
///
/// ```text
/// tokens     input 400 · output 800 · cache write 1.6k · cache read 118k
/// ```
///
/// Each count is coloured by its kind: input in the text colour, output
/// purple, cache writes yellow (they cost extra) and cache reads green (the
/// cheap case). The names and separators stay plain. Kinds that are not
/// known are left out, and so is the whole line when none is. On a narrow
/// panel the line is cut to fit.
fn tokens_line(usage: &Usage, room: usize, palette: Palette) -> Option<Line<'static>> {
    let tokens = usage.tokens?;
    let kinds: [(&str, Option<u64>, Style); 4] = [
        ("input", tokens.input, palette.token_input()),
        ("output", tokens.output, palette.token_output()),
        ("cache write", tokens.cache_write, palette.warning()),
        ("cache read", tokens.cache_read, palette.added()),
    ];
    let mut content: Vec<Span<'static>> = Vec::new();
    for (name, n, style) in kinds {
        let Some(n) = n else { continue };
        if !content.is_empty() {
            content.push(" · ".into());
        }
        content.push(format!("{name} ").into());
        content.push(Span::styled(format::tokens_fine(n), style));
    }
    if content.is_empty() {
        return None;
    }
    Some(labelled("tokens", shorten_spans(content, room), palette))
}

fn history_line(
    session: &Session,
    usage: &Usage,
    room: usize,
    palette: Palette,
) -> Option<Line<'static>> {
    let history = &session.history;
    if history.is_empty() {
        // History is made of context figures; without them it never fills.
        return usage.context_pct.map(|_| {
            labelled(
                "history",
                vec![Span::styled(HISTORY_EMPTY, palette.dim())],
                palette,
            )
        });
    }
    let note = 2 + HISTORY_NOTE.len();
    let (cells, with_note) = if room >= history.len() + note {
        (history.len(), true)
    } else if room >= NARROWEST_SPARK + note {
        (room - note, true)
    } else {
        (room, false)
    };
    let mut content = bars::sparkline(history, cells, palette);
    if with_note {
        content.push("  ".into());
        content.push(Span::styled(HISTORY_NOTE, palette.dim()));
    }
    Some(labelled("history", content, palette))
}

/// `+312 −87`: lines the session added and removed, as far as known.
fn edits_line(usage: &Usage, palette: Palette) -> Option<Line<'static>> {
    let parts: Vec<Span<'static>> = [
        usage
            .lines_added
            .map(|n| Span::styled(format!("+{n}"), palette.added())),
        usage
            .lines_removed
            .map(|n| Span::styled(format!("\u{2212}{n}"), palette.removed())),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut content = Vec::new();
    for part in parts {
        if !content.is_empty() {
            content.push(" ".into());
        }
        content.push(part);
    }
    (!content.is_empty()).then(|| labelled("edits", content, palette))
}

/// `finished   4m ago · worked 6m · +312 −87`: what a
/// `done` session's last run did.
fn finished_line(
    session: &Session,
    now: u64,
    room: usize,
    palette: Palette,
) -> Option<Line<'static>> {
    let finish = session
        .finish
        .as_ref()
        .filter(|_| session.status == Status::Done)?;
    let summary = finish.summary(session.usage.as_ref(), now);
    let summary = summary.strip_prefix("finished ").unwrap_or(&summary);
    Some(labelled(
        "finished",
        vec![Span::styled(
            text::shorten(summary, room),
            palette.status(Status::Done),
        )],
        palette,
    ))
}

/// With no activity time, a child counts as running work only if it
/// started this recently, in seconds.
const RECENT: u64 = 10 * 60;

/// `cargo test --release · 42s`: the newest process the session started
/// since it last did something, and how long it has run. Processes from
/// before then are long-lived helpers (dev servers, language servers) and
/// are skipped. Without an activity time, only those from the last ten
/// minutes count.
fn running_line(
    session: &Session,
    now: u64,
    room: usize,
    palette: Palette,
) -> Option<Line<'static>> {
    let active = session.usage.as_ref().and_then(|u| u.captured_at);
    let newest = session
        .children
        .iter()
        .filter(|child| match active {
            Some(at) => child.started_at > at,
            None => child.started_at >= now.saturating_sub(RECENT),
        })
        .max_by_key(|child| (child.started_at, child.pid))?;
    let what = format::printable(newest.command.as_deref().unwrap_or(&newest.name));
    let tail = format!(
        " · {}",
        format::duration(format::elapsed(now, newest.started_at))
    );
    let what = text::shorten(&what, room.saturating_sub(text::width(&tail)));
    Some(labelled(
        "running",
        vec![format!("{what}{tail}").into()],
        palette,
    ))
}

/// `9.1.0 · in Claude Desktop · open 1h 5m · worked 30m`: the agent's
/// version, whether it runs in the Claude Desktop app, how long ago the
/// session started, and how long it has spent on requests, leaving out
/// what is not known. Dim, as the last line.
fn footer_line(
    session: &Session,
    now: u64,
    room: usize,
    palette: Palette,
) -> Option<Line<'static>> {
    let usage = session.usage.as_ref();
    let parts: Vec<String> = [
        usage
            .and_then(|u| u.version.as_deref())
            .map(format::printable),
        session.desktop.then(|| "in Claude Desktop".to_string()),
        table::age_text(session, now).map(|age| format!("open {age}")),
        usage
            .and_then(|u| u.api_ms)
            .map(|ms| format!("worked {}", format::duration(ms / 1_000))),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| {
        Line::from(Span::styled(
            text::shorten(&parts.join(" · "), room),
            palette.dim(),
        ))
    })
}

fn processes_line(session: &Session, room: usize, palette: Palette) -> Option<Line<'static>> {
    // Full command lines are long, so they are cut one by one before the
    // list is fitted: room for at least two of them on a wide screen.
    let longest = (room / 2).max(24);
    let items: Vec<String> = session
        .children
        .iter()
        .map(|child| {
            let what = child.command.as_deref().unwrap_or(&child.name);
            format!(
                "{} {}",
                text::shorten(&format::printable(what), longest),
                format::bytes(child.mem_bytes)
            )
        })
        .collect();
    (!items.is_empty()).then(|| {
        labelled(
            "processes",
            vec![text::join_within(&items, " · ", room).into()],
            palette,
        )
    })
}

fn ports_line(
    session: &Session,
    snapshot: &Snapshot,
    settings: &Settings,
    room: usize,
    palette: Palette,
) -> Option<Line<'static>> {
    if !settings.panels.ports || !snapshot.ports_known {
        return None;
    }
    let items: Vec<String> = table::shown_ports(session)
        .map(|port| match &port.command {
            Some(command) => format!("{} {}", port.port, format::printable(command)),
            None => port.port.to_string(),
        })
        .collect();
    (!items.is_empty()).then(|| {
        labelled(
            "ports",
            vec![text::join_within(&items, " · ", room).into()],
            palette,
        )
    })
}

/// `name · status · model`, leaving out what is not known, cut to fit a
/// box `width` columns wide.
fn title(session: &Session, width: usize, palette: Palette) -> Line<'static> {
    let name = format::printable(&session.display_name());
    let status = format::printable(&session.status_detail());
    let model = session
        .usage
        .as_ref()
        .and_then(|u| u.model.as_deref())
        .map(format::printable);
    // Corners and a space on each side.
    let room = width.saturating_sub(4);
    let mut parts = vec![
        (name, palette.title()),
        (status, palette.status(session.status)),
    ];
    if let Some(model) = model {
        parts.push((model, palette.title()));
    }
    let whole: Vec<&str> = parts.iter().map(|(text, _)| text.as_str()).collect();
    let whole = whole.join(" · ");
    if text::width(&whole) > room {
        let cut = text::shorten(&whole, room);
        return Line::from(vec![
            " ".into(),
            Span::styled(cut, palette.title()),
            " ".into(),
        ]);
    }
    let mut spans: Vec<Span<'static>> = vec![" ".into()];
    for (i, (text, style)) in parts.into_iter().enumerate() {
        if i > 0 {
            spans.push(" · ".into());
        }
        spans.push(Span::styled(text, style));
    }
    spans.push(" ".into());
    Line::from(spans)
}

/// The panel for `session`, for a box `width` columns wide.
pub fn build(
    session: &Session,
    snapshot: &Snapshot,
    settings: &Settings,
    width: u16,
    palette: Palette,
    now: u64,
) -> Panel {
    let width = usize::from(width);
    let room = width.saturating_sub(FRAME + LABEL);
    let mut lines = Vec::new();
    lines.extend(finished_line(session, now, room, palette));
    match &session.usage {
        None => {
            let note = if session.desktop {
                NO_PAYLOAD_DESKTOP
            } else {
                NO_PAYLOAD
            };
            lines.push(Line::from(Span::styled(note, palette.dim())));
        }
        Some(usage) => {
            lines.extend(context_line(usage, room, palette));
            lines.extend(tokens_line(usage, room, palette));
            lines.extend(edits_line(usage, palette));
            lines.extend(history_line(session, usage, room, palette));
        }
    }
    lines.extend(running_line(session, now, room, palette));
    lines.extend(processes_line(session, room, palette));
    lines.extend(ports_line(session, snapshot, settings, room, palette));
    lines.extend(footer_line(
        session,
        now,
        width.saturating_sub(FRAME),
        palette,
    ));
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(NOTHING, palette.dim())));
    }
    Panel {
        title: title(session, width, palette),
        lines,
    }
}

pub fn draw(frame: &mut Frame, area: Rect, panel: &Panel, palette: Palette) {
    let block = Block::bordered()
        .border_style(palette.border())
        .title(panel.title.clone())
        .padding(Padding::horizontal(1));
    frame.render_widget(Paragraph::new(panel.lines.clone()).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Theme;
    use crate::model::{AgentEntry, ChildProc, Port, Status, Tokens};

    const NOW: u64 = 1_700_003_900;

    fn palette() -> Palette {
        Palette::new(Theme::Terminal, true)
    }

    fn demo_session(name: &str) -> (Session, Snapshot) {
        let snapshot = crate::demo::snapshot(NOW);
        let session = snapshot
            .sessions
            .iter()
            .find(|s| s.display_name() == name)
            .unwrap()
            .clone();
        (session, snapshot)
    }

    fn text(panel: &Panel) -> Vec<String> {
        panel
            .lines
            .iter()
            .map(|line| line.to_string().trim_end().to_string())
            .collect()
    }

    #[test]
    fn full_data_fills_every_line() {
        let (session, snapshot) = demo_session("demo-shop-a1");
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            110,
            palette(),
            NOW,
        );
        assert_eq!(
            panel.title.to_string(),
            " demo-shop-a1 · busy · Demo Large "
        );
        assert_eq!(
            text(&panel),
            vec![
                "context    ████░░░░░░░░░░░░░░░░░░░░░░░░░░ 12%   121k of 1.0M",
                "tokens     input 400 · output 800 · cache write 1.6k · cache read 118k",
                "edits      +312 −87",
                "history    ▁▁▂▂▃▃▄▅▆▆▇█  context since the dashboard started",
                "running    cargo test --release · 8s",
                "processes  node --inspect server.js 312M · vite --port 5173 96M · +2 more",
                "ports      5173 vite · 9229 node",
                "9.1.0 · open 1h 5m · worked 30m",
            ]
        );
        // Every row counts, the one token row included, plus the border.
        assert_eq!(panel.height(), 10);
    }

    #[test]
    fn a_session_without_a_payload_says_how_to_get_one() {
        let (session, snapshot) = demo_session("demo-api-nightly");
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            110,
            palette(),
            NOW,
        );
        assert_eq!(text(&panel), vec![NO_PAYLOAD, "open 1h 6m"]);
        assert_eq!(panel.title.to_string(), " demo-api-nightly · idle ");
    }

    #[test]
    fn a_payload_without_history_says_it_fills_in() {
        let (session, snapshot) = demo_session("demo-shop-b2");
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            110,
            palette(),
            NOW,
        );
        assert_eq!(
            text(&panel),
            vec![
                "context    █████████░░░░░░░░░░░░░░░░░░░░░ 31%   62k of 200k",
                "history    fills in as the session works",
                "9.0.4 · open 1h 3m · worked 3m",
            ]
        );
        assert_eq!(
            panel.title.to_string(),
            " demo-shop-b2 · waiting: permission prompt · Demo Small "
        );
    }

    #[test]
    fn no_children_means_no_processes_line() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        session.children.clear();
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            110,
            palette(),
            NOW,
        );
        assert!(!text(&panel).iter().any(|l| l.starts_with("processes")));
        assert!(!text(&panel).iter().any(|l| l.starts_with("running")));
        assert_eq!(panel.height(), 8);
    }

    #[test]
    fn ports_are_left_out_when_switched_off_or_unknown() {
        let (session, mut snapshot) = demo_session("demo-shop-a1");
        let mut settings = Settings::default();
        settings.panels.ports = false;
        let panel = build(&session, &snapshot, &settings, 110, palette(), NOW);
        assert!(!text(&panel).iter().any(|l| l.starts_with("ports")));

        snapshot.ports_known = false;
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            110,
            palette(),
            NOW,
        );
        assert!(!text(&panel).iter().any(|l| l.starts_with("ports")));
    }

    #[test]
    fn a_long_process_list_is_cut_with_a_count() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        session.children = (0..20)
            .map(|i| ChildProc {
                pid: 5000 + i,
                name: format!("demo-worker-{i}"),
                mem_bytes: 10 * 1024 * 1024,
                started_at: 0,
                command: None,
            })
            .collect();
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            80,
            palette(),
            NOW,
        );
        let line = text(&panel)
            .into_iter()
            .find(|l| l.starts_with("processes"))
            .unwrap();
        assert!(line.ends_with("more"), "{line}");
        assert!(line.contains("demo-worker-0 10M · "), "{line}");
        assert!(text::width(&line) <= 80 - FRAME, "{line}");
    }

    #[test]
    fn long_names_are_cut_and_made_printable() {
        let session = Session {
            entry: AgentEntry {
                name: Some(format!("demo-{}\x1b[31m", "x".repeat(200))),
                ..AgentEntry::default()
            },
            status: Status::Busy,
            usage: Some(Usage {
                model: Some("Demo\nLarge".to_string()),
                ..Usage::default()
            }),
            process: None,
            branch: None,
            worktree: None,
            children: vec![ChildProc {
                pid: 1,
                name: "demo\x07bell".to_string(),
                mem_bytes: 1024,
                started_at: 0,
                command: Some("demo\x07bell --flag".to_string()),
            }],
            ports: vec![Port {
                port: 3000,
                pid: 1,
                command: Some("demo\tserver".to_string()),
            }],
            history: Vec::new(),
            finish: None,
            cpu_pct: None,
            desktop: false,
        };
        let snapshot = Snapshot {
            ports_known: true,
            ..Snapshot::default()
        };
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            40,
            palette(),
            NOW,
        );
        let title = panel.title.to_string();
        assert!(text::width(&title) <= 40 - 2, "{title}");
        assert!(title.contains('…'), "{title}");
        for line in text(&panel).iter().chain([&title]) {
            assert!(!line.chars().any(char::is_control), "{line:?}");
        }
        assert!(
            text(&panel).contains(&"processes  demo?bell --flag 1K".to_string()),
            "the command line is shown, made printable"
        );
        assert!(text(&panel).contains(&"ports      3000 demo?server".to_string()));
    }

    #[test]
    fn a_long_command_line_is_cut_so_others_still_show() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        session.children[0].command = Some(format!("node {}", "x".repeat(300)));
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            110,
            palette(),
            NOW,
        );
        let line = text(&panel)
            .into_iter()
            .find(|l| l.starts_with("processes"))
            .unwrap();
        assert!(line.contains("…"), "{line}");
        assert!(line.contains("vite --port 5173 96M"), "{line}");
        assert!(text::width(&line) <= 110 - FRAME, "{line}");
    }

    #[test]
    fn nothing_known_is_said_plainly() {
        let session = Session {
            entry: AgentEntry::default(),
            status: Status::Idle,
            usage: Some(Usage::default()),
            process: None,
            branch: None,
            worktree: None,
            children: Vec::new(),
            ports: Vec::new(),
            history: Vec::new(),
            finish: None,
            cpu_pct: None,
            desktop: false,
        };
        let panel = build(
            &session,
            &Snapshot::default(),
            &Settings::default(),
            80,
            palette(),
            NOW,
        );
        assert_eq!(text(&panel), vec![NOTHING]);
    }

    fn line(panel: &Panel, label: &str) -> Option<String> {
        text(panel)
            .into_iter()
            .find(|l| l.split_whitespace().next() == Some(label))
    }

    fn panel_for(session: &Session, snapshot: &Snapshot, width: u16) -> Panel {
        build(
            session,
            snapshot,
            &Settings::default(),
            width,
            palette(),
            NOW,
        )
    }

    fn child(pid: u32, command: Option<&str>, started_at: u64) -> ChildProc {
        ChildProc {
            pid,
            name: format!("demo-{pid}"),
            mem_bytes: 1024,
            started_at,
            command: command.map(str::to_string),
        }
    }

    #[test]
    fn running_shows_the_newest_child_since_the_last_payload() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        let saved = session.usage.as_ref().unwrap().captured_at.unwrap();
        session.children = vec![
            child(10, Some("demo-server --watch"), saved - 3_000),
            child(11, Some("cargo build"), saved + 1),
            child(12, Some("cargo test --release"), saved + 5),
            child(13, None, saved + 2),
        ];
        let panel = panel_for(&session, &snapshot, 110);
        assert_eq!(
            line(&panel, "running").as_deref(),
            Some("running    cargo test --release · 7s")
        );
    }

    #[test]
    fn running_falls_back_to_the_process_name() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        session.children = vec![child(10, None, NOW - 5)];
        let panel = panel_for(&session, &snapshot, 110);
        assert_eq!(
            line(&panel, "running").as_deref(),
            Some("running    demo-10 · 5s")
        );
    }

    #[test]
    fn helpers_from_before_the_last_payload_are_not_running_work() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        let saved = session.usage.as_ref().unwrap().captured_at.unwrap();
        session.children = vec![
            child(10, Some("demo-server"), saved - 1),
            child(11, Some("demo-lsp"), saved),
        ];
        let panel = panel_for(&session, &snapshot, 110);
        assert_eq!(line(&panel, "running"), None);
        assert!(line(&panel, "processes").is_some());
    }

    #[test]
    fn without_a_payload_only_children_from_the_last_ten_minutes_count() {
        let (mut session, snapshot) = demo_session("demo-api-nightly");
        assert!(session.usage.is_none());
        session.children = vec![child(10, Some("demo-old-job"), NOW - RECENT - 1)];
        assert_eq!(line(&panel_for(&session, &snapshot, 110), "running"), None);

        session
            .children
            .push(child(11, Some("demo-new-job"), NOW - 120));
        assert_eq!(
            line(&panel_for(&session, &snapshot, 110), "running").as_deref(),
            Some("running    demo-new-job · 2m")
        );
    }

    #[test]
    fn a_long_running_command_is_cut_to_fit() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        session.children = vec![child(
            10,
            Some(&format!("demo {}", "x".repeat(200))),
            NOW - 3,
        )];
        let running = line(&panel_for(&session, &snapshot, 60), "running").unwrap();
        assert!(running.contains('…'), "{running}");
        assert!(running.ends_with(" · 3s"), "{running}");
        assert!(text::width(&running) <= 60 - FRAME, "{running}");
    }

    #[test]
    fn edits_show_lines_added_and_removed_when_known() {
        let mut usage = Usage {
            lines_added: Some(312),
            lines_removed: Some(87),
            ..Usage::default()
        };
        let edits = |usage: &Usage| edits_line(usage, palette()).map(|l| l.to_string());
        assert_eq!(edits(&usage).as_deref(), Some("edits      +312 −87"));
        usage.lines_removed = None;
        assert_eq!(edits(&usage).as_deref(), Some("edits      +312"));
        usage.lines_added = None;
        assert_eq!(edits(&usage), None);

        let (session, snapshot) = demo_session("demo-shop-b2");
        assert_eq!(line(&panel_for(&session, &snapshot, 110), "edits"), None);
    }

    #[test]
    fn edits_colour_the_added_green_and_the_removed_red() {
        use ratatui::style::Color;
        let usage = Usage {
            lines_added: Some(312),
            lines_removed: Some(87),
            ..Usage::default()
        };
        let edits = edits_line(&usage, Palette::new(Theme::default(), true)).unwrap();
        let colour = |prefix: &str| {
            edits
                .spans
                .iter()
                .find(|s| s.content.starts_with(prefix))
                .and_then(|s| s.style.fg)
        };
        let Some(Color::Rgb(r, g, b)) = colour("+") else {
            panic!("added has no colour: {edits:?}");
        };
        assert!(g > r && g > b, "added is not green: {r},{g},{b}");
        let Some(Color::Rgb(r, g, b)) = colour("\u{2212}") else {
            panic!("removed has no colour: {edits:?}");
        };
        assert!(r > g && r > b, "removed is not red: {r},{g},{b}");
        // The label keeps the style of the other labels.
        assert_eq!(
            edits.spans[0].style,
            Palette::new(Theme::default(), true).dim()
        );
    }

    #[test]
    fn the_sessions_own_port_is_not_in_the_ports_line() {
        let (session, snapshot) = demo_session("demo-shop-a1");
        let ports = line(&panel_for(&session, &snapshot, 110), "ports").unwrap();
        assert_eq!(ports, "ports      5173 vite · 9229 node");
        assert!(!ports.contains("50101"));

        // A session whose only port is its own has no ports line.
        let (session, snapshot) = demo_session("demo-shop-b2");
        assert!(!session.ports.is_empty());
        assert_eq!(line(&panel_for(&session, &snapshot, 110), "ports"), None);
    }

    fn full_tokens() -> Usage {
        Usage {
            tokens: Some(Tokens {
                input: Some(2),
                output: Some(279),
                cache_write: Some(1_100),
                cache_read: Some(435_000),
            }),
            ..Usage::default()
        }
    }

    fn token_text(usage: &Usage, room: usize) -> Option<String> {
        tokens_line(usage, room, palette()).map(|line| line.to_string())
    }

    #[test]
    fn tokens_are_one_row_of_counts() {
        assert_eq!(
            token_text(&full_tokens(), 95).as_deref(),
            Some("tokens     input 2 · output 279 · cache write 1.1k · cache read 435k")
        );
        let zero = Usage {
            tokens: Some(Tokens {
                input: Some(0),
                output: Some(0),
                ..Tokens::default()
            }),
            ..Usage::default()
        };
        assert_eq!(
            token_text(&zero, 95).as_deref(),
            Some("tokens     input 0 · output 0")
        );
    }

    #[test]
    fn each_token_count_takes_its_kinds_colour_and_the_words_stay_plain() {
        for theme in Theme::ALL {
            let palette = Palette::new(theme, true);
            let line = tokens_line(&full_tokens(), 95, palette).unwrap();
            let style = |text: &str| {
                line.spans
                    .iter()
                    .find(|s| s.content == text)
                    .unwrap_or_else(|| panic!("no {text:?} in {line:?}"))
                    .style
            };
            assert_eq!(style("2"), palette.token_input(), "{theme}");
            assert_eq!(style("279"), palette.token_output(), "{theme}");
            assert_eq!(style("1.1k"), palette.warning(), "{theme}");
            assert_eq!(style("435k"), palette.added(), "{theme}");
            for plain in ["input ", "output ", "cache write ", "cache read ", " · "] {
                assert_eq!(style(plain), Style::new(), "{theme} {plain:?}");
            }
            // The label keeps the style of the other labels.
            assert_eq!(line.spans[0].style, palette.dim());
            // Nothing but the label, the words, the separators and the
            // counts: no bar.
            assert_eq!(line.spans.len(), 1 + 4 * 2 + 3, "{line:?}");
        }
        let output = Palette::new(Theme::Terminal, true).token_output();
        assert_eq!(output.fg, Some(ratatui::style::Color::Magenta));
    }

    #[test]
    fn tokens_leave_out_missing_counts() {
        let usage = Usage {
            tokens: Some(Tokens {
                input: Some(12),
                cache_read: Some(50_000),
                ..Tokens::default()
            }),
            ..Usage::default()
        };
        assert_eq!(
            token_text(&usage, 95).as_deref(),
            Some("tokens     input 12 · cache read 50k")
        );
        let tokens = tokens_line(&usage, 95, palette()).unwrap();
        let fifty = tokens.spans.iter().find(|s| s.content == "50k").unwrap();
        assert_eq!(fifty.style, palette().added());
        let empty = Usage {
            tokens: Some(Tokens::default()),
            ..Usage::default()
        };
        assert_eq!(tokens_line(&empty, 95, palette()), None);
        assert_eq!(tokens_line(&Usage::default(), 95, palette()), None);

        // A session without token figures has no tokens line at all.
        let (session, snapshot) = demo_session("demo-shop-b2");
        let panel = panel_for(&session, &snapshot, 110);
        assert_eq!(line(&panel, "tokens"), None, "{:?}", text(&panel));
    }

    #[test]
    fn a_narrow_token_line_is_cut_to_fit() {
        let usage = full_tokens();
        let counts = "input 2 · output 279 · cache write 1.1k · cache read 435k";
        let counts_width = text::width(counts);
        // The counts stay whole while they fit.
        assert_eq!(
            token_text(&usage, counts_width).unwrap(),
            format!("tokens     {counts}")
        );
        // Then they are cut, keeping their colours.
        let cut = tokens_line(&usage, 30, Palette::new(Theme::default(), true)).unwrap();
        assert_eq!(cut.to_string(), "tokens     input 2 · output 279 · cache…");
        let output = cut.spans.iter().find(|s| s.content == "279").unwrap();
        assert_eq!(
            output.style,
            Palette::new(Theme::default(), true).token_output()
        );
        // A count cut part-way keeps its colour.
        let cut = tokens_line(&usage, 19, Palette::new(Theme::default(), true)).unwrap();
        assert_eq!(cut.to_string(), "tokens     input 2 · output 2…");
        let two = cut.spans.iter().rfind(|s| s.content == "2");
        assert_eq!(
            two.map(|s| s.style),
            Some(Palette::new(Theme::default(), true).token_output()),
            "{cut:?}"
        );
        // Whatever the room, the line never takes more.
        for room in 0..120 {
            let line = token_text(&usage, room).unwrap();
            assert!(text::width(&line) <= LABEL + room, "{room}: {line}");
        }
    }

    #[test]
    fn without_colour_the_token_line_keeps_its_text() {
        let coloured = tokens_line(&full_tokens(), 95, Palette::new(Theme::default(), true));
        for theme in Theme::ALL {
            let plain = tokens_line(&full_tokens(), 95, Palette::new(theme, false)).unwrap();
            assert_eq!(
                plain.to_string(),
                coloured.as_ref().unwrap().to_string(),
                "{theme}"
            );
            assert!(plain
                .spans
                .iter()
                .all(|s| s.style.fg.is_none() && s.style.bg.is_none()));
        }
    }

    #[test]
    fn a_tiny_panel_never_panics_and_the_tokens_line_fits() {
        let (session, snapshot) = demo_session("demo-shop-a1");
        for width in 0..40 {
            let panel = panel_for(&session, &snapshot, width);
            let room = usize::from(width).saturating_sub(FRAME + LABEL);
            if let Some(tokens) = line(&panel, "tokens") {
                assert!(text::width(&tokens) <= LABEL + room, "{width}: {tokens}");
            }
        }
    }

    #[test]
    fn the_footer_says_version_age_and_time_worked() {
        let (mut session, snapshot) = demo_session("demo-shop-a1");
        let footer = |session: &Session| {
            text(&panel_for(session, &snapshot, 110))
                .last()
                .cloned()
                .unwrap()
        };
        assert_eq!(footer(&session), "9.1.0 · open 1h 5m · worked 30m");
        assert!(
            !text(&panel_for(&session, &snapshot, 110))
                .iter()
                .any(|l| l.starts_with("age")),
            "the age line is gone"
        );

        let usage = session.usage.as_mut().unwrap();
        usage.version = None;
        assert_eq!(footer(&session), "open 1h 5m · worked 30m");
        session.usage.as_mut().unwrap().api_ms = None;
        assert_eq!(footer(&session), "open 1h 5m");
        session.entry.started_at_ms = None;
        session.usage.as_mut().unwrap().api_ms = Some(7_500_000);
        assert_eq!(footer(&session), "worked 2h 5m");
        session.usage.as_mut().unwrap().api_ms = None;
        assert!(footer_line(&session, NOW, 100, palette()).is_none());

        // Without a payload the age still shows.
        let (mut session, snapshot) = demo_session("demo-api-nightly");
        assert_eq!(
            text(&panel_for(&session, &snapshot, 110)),
            vec![NO_PAYLOAD, "open 1h 6m"]
        );

        // A session in Claude Desktop says so, and `setup` is no help there.
        session.desktop = true;
        assert_eq!(
            text(&panel_for(&session, &snapshot, 110)),
            vec![NO_PAYLOAD_DESKTOP, "in Claude Desktop · open 1h 6m"]
        );
    }

    #[test]
    fn the_footer_is_dim_printable_and_cut_to_fit() {
        let (mut session, _) = demo_session("demo-shop-a1");
        session.usage.as_mut().unwrap().version = Some("9.\x1b[31m1".to_string());
        let line = footer_line(&session, NOW, 100, palette()).unwrap();
        assert!(!line.to_string().chars().any(char::is_control), "{line}");
        assert!(line.spans.iter().all(|s| s.style == palette().dim()));
        let short = footer_line(&session, NOW, 12, palette())
            .unwrap()
            .to_string();
        assert!(text::width(&short) <= 12, "{short}");
        assert!(short.ends_with('…'), "{short}");
    }

    #[test]
    fn a_narrow_panel_shortens_the_gauge_and_history() {
        let (session, snapshot) = demo_session("demo-shop-a1");
        let panel = build(
            &session,
            &snapshot,
            &Settings::default(),
            50,
            palette(),
            NOW,
        );
        let lines = text(&panel);
        // Sixteen cells: 12% fills two of them.
        assert!(
            lines[0].starts_with("context    ██░░░░░░░░░░░░░░ 12%"),
            "{lines:?}"
        );
        assert!(lines[0].ends_with("12%   121k of 1.0M"), "{lines:?}");
        assert!(text::width(&lines[0]) <= 50 - FRAME, "{lines:?}");
        // The token counts are cut to fit.
        assert_eq!(lines[1], "tokens     input 400 · output 800 · cache wri…");
        assert_eq!(lines[3], "history    ▁▁▂▂▃▃▄▅▆▆▇█", "no room for the note");
        for line in &lines {
            assert!(text::width(line) <= 50 - FRAME, "{lines:?}");
        }
    }
}
