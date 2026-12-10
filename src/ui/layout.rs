//! Which parts of the dashboard get rows when the screen is short.
//!
//! Parts are given rows in order of importance: the title line, the table
//! (its header and up to three rows), the footer, notices, the quota bars,
//! the orphan ports line, the blank line under the header, and last the
//! detail panel. Whatever is left then lets the table grow to its full
//! length, and any rows after that stay blank above the notices.

use ratatui::layout::Rect;

/// What the screen would like to show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wants {
    /// Rows the table needs to show everything: its header and every row.
    pub table: u16,
    /// Rows the table keeps before anything less important gets one: its
    /// header and up to three rows.
    pub table_min: u16,
    pub notices: u16,
    pub quota: bool,
    pub orphan: bool,
    /// The detail panel's height, border included, when it is wanted.
    pub detail: Option<u16>,
}

/// Rows given to each part, top to bottom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rows {
    pub title: u16,
    pub quota: u16,
    /// The blank line under the header.
    pub spacer: u16,
    pub table: u16,
    /// The blank line between the table and the detail panel.
    pub gap: u16,
    pub detail: u16,
    pub notices: u16,
    pub orphan: u16,
    pub footer: u16,
}

/// Share `height` rows out by importance.
pub fn plan(height: u16, wants: &Wants) -> Rows {
    let mut left = height;
    let mut take = |want: u16, whole: bool| {
        // A part that must be whole gets all it wants or nothing.
        let got = if whole && want > left {
            0
        } else {
            want.min(left)
        };
        left -= got;
        got
    };
    let mut rows = Rows {
        title: take(1, false),
        ..Rows::default()
    };
    let table_min = wants.table_min.min(wants.table);
    rows.table = take(table_min, false);
    rows.footer = take(1, false);
    rows.notices = take(wants.notices, false);
    rows.quota = take(u16::from(wants.quota), false);
    rows.orphan = take(u16::from(wants.orphan), false);
    rows.spacer = take(1, false);
    if let Some(detail) = wants.detail.filter(|&d| d > 0) {
        // The panel and the blank line above it are drawn whole or not at
        // all.
        if take(detail.saturating_add(1), true) > 0 {
            rows.gap = 1;
            rows.detail = detail;
        }
    }
    rows.table += take(wants.table.saturating_sub(table_min), false);
    rows
}

/// Where each part goes on screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Areas {
    pub title: Rect,
    pub quota: Rect,
    pub table: Rect,
    pub detail: Rect,
    pub notices: Rect,
    pub orphan: Rect,
    pub footer: Rect,
}

/// Lay `rows` out in `area`: the title, quota, table and detail panel from
/// the top, the notices, orphan line and footer from the bottom.
pub fn areas(area: Rect, rows: &Rows) -> Areas {
    let strip = |y: u16, height: u16| Rect {
        x: area.x,
        y,
        width: area.width,
        height,
    };
    let mut y = area.y;
    let mut next = |height: u16| {
        let rect = strip(y, height);
        y = y.saturating_add(height);
        rect
    };
    let title = next(rows.title);
    let quota = next(rows.quota);
    next(rows.spacer);
    let table = next(rows.table);
    next(rows.gap);
    let detail = next(rows.detail);

    let mut y = area.bottom();
    let mut previous = |height: u16| {
        y = y.saturating_sub(height);
        strip(y, height)
    };
    let footer = previous(rows.footer);
    let orphan = previous(rows.orphan);
    let notices = previous(rows.notices);
    Areas {
        title,
        quota,
        table,
        detail,
        notices,
        orphan,
        footer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demo: seven sessions, quota, an orphan port and a seven-row panel.
    fn demo() -> Wants {
        Wants {
            table: 5,
            table_min: 4,
            notices: 0,
            quota: true,
            orphan: true,
            detail: Some(7),
        }
    }

    fn total(rows: &Rows) -> u16 {
        rows.title
            + rows.quota
            + rows.spacer
            + rows.table
            + rows.gap
            + rows.detail
            + rows.notices
            + rows.orphan
            + rows.footer
    }

    #[test]
    fn a_tall_screen_has_room_for_everything() {
        let rows = plan(24, &demo());
        assert_eq!(
            rows,
            Rows {
                title: 1,
                quota: 1,
                spacer: 1,
                table: 5,
                gap: 1,
                detail: 7,
                notices: 0,
                orphan: 1,
                footer: 1,
            }
        );
    }

    #[test]
    fn the_detail_panel_goes_first_then_the_lesser_lines() {
        let rows = plan(12, &demo());
        assert_eq!(rows.detail, 0);
        assert_eq!(rows.table, 5, "the table takes the room back");
        assert_eq!((rows.quota, rows.orphan, rows.footer), (1, 1, 1));

        let rows = plan(7, &demo());
        assert_eq!((rows.title, rows.table, rows.footer), (1, 4, 1));
        assert_eq!((rows.quota, rows.orphan, rows.spacer), (1, 0, 0));

        let rows = plan(6, &demo());
        assert_eq!(
            (rows.title, rows.table, rows.footer, rows.quota),
            (1, 4, 1, 0)
        );

        let rows = plan(3, &demo());
        assert_eq!((rows.title, rows.table, rows.footer), (1, 2, 0));
    }

    #[test]
    fn notices_come_before_the_quota_bars() {
        let wants = Wants {
            notices: 2,
            ..demo()
        };
        let rows = plan(8, &wants);
        assert_eq!((rows.notices, rows.quota, rows.orphan), (2, 0, 0));
    }

    #[test]
    fn many_sessions_keep_the_footer_and_the_panel() {
        // Thirty sessions on 24 rows: the table keeps its header and three
        // rows, everything else is placed, and the table gets the rest.
        let wants = Wants {
            table: 31,
            ..demo()
        };
        let rows = plan(24, &wants);
        assert_eq!((rows.footer, rows.detail, rows.orphan), (1, 7, 1));
        // Title, quota, spacer, gap, orphan, footer, panel.
        assert_eq!(rows.table, 24 - 1 - 1 - 1 - 1 - 1 - 1 - 7);
        assert_eq!(total(&rows), 24);
    }

    #[test]
    fn the_rows_never_add_up_to_more_than_the_screen() {
        for height in 0..40 {
            for detail in [None, Some(0), Some(3), Some(9)] {
                let wants = Wants { detail, ..demo() };
                let rows = plan(height, &wants);
                assert!(total(&rows) <= height, "{height} {detail:?}");
                let areas = areas(Rect::new(0, 0, 10, height), &rows);
                assert!(areas.detail.bottom() <= height);
                assert!(areas.footer.y <= height);
            }
        }
    }
}
