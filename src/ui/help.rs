//! The help box, drawn over the table.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph, Wrap};
use ratatui::Frame;

use super::theme::Palette;
use crate::app::App;
use crate::poller::Schedule;

const KEYS: [(&str, &str); 11] = [
    ("g G", "first / last row"),
    ("Enter", "go to the session's tab"),
    ("x", "stop the selected session (Enter to confirm)"),
    ("X", "ports left by ended sessions: stop one or all"),
    ("d", "show or hide the detail panel"),
    ("t", "choose a theme"),
    ("b", "switch the bell for done or waiting sessions"),
    ("r", "read the session list now"),
    ("?", "show or hide this help"),
    ("Esc", "quit"),
    ("q", "quit"),
];

fn schedule_note(schedule: Schedule) -> String {
    match schedule {
        Schedule::Fixed { every } => format!(
            "The session list is read every {} s. Everything else refreshes every second.",
            every.as_secs()
        ),
        Schedule::Adaptive { baseline, gap } => format!(
            "The session list is read every {} s, and as soon as {} s after the last \
             read when a session's files or activity change. Everything else \
             refreshes every second.",
            baseline.as_secs(),
            gap.as_secs()
        ),
    }
}

pub fn draw(frame: &mut Frame, app: &App, palette: Palette) {
    let mut lines: Vec<Line> = vec![Line::default()];
    for (key, action) in KEYS {
        lines.push(Line::from(vec![
            Span::styled(format!("{key:<6}"), palette.bold()),
            action.into(),
        ]));
    }
    lines.push(Line::default());
    for note in [
        schedule_note(app.schedule),
        "done: finished, not looked at yet; Enter clears it.".to_string(),
        "worktree: main, or the name of a linked git worktree.".to_string(),
    ] {
        lines.push(Line::from(note));
    }

    let screen = frame.area();
    let width = 64.min(screen.width);
    // Room for the border, plus spare rows for notes that wrap.
    let height = (lines.len() as u16 + 6).min(screen.height);
    let area = Rect {
        x: screen.x + (screen.width - width) / 2,
        y: screen.y + (screen.height - height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: true }).block(
            Block::bordered()
                .style(palette.background())
                .border_style(palette.border())
                .title(Span::styled(" help ", palette.border()))
                .padding(Padding::horizontal(2)),
        ),
        area,
    );
}
