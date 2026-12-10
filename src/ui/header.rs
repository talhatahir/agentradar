//! The top of the screen: how many sessions and what they are doing, and
//! under that the usage limits as bars when known.

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::bars;
use super::theme::Palette;
use crate::app::App;
use crate::format;
use crate::model::{Pace, Quota, Status, Window};
use crate::table;

/// Cells in a quota bar when there is room.
const BAR: usize = 20;
/// The bars' length when the full labels and reset times would not fit
/// with full-length bars.
const SHORT_BAR: usize = 12;
/// Bars are never narrower than this; below it the plain text is shown.
const NARROWEST_BAR: usize = 8;
/// The label at the start of the quota line, when there is room.
const HEADING: &str = "Usage limits";
/// Blank columns between the two windows.
const GAP: &str = "   ";

/// The quota to draw as bars: known, with at least one window, and the
/// quota panel switched on.
pub fn quota(app: &App) -> Option<Quota> {
    if !app.settings.panels.quota {
        return None;
    }
    let quota = app.update.as_ref()?.snapshot.quota?;
    (!quota.is_empty()).then_some(quota)
}

pub fn draw_title(frame: &mut Frame, area: Rect, app: &App, palette: Palette) {
    let mut title: Vec<Span> = palette.gradient_title("agentradar");
    title.push("  ".into());
    match &app.update {
        None => title.push(Span::styled("reading the session list…", palette.dim())),
        Some(_) => {
            let all = app.sessions();
            let total = all.len();
            let noun = if total == 1 { "session" } else { "sessions" };
            title.push(format!("{total} {noun}").into());

            let counts = [
                (Status::Waiting, "waiting"),
                (Status::Done, "done"),
                (Status::Busy, "busy"),
                (Status::Idle, "idle"),
                (Status::Unknown, "other"),
            ];
            // A count that does not fit whole is left out, with the ones
            // after it, rather than cut mid-word.
            let mut first = true;
            let mut width = Line::from(title.clone()).width();
            for (status, word) in counts {
                let n = all.iter().filter(|s| s.status == status).count();
                if n == 0 {
                    continue;
                }
                let count = format!("{n} {word}");
                width += 2 + count.chars().count();
                if width > usize::from(area.width) {
                    break;
                }
                title.push(if first { ": " } else { ", " }.into());
                title.push(Span::styled(count, palette.status(status)));
                first = false;
            }
        }
    }
    // How the sessions are paid for, at the right, when it fits beside the
    // rest with two columns to spare; otherwise it is left out.
    let login = app
        .update
        .as_ref()
        .and_then(|u| u.snapshot.login.as_ref())
        .and_then(|login| Some((login.label()?, login.signed_out())));
    let title = Line::from(title);
    frame.render_widget(Paragraph::new(title.clone()), area);
    if let Some((label, signed_out)) = login {
        let style = if signed_out {
            palette.warning()
        } else {
            palette.dim()
        };
        let right = Line::from(Span::styled(label, style));
        if title.width() + 2 + right.width() <= usize::from(area.width) {
            frame.render_widget(Paragraph::new(right.right_aligned()), area);
        }
    }
}

pub fn draw_quota(frame: &mut Frame, area: Rect, quota: &Quota, now: u64, palette: Palette) {
    let line = quota_line(quota, now, usize::from(area.width), palette);
    frame.render_widget(Paragraph::new(line), area);
}

/// What a rung of the quota line's narrowing keeps.
#[derive(Debug, Clone, Copy)]
struct Fit {
    /// The `Usage limits` heading at the start.
    heading: bool,
    /// `Current usage` and `Weekly usage (all models)`, or `5h` and `7d`.
    long_labels: bool,
    /// `full in …` after an ahead-of-pace arrow.
    full: bool,
    /// `resets in …`.
    resets: bool,
    /// The pace arrow, `⇡8%` or `⇣31%`.
    pace: bool,
    /// Cells in each bar.
    cells: usize,
}

/// One window: `Current usage ███████░░░░░░░░░░░░░ 35%`, then the pace
/// (`⇡8%`, `full in 1h 20m`) and `resets in 1h 41m`, as `fit` allows.
fn window_spans(
    label: &str,
    window: Window,
    length: u64,
    now: u64,
    fit: Fit,
    palette: Palette,
) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(label.to_string(), palette.dim()), " ".into()];
    spans.extend(bars::bar(window.used_pct, fit.cells, palette));
    spans.push(" ".into());
    spans.push(Span::styled(
        format::percent(window.used_pct),
        palette.level(window.used_pct),
    ));
    if fit.pace {
        if let Some(pace) = window.pace(length, now) {
            spans.push(" ".into());
            spans.push(Span::styled(
                table::pace_text(pace),
                pace_style(pace, palette),
            ));
            if let (true, Some(secs)) = (fit.full, pace.full_in) {
                spans.push("  ".into());
                spans.push(Span::styled(
                    table::full_in_text(secs),
                    palette.fixed(PACE_YELLOW, Color::Yellow),
                ));
            }
        }
    }
    if fit.resets {
        let when = match window.resets_at {
            Some(at) if at > now => Some(format!("resets in {}", format::duration(at - now))),
            // The window has rolled over since the figure was captured.
            Some(at) => Some(format!("reset {} ago", format::duration(now - at))),
            None => None,
        };
        if let Some(when) = when {
            spans.push("  ".into());
            spans.push(Span::styled(when, palette.dim()));
        }
    }
    spans
}

/// Ahead of pace by this many points or more reads as a danger (red);
/// less is a warning (yellow).
const PACE_DANGER: f64 = 15.0;

/// The pace colours, the same in every theme so that green, yellow and
/// red always mean the same. Each is one of the 256 standard colours, so
/// it looks the same without 24-bit colour too.
const PACE_GREEN: Color = Color::Rgb(0x5f, 0xd7, 0x5f);
const PACE_YELLOW: Color = Color::Rgb(0xff, 0xd7, 0x00);
const PACE_RED: Color = Color::Rgb(0xff, 0x5f, 0x5f);

/// Behind pace is green; ahead is yellow, or red from [`PACE_DANGER`].
/// The `terminal` theme uses the terminal's own green, yellow and red.
fn pace_style(pace: Pace, palette: Palette) -> Style {
    match pace.delta {
        d if d >= PACE_DANGER => palette.fixed(PACE_RED, Color::Red),
        d if d > 0.0 => palette.fixed(PACE_YELLOW, Color::Yellow),
        _ => palette.fixed(PACE_GREEN, Color::Green),
    }
}

fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(Span::width).sum()
}

/// The quota windows that have figures, with their labels and lengths.
fn windows(quota: &Quota, long_labels: bool) -> Vec<(&'static str, Window, u64)> {
    table::quota_windows(quota)
        .into_iter()
        .filter_map(|(short, window, length)| {
            let label = match (long_labels, short) {
                (false, _) => short,
                (true, "5h") => "Current usage",
                (true, _) => "Weekly usage (all models)",
            };
            Some((label, window?, length))
        })
        .collect()
}

/// The quota line for a row `width` columns wide. When it is too narrow,
/// the `Usage limits` heading goes first, then the bars shorten, then
/// `full in …` goes, then `resets in …`, then `Current usage` and `Weekly usage (all models)` shorten to
/// `5h` and `7d` with full bars again, then the bars shrink to eight cells;
/// then the pace arrows go, with the bars back as long as they fit, and
/// last the plain text line is shown instead.
pub fn quota_line(quota: &Quota, now: u64, width: usize, palette: Palette) -> Line<'static> {
    let long = |full, resets, cells| Fit {
        heading: false,
        long_labels: true,
        full,
        resets,
        pace: true,
        cells,
    };
    // The labels, reset times and pace are worth more than long bars; a
    // pace arrow, a few columns, outlasts the reset times and the labels.
    let mut tries = vec![
        Fit {
            heading: true,
            ..long(true, true, BAR)
        },
        long(true, true, BAR),
        long(true, true, SHORT_BAR),
        long(false, true, SHORT_BAR),
        long(false, false, SHORT_BAR),
    ];
    for pace in [true, false] {
        tries.extend((NARROWEST_BAR..=BAR).rev().map(|cells| Fit {
            heading: false,
            long_labels: false,
            full: false,
            resets: false,
            pace,
            cells,
        }));
    }
    for fit in tries {
        let mut spans: Vec<Span<'static>> = Vec::new();
        if fit.heading {
            spans.extend(palette.gradient_title(HEADING));
            spans.push("  ".into());
        }
        let start = spans.len();
        for (label, window, length) in windows(quota, fit.long_labels) {
            if spans.len() > start {
                spans.push(GAP.into());
            }
            spans.extend(window_spans(label, window, length, now, fit, palette));
        }
        if spans_width(&spans) <= width {
            return Line::from(spans);
        }
    }

    let text = table::quota_text(quota, now).unwrap_or_default();
    Line::from(vec![Span::styled("quota  ", palette.dim()), text.into()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Theme;
    use crate::ui::text;

    const NOW: u64 = 1_700_003_900;

    fn quota(five: Option<f64>, seven: Option<f64>) -> Quota {
        Quota {
            five_hour: five.map(|used_pct| Window {
                used_pct,
                resets_at: Some(NOW + 6_100),
            }),
            seven_day: seven.map(|used_pct| Window {
                used_pct,
                resets_at: Some(NOW + 496_100),
            }),
            captured_at: Some(NOW - 12),
        }
    }

    fn line(quota: &Quota, width: usize) -> String {
        let palette = Palette::new(Theme::Terminal, true);
        quota_line(quota, NOW, width, palette).to_string()
    }

    // The demo's figures: the five-hour window behind pace, the week ahead.
    const FULL: &str = "Current usage ███████░░░░░░░░░░░░░ 35% ⇣31%  resets in 1h 41m   \
                        Weekly usage (all models) █████░░░░░░░░░░░░░░░ 26% ⇡8%  full in 3d 13h  resets in 5d 17h";

    /// The heading at the start of a wide line.
    const HEAD: &str = "Usage limits  ";

    #[test]
    fn both_windows_fit_a_wide_row_with_no_age() {
        let text = line(&quota(Some(35.0), Some(26.0)), 190);
        assert_eq!(text, format!("{HEAD}{FULL}"));
        assert!(!text.contains("ago"), "{text}");
    }

    #[test]
    fn one_window_is_drawn_alone() {
        let text = line(&quota(None, Some(17.0)), 110);
        assert!(
            text.starts_with("Usage limits  Weekly usage (all models) ███░░"),
            "{text}"
        );
        assert!(!text.contains("Current"), "{text}");
        let text = line(&quota(Some(35.0), None), 110);
        assert!(
            text.starts_with("Usage limits  Current usage ███████░"),
            "{text}"
        );
        assert!(!text.contains("Weekly"), "{text}");
    }

    #[test]
    fn bars_clamp_but_the_figure_is_as_reported() {
        let text = line(&quota(Some(0.0), Some(150.0)), 180);
        assert!(
            text.starts_with("Usage limits  Current usage ░░░░░░░░░░░░░░░░░░░░ 0%"),
            "{text}"
        );
        assert!(
            text.contains("Weekly usage (all models) ████████████████████ 150%"),
            "{text}"
        );
        let text = line(&quota(Some(100.0), None), 140);
        assert!(
            text.starts_with("Usage limits  Current usage ████████████████████ 100%"),
            "{text}"
        );
    }

    #[test]
    fn narrowing_gives_things_up_in_order() {
        let q = quota(Some(35.0), Some(26.0));
        let full = text::width(FULL);

        // Just room for the heading.
        let text = line(&q, full + text::width(HEAD));
        assert_eq!(text, format!("{HEAD}{FULL}"));

        // One column less: the heading goes first.
        let text = line(&q, full + text::width(HEAD) - 1);
        assert_eq!(text, FULL);

        // Then the bars shorten, keeping the rest.
        let text = line(&q, full - 1);
        assert_eq!(
            text,
            "Current usage ████░░░░░░░░ 35% ⇣31%  resets in 1h 41m   \
             Weekly usage (all models) ███░░░░░░░░░ 26% ⇡8%  full in 3d 13h  resets in 5d 17h"
        );

        // Then `full in` goes.
        let text = line(&q, 122);
        assert_eq!(
            text,
            "Current usage ████░░░░░░░░ 35% ⇣31%  resets in 1h 41m   \
             Weekly usage (all models) ███░░░░░░░░░ 26% ⇡8%  resets in 5d 17h"
        );

        // Then the reset times; the pace arrows stay.
        let text = line(&q, 106);
        assert_eq!(
            text,
            "Current usage ████░░░░░░░░ 35% ⇣31%   Weekly usage (all models) ███░░░░░░░░░ 26% ⇡8%"
        );

        // Then the labels shorten, with full bars again.
        let text = line(&q, 70);
        assert_eq!(
            text,
            "5h ███████░░░░░░░░░░░░░ 35% ⇣31%   7d █████░░░░░░░░░░░░░░░ 26% ⇡8%"
        );

        // Then the bars shrink, one cell at a time.
        let text = line(&q, 65);
        assert_eq!(
            text,
            "5h ███████░░░░░░░░░░░░ 35% ⇣31%   7d █████░░░░░░░░░░░░░░ 26% ⇡8%"
        );

        // Down to eight cells.
        let text = line(&q, 42);
        assert_eq!(text, "5h ███░░░░░ 35% ⇣31%   7d ██░░░░░░ 26% ⇡8%");

        // Then the arrows go, and the bars are as long as fits.
        let text = line(&q, 41);
        assert_eq!(text, "5h ████░░░░░░░░ 35%   7d ███░░░░░░░░░ 26%");

        // Down to eight cells again.
        let text = line(&q, 33);
        assert_eq!(text, "5h ███░░░░░ 35%   7d ██░░░░░░ 26%");

        // Then the plain text, cut by the screen.
        let text = line(&q, 32);
        assert!(
            text.starts_with("quota  5h 35% ⇣31%, resets in 1h 41m"),
            "{text}"
        );
    }

    #[test]
    fn without_pace_the_line_narrows_as_before() {
        // Both windows on pace: 66% of five hours and 18% of the week
        // passed.
        let q = quota(Some(66.0), Some(18.0));
        let text = line(&q, 160);
        assert!(!text.contains(['⇡', '⇣']), "{text}");
        assert!(!text.contains("full in"), "{text}");
        assert_eq!(
            line(&q, 90),
            "Current usage ████████░░░░ 66%   Weekly usage (all models) ██░░░░░░░░░░ 18%"
        );
        assert_eq!(line(&q, 33), "5h █████░░░ 66%   7d █░░░░░░░ 18%");
        assert!(line(&q, 32).starts_with("quota  5h 66%, resets"));
    }

    #[test]
    fn the_line_never_overflows() {
        let quotas = [
            quota(Some(35.0), Some(26.0)),
            quota(Some(90.0), Some(60.0)),
            quota(Some(10.0), Some(5.0)),
            quota(Some(66.0), Some(18.0)),
            quota(None, Some(26.0)),
            quota(Some(100.0), None),
        ];
        for q in quotas {
            for width in 0..=200 {
                let text = line(&q, width);
                if !text.starts_with("quota  ") {
                    assert!(text::width(&text) <= width, "{width}: {text}");
                }
            }
        }
        // The arrows are one column each.
        assert_eq!(text::width("⇡8%"), 3);
        assert_eq!(text::width("⇣31%"), 4);
    }

    #[test]
    fn ahead_is_yellow_then_red_and_behind_is_green() {
        use ratatui::style::Color;
        let palette = Palette::new(Theme::Terminal, true);
        let style = |delta| {
            pace_style(
                Pace {
                    delta,
                    full_in: None,
                },
                palette,
            )
            .fg
        };
        assert_eq!(style(2.0), Some(Color::Yellow));
        assert_eq!(style(14.9), Some(Color::Yellow));
        assert_eq!(style(15.0), Some(Color::Red));
        assert_eq!(style(-31.0), Some(Color::Green));

        // On screen: the week's arrow and its `full in` are yellow, the
        // five-hour one green.
        let q = quota(Some(35.0), Some(26.0));
        let spans = quota_line(&q, NOW, 160, palette).spans;
        let colour = |text: &str| {
            spans
                .iter()
                .find(|span| span.content == text)
                .unwrap_or_else(|| panic!("no span {text:?}"))
                .style
                .fg
        };
        assert_eq!(colour("⇣31%"), Some(Color::Green));
        assert_eq!(colour("⇡8%"), Some(Color::Yellow));
        assert_eq!(colour("full in 3d 13h"), Some(Color::Yellow));

        // Every theme with its own colours uses the same three, whatever
        // its own green, yellow and red are.
        for theme in Theme::ALL {
            let palette = Palette::new(theme, true);
            if theme == Theme::Terminal {
                continue;
            }
            let spans = quota_line(&q, NOW, 160, palette).spans;
            let colour = |text: &str| spans.iter().find(|s| s.content == text).unwrap().style.fg;
            assert_eq!(colour("⇣31%"), Some(PACE_GREEN), "{theme}");
            assert_eq!(colour("⇡8%"), Some(PACE_YELLOW), "{theme}");
            assert_eq!(colour("full in 3d 13h"), Some(PACE_YELLOW), "{theme}");
        }
    }

    #[test]
    fn a_window_that_has_rolled_over_says_so() {
        let q = Quota {
            five_hour: Some(Window {
                used_pct: 90.0,
                resets_at: Some(NOW - 300),
            }),
            seven_day: None,
            captured_at: None,
        };
        let text = line(&q, 80);
        assert!(text.ends_with("90%  reset 5m ago"), "{text}");
    }
}
