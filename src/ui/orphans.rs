//! The line about ports left listening by sessions that have ended.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph};
use ratatui::Frame;

use super::text;
use super::theme::Palette;
use crate::app::App;
use crate::format;
use crate::model::OrphanPort;

const PREFIX: &str = "orphan ports: ";

fn item(orphan: &OrphanPort, now: u64) -> String {
    let port = match &orphan.command {
        Some(command) => format!("{} {}", orphan.port, format::printable(command)),
        None => orphan.port.to_string(),
    };
    format!(
        "{port}, left by {} (ended {} ago)",
        format::printable(&orphan.session_name),
        format::duration(format::elapsed(now, orphan.ended_at))
    )
}

/// `orphan ports: 8080 python3, left by demo-api-old (ended 4m ago)`, with
/// several separated by `; ` and cut to `width` with `+N more`.
pub fn line(orphans: &[OrphanPort], now: u64, width: usize, palette: Palette) -> Line<'static> {
    let items: Vec<String> = orphans.iter().map(|o| item(o, now)).collect();
    let room = width.saturating_sub(PREFIX.len());
    Line::from(vec![
        Span::styled(PREFIX, palette.warning()),
        text::join_within(&items, "; ", room).into(),
    ])
}

pub fn draw(frame: &mut Frame, area: Rect, orphans: &[OrphanPort], now: u64, palette: Palette) {
    let line = line(orphans, now, usize::from(area.width), palette);
    frame.render_widget(Paragraph::new(line), area);
}

const LIST_HINT: &str = "Enter stop · a stop all · Esc close";

/// The orphan ports list (`X`): one row per port, the selected one
/// highlighted, in a box over the middle of the screen.
pub fn draw_list(frame: &mut Frame, app: &App, now: u64, palette: Palette) {
    let orphans = app.orphans();
    let selected = app
        .orphan_list
        .unwrap_or(0)
        .min(orphans.len().saturating_sub(1));
    let screen = frame.area();
    let width = 90.min(screen.width);
    let room = usize::from(width.saturating_sub(4));

    let mut lines: Vec<Line> = vec![Line::default()];
    for (i, orphan) in orphans.iter().enumerate() {
        let text = text::shorten(&item(orphan, now), room);
        lines.push(if i == selected {
            Line::from(Span::styled(text, palette.highlight()))
        } else {
            Line::from(text)
        });
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        text::shorten(LIST_HINT, room),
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
                .title(Span::styled(" orphan ports ", palette.border()))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Theme;

    const NOW: u64 = 1_700_003_900;

    fn orphan(port: u16, command: Option<&str>, name: &str, ago: u64) -> OrphanPort {
        OrphanPort {
            port,
            pid: 4300,
            command: command.map(str::to_string),
            session_name: name.to_string(),
            ended_at: NOW - ago,
        }
    }

    fn text(orphans: &[OrphanPort], width: usize) -> String {
        line(orphans, NOW, width, Palette::new(Theme::Terminal, true)).to_string()
    }

    #[test]
    fn one_orphan_is_named_with_its_session() {
        let one = [orphan(8080, Some("python3"), "demo-api-old", 240)];
        assert_eq!(
            text(&one, 110),
            "orphan ports: 8080 python3, left by demo-api-old (ended 4m ago)"
        );
    }

    #[test]
    fn several_are_separated_and_cut_to_width() {
        let several = [
            orphan(8080, Some("python3"), "demo-api-old", 240),
            orphan(3000, None, "demo-web-old", 7_200),
            orphan(5432, Some("demo\x1bdb"), "demo-db-old", 60),
        ];
        assert_eq!(
            text(&several, 200),
            "orphan ports: 8080 python3, left by demo-api-old (ended 4m ago); \
             3000, left by demo-web-old (ended 2h 0m ago); \
             5432 demo?db, left by demo-db-old (ended 1m ago)"
        );
        let cut = text(&several, 80);
        assert_eq!(
            cut,
            "orphan ports: 8080 python3, left by demo-api-old (ended 4m ago); +2 more"
        );
        assert!(text::width(&cut) <= 80);
        assert_eq!(text(&several, 22), "orphan ports: +3 more");
    }
}
