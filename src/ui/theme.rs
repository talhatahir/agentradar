//! Colours. Every style the dashboard draws with comes from a [`Palette`],
//! so the theme and the no-colour switch are decided in one place.
//!
//! The `terminal` theme uses only the terminal's own named colours, so the
//! dashboard follows whatever theme the terminal has. The others
//! (`default`, dracula, gruvbox, nord, vice, kanagawa, ayu and phosphor)
//! each paint their own background and use their own palette. With colour
//! turned off (`NO_COLOR`), only attributes such as bold and dim are used.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::config::Theme;
use crate::model::Status;

/// From this share up, a figure reads as a warning (yellow).
pub const WARN: f64 = 60.0;
/// From this share up, a figure reads as a danger (red).
pub const DANGER: f64 = 80.0;

type Rgb = (u8, u8, u8);

/// The colours of a theme that paints its own background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Colours {
    background: Rgb,
    /// The selected row.
    surface: Rgb,
    text: Rgb,
    /// Text that matters less; what dim gives in the other themes.
    muted: Rgb,
    /// Borders, box titles and the program name.
    accent: Rgb,
    green: Rgb,
    yellow: Rgb,
    red: Rgb,
    purple: Rgb,
}

/// Each theme's own palette; `None` for `terminal`, which keeps the
/// terminal's background and colours.
fn colours(theme: Theme) -> Option<Colours> {
    let c = |background, surface, text, muted, accent, green, yellow, red, purple| Colours {
        background,
        surface,
        text,
        muted,
        accent,
        green,
        yellow,
        red,
        purple,
    };
    Some(match theme {
        Theme::Standard => c(
            (0x1a, 0x1a, 0x1a),
            (0x6a, 0x2f, 0x2f),
            (0xcc, 0xcc, 0xcc),
            (0x70, 0x70, 0x70),
            (0xb5, 0x40, 0x40),
            (0x77, 0xca, 0x9b),
            (0xcb, 0xc0, 0x6c),
            (0xdc, 0x4c, 0x4c),
            (0xa0, 0x80, 0xd0),
        ),
        Theme::Dracula => c(
            (0x28, 0x2a, 0x36),
            (0x44, 0x47, 0x5a),
            (0xf8, 0xf8, 0xf2),
            (0x62, 0x72, 0xa4),
            (0xbd, 0x93, 0xf9),
            (0x50, 0xfa, 0x7b),
            (0xf1, 0xfa, 0x8c),
            (0xff, 0x55, 0x55),
            (0xff, 0x79, 0xc6),
        ),
        Theme::Nord => c(
            (0x2e, 0x34, 0x40),
            (0x43, 0x4c, 0x5e),
            (0xd8, 0xde, 0xe9),
            (0x7b, 0x88, 0xa1),
            (0x88, 0xc0, 0xd0),
            (0xa3, 0xbe, 0x8c),
            (0xeb, 0xcb, 0x8b),
            (0xbf, 0x61, 0x6a),
            (0xb4, 0x8e, 0xad),
        ),
        Theme::Vice => c(
            (0x16, 0x0b, 0x1e),
            (0x3b, 0x14, 0x6b),
            (0xff, 0xf1, 0xe8),
            (0xb8, 0x93, 0xcf),
            (0xf3, 0x6a, 0x78),
            (0xff, 0xb4, 0x58),
            (0xff, 0x9b, 0x55),
            (0xc9, 0x34, 0x9b),
            (0xa8, 0x6f, 0xd0),
        ),
        // `gruvbox` wears Monokai's colours: its orange is the accent, so its
        // pink can be red.
        Theme::Gruvbox => c(
            (0x27, 0x28, 0x22),
            (0x49, 0x48, 0x3e),
            (0xf8, 0xf8, 0xf2),
            (0x75, 0x71, 0x5e),
            (0xfd, 0x97, 0x1f),
            (0xa6, 0xe2, 0x2e),
            (0xe6, 0xdb, 0x74),
            (0xf9, 0x26, 0x72),
            (0xae, 0x81, 0xff),
        ),
        // Kanagawa wave: sumiInk, waveBlue2, fujiWhite, fujiGray, crystalBlue,
        // springGreen, carpYellow, peachRed, oniViolet.
        Theme::Kanagawa => c(
            (0x1f, 0x1f, 0x28),
            (0x2d, 0x4f, 0x67),
            (0xdc, 0xd7, 0xba),
            (0x72, 0x71, 0x69),
            (0x7e, 0x9c, 0xd8),
            (0x98, 0xbb, 0x6c),
            (0xe6, 0xc3, 0x84),
            (0xff, 0x5d, 0x62),
            (0x95, 0x7f, 0xb8),
        ),
        // Ayu dark.
        Theme::Ayu => c(
            (0x0b, 0x0e, 0x14),
            (0x27, 0x37, 0x47),
            (0xbf, 0xbd, 0xb6),
            (0x56, 0x5b, 0x66),
            (0xff, 0x8f, 0x40),
            (0xaa, 0xd9, 0x4c),
            (0xe6, 0xb4, 0x50),
            (0xd9, 0x57, 0x57),
            (0xd2, 0xa6, 0xff),
        ),
        // Our own green screen: shades of phosphor green, with a yellow-green
        // and an orange-red kept for warnings and dangers.
        Theme::Phosphor => c(
            (0x05, 0x0a, 0x05),
            (0x13, 0x3d, 0x1c),
            (0x8c, 0xff, 0x9e),
            (0x2e, 0x8b, 0x45),
            (0x33, 0xff, 0x66),
            (0x33, 0xff, 0x66),
            (0xcc, 0xff, 0x33),
            (0xff, 0x55, 0x33),
            (0x66, 0xff, 0xcc),
        ),
        Theme::Terminal => return None,
    })
}

fn rgb((r, g, b): Rgb) -> Color {
    Color::Rgb(r, g, b)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    theme: Theme,
    colour: bool,
    /// Whether the terminal shows 24-bit colour; if not, each colour is
    /// swapped for the nearest of the 256 standard ones.
    truecolor: bool,
}

impl Palette {
    /// `colour` is false when the user asked for no colour at all.
    pub fn new(theme: Theme, colour: bool) -> Self {
        Self {
            theme,
            colour,
            truecolor: true,
        }
    }

    /// The same palette for a terminal that does or does not show 24-bit
    /// colour.
    pub fn truecolor(self, truecolor: bool) -> Self {
        Self { truecolor, ..self }
    }

    /// The theme's own colours, when it has them and colour is on.
    fn own(self) -> Option<Colours> {
        colours(self.theme).filter(|_| self.colour)
    }

    /// Drop the colours from `style` when colour is off, and bring them
    /// within 256 when the terminal has no more.
    fn paint(self, style: Style) -> Style {
        if !self.colour {
            return Style {
                fg: None,
                bg: None,
                ..style
            };
        }
        if self.truecolor {
            return style;
        }
        Style {
            fg: style.fg.map(to_256),
            bg: style.bg.map(to_256),
            ..style
        }
    }

    /// Laid over the whole screen before anything else is drawn: the
    /// theme's background and text colour, or nothing.
    pub fn background(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().bg(rgb(c.background)).fg(rgb(c.text))),
            None => Style::new(),
        }
    }

    pub fn status(self, status: Status) -> Style {
        if let Some(c) = self.own() {
            return self.paint(match status {
                Status::Waiting => Style::new().fg(rgb(c.yellow)).add_modifier(Modifier::BOLD),
                Status::Done => Style::new().fg(rgb(c.accent)).add_modifier(Modifier::BOLD),
                Status::Busy => Style::new().fg(rgb(c.green)),
                Status::Idle => Style::new().fg(rgb(c.muted)),
                Status::Unknown => Style::new().fg(rgb(c.purple)),
            });
        }
        self.paint(match status {
            Status::Waiting => Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            Status::Done => Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            Status::Busy => Style::new().fg(Color::Green),
            Status::Idle => Style::new().add_modifier(Modifier::DIM),
            Status::Unknown => Style::new().fg(Color::Magenta),
        })
    }

    pub fn dim(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.muted))),
            None => Style::new().add_modifier(Modifier::DIM),
        }
    }

    pub fn bold(self) -> Style {
        Style::new().add_modifier(Modifier::BOLD)
    }

    pub fn error(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.red))),
            None => self.paint(Style::new().fg(Color::Red)),
        }
    }

    /// Lines a session added: green.
    pub fn added(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.green))),
            None => self.paint(Style::new().fg(Color::Green)),
        }
    }

    /// Lines a session removed: red, as an error.
    pub fn removed(self) -> Style {
        self.error()
    }

    /// `colour` in every theme that has its own colours, as the pace
    /// arrows want; `named`, one of the terminal's own colours, in the
    /// `terminal` theme. Still dropped when colour is off, and brought
    /// within 256 when needed.
    pub fn fixed(self, colour: Color, named: Color) -> Style {
        let colour = if colours(self.theme).is_some() {
            colour
        } else {
            named
        };
        self.paint(Style::new().fg(colour))
    }

    pub fn warning(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.yellow))),
            None => self.paint(Style::new().fg(Color::Yellow)),
        }
    }

    /// Input token counts in the detail panel: the plain text colour.
    pub fn token_input(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.text))),
            None => Style::new(),
        }
    }

    /// Output token counts in the detail panel: purple, apart from the
    /// text colour and the cache kinds' green and yellow.
    pub fn token_output(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.purple))),
            None => self.paint(Style::new().fg(Color::Magenta)),
        }
    }

    /// The selected row of a table.
    pub fn highlight(self) -> Style {
        match self.own() {
            Some(c) => self.paint(
                Style::new()
                    .bg(rgb(c.surface))
                    .fg(rgb(c.text))
                    .add_modifier(Modifier::BOLD),
            ),
            None => Style::new().add_modifier(Modifier::REVERSED),
        }
    }

    /// Everything behind an open box, so the box stands out: faint, without
    /// the colours, bold or highlight it had.
    pub fn backdrop(self) -> Style {
        match self.own() {
            Some(c) => self.paint(
                Style::reset()
                    .fg(rgb(c.muted))
                    .bg(rgb(c.background))
                    .add_modifier(Modifier::DIM),
            ),
            None => self.paint(
                Style::reset()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::DIM),
            ),
        }
    }

    /// The program name at the top left.
    pub fn brand(self) -> Style {
        let style = self.bold();
        match self.own() {
            Some(c) => self.paint(style.fg(rgb(c.accent))),
            None => style,
        }
    }

    /// The program name and the `Usage limits` heading. In `vice` each
    /// letter has its own colour, shading from magenta through coral pink
    /// to orange; in every other theme, and without colour, it is one span
    /// in the [`Palette::brand`] style. Either way the text and its width
    /// are unchanged.
    pub fn gradient_title(self, text: &str) -> Vec<Span<'static>> {
        let ramp = match (self.theme, self.own()) {
            (Theme::Vice, Some(c)) => [c.red, c.accent, c.yellow],
            _ => return vec![Span::styled(text.to_string(), self.brand())],
        };
        let last = text.chars().count().saturating_sub(1).max(1) as f64;
        text.chars()
            .enumerate()
            .map(|(i, letter)| {
                let style = self.paint(self.bold().fg(blend(ramp, i as f64 / last)));
                Span::styled(letter.to_string(), style)
            })
            .collect()
    }

    /// Box borders.
    pub fn border(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.accent))),
            None => Style::new(),
        }
    }

    /// Box titles.
    pub fn title(self) -> Style {
        self.brand()
    }

    /// A percentage as text: yellow from 60%, red from 80%; green below in
    /// the themes with their own colours.
    pub fn level(self, pct: f64) -> Style {
        if let Some(c) = self.own() {
            let colour = match pct {
                p if p >= DANGER => c.red,
                p if p >= WARN => c.yellow,
                _ => c.green,
            };
            return self.paint(Style::new().fg(rgb(colour)));
        }
        self.paint(match pct {
            p if p >= DANGER => Style::new().fg(Color::Red),
            p if p >= WARN => Style::new().fg(Color::Yellow),
            _ => Style::new(),
        })
    }

    /// A filled cell of a bar that shows `pct` in all, the cell sitting at
    /// `position` (0 to 1) along the bar.
    pub fn bar_filled(self, pct: f64, position: f64) -> Style {
        if let Some(c) = self.own() {
            return self.paint(Style::new().fg(blend([c.green, c.yellow, c.red], position)));
        }
        self.level(pct)
    }

    /// An empty cell of a bar.
    pub fn bar_empty(self) -> Style {
        match self.own() {
            Some(c) => self.paint(Style::new().fg(rgb(c.surface))),
            None => self.dim(),
        }
    }

    /// One cell of the history line, showing `pct`.
    pub fn spark(self, pct: f64) -> Style {
        self.level(pct)
    }
}

/// The colour at `position` (0 to 1, clamped) along three colours.
fn blend([first, middle, last]: [Rgb; 3], position: f64) -> Color {
    let t = if position.is_finite() {
        position.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (from, to, t) = if t < 0.5 {
        (first, middle, t * 2.0)
    } else {
        (middle, last, (t - 0.5) * 2.0)
    };
    let mix = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8;
    Color::Rgb(mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

/// The nearest of the 256 standard terminal colours to an RGB one; other
/// colours are left alone.
pub fn to_256(colour: Color) -> Color {
    let Color::Rgb(r, g, b) = colour else {
        return colour;
    };
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let nearest_level = |v: u8| {
        (0..6)
            .min_by_key(|&i| (i32::from(LEVELS[i]) - i32::from(v)).abs())
            .unwrap_or(0)
    };
    let distance = |(r2, g2, b2): (u8, u8, u8)| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(r, r2) + d(g, g2) + d(b, b2)
    };
    let (ri, gi, bi) = (nearest_level(r), nearest_level(g), nearest_level(b));
    let cube = (LEVELS[ri], LEVELS[gi], LEVELS[bi]);
    let cube_index = 16 + 36 * ri + 6 * gi + bi;
    // The 24 greys run from 8 to 238 in steps of 10.
    let average = (u32::from(r) + u32::from(g) + u32::from(b)) / 3;
    let grey_step = (average.saturating_sub(3) / 10).min(23) as u8;
    let grey = 8 + 10 * grey_step;
    if distance((grey, grey, grey)) < distance(cube) {
        Color::Indexed(232 + grey_step)
    } else {
        Color::Indexed(cube_index as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blend_runs_through_three_colours_and_clamps() {
        let stops = [(0, 0, 0), (100, 100, 100), (200, 0, 0)];
        assert_eq!(blend(stops, 0.0), Color::Rgb(0, 0, 0));
        assert_eq!(blend(stops, 0.25), Color::Rgb(50, 50, 50));
        assert_eq!(blend(stops, 0.5), Color::Rgb(100, 100, 100));
        assert_eq!(blend(stops, 1.0), Color::Rgb(200, 0, 0));
        assert_eq!(blend(stops, -3.0), Color::Rgb(0, 0, 0));
        assert_eq!(blend(stops, 7.0), Color::Rgb(200, 0, 0));
        assert_eq!(blend(stops, f64::NAN), Color::Rgb(0, 0, 0));
    }

    #[test]
    fn the_terminal_theme_uses_named_colours_by_threshold() {
        let palette = Palette::new(Theme::Terminal, true);
        assert_eq!(palette.level(12.0), Style::new());
        assert_eq!(palette.level(60.0).fg, Some(Color::Yellow));
        assert_eq!(palette.level(80.0).fg, Some(Color::Red));
        assert_eq!(palette.bar_filled(85.0, 0.1).fg, Some(Color::Red));
        assert_eq!(palette.border(), Style::new());
    }

    #[test]
    fn no_colour_keeps_attributes_only() {
        for theme in Theme::ALL {
            let palette = Palette::new(theme, false);
            for style in [
                palette.status(Status::Waiting),
                palette.level(90.0),
                palette.bar_filled(90.0, 0.9),
                palette.border(),
                palette.brand(),
                palette.error(),
                palette.added(),
                palette.removed(),
                palette.token_input(),
                palette.token_output(),
            ] {
                assert_eq!(style.fg, None, "{theme}");
                assert_eq!(style.bg, None, "{theme}");
            }
            assert!(palette
                .status(Status::Waiting)
                .add_modifier
                .contains(Modifier::BOLD));
        }
    }

    #[test]
    fn added_and_removed_are_green_and_red() {
        let own = Palette::new(Theme::Gruvbox, true);
        assert_eq!(own.added().fg, Some(Color::Rgb(0xa6, 0xe2, 0x2e)));
        assert_eq!(own.removed().fg, Some(Color::Rgb(0xf9, 0x26, 0x72)));
        let standard = Palette::new(Theme::Standard, true);
        assert_eq!(standard.added().fg, Some(Color::Rgb(0x77, 0xca, 0x9b)));
        assert_eq!(standard.removed().fg, Some(Color::Rgb(0xdc, 0x4c, 0x4c)));
        let terminal = Palette::new(Theme::Terminal, true);
        assert_eq!(terminal.added().fg, Some(Color::Green));
        assert_eq!(terminal.removed().fg, Some(Color::Red));
        let limited = Palette::new(Theme::Gruvbox, true).truecolor(false);
        assert!(matches!(limited.added().fg, Some(Color::Indexed(_))));
        assert!(matches!(limited.removed().fg, Some(Color::Indexed(_))));
        for theme in Theme::ALL {
            let plain = Palette::new(theme, false);
            assert_eq!(plain.added().fg, None, "{theme}");
            assert_eq!(plain.removed().fg, None, "{theme}");
        }
    }

    #[test]
    fn the_token_kinds_have_four_different_colours() {
        for theme in Theme::ALL {
            for truecolor in [true, false] {
                let palette = Palette::new(theme, true).truecolor(truecolor);
                let kinds = [
                    palette.token_input(),
                    palette.token_output(),
                    palette.warning(),
                    palette.added(),
                ];
                for (i, a) in kinds.iter().enumerate() {
                    for b in &kinds[i + 1..] {
                        assert_ne!(a.fg, b.fg, "{theme} truecolor {truecolor}");
                    }
                }
            }
        }
        let terminal = Palette::new(Theme::Terminal, true);
        assert_eq!(terminal.token_input(), Style::new());
        assert_eq!(terminal.token_output().fg, Some(Color::Magenta));
        let gruvbox = Palette::new(Theme::Gruvbox, true);
        assert_eq!(gruvbox.token_input().fg, Some(Color::Rgb(0xf8, 0xf8, 0xf2)));
        assert_eq!(
            gruvbox.token_output().fg,
            Some(Color::Rgb(0xae, 0x81, 0xff))
        );
    }

    #[test]
    fn rgb_is_brought_to_the_nearest_of_256() {
        assert_eq!(to_256(Color::Rgb(0, 0, 0)), Color::Indexed(16));
        assert_eq!(to_256(Color::Rgb(255, 255, 255)), Color::Indexed(231));
        assert_eq!(to_256(Color::Rgb(255, 0, 0)), Color::Indexed(196));
        // A dark grey lands on the grey ramp.
        assert_eq!(to_256(Color::Rgb(0x28, 0x28, 0x28)), Color::Indexed(235));
        assert_eq!(to_256(Color::Red), Color::Red, "named colours stay");
        let palette = Palette::new(Theme::Gruvbox, true).truecolor(false);
        assert!(matches!(palette.background().bg, Some(Color::Indexed(_))));
        assert!(matches!(
            palette.bar_filled(50.0, 0.5).fg,
            Some(Color::Indexed(_))
        ));
    }

    #[test]
    fn themes_with_their_own_colours_use_them() {
        let palette = Palette::new(Theme::Gruvbox, true);
        assert_eq!(palette.background().bg, Some(Color::Rgb(0x27, 0x28, 0x22)));
        assert_eq!(palette.level(10.0).fg, Some(Color::Rgb(0xa6, 0xe2, 0x2e)));
        assert_eq!(palette.level(65.0).fg, Some(Color::Rgb(0xe6, 0xdb, 0x74)));
        assert_eq!(palette.level(90.0).fg, Some(Color::Rgb(0xf9, 0x26, 0x72)));
        assert_eq!(palette.border().fg, Some(Color::Rgb(0xfd, 0x97, 0x1f)));
        assert_eq!(palette.highlight().bg, Some(Color::Rgb(0x49, 0x48, 0x3e)));
        assert_eq!(
            palette.bar_filled(90.0, 0.0).fg,
            Some(Color::Rgb(0xa6, 0xe2, 0x2e))
        );
        assert_eq!(
            palette.bar_filled(90.0, 1.0).fg,
            Some(Color::Rgb(0xf9, 0x26, 0x72))
        );
        // Without colour, dim is the attribute again.
        let plain = Palette::new(Theme::Gruvbox, false);
        assert_eq!(plain.background(), Style::new());
        assert!(plain.dim().add_modifier.contains(Modifier::DIM));
        assert!(plain.highlight().add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn vice_has_its_sunset_colours() {
        assert_eq!(
            colours(Theme::Vice),
            Some(Colours {
                background: (0x16, 0x0b, 0x1e),
                surface: (0x3b, 0x14, 0x6b),
                text: (0xff, 0xf1, 0xe8),
                muted: (0xb8, 0x93, 0xcf),
                accent: (0xf3, 0x6a, 0x78),
                green: (0xff, 0xb4, 0x58),
                yellow: (0xff, 0x9b, 0x55),
                red: (0xc9, 0x34, 0x9b),
                purple: (0xa8, 0x6f, 0xd0),
            })
        );
        let palette = Palette::new(Theme::Vice, true);
        assert_eq!(palette.background().bg, Some(Color::Rgb(0x16, 0x0b, 0x1e)));
        assert_eq!(palette.border().fg, Some(Color::Rgb(0xf3, 0x6a, 0x78)));
        assert_eq!(palette.brand().fg, Some(Color::Rgb(0xf3, 0x6a, 0x78)));
        assert_eq!(
            palette.bar_filled(90.0, 0.0).fg,
            Some(Color::Rgb(0xff, 0xb4, 0x58))
        );
        assert_eq!(
            palette.bar_filled(90.0, 0.5).fg,
            Some(Color::Rgb(0xff, 0x9b, 0x55))
        );
        assert_eq!(
            palette.bar_filled(90.0, 1.0).fg,
            Some(Color::Rgb(0xc9, 0x34, 0x9b))
        );
    }

    const MAGENTA: Color = Color::Rgb(0xc9, 0x34, 0x9b);
    const ORANGE: Color = Color::Rgb(0xff, 0x9b, 0x55);

    #[test]
    fn the_vice_title_shades_letter_by_letter() {
        let palette = Palette::new(Theme::Vice, true);
        for text in ["agentradar", "Usage limits"] {
            let spans = palette.gradient_title(text);
            assert_eq!(spans.len(), text.chars().count(), "{text}");
            let joined: String = spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(joined, text);
            let width: usize = spans.iter().map(Span::width).sum();
            assert_eq!(width, text.chars().count());
            let fgs: Vec<_> = spans.iter().map(|s| s.style.fg).collect();
            assert_eq!(fgs[0], Some(MAGENTA), "{text}");
            assert_eq!(fgs[fgs.len() - 1], Some(ORANGE), "{text}");
            assert!(fgs.iter().all(|fg| matches!(fg, Some(Color::Rgb(..)))));
            assert!(fgs.windows(2).all(|w| w[0] != w[1]), "{text}: {fgs:?}");
            assert!(spans
                .iter()
                .all(|s| s.style.add_modifier.contains(Modifier::BOLD)));
        }
        // The middle is coral pink.
        let five = palette.gradient_title("abcde");
        assert_eq!(five[2].style.fg, Some(Color::Rgb(0xf3, 0x6a, 0x78)));
        // One letter or none never divides by zero.
        assert_eq!(palette.gradient_title("a")[0].style.fg, Some(MAGENTA));
        assert!(palette.gradient_title("").is_empty());
    }

    #[test]
    fn other_themes_keep_a_plain_title() {
        for theme in Theme::ALL.into_iter().filter(|t| *t != Theme::Vice) {
            for colour in [true, false] {
                let palette = Palette::new(theme, colour);
                let spans = palette.gradient_title("agentradar");
                assert_eq!(spans, vec![Span::styled("agentradar", palette.brand())]);
            }
        }
    }

    #[test]
    fn the_vice_title_without_colour_or_in_256() {
        let plain = Palette::new(Theme::Vice, false).gradient_title("agentradar");
        assert!(plain
            .iter()
            .all(|s| s.style.fg.is_none() && s.style.bg.is_none()));
        assert!(plain
            .iter()
            .all(|s| s.style.add_modifier.contains(Modifier::BOLD)));
        let limited = Palette::new(Theme::Vice, true)
            .truecolor(false)
            .gradient_title("agentradar");
        assert_eq!(limited.len(), 10);
        assert!(limited
            .iter()
            .all(|s| matches!(s.style.fg, Some(Color::Indexed(_)))));
        assert!(limited
            .iter()
            .all(|s| s.style.add_modifier.contains(Modifier::BOLD)));
    }
}
