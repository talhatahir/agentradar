//! Bars, gauges and the history sparkline, as styled spans.

use ratatui::text::Span;

use super::theme::Palette;

const FULL: char = '█';
const EMPTY: char = '░';
/// The sparkline's levels, lowest first.
const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// How many of `cells` a bar showing `pct` fills: to the nearest cell,
/// with the share clamped to 0–100.
pub fn filled(pct: f64, cells: usize) -> usize {
    if !pct.is_finite() {
        return 0;
    }
    let share = pct.clamp(0.0, 100.0) / 100.0;
    ((share * cells as f64).round() as usize).min(cells)
}

/// A bar of `cells` cells showing `pct`, one span per cell.
pub fn bar(pct: f64, cells: usize, palette: Palette) -> Vec<Span<'static>> {
    let full = filled(pct, cells);
    (0..cells)
        .map(|i| {
            if i < full {
                let position = (i as f64 + 0.5) / cells as f64;
                Span::styled(FULL.to_string(), palette.bar_filled(pct, position))
            } else {
                Span::styled(EMPTY.to_string(), palette.bar_empty())
            }
        })
        .collect()
}

/// The last `cells` values of `values` as sparkline characters, scaled
/// between the lowest and highest of those values. A flat series is a row
/// of the lowest level. Values that are not numbers count as the lowest.
pub fn spark_levels(values: &[f32], cells: usize) -> Vec<char> {
    let shown = &values[values.len().saturating_sub(cells)..];
    let finite = shown.iter().copied().filter(|v| v.is_finite());
    let low = finite.clone().fold(f32::INFINITY, f32::min);
    let high = finite.fold(f32::NEG_INFINITY, f32::max);
    let range = high - low;
    shown
        .iter()
        .map(|&v| {
            if !v.is_finite() || !range.is_finite() || range <= 0.0 {
                return LEVELS[0];
            }
            let share = f64::from((v - low) / range);
            // The small nudge keeps rounding error from losing a level.
            let index = (share * (LEVELS.len() - 1) as f64 + 1e-6).floor();
            LEVELS[(index.max(0.0) as usize).min(LEVELS.len() - 1)]
        })
        .collect()
}

/// The sparkline of `values` in at most `cells` cells, coloured by the
/// percentage each cell shows.
pub fn sparkline(values: &[f32], cells: usize, palette: Palette) -> Vec<Span<'static>> {
    let shown = &values[values.len().saturating_sub(cells)..];
    spark_levels(values, cells)
        .into_iter()
        .zip(shown)
        .map(|(ch, &v)| Span::styled(ch.to_string(), palette.spark(f64::from(v))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Theme;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn levels(values: &[f32], cells: usize) -> String {
        spark_levels(values, cells).into_iter().collect()
    }

    #[test]
    fn bars_round_to_the_nearest_cell_and_clamp() {
        let palette = Palette::new(Theme::Terminal, true);
        assert_eq!(text(&bar(35.0, 20, palette)), "███████░░░░░░░░░░░░░");
        assert_eq!(text(&bar(17.0, 20, palette)), "███░░░░░░░░░░░░░░░░░");
        assert_eq!(text(&bar(12.0, 30, palette)).matches('█').count(), 4);
        assert_eq!(text(&bar(0.0, 8, palette)), "░░░░░░░░");
        assert_eq!(text(&bar(100.0, 8, palette)), "████████");
        assert_eq!(text(&bar(150.0, 8, palette)), "████████");
        assert_eq!(text(&bar(-20.0, 8, palette)), "░░░░░░░░");
        assert_eq!(text(&bar(f64::NAN, 8, palette)), "░░░░░░░░");
        assert_eq!(text(&bar(50.0, 0, palette)), "");
    }

    #[test]
    fn a_rising_series_climbs_from_lowest_to_highest() {
        // The demo session's history.
        let demo = [
            2.0, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.5, 10.0, 11.0, 12.0,
        ];
        assert_eq!(levels(&demo, 30), "▁▁▂▂▃▃▄▅▆▆▇█");
        assert_eq!(levels(&[0.0, 50.0, 100.0], 30), "▁▄█");
    }

    #[test]
    fn a_flat_series_is_a_row_of_the_lowest_level() {
        assert_eq!(levels(&[40.0; 5], 30), "▁▁▁▁▁");
    }

    #[test]
    fn a_single_point_is_one_low_cell() {
        assert_eq!(levels(&[73.0], 30), "▁");
    }

    #[test]
    fn more_points_than_cells_keeps_the_most_recent() {
        let values: Vec<f32> = (0..100).map(|v| v as f32).collect();
        let shown = levels(&values, 8);
        assert_eq!(shown.chars().count(), 8);
        // Scaled over the eight kept values, 92 to 99.
        assert_eq!(shown, "▁▂▃▄▅▆▇█");
    }

    #[test]
    fn an_empty_series_draws_nothing() {
        assert_eq!(levels(&[], 30), "");
        assert_eq!(levels(&[1.0, 2.0], 0), "");
        assert_eq!(levels(&[f32::NAN, 5.0], 5), "▁▁");
    }

    #[test]
    fn the_sparkline_has_one_span_per_cell() {
        let palette = Palette::new(Theme::Gruvbox, true);
        assert_eq!(sparkline(&[10.0, 90.0, 50.0], 2, palette).len(), 2);
    }
}
