//! The box that asks before a stop, and the bottom line after an action.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph};
use ratatui::Frame;

use super::text;
use super::theme::Palette;
use crate::actions::Signal;
use crate::app::{Request, Target};
use crate::format;
use crate::model::Status;

/// The widest the box gets, border included.
const WIDTH: u16 = 60;

/// Room for the border and the padding on each side.
const FRAME: u16 = 4;

/// The box's title and lines for `request`, each line at most `room`
/// columns wide.
pub fn content(request: &Request, room: usize, palette: Palette) -> (String, Vec<Line<'static>>) {
    let force = request.signal == Signal::Kill;
    let verb = if force { "Force-stop" } else { "Stop" };
    let fit = |text: String| text::shorten(&text, room);
    let mut lines: Vec<Line<'static>> = vec![Line::default()];

    let (title, explain): (String, &[&str]) = match &request.target {
        Target::Session {
            name, pid, status, ..
        } => {
            let name = format::printable(name);
            let name = text::shorten(&name, room.saturating_sub(verb.len() + 2));
            lines.push(Line::from(Span::styled(
                format!("{verb} {name}?"),
                palette.bold(),
            )));
            // Stopping a session that is working or waiting on you loses
            // that work, so its status stands out.
            let word = status.label().to_string();
            lines.push(Line::from(vec![
                "status ".into(),
                match status {
                    Status::Busy | Status::Waiting => Span::styled(word, palette.error()),
                    _ => word.into(),
                },
                format!(" · pid {pid}").into(),
            ]));
            let explain: &[&str] = if force {
                &[
                    "It gets SIGKILL and stops at once.",
                    "Unsaved work is lost.",
                ]
            } else {
                &[
                    "It gets SIGTERM and exits, as closing its tab would.",
                    "Programs it started keep running.",
                ]
            };
            (format!(" {verb} session "), explain)
        }
        Target::Port(orphan) => {
            lines.push(Line::from(Span::styled(
                format!("{verb} port {}?", orphan.port),
                palette.bold(),
            )));
            let program = orphan
                .command
                .as_deref()
                .map_or_else(String::new, |c| format!("{} · ", format::printable(c)));
            lines.push(Line::from(fit(format!(
                "{program}pid {} · left by {}",
                orphan.pid,
                format::printable(&orphan.session_name)
            ))));
            let explain: &[&str] = if force {
                &["It gets SIGKILL and stops at once."]
            } else {
                &["It gets SIGTERM."]
            };
            (format!(" {verb} orphan port "), explain)
        }
        Target::Ports(orphans) => {
            let question = if orphans.len() == 1 {
                "Stop the only orphan port?".to_string()
            } else {
                format!("Stop all {} orphan ports?", orphans.len())
            };
            lines.push(Line::from(Span::styled(question, palette.bold())));
            let numbers: Vec<String> = orphans.iter().map(|o| o.port.to_string()).collect();
            let label = if orphans.len() == 1 { "port" } else { "ports" };
            lines.push(Line::from(format!(
                "{label} {}",
                text::join_within(&numbers, ", ", room.saturating_sub(label.len() + 1))
            )));
            let explain: &[&str] = if orphans.len() == 1 {
                &["It gets SIGTERM."]
            } else {
                &["Each gets SIGTERM."]
            };
            (" Stop orphan ports ".to_string(), explain)
        }
    };

    lines.push(Line::default());
    for line in explain {
        lines.push(Line::from(Span::styled(
            fit((*line).to_string()),
            palette.dim(),
        )));
    }
    lines.push(Line::default());
    lines.push(
        Line::from(vec![
            Span::styled("Enter", palette.bold()),
            Span::styled(" stop     ", palette.dim()),
            Span::styled("Esc", palette.bold()),
            Span::styled(" cancel", palette.dim()),
        ])
        .centered(),
    );
    (title, lines)
}

/// Draw the question for `request` in a box in the middle of the screen,
/// over everything else.
pub fn draw(frame: &mut Frame, request: &Request, palette: Palette) {
    let width = WIDTH.min(frame.area().width);
    let room = usize::from(width.saturating_sub(FRAME));
    let (title, lines) = content(request, room, palette);
    draw_box(frame, title, lines, palette);
}

/// The box's title and lines asking to switch the bell, which is `on` now.
pub fn bell_content(on: bool, room: usize, palette: Palette) -> (String, Vec<Line<'static>>) {
    let fit = |text: &str| text::shorten(text, room);
    let (question, verb) = if on {
        ("Turn the bell off?", " turn off     ")
    } else {
        ("Turn the bell on?", " turn on     ")
    };
    let lines = vec![
        Line::default(),
        Line::from(Span::styled(question, palette.bold())),
        Line::default(),
        Line::from(Span::styled(
            fit("It rings when a session is done or waiting for you."),
            palette.dim(),
        )),
        Line::from(Span::styled(
            fit("What it does is set in your terminal."),
            palette.dim(),
        )),
        Line::default(),
        Line::from(vec![
            Span::styled("Enter", palette.bold()),
            Span::styled(verb, palette.dim()),
            Span::styled("Esc", palette.bold()),
            Span::styled(" cancel", palette.dim()),
        ])
        .centered(),
    ];
    (" Bell ".to_string(), lines)
}

/// Draw the question about the bell, which is `on` now.
pub fn draw_bell(frame: &mut Frame, on: bool, palette: Palette) {
    let width = WIDTH.min(frame.area().width);
    let room = usize::from(width.saturating_sub(FRAME));
    let (title, lines) = bell_content(on, room, palette);
    draw_box(frame, title, lines, palette);
}

/// `lines` in a box titled `title`, in the middle of the screen.
fn draw_box(frame: &mut Frame, title: String, lines: Vec<Line<'static>>, palette: Palette) {
    let screen = frame.area();
    let width = WIDTH.min(screen.width);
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
                .title(Span::styled(title, palette.bold()))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
}

/// A message about an action.
pub fn notice(text: &str, palette: Palette) -> Line<'static> {
    Line::from(Span::styled(format::printable(text), palette.bold()))
}
