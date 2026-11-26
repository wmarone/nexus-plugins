//! Button faces. Held down, the light and dark bevel edges swap.

use nexus_plugin_common::{Rect, Rgb, Surface, inset, lerp};
use serde::Deserialize;

/// Transparent gap between a button face and its section edge.
pub const MARGIN: u32 = 3;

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
    pub fn draw(self, s: &mut Surface, face: Rect, pressed: bool) {
        let bevel = |s: &mut Surface, r: Rect, tl: Rgb, br: Rgb| {
            if pressed {
                s.bevel(r, br, tl)
            } else {
                s.bevel(r, tl, br)
            }
        };
        match self {
            Style::Win30 => {
                s.rounded(face, 1, Some(BLACK), |_| Some(GREY));
                bevel(s, inset(face, 1), WHITE, DARK);
            }
            Style::Win31 => {
                s.fill(face, GREY);
                s.outline(face, BLACK);
                bevel(s, inset(face, 1), WHITE, DARK);
                bevel(s, inset(face, 2), GREY, DARK);
            }
            Style::Win95 => {
                s.fill(face, GREY);
                bevel(s, face, WHITE, BLACK);
                bevel(s, inset(face, 1), LIGHT, DARK);
            }
            Style::Win7 => {
                let h = face.height.max(1);
                let half = h / 2;
                let (t0, t1, b0, b1) = if pressed {
                    (
                        rgb(196, 229, 246),
                        rgb(152, 209, 239),
                        rgb(110, 176, 219),
                        rgb(86, 157, 202),
                    )
                } else {
                    (
                        rgb(242, 242, 242),
                        rgb(235, 235, 235),
                        rgb(221, 221, 221),
                        rgb(207, 207, 207),
                    )
                };
                let fill = move |y: u32| {
                    Some(if y < half {
                        lerp(t0, t1, y as f32 / half.max(1) as f32)
                    } else {
                        lerp(b0, b1, (y - half) as f32 / (h - half).max(1) as f32)
                    })
                };
                let border = if pressed {
                    rgb(44, 98, 139)
                } else {
                    rgb(112, 112, 112)
                };
                s.rounded(face, 3, Some(border), fill);
                if !pressed {
                    s.rounded(inset(face, 1), 2, Some(WHITE), |_| None);
                }
            }
        }
    }
}
