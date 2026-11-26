//! How each Windows version draws a scroll bar.

use nexus_plugin_common::{Rect, Rgb, Surface, inset, lerp};
use serde::Deserialize;

use crate::bar::{Dir, Layout, MARGIN, Part, Thumb};

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

const GREY: Rgb = rgb(192, 192, 192);
const LIGHT: Rgb = rgb(223, 223, 223);
const DARK: Rgb = rgb(128, 128, 128);
const WHITE: Rgb = rgb(255, 255, 255);
const BLACK: Rgb = rgb(0, 0, 0);

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    Win30,
    Win31,
    Win95,
    Win7,
}

impl Style {
    pub fn draw(self, s: &mut Surface, layout: &Layout, thumb: Thumb, pressed: Option<Part>) {
        let height = s.height().saturating_sub(2 * MARGIN);
        let part = |x: u32, width: u32| Rect {
            x,
            y: MARGIN,
            width,
            height,
        };
        let bar = part(layout.left, 2 * layout.arrow + layout.track_len);
        let track = part(layout.track, layout.track_len);

        self.track(s, track);
        // The side of the track being paged shows pressed.
        match pressed {
            Some(Part::Page(Dir::Left)) => self.track_pressed(s, part(track.x, thumb.x - track.x)),
            Some(Part::Page(Dir::Right)) => {
                let x = thumb.x + thumb.len;
                self.track_pressed(s, part(x, track.x + track.width - x));
            }
            _ => {}
        }
        self.thumb(s, part(thumb.x, thumb.len), pressed == Some(Part::Thumb));
        let arrows = [(Dir::Left, bar.x), (Dir::Right, track.x + track.width)];
        for (dir, x) in arrows {
            self.arrow(
                s,
                part(x, layout.arrow),
                dir,
                pressed == Some(Part::Arrow(dir)),
            );
        }
        if matches!(self, Style::Win30 | Style::Win31) {
            s.outline(bar, BLACK);
        }
    }

    fn track(self, s: &mut Surface, r: Rect) {
        match self {
            Style::Win30 => s.fill(r, LIGHT),
            Style::Win31 => dither(s, r, LIGHT, GREY),
            Style::Win95 => dither(s, r, WHITE, GREY),
            Style::Win7 => gradient(s, r, rgb(227, 227, 227), rgb(242, 242, 242)),
        }
    }

    fn track_pressed(self, s: &mut Surface, r: Rect) {
        match self {
            Style::Win30 => s.fill(r, DARK),
            Style::Win31 => dither(s, r, DARK, GREY),
            Style::Win95 => dither(s, r, BLACK, DARK),
            Style::Win7 => gradient(s, r, rgb(172, 185, 196), rgb(196, 209, 220)),
        }
    }

    /// The thumb. Only Windows 7 changes it while it is held.
    fn thumb(self, s: &mut Surface, r: Rect, pressed: bool) {
        match self {
            Style::Win30 => raised(s, r),
            Style::Win31 => {
                raised(s, r);
                s.outline(r, BLACK);
                s.bevel(inset(r, 1), WHITE, DARK);
                s.bevel(inset(r, 2), GREY, DARK);
            }
            Style::Win95 => {
                s.fill(r, GREY);
                s.bevel(r, LIGHT, BLACK);
                s.bevel(inset(r, 1), WHITE, DARK);
            }
            Style::Win7 => {
                win7_face(s, r, pressed);
                // Three grip lines.
                let (mid, grip) = (r.x + r.width / 2, r.height / 3);
                for x in [mid - 3, mid, mid + 3] {
                    s.fill(
                        Rect {
                            x,
                            y: r.y + (r.height - grip) / 2,
                            width: 1,
                            height: grip,
                        },
                        rgb(96, 96, 96),
                    );
                }
            }
        }
    }

    fn arrow(self, s: &mut Surface, r: Rect, dir: Dir, pressed: bool) {
        // Windows 3.x and 95 push the glyph down and right while held.
        let mut nudge = u32::from(pressed);
        let mut ink = BLACK;
        match self {
            Style::Win30 | Style::Win31 => {
                s.fill(r, GREY);
                s.outline(r, BLACK);
                let face = inset(r, 1);
                if pressed {
                    s.bevel(face, DARK, GREY);
                } else {
                    s.bevel(face, WHITE, DARK);
                    if self == Style::Win31 {
                        s.bevel(inset(face, 1), GREY, DARK);
                    }
                }
            }
            Style::Win95 => {
                s.fill(r, GREY);
                if pressed {
                    s.outline(r, DARK);
                } else {
                    s.bevel(r, LIGHT, BLACK);
                    s.bevel(inset(r, 1), WHITE, DARK);
                }
            }
            Style::Win7 => {
                win7_face(s, r, pressed);
                nudge = 0;
                ink = rgb(80, 80, 80);
            }
        }
        let stem = matches!(self, Style::Win30 | Style::Win31);
        glyph(
            s,
            Rect {
                x: r.x + nudge,
                y: r.y + nudge,
                ..r
            },
            dir,
            stem,
            ink,
        );
    }
}

fn raised(s: &mut Surface, r: Rect) {
    s.fill(r, GREY);
    s.outline(r, BLACK);
    s.bevel(inset(r, 1), WHITE, DARK);
}

/// A rounded button face: grey, or blue while held.
fn win7_face(s: &mut Surface, r: Rect, pressed: bool) {
    let (top, bottom, border) = if pressed {
        (rgb(180, 220, 244), rgb(98, 166, 210), rgb(44, 98, 139))
    } else {
        (rgb(244, 244, 244), rgb(208, 208, 208), rgb(128, 128, 128))
    };
    let h = r.height.max(2);
    s.rounded(r, 2, Some(border), |y| {
        Some(lerp(top, bottom, y as f32 / (h - 1) as f32))
    });
}

/// A one-pixel checkerboard.
fn dither(s: &mut Surface, r: Rect, a: Rgb, b: Rgb) {
    for y in r.y..r.y + r.height {
        for x in r.x..r.x + r.width {
            s.set(x, y, if (x + y) % 2 == 0 { a } else { b });
        }
    }
}

/// A top-to-bottom blend.
fn gradient(s: &mut Surface, r: Rect, top: Rgb, bottom: Rgb) {
    for i in 0..r.height {
        let color = lerp(
            top,
            bottom,
            i as f32 / r.height.saturating_sub(1).max(1) as f32,
        );
        s.fill(
            Rect {
                y: r.y + i,
                height: 1,
                ..r
            },
            color,
        );
    }
}

/// An arrow head centred in `r`, optionally with a stem behind it.
fn glyph(s: &mut Surface, r: Rect, dir: Dir, stem: bool, color: Rgb) {
    // `depth` columns, from the tip back; column i is 2i + 1 pixels tall.
    let depth = (r.width / 3).min(r.height / 3).clamp(2, 9);
    let tail = if stem { depth * 2 / 3 } else { 0 };
    let start = r.x + r.width.saturating_sub(depth + tail) / 2;
    let mid = r.y + r.height / 2;
    for i in 0..depth + tail {
        let half = if i < depth { i } else { depth / 3 };
        let x = match dir {
            Dir::Left => start + i,
            Dir::Right => start + depth + tail - 1 - i,
        };
        s.fill(
            Rect {
                x,
                y: mid.saturating_sub(half),
                width: 1,
                height: 2 * half + 1,
            },
            color,
        );
    }
}
