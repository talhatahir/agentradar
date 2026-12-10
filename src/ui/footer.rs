//! The bottom line: the keys on the left, how fresh the data is on the right.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::theme::Palette;
use crate::app::App;
use crate::format;

/// The keys, in order. `b` is followed by whether the bell is on.
const KEYS: [(&str, &str); 7] = [
    ("x", "stop"),
    ("d", "detail"),
    ("t", "theme"),
    ("b", "bell"),
    ("r", "refresh"),
    ("?", "help"),
    ("q", "quit"),
];

/// When the keys do not fit, they go in this order (positions in `KEYS`),
/// so `? help` and `q quit` stay longest.
const DROP_ORDER: [usize; 7] = [4, 2, 3, 1, 0, 5, 6];

/// How many keys, the first in [`DROP_ORDER`], may go to make room for how
/// fresh the data is.
const FRESHNESS_BEATS: usize = 3;

fn freshness(app: &App, now: u64) -> Option<String> {
    let health = &app.update.as_ref()?.health;
    let mut parts = Vec::new();
    match health.agents_at {
        Some(at) => parts.push(format!(
            "list read {} ago",
            format::duration(format::elapsed(now, at))
        )),
        None => parts.push("list not read yet".to_string()),
    }
    if health.payloads > 0 {
        let noun = if health.payloads == 1 {
            "payload"
        } else {
            "payloads"
        };
        parts.push(format!("{} {noun}", health.payloads));
    }
    Some(parts.join(" · "))
}

fn keys_line(shown: &[bool; KEYS.len()], bell: bool, palette: Palette) -> Line<'static> {
    let mut spans: Vec<Span> = Vec::new();
    for ((key, action), _) in KEYS.iter().zip(shown).filter(|(_, &on)| on) {
        if !spans.is_empty() {
            spans.push("   ".into());
        }
        spans.push(Span::styled(*key, palette.bold()));
        let action = match (*key, bell) {
            ("b", true) => "bell on",
            ("b", false) => "bell off",
            _ => action,
        };
        spans.push(Span::styled(format!(" {action}"), palette.dim()));
    }
    Line::from(spans)
}

pub fn draw(frame: &mut Frame, area: Rect, app: &App, now: u64, palette: Palette) {
    if let Some(text) = app.current_notice() {
        frame.render_widget(Paragraph::new(super::prompt::notice(text, palette)), area);
        return;
    }
    let width = usize::from(area.width);
    let mut shown = [true; KEYS.len()];
    let bell = app.settings.bell;
    let mut keys = keys_line(&shown, bell, palette);

    // The right-hand side is shown only when it cannot run into the keys.
    // It is worth more than the first few keys to go, which help lists.
    if let Some(text) = freshness(app, now) {
        let line = Line::from(Span::styled(text, palette.dim()));
        let mut trial = shown;
        for dropped in [None]
            .into_iter()
            .chain(DROP_ORDER[..FRESHNESS_BEATS].iter().map(Some))
        {
            if let Some(&index) = dropped {
                trial[index] = false;
            }
            let keys = keys_line(&trial, bell, palette);
            if keys.width() + 2 + line.width() <= width {
                frame.render_widget(Paragraph::new(keys), area);
                frame.render_widget(Paragraph::new(line.right_aligned()), area);
                return;
            }
        }
    }
    for dropped in DROP_ORDER {
        if keys.width() <= width {
            break;
        }
        shown[dropped] = false;
        keys = keys_line(&shown, bell, palette);
    }
    frame.render_widget(Paragraph::new(keys), area);
}
