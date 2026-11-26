use nexus_plugin_api::{Canvas, Rect, Rgb};

/// A premultiplied BGRA buffer, transparent until drawn on.
#[derive(Debug, Default)]
pub struct Surface {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Surface {
    pub fn new(width: u32, height: u32) -> Self {
        Surface {
            width,
            height,
            pixels: vec![0; width as usize * height as usize * 4],
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The whole surface.
    pub fn bounds(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Make every pixel transparent.
    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    /// The pixel at (x, y) as `[b, g, r, a]`.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        let i = self.index(x, y)?;
        self.pixels[i..i + 4].try_into().ok()
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.height)
            .then(|| (y as usize * self.width as usize + x as usize) * 4)
    }

    /// Replace a pixel with `color` at opacity `alpha`. Writes outside the
    /// surface are ignored.
    pub fn set_alpha(&mut self, x: u32, y: u32, color: Rgb, alpha: u8) {
        if let Some(i) = self.index(x, y) {
            let pre = |c: u8| ((c as u32 * alpha as u32 + 127) / 255) as u8;
            self.pixels[i..i + 4].copy_from_slice(&[
                pre(color.b),
                pre(color.g),
                pre(color.r),
                alpha,
            ]);
        }
    }

    /// Replace a pixel with opaque `color`.
    pub fn set(&mut self, x: u32, y: u32, color: Rgb) {
        self.set_alpha(x, y, color, 255);
    }

    pub fn fill(&mut self, r: Rect, color: Rgb) {
        for y in r.y..r.y.saturating_add(r.height).min(self.height) {
            for x in r.x..r.x.saturating_add(r.width).min(self.width) {
                self.set(x, y, color);
            }
        }
    }

    pub fn outline(&mut self, r: Rect, color: Rgb) {
        self.bevel(r, color, color);
    }

    /// 1 px frame: top and left edges in `tl`, bottom and right in `br`.
    pub fn bevel(&mut self, r: Rect, tl: Rgb, br: Rgb) {
        if r.width == 0 || r.height == 0 {
            return;
        }
        for x in r.x..r.x + r.width {
            self.set(x, r.y, tl);
            self.set(x, r.y + r.height - 1, br);
        }
        for y in r.y..r.y + r.height {
            self.set(r.x, y, tl);
            self.set(r.x + r.width - 1, y, br);
        }
    }

    /// A rounded box with an optional 1 px border. `fill` gives the color for
    /// a row counted from the top of `r`; `None` leaves what is underneath.
    pub fn rounded(
        &mut self,
        r: Rect,
        radius: u32,
        border: Option<Rgb>,
        fill: impl Fn(u32) -> Option<Rgb>,
    ) {
        for y in r.y..r.y + r.height {
            for x in r.x..r.x + r.width {
                if !inside(x, y, r, radius) {
                    continue;
                }
                match border {
                    Some(b) if !inside(x, y, inset(r, 1), radius.saturating_sub(1)) => {
                        self.set(x, y, b)
                    }
                    _ => {
                        if let Some(c) = fill(y - r.y) {
                            self.set(x, y, c);
                        }
                    }
                }
            }
        }
    }

    /// A view for the host to draw into.
    pub(crate) fn canvas(&mut self) -> Canvas {
        Canvas {
            pixels: self.pixels.as_mut_ptr(),
            len: self.pixels.len(),
            width: self.width,
            height: self.height,
        }
    }
}

/// Shrink `r` by `n` pixels on every side (never below zero size).
pub fn inset(r: Rect, n: u32) -> Rect {
    Rect {
        x: r.x + n.min(r.width / 2),
        y: r.y + n.min(r.height / 2),
        width: r.width.saturating_sub(2 * n),
        height: r.height.saturating_sub(2 * n),
    }
}

/// The color a fraction `t` (0..=1) of the way from `a` to `b`.
pub fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * t).round() as u8;
    Rgb {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
    }
}

/// Is (x, y) inside `r` with corners rounded by `radius`?
fn inside(x: u32, y: u32, r: Rect, radius: u32) -> bool {
    if x < r.x || y < r.y || x >= r.x + r.width || y >= r.y + r.height {
        return false;
    }
    // Distance past the inner rectangle that the corner circles are centred on.
    let past = |v: u32, lo: u32, len: u32| {
        let (v, lo, hi, rad) = (v as i64, lo as i64, (lo + len) as i64 - 1, radius as i64);
        (lo + rad - v).max(v - (hi - rad)).max(0)
    };
    let (dx, dy) = (past(x, r.x, r.width), past(y, r.y, r.height));
    dx * dx + dy * dy <= (radius as i64).pow(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb { r: 255, g: 0, b: 0 };

    #[test]
    fn pixels_are_premultiplied_bgra() {
        let mut s = Surface::new(2, 1);
        s.set_alpha(0, 0, RED, 128);
        assert_eq!(s.pixel(0, 0), Some([0, 0, 128, 128]));
        assert_eq!(s.pixel(1, 0), Some([0; 4]));
    }

    #[test]
    fn writes_outside_are_ignored() {
        let mut s = Surface::new(4, 4);
        s.set(4, 0, RED);
        s.fill(
            Rect {
                x: 2,
                y: 2,
                width: 100,
                height: 100,
            },
            RED,
        );
        assert_eq!(s.pixels().chunks(4).filter(|p| p[3] != 0).count(), 4);
        assert_eq!(s.pixel(4, 0), None);
    }

    #[test]
    fn rounded_corners_are_cut() {
        let r = Rect {
            x: 0,
            y: 0,
            width: 20,
            height: 20,
        };
        assert!(!inside(0, 0, r, 3));
        assert!(inside(3, 0, r, 3));
        assert!(inside(10, 10, r, 3));
        assert!(!inside(20, 5, r, 3));
        assert!(inside(0, 0, r, 0));
    }
}
