//! The sessions table.

use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState};
use ratatui::Frame;

use super::bars;
use super::text;
use super::theme::Palette;
use crate::format;
use crate::model::{Session, Snapshot, Status};
use crate::poller::Update;
use crate::table::{self, Column, BLANK};

/// Blank columns between two table columns.
const SPACING: u16 = 2;
/// The name and status columns are never squeezed below this.
const NARROWEST: u16 = 8;
/// Cells in the context bar when there is room.
const BAR: u16 = 10;
/// A context bar narrower than this is left out.
const NARROWEST_BAR: u16 = 3;

/// When the screen is too narrow, columns go in this order, least
/// important first. Status and name always stay.
const DROP_ORDER: [Column; 9] = [
    Column::Ports,
    Column::Memory,
    Column::Worktree,
    Column::Branch,
    Column::Cpu,
    Column::Tokens,
    Column::Project,
    Column::Model,
    Column::Context,
];

/// These columns are never wider than this, however long their text.
const WIDEST: [(Column, u16); 2] = [(Column::Name, 30), (Column::Branch, 24)];

/// Before any column is dropped, these are shortened, in this order, but
/// never below the given width.
const SHORTEN_ORDER: [(Column, u16); 5] = [
    (Column::Project, 14),
    (Column::Worktree, 12),
    (Column::Branch, 14),
    (Column::Model, 10),
    (Column::Name, 20),
];

/// One column of the table, ready to draw.
struct Fitted {
    column: Column,
    width: u16,
    cells: Vec<String>,
    /// Cells of the bar before the percentage; only the context column has
    /// one.
    bar: u16,
}

fn marker(status: Status) -> &'static str {
    match status {
        Status::Waiting => "▲",
        Status::Done => "✓",
        Status::Busy => "●",
        Status::Idle => "○",
        Status::Unknown => "?",
    }
}

fn text_width(text: &str) -> u16 {
    text::width_u16(text)
}

fn total_width(columns: &[Fitted]) -> u16 {
    let gaps = SPACING * columns.len().saturating_sub(1) as u16;
    columns
        .iter()
        .fold(gaps, |sum, column| sum.saturating_add(column.width))
}

/// Choose the columns that fit in `available` and how wide each is. With
/// `ports` false the ports column is left out even when there is data.
fn fit(snapshot: &Snapshot, available: u16, ports: bool) -> Vec<Fitted> {
    let mut columns: Vec<Fitted> = table::visible_columns(snapshot)
        .into_iter()
        .filter(|column| ports || *column != Column::Ports)
        .map(|column| {
            let cells: Vec<String> = snapshot
                .sessions
                .iter()
                .map(|session| {
                    let text = column.cell(session).unwrap_or_else(|| BLANK.to_string());
                    if column == Column::Status {
                        format!("{} {text}", marker(session.status))
                    } else {
                        text
                    }
                })
                .collect();
            let width = cells
                .iter()
                .map(|cell| text_width(cell))
                .chain([text_width(column.title())])
                .max()
                .unwrap_or(0);
            Fitted {
                column,
                width,
                cells,
                bar: 0,
            }
        })
        .collect();

    for (capped, widest) in WIDEST {
        if let Some(fitted) = columns.iter_mut().find(|f| f.column == capped) {
            fitted.width = fitted.width.min(widest);
        }
    }

    // Too wide: first shorten the long text columns, then drop columns,
    // and as a last resort squeeze the two that always stay.
    for (shortened, floor) in SHORTEN_ORDER {
        let excess = total_width(&columns).saturating_sub(available);
        if let Some(fitted) = columns.iter_mut().find(|f| f.column == shortened) {
            fitted.width = fitted
                .width
                .saturating_sub(excess)
                .max(floor.min(fitted.width));
        }
    }
    for dropped in DROP_ORDER {
        if total_width(&columns) <= available {
            break;
        }
        columns.retain(|fitted| fitted.column != dropped);
    }
    for squeezed in [Column::Name, Column::Status] {
        let excess = total_width(&columns).saturating_sub(available);
        if let Some(fitted) = columns.iter_mut().find(|f| f.column == squeezed) {
            fitted.width = fitted
                .width
                .saturating_sub(excess)
                .max(NARROWEST.min(fitted.width));
        }
    }

    for fitted in &mut columns {
        for cell in &mut fitted.cells {
            shorten(cell, fitted.width);
        }
    }
    give_bar_room(&mut columns, snapshot, available);
    columns
}

/// The context bar comes last: it gets the room the columns leave, inside
/// the context column (its title is wider than a percentage) and after the
/// table, up to [`BAR`] cells. Below [`NARROWEST_BAR`] it is left out, so it
/// never costs a column or shortens any text.
fn give_bar_room(columns: &mut [Fitted], snapshot: &Snapshot, available: u16) {
    let has_pct = snapshot
        .sessions
        .iter()
        .any(|session| context_pct(session).is_some());
    let slack = available.saturating_sub(total_width(columns));
    let Some(fitted) = columns.iter_mut().find(|f| f.column == Column::Context) else {
        return;
    };
    if !has_pct {
        return;
    }
    let figure = figure_width(fitted);
    // One blank between the bar and the percentage.
    let room = (fitted.width - figure.min(fitted.width))
        .saturating_add(slack)
        .saturating_sub(1);
    let bar = room.min(BAR);
    if bar >= NARROWEST_BAR {
        fitted.bar = bar;
        fitted.width = fitted.width.max(bar + 1 + figure);
    }
}

/// The widest percentage (or blank) in a context column.
fn figure_width(fitted: &Fitted) -> u16 {
    fitted
        .cells
        .iter()
        .map(|cell| text_width(cell))
        .max()
        .unwrap_or(0)
}

fn context_pct(session: &Session) -> Option<f64> {
    session.usage.as_ref().and_then(|usage| usage.context_pct)
}

/// The dim line under a session's row: what a waiting session waits for
/// (`└ waiting: permission prompt`), or what a done one did
/// (`└ finished 4m ago · worked 6m · +312 −87`). `None` for any other
/// session, and when there is nothing to say.
pub fn note(session: &Session, now: u64) -> Option<String> {
    match session.status {
        Status::Waiting => {
            let what = session.entry.waiting_for.as_deref()?.trim();
            (!what.is_empty())
                .then(|| format!("└ {}: {}", session.status_text(), format::printable(what)))
        }
        Status::Done => {
            let summary = session
                .finish
                .as_ref()?
                .summary(session.usage.as_ref(), now);
            (!summary.is_empty()).then(|| format!("└ {summary}"))
        }
        _ => None,
    }
}

/// Rows a session takes in the table: two when its note is shown. Whether
/// there is a note does not depend on the time, only its wording does.
pub fn row_height(session: &Session, notes: bool) -> u16 {
    if notes && note(session, 0).is_some() {
        2
    } else {
        1
    }
}

/// Cut `text` to `width` columns, ending in an ellipsis when cut.
fn shorten(text: &mut String, width: u16) {
    *text = text::shorten(text, usize::from(width));
}

fn cell_style(column: Column, session: &Session, text: &str, palette: Palette) -> Style {
    if text == BLANK {
        return palette.dim();
    }
    match column {
        Column::Status => palette.status(session.status),
        Column::Cpu => session
            .cpu_pct
            .map_or(Style::new(), |pct| cpu_style(pct, palette)),
        // The context cell styles its own spans: see `context_cell`.
        _ => Style::new(),
    }
}

/// How many cores the machine has, for the CPU column's colours.
fn cores() -> f32 {
    std::thread::available_parallelism().map_or(1, |n| n.get()) as f32
}

/// A session's CPU, `pct` of one core: dim when it is next to nothing,
/// yellow from half of the whole machine, red from 80%.
fn cpu_style(pct: f32, palette: Palette) -> Style {
    let share = pct / (cores() * 100.0);
    if share >= 0.8 {
        palette.error()
    } else if share >= 0.5 {
        palette.warning()
    } else if pct < 5.0 {
        palette.dim()
    } else {
        Style::new()
    }
}

/// `██████░░░░ 43%`: the bar, then the percentage right-aligned to the
/// widest one, so the bars of every row line up. Without a bar, or without
/// a percentage, it is the text alone.
fn context_cell(fitted: &Fitted, session: &Session, text: &str, palette: Palette) -> Cell<'static> {
    let pct = context_pct(session);
    let style = pct.map_or(Style::new(), |pct| palette.level(pct));
    let (Some(pct), true) = (pct, fitted.bar > 0) else {
        let style = if text == BLANK { palette.dim() } else { style };
        return Cell::from(Line::from(Span::styled(text.to_string(), style)).right_aligned());
    };
    let figure = figure_width(fitted);
    let lead = fitted.width.saturating_sub(fitted.bar + 1 + figure);
    let pad = figure.saturating_sub(text_width(text));
    let mut spans = vec![Span::raw(" ".repeat(usize::from(lead)))];
    spans.extend(bars::bar(pct, usize::from(fitted.bar), palette));
    spans.push(Span::raw(" ".repeat(1 + usize::from(pad))));
    spans.push(Span::styled(text.to_string(), style));
    Cell::from(Line::from(spans))
}

fn aligned(column: Column, text: &str) -> Line<'_> {
    if column.right_aligned() {
        Line::raw(text).right_aligned()
    } else {
        Line::raw(text)
    }
}

/// Rows the table needs to show everything, the lines under waiting
/// sessions included, and rows it keeps before less important parts get
/// any: its header and three more.
pub fn rows_wanted(update: Option<&Update>) -> (u16, u16) {
    match update {
        None => (0, 0),
        Some(update) if update.snapshot.sessions.is_empty() => (1, 1),
        Some(update) => {
            let sessions = &update.snapshot.sessions;
            let n = sessions.len().min(usize::from(u16::MAX - 1)) as u16;
            let lines = sessions
                .iter()
                .fold(1u16, |sum, s| sum.saturating_add(row_height(s, true)));
            (lines, n.min(3) + 1)
        }
    }
}

/// `ports` is whether the ports column is switched on.
pub fn draw(
    frame: &mut Frame,
    area: Rect,
    update: Option<&Update>,
    state: &mut TableState,
    ports: bool,
    now: u64,
    palette: Palette,
) {
    let Some(update) = update else {
        return; // the header already says the list is being read
    };
    let snapshot = &update.snapshot;
    if snapshot.sessions.is_empty() {
        let message = if update.health.agents_at.is_some() {
            "No sessions are running."
        } else {
            "No session data yet."
        };
        frame.render_widget(Paragraph::new(message).style(palette.dim()), area);
        return;
    }

    let columns = fit(snapshot, area.width, ports);
    // A two-row session needs room for both rows under the header, or the
    // table would scroll past it.
    let notes = area.height >= 3;
    let header = Row::new(columns.iter().map(|fitted| {
        let title = Line::raw(fitted.column.title());
        Cell::from(if fitted.column.right_aligned() {
            title.right_aligned()
        } else {
            title
        })
    }))
    .style(palette.bold());
    let rows = snapshot.sessions.iter().enumerate().map(|(i, session)| {
        Row::new(columns.iter().map(|fitted| {
            let text = fitted.cells[i].as_str();
            if fitted.column == Column::Context {
                return context_cell(fitted, session, text, palette);
            }
            Cell::from(aligned(fitted.column, text)).style(cell_style(
                fitted.column,
                session,
                text,
                palette,
            ))
        }))
        .height(row_height(session, notes))
    });
    let widths: Vec<Constraint> = columns
        .iter()
        .map(|fitted| Constraint::Length(fitted.width))
        .collect();

    let table = Table::new(rows, widths.clone())
        .header(header)
        .column_spacing(SPACING)
        .row_highlight_style(palette.highlight());
    frame.render_stateful_widget(table, area, state);
    if notes {
        draw_notes(
            frame, area, snapshot, &columns, &widths, state, now, palette,
        );
    }
}

/// Write each visible session's note on its second row, from the name
/// column to the right edge. The table has drawn the rows already, the
/// highlight included, so the text is laid over them and keeps it.
#[allow(clippy::too_many_arguments)]
fn draw_notes(
    frame: &mut Frame,
    area: Rect,
    snapshot: &Snapshot,
    columns: &[Fitted],
    widths: &[Constraint],
    state: &TableState,
    now: u64,
    palette: Palette,
) {
    // The same layout the table uses for its columns.
    let spots = Layout::horizontal(widths.iter().copied())
        .flex(Flex::Start)
        .spacing(SPACING)
        .split(Rect::new(area.x, area.y, area.width, 1));
    let Some(x) = columns
        .iter()
        .position(|fitted| fitted.column == Column::Name)
        .and_then(|i| spots.get(i))
        .map(|spot| spot.x)
    else {
        return;
    };
    let room = usize::from(area.right().saturating_sub(x));
    // The rows start under the header.
    let mut y = area.y.saturating_add(1);
    for (i, session) in snapshot.sessions.iter().enumerate().skip(state.offset()) {
        if y >= area.bottom() {
            break;
        }
        let height = row_height(session, true);
        let below = y.saturating_add(1);
        if let (Some(note), true) = (note(session, now), below < area.bottom()) {
            let note = text::shorten(&note, room);
            let buffer = frame.buffer_mut();
            let (end, _) = buffer.set_stringn(x, below, &note, room, palette.dim());
            // On the selected row the highlight goes back over the note, as
            // it goes over every other cell of the row, so the note keeps
            // the highlight's readable text colour.
            if state.selected() == Some(i) {
                let width = end.saturating_sub(x);
                buffer.set_style(Rect::new(x, below, width, 1), palette.highlight());
            }
        }
        y = y.saturating_add(height);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Modifier;
    use ratatui::Terminal;

    use super::*;
    use crate::config::Theme;
    use crate::poller::Update;

    const NOW: u64 = 1_700_003_900;

    fn demo() -> Update {
        Update {
            snapshot: crate::demo::snapshot(NOW),
            health: crate::demo::health(NOW),
        }
    }

    fn context(columns: &[Fitted]) -> Option<&Fitted> {
        columns.iter().find(|f| f.column == Column::Context)
    }

    /// The table alone, drawn with `selected` highlighted.
    fn draw_table(
        update: &Update,
        width: u16,
        height: u16,
        selected: usize,
        palette: Palette,
    ) -> (Buffer, TableState) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut state = TableState::default().with_selected(Some(selected));
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw(frame, area, Some(update), &mut state, true, NOW, palette);
            })
            .unwrap();
        (terminal.backend().buffer().clone(), state)
    }

    fn rows_of(buffer: &Buffer) -> Vec<String> {
        let area = buffer.area;
        (area.top()..area.bottom())
            .map(|y| {
                (area.left()..area.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn the_context_bar_takes_the_room_left_up_to_ten_cells() {
        let snapshot = crate::demo::snapshot(NOW);
        let wide = fit(&snapshot, 200, true);
        assert_eq!(context(&wide).unwrap().bar, BAR);
        let full = total_width(&wide);

        // Narrower: the bar shrinks before anything else changes.
        let columns = fit(&snapshot, full - 4, true);
        assert_eq!(columns.len(), wide.len());
        assert_eq!(context(&columns).unwrap().bar, BAR - 4);
        // Inside the title's own width there is room for three cells.
        let columns = fit(&snapshot, full - 7, true);
        assert_eq!(columns.len(), wide.len());
        assert_eq!(context(&columns).unwrap().bar, 3);
        assert_eq!(context(&columns).unwrap().width, 7);
    }

    #[test]
    fn a_bar_with_too_little_room_is_left_out_and_the_percentage_stays() {
        let mut snapshot = crate::demo::snapshot(NOW);
        // A context column no wider than `100%` leaves no room inside it.
        snapshot.sessions[0].usage.as_mut().unwrap().context_pct = Some(100.0);
        let wide = fit(&snapshot, 200, true);
        let natural = total_width(&wide) - (BAR + 1) - 4 + 7;
        let columns = fit(&snapshot, natural, true);
        let fitted = context(&columns).unwrap();
        assert_eq!(fitted.bar, 0, "{natural}");
        assert_eq!(fitted.width, 7);

        // At 40 columns most columns are gone, but the context column
        // stays with its percentages.
        let columns = fit(&snapshot, 40, true);
        let fitted = context(&columns).unwrap();
        assert!(fitted.cells.contains(&"100%".to_string()));
        assert!(total_width(&columns) <= 40);
        // With nothing but the two columns that always stay and context,
        // a bar comes back if there is room for one.
        assert!(fitted.bar == 0 || fitted.bar >= NARROWEST_BAR);
    }

    #[test]
    fn no_percentage_anywhere_means_no_bar() {
        let mut snapshot = crate::demo::snapshot(NOW);
        for session in &mut snapshot.sessions {
            if let Some(usage) = session.usage.as_mut() {
                usage.context_pct = None;
            }
        }
        let columns = fit(&snapshot, 200, true);
        assert!(context(&columns).is_none_or(|f| f.bar == 0));
    }

    #[test]
    fn the_bar_lines_up_and_blank_rows_say_dash() {
        let (buffer, _) = draw_table(&demo(), 200, 8, 1, Palette::new(Theme::Terminal, true));
        let lines = rows_of(&buffer);
        let b2 = lines.iter().find(|l| l.contains("demo-shop-b2")).unwrap();
        let a1 = lines.iter().find(|l| l.contains("demo-shop-a1")).unwrap();
        assert!(b2.contains("███░░░░░░░ 31%"), "{lines:#?}");
        assert!(a1.contains("█░░░░░░░░░ 12%"), "{lines:#?}");
        assert_eq!(b2.find('█'), a1.find('█'), "{lines:#?}");
        let idle = lines.iter().find(|l| l.contains("demo-docs-c3")).unwrap();
        assert!(!idle.contains('░'), "{idle}");
    }

    #[test]
    fn only_waiting_and_done_sessions_have_a_note() {
        let snapshot = crate::demo::snapshot(NOW);
        let notes: Vec<Option<String>> = snapshot.sessions.iter().map(|s| note(s, NOW)).collect();
        assert_eq!(
            notes,
            vec![
                Some("└ waiting: permission prompt".to_string()),
                None,
                None,
                None,
                Some("└ finished 4m ago · worked 6m · +128 −14".to_string()),
                None,
                None,
            ]
        );
        let mut b2 = snapshot.sessions[0].clone();
        b2.entry.waiting_for = None;
        assert_eq!(note(&b2, NOW), None);
        b2.entry.waiting_for = Some("  ".to_string());
        assert_eq!(note(&b2, NOW), None);
        b2.entry.waiting_for = Some("a\x07bell".to_string());
        assert_eq!(note(&b2, NOW).as_deref(), Some("└ waiting: a?bell"));
        let mut busy = snapshot.sessions[1].clone();
        busy.entry.waiting_for = Some("permission prompt".to_string());
        assert_eq!(note(&busy, NOW), None, "only waiting sessions");
    }

    #[test]
    fn the_note_counts_in_the_rows_the_table_wants() {
        let update = demo();
        // Header, seven sessions, and the notes of the waiting one and the
        // done one; the least kept is the header and three rows.
        assert_eq!(rows_wanted(Some(&update)), (10, 4));
        let mut quiet = demo();
        quiet.snapshot.sessions[0].entry.waiting_for = None;
        assert_eq!(rows_wanted(Some(&quiet)), (9, 4));
    }

    #[test]
    fn the_note_sits_under_the_name_and_the_highlight_covers_it() {
        let palette = Palette::new(Theme::Terminal, true);
        let (buffer, state) = draw_table(&demo(), 110, 8, 0, palette);
        let lines = rows_of(&buffer);
        assert!(
            lines[1].starts_with("▲ waiting  demo-shop-b2"),
            "{lines:#?}"
        );
        assert_eq!(lines[2], "           └ waiting: permission prompt");
        assert!(
            lines[3].starts_with("● busy     demo-shop-a1"),
            "{lines:#?}"
        );
        assert_eq!(state.selected(), Some(0));
        // Both of the selected session's rows are highlighted, across the
        // whole width; the next session's row is not.
        for y in [1, 2] {
            for x in 0..110 {
                assert!(
                    buffer[(x, y)].modifier.contains(Modifier::REVERSED),
                    "{x},{y}"
                );
            }
        }
        assert!(!buffer[(0, 3)].modifier.contains(Modifier::REVERSED));
        // The note itself is dim.
        assert!(buffer[(11, 2)].modifier.contains(Modifier::DIM));

        // In a theme with its own colours, the selected note takes the
        // highlight's text colour like the rest of its row; unselected, it
        // is muted.
        let themed = Palette::new(Theme::Standard, true);
        let (buffer, _) = draw_table(&demo(), 110, 8, 0, themed);
        assert_eq!(buffer[(11, 2)].symbol(), "└");
        assert_eq!(buffer[(11, 2)].fg, themed.highlight().fg.unwrap());
        assert_eq!(buffer[(11, 2)].bg, themed.highlight().bg.unwrap());
        assert_eq!(buffer[(11, 2)].fg, buffer[(0, 1)].fg);
        let (buffer, _) = draw_table(&demo(), 110, 8, 1, themed);
        assert_eq!(buffer[(11, 2)].fg, themed.dim().fg.unwrap());

        // Selecting the next session highlights its row only.
        let (buffer, _) = draw_table(&demo(), 110, 8, 1, palette);
        assert!(!buffer[(0, 2)].modifier.contains(Modifier::REVERSED));
        assert!(buffer[(0, 3)].modifier.contains(Modifier::REVERSED));
        assert!(lines.iter().any(|l| l.contains("demo-docs-c3")));
    }

    #[test]
    fn a_short_table_keeps_the_selected_session_in_view() {
        let palette = Palette::new(Theme::Terminal, true);
        // Only one row under the header: no notes, so the waiting session
        // still fits.
        let (buffer, _) = draw_table(&demo(), 110, 2, 0, palette);
        let lines = rows_of(&buffer);
        assert!(lines[1].contains("demo-shop-b2"), "{lines:#?}");
        // Two rows: the waiting session and its note.
        let (buffer, _) = draw_table(&demo(), 110, 3, 0, palette);
        let lines = rows_of(&buffer);
        assert!(lines[1].contains("demo-shop-b2"), "{lines:#?}");
        assert!(lines[2].contains("└ waiting"), "{lines:#?}");
        // The last session selected on a short table: it scrolls into
        // view, and the note above it is not drawn over it.
        for height in 2..8 {
            let (buffer, state) = draw_table(&demo(), 110, height, 3, palette);
            let shown = rows_of(&buffer);
            assert!(
                shown.iter().any(|l| l.contains("demo-docs-c3")),
                "{height}: {shown:#?}"
            );
            assert_eq!(state.selected(), Some(3));
            assert!(
                shown
                    .iter()
                    .filter(|l| l.contains("└ waiting"))
                    .all(|l| l.starts_with("           └")),
                "{height}: {shown:#?}"
            );
        }
    }

    #[test]
    fn a_narrow_note_is_cut_and_nothing_is_drawn_past_the_edge() {
        let palette = Palette::new(Theme::Terminal, true);
        let (buffer, _) = draw_table(&demo(), 30, 8, 0, palette);
        let lines = rows_of(&buffer);
        assert!(lines[2].contains("└ waiting: per"), "{lines:#?}");
        assert!(lines[2].ends_with('…'), "{lines:#?}");
        for width in 0..40 {
            for height in 0..8 {
                draw_table(&demo(), width, height, 0, palette);
            }
        }
    }

    #[test]
    fn no_colour_means_no_colour_in_the_bars_or_notes() {
        for theme in Theme::ALL {
            let (buffer, _) = draw_table(&demo(), 200, 8, 1, Palette::new(theme, false));
            for cell in buffer.content() {
                assert_eq!(cell.fg, ratatui::style::Color::Reset, "{theme}");
                assert_eq!(cell.bg, ratatui::style::Color::Reset, "{theme}");
            }
        }
    }

    #[test]
    fn a_done_session_says_what_its_run_did() {
        let mut update = demo();
        let docs = update
            .snapshot
            .sessions
            .iter_mut()
            .find(|s| s.display_name() == "demo-docs-c3")
            .unwrap();
        docs.status = Status::Done;
        docs.finish = Some(crate::model::Finish {
            started: NOW - 600,
            ended: Some(NOW - 240),
            lines: None,
        });
        let (buffer, _) = draw_table(&update, 120, 12, 0, Palette::new(Theme::Terminal, true));
        let lines = rows_of(&buffer);
        let row = lines
            .iter()
            .position(|l| l.contains("demo-docs-c3"))
            .unwrap();
        assert!(
            lines[row].starts_with("✓ done     demo-docs-c3"),
            "{lines:#?}"
        );
        assert_eq!(
            lines[row + 1].trim_end(),
            "           └ finished 4m ago · worked 6m"
        );
    }
}
