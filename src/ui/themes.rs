//! The theme picker (`t`): every theme in a box, the highlighted one
//! already applied to the dashboard behind it.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph};
use ratatui::Frame;

use super::text;
use super::theme::Palette;
use crate::app::App;
use crate::config::Theme;

const HINT: &str = "j/k move · Enter keep · Esc back";

/// A word about the themes that need one.
fn note(theme: Theme) -> &'static str {
    match theme {
        Theme::Terminal => "your terminal's colours",
        _ => "",
    }
}

pub fn draw(frame: &mut Frame, app: &App, palette: Palette) {
    let Some(picker) = app.picker else {
        return;
    };
    let screen = frame.area();
    let width = 46.min(screen.width);
    let room = usize::from(width.saturating_sub(4));

    let mut lines: Vec<Line> = vec![Line::default()];
    for (i, theme) in Theme::ALL.iter().enumerate() {
        let mark = if i == picker.index { "▸ " } else { "  " };
        let mut label = format!("{mark}{:<12}{}", theme.name(), note(*theme));
        if *theme == picker.before {
            label.push_str(if note(*theme).is_empty() {
                "(now)"
            } else {
                " (now)"
            });
        }
        let label = text::shorten(&label, room);
        lines.push(if i == picker.index {
            Line::from(Span::styled(label, palette.highlight()))
        } else {
            Line::from(label)
        });
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        text::shorten(HINT, room),
        palette.dim(),
    )));

    let height = (lines.len() as u16 + 2).min(screen.height);
    let area = Rect {
        x: screen.x + (screen.width - width) / 2,
        y: screen.y + (screen.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .style(palette.background())
                .border_style(palette.border())
                .title(Span::styled(" theme ", palette.title()))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
}
