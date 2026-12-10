//! Drawing. Everything here reads the app state and writes to the frame;
//! nothing here reads a file, starts a program or waits.
//!
//! Every style comes from a [`theme::Palette`], built from the configured
//! theme and the no-colour switch, and handed to each part.

mod bars;
mod detail;
mod footer;
mod header;
mod help;
mod layout;
mod orphans;
mod prompt;
pub(crate) mod sessions;
mod text;
pub mod theme;
mod themes;

use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::app::App;
use crate::format;
use crate::table;
use theme::Palette;

/// The palette `app` draws with.
pub fn palette(app: &App) -> Palette {
    Palette::new(app.settings.theme, !app.no_color).truecolor(app.truecolor)
}

/// Draw the whole dashboard. `now` is Unix seconds.
pub fn draw(frame: &mut Frame, app: &mut App, now: u64) {
    let palette = palette(app);
    let screen = frame.area();
    // The theme's own background goes under everything.
    frame.buffer_mut().set_style(screen, palette.background());
    let notices = notices(app, palette);
    let quota = header::quota(app);
    let (table, table_min) = sessions::rows_wanted(app.update.as_ref());

    let panel = match (&app.update, app.selected_session()) {
        (Some(update), Some(session)) if app.show_detail => Some(detail::build(
            session,
            &update.snapshot,
            &app.settings,
            screen.width,
            palette,
            now,
        )),
        _ => None,
    };
    let orphans = app
        .update
        .as_ref()
        .map(|update| update.snapshot.orphan_ports.clone())
        .filter(|orphans| app.settings.panels.ports && !orphans.is_empty());

    let rows = layout::plan(
        screen.height,
        &layout::Wants {
            table,
            table_min,
            notices: notices.len().min(usize::from(u16::MAX)) as u16,
            quota: quota.is_some(),
            orphan: orphans.is_some(),
            detail: panel.as_ref().map(detail::Panel::height),
        },
    );
    let areas = layout::areas(screen, &rows);

    if rows.title > 0 {
        header::draw_title(frame, areas.title, app, palette);
    }
    if let (Some(quota), true) = (&quota, rows.quota > 0) {
        header::draw_quota(frame, areas.quota, quota, now, palette);
    }
    // Kept for mouse clicks: which screen rows are the table's.
    app.table_area = if rows.table > 0 {
        areas.table
    } else {
        ratatui::layout::Rect::default()
    };
    if rows.table > 0 {
        sessions::draw(
            frame,
            areas.table,
            app.update.as_ref(),
            &mut app.table,
            app.settings.panels.ports,
            now,
            palette,
        );
    }
    if let (Some(panel), true) = (&panel, rows.detail > 0) {
        detail::draw(frame, areas.detail, panel, palette);
    }
    if rows.notices > 0 {
        frame.render_widget(Paragraph::new(notices), areas.notices);
    }
    if let (Some(orphans), true) = (&orphans, rows.orphan > 0) {
        orphans::draw(frame, areas.orphan, orphans, now, palette);
    }
    if rows.footer > 0 {
        footer::draw(frame, areas.footer, app, now, palette);
    }
    // A box is about to be drawn: what is behind it recedes.
    if app.orphan_list.is_some() || app.show_help || app.prompt.is_some() || app.bell_prompt {
        backdrop(frame, palette);
    }
    if app.orphan_list.is_some() {
        orphans::draw_list(frame, app, now, palette);
    }
    if app.show_help {
        help::draw(frame, app, palette);
    }
    if app.picker.is_some() {
        themes::draw(frame, app, palette);
    }
    // The question before a stop goes over everything else.
    if let Some(request) = &app.prompt {
        prompt::draw(frame, request, palette);
    } else if app.bell_prompt {
        prompt::draw_bell(frame, app.settings.bell, palette);
    }
}

/// Redraw everything drawn so far in the faint backdrop style.
fn backdrop(frame: &mut Frame, palette: Palette) {
    let area = frame.area();
    let style = palette.backdrop();
    let buffer = frame.buffer_mut();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buffer[(x, y)].set_style(style);
        }
    }
}

/// Lines shown above the footer when something needs saying.
fn notices(app: &App, palette: Palette) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let Some(update) = &app.update else {
        return lines;
    };
    let health = &update.health;

    if let Some(error) = &health.agents_error {
        // The error can quote what the agent CLI printed.
        let error = format::printable(error);
        lines.push(Line::from(Span::styled(
            format!("session list: {error}"),
            palette.error(),
        )));
    }
    if !health.drift.is_empty() {
        lines.push(Line::from(Span::styled(
            format!(
                "the session list lacks expected fields ({}); run `agentradar doctor`",
                health.drift.join(", ")
            ),
            palette.warning(),
        )));
    }
    let visible = table::visible_columns(&update.snapshot);
    if let Some(hint) = table::capture_hint(&update.snapshot, &visible) {
        lines.push(Line::from(Span::styled(hint, palette.dim())));
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;

    use super::*;
    use crate::merge::merge;
    use crate::model::{AgentEntry, ProcInfo, Quota, Usage, Window};
    use crate::poller::{Health, Schedule, Update};

    const NOW: u64 = 1_700_003_900;

    fn entry(n: u32, name: &str, status: &str, waiting_for: Option<&str>) -> AgentEntry {
        AgentEntry {
            session_id: Some(format!("00000000-0000-4000-8000-00000000000{n}")),
            pid: Some(4100 + n),
            name: Some(name.to_string()),
            cwd: Some("/home/dev/projects/demo-shop".to_string()),
            kind: Some("interactive".to_string()),
            status: Some(status.to_string()),
            waiting_for: waiting_for.map(str::to_string),
            started_at_ms: Some(1_700_000_000_000),
            ..AgentEntry::default()
        }
    }

    /// Three sessions; the first has usage figures and quota.
    fn demo(with_usage: bool) -> Update {
        let entries = [
            entry(1, "demo-shop-a1", "busy", None),
            entry(2, "demo-shop-b2", "waiting", Some("permission prompt")),
            entry(3, "demo-docs-c3", "idle", None),
        ];
        let mut usage = HashMap::new();
        if with_usage {
            usage.insert(
                "00000000-0000-4000-8000-000000000001".to_string(),
                Usage {
                    model: Some("Demo Large".to_string()),
                    context_pct: Some(85.0),
                    context_tokens: Some(170_000),
                    captured_at: Some(NOW - 12),
                    quota: Some(Quota {
                        five_hour: Some(Window {
                            used_pct: 35.0,
                            resets_at: Some(NOW + 6_100),
                        }),
                        seven_day: None,
                        captured_at: Some(NOW - 12),
                    }),
                    ..Usage::default()
                },
            );
        }
        let processes = HashMap::from([(
            4101,
            ProcInfo {
                cpu_pct: Some(12.0),
                mem_bytes: 312 * 1024 * 1024,
            },
        )]);
        let branches = HashMap::from([(
            "/home/dev/projects/demo-shop".to_string(),
            "main".to_string(),
        )]);
        Update {
            snapshot: merge(&entries, &usage, &processes, &branches),
            health: Health {
                agents_at: Some(NOW - 3),
                polls: 1,
                payloads: usize::from(with_usage),
                ..Health::default()
            },
        }
    }

    /// Draw the app on a screen of the given size and return its lines.
    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app, NOW)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn app_with(update: Update) -> App {
        let mut app = App::new(Schedule::fixed());
        app.apply(update);
        app
    }

    #[test]
    fn a_wide_screen_shows_every_column_with_data() {
        let lines = screen(&mut app_with(demo(true)), 120, 12);
        let text = lines.join("\n");

        assert!(lines[0].starts_with("agentradar"), "{text}");
        assert!(lines[0].contains("3 sessions"), "{text}");
        assert!(lines[0].contains("1 waiting, 1 busy, 1 idle"), "{text}");
        assert!(
            lines[1].starts_with(
                "Usage limits  Current usage ███████░░░░░░░░░░░░░ 35% ⇣31%  resets in 1h 41m"
            ),
            "{text}"
        );

        let header = lines
            .iter()
            .find(|line| line.contains("Status") && line.contains("Name"))
            .unwrap_or_else(|| panic!("no table header:\n{text}"));
        for title in ["Folder", "Branch", "Model", "Context", "Tokens", "Mem"] {
            assert!(header.contains(title), "missing {title}:\n{text}");
        }

        // Newest first, whatever the status; a waiting session has what it
        // waits for on the line under it.
        let at = lines.iter().position(|l| l == header).unwrap();
        assert!(
            lines[at + 1].starts_with("● busy     demo-shop-a1"),
            "{text}"
        );
        assert!(
            lines[at + 2].starts_with("▲ waiting  demo-shop-b2"),
            "{text}"
        );
        assert!(
            lines[at + 3].ends_with("└ waiting: permission prompt"),
            "{text}"
        );
        let busy = lines.iter().find(|l| l.contains("demo-shop-a1")).unwrap();
        for cell in ["busy", "main", "Demo Large", "85%", "170k", "312M"] {
            assert!(busy.contains(cell), "missing {cell}:\n{text}");
        }

        let footer = lines.last().unwrap();
        assert!(footer.contains("q quit"), "{text}");
        assert!(footer.contains("list read 3s ago"), "{text}");
    }

    #[test]
    fn a_narrow_screen_drops_the_least_important_columns() {
        let lines = screen(&mut app_with(demo(true)), 60, 12);
        let text = lines.join("\n");
        let header = lines
            .iter()
            .find(|line| line.contains("Status") && line.contains("Name"))
            .unwrap_or_else(|| panic!("no table header:\n{text}"));
        assert!(!header.contains("Mem"), "{text}");
        assert!(!header.contains("Age"), "{text}");
        assert!(
            header.contains("Context"),
            "context is the last to go:\n{text}"
        );
        assert!(text.contains("demo-shop-b2"), "{text}");
        assert!(lines.iter().all(|line| line.chars().count() <= 60));
    }

    #[test]
    fn the_ports_column_is_the_first_to_go() {
        let demo = || Update {
            snapshot: crate::demo::snapshot(NOW),
            health: crate::demo::health(NOW),
        };
        let wide = screen(&mut app_with(demo()), 200, 14);
        let header = |lines: &[String]| {
            lines
                .iter()
                .find(|line| line.contains("Status") && line.contains("Name"))
                .cloned()
                .unwrap_or_else(|| panic!("no table header:\n{}", lines.join("\n")))
        };
        assert!(
            header(&wide).trim_end().ends_with("Ports"),
            "{}",
            wide.join("\n")
        );
        let busy = wide.iter().find(|l| l.contains("demo-shop-a1")).unwrap();
        assert!(busy.ends_with("5173 9229"), "{}", wide.join("\n"));

        assert!(
            busy.contains("█░░░░░░░░░ 12%"),
            "a full bar when there is room"
        );

        // Narrower, the context bar gives up its cells first: seven of them
        // fit inside the context title's own width with three left.
        let full = busy.chars().count() as u16;
        for (width, cells) in [(full - 1, 9), (full - 7, 3)] {
            let lines = screen(&mut app_with(demo()), width, 14);
            let text = lines.join("\n");
            assert!(header(&lines).ends_with("Ports"), "{width}:\n{text}");
            let busy = lines.iter().find(|l| l.contains("demo-shop-a1")).unwrap();
            let bar = busy.matches(['█', '░']).count();
            assert_eq!(bar, cells, "{width}:\n{text}");
        }

        // One column narrower than that: only ports go, and the bar takes
        // back the room they leave.
        let narrow = screen(&mut app_with(demo()), full - 8, 14);
        let text = narrow.join("\n");
        assert!(!header(&narrow).contains("Ports"), "{text}");
        assert!(header(&narrow).contains("Mem"), "{text}");
        assert!(header(&narrow).contains("Tokens"), "{text}");
        let busy = narrow.iter().find(|l| l.contains("demo-shop-a1")).unwrap();
        assert!(busy.contains("█░░░░░░░░░ 12%"), "{text}");
    }

    #[test]
    fn ports_switched_off_show_nowhere() {
        let mut settings = crate::config::Settings::default();
        settings.panels.ports = false;
        let mut app = App::new(Schedule::fixed()).with_settings(settings);
        app.apply(Update {
            snapshot: crate::demo::snapshot(NOW),
            health: crate::demo::health(NOW),
        });
        // Select the session that has ports, so its panel is the one drawn.
        let has_ports = |app: &App| {
            app.selected_session()
                .is_some_and(|session| table::shown_ports(session).next().is_some())
        };
        for _ in 0..4 {
            if has_ports(&app) {
                break;
            }
            app.on_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        }
        assert!(has_ports(&app), "the demo has a session with ports");
        let lines = screen(&mut app, 200, 30);
        let text = lines.join("\n");
        assert!(text.contains("processes"), "the panel is drawn:\n{text}");
        assert!(!text.contains("ports"), "{text}");
        assert!(!text.contains("5173 9229"), "no ports column:\n{text}");
        assert!(!text.contains("5173 vite"), "no ports line:\n{text}");
    }

    #[test]
    fn long_text_is_shortened_before_any_column_is_dropped() {
        let mut update = demo(true);
        for session in &mut update.snapshot.sessions {
            session.entry.cwd =
                Some("/home/dev/projects/demo-a-project-with-a-very-long-name".to_string());
            session.branch = Some("feature/demo-a-branch-with-a-very-long-name".to_string());
        }
        let lines = screen(&mut app_with(update), 110, 12);
        let text = lines.join("\n");
        let header = lines
            .iter()
            .find(|line| line.contains("Status") && line.contains("Name"))
            .unwrap_or_else(|| panic!("no table header:\n{text}"));
        assert!(header.contains("Mem"), "a column was dropped:\n{text}");
        assert!(text.contains("demo-a-project-with-a-v…"), "{text}");
        // The branch is never wider than 24, room or not.
        assert!(text.contains(" feature/demo-a-branch-w… "), "{text}");
        assert!(!text.contains("with-a-very-long-name"), "{text}");
        assert!(text.contains("demo-shop-b2"), "names are intact:\n{text}");
    }

    #[test]
    fn a_long_name_is_cut_to_thirty_columns() {
        let mut update = demo(true);
        let first = &mut update.snapshot.sessions[0];
        first.entry.name = Some("demo a session name that goes on and on and on".to_string());
        if let Some(usage) = first.usage.as_mut() {
            usage.session_name = None;
        }
        let lines = screen(&mut app_with(update), 200, 12);
        let text = lines.join("\n");
        assert!(text.contains("demo a session name that goes…"), "{text}");
        assert!(!text.contains("and on and on"), "{text}");
    }

    #[test]
    fn missing_usage_hides_columns_and_says_why() {
        let lines = screen(&mut app_with(demo(false)), 120, 12);
        let text = lines.join("\n");
        assert!(!text.contains("Tokens  "), "{text}");
        assert!(!text.contains("quota"), "{text}");
        assert!(
            text.contains("not shown, no data: model, context, tokens."),
            "{text}"
        );
    }

    #[test]
    fn before_the_first_read_the_screen_says_it_is_reading() {
        let mut app = App::new(Schedule::fixed());
        let text = screen(&mut app, 80, 8).join("\n");
        assert!(text.contains("reading the session list"), "{text}");
    }

    #[test]
    fn a_failed_read_and_drift_are_shown_above_the_footer() {
        let mut update = demo(true);
        update.health.agents_error = Some("the agent CLI (`claude`) was not found".to_string());
        update.health.drift = vec!["status"];
        let text = screen(&mut app_with(update), 120, 14).join("\n");
        assert!(text.contains("session list: the agent CLI"), "{text}");
        assert!(
            text.contains("lacks expected fields (status); run `agentradar doctor`"),
            "{text}"
        );
    }

    #[test]
    fn an_empty_list_is_stated_plainly() {
        let mut update = demo(true);
        update.snapshot.sessions.clear();
        let text = screen(&mut app_with(update), 80, 8).join("\n");
        assert!(text.contains("No sessions are running."), "{text}");
    }

    #[test]
    fn help_is_drawn_over_the_table() {
        let mut app = app_with(demo(true));
        app.on_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
        let text = screen(&mut app, 100, 24).join("\n");
        assert!(text.contains("read the session list now"), "{text}");
        assert!(text.contains("every 10 s"), "{text}");
    }

    #[test]
    fn a_tiny_screen_does_not_panic() {
        let mut app = app_with(demo(true));
        for (width, height) in [(1, 1), (10, 3), (20, 2), (200, 60)] {
            screen(&mut app, width, height);
        }
        app.show_help = true;
        screen(&mut app, 12, 4);
    }
}
