//! Where the parts of the bar are and how touches move the thumb. Behaves
//! like a Windows scroll bar: arrows move a line, the track moves a page, both
//! repeat while held, and the thumb can be dragged.

use std::time::{Duration, Instant};

use nexus_plugin_common::TouchPhase;

/// Transparent gap between the bar and its section edge.
pub const MARGIN: u32 = 3;
const MAX_ARROW: u32 = 32;
const MIN_THUMB: u32 = 20;
/// Held this long, an arrow or the track starts repeating.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(80);
/// A tap shorter than this still shows the part pressed for this long.
const FLASH: Duration = Duration::from_millis(150);

/// Horizontal positions, in pixels from the section's left edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Left edge of the left arrow.
    pub left: u32,
    pub arrow: u32,
    /// Left edge and length of the track between the arrows.
    pub track: u32,
    pub track_len: u32,
}

impl Layout {
    /// `width` must be at least 64.
    pub fn new(width: u32) -> Layout {
        let inner = width - 2 * MARGIN;
        let arrow = MAX_ARROW.min(inner / 4);
        Layout {
            left: MARGIN,
            arrow,
            track: MARGIN + arrow,
            track_len: inner - 2 * arrow,
        }
    }
}

/// The thumb's left edge and length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thumb {
    pub x: u32,
    pub len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
}

/// A part that can look pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Arrow(Dir),
    /// The track to one side of the thumb.
    Page(Dir),
    Thumb,
}

#[derive(Debug, Clone, Copy)]
enum Held {
    /// An arrow or one side of the track.
    Step {
        part: Part,
        since: Instant,
        next_repeat: Instant,
    },
    /// `grab` is the finger's distance from the thumb's left edge.
    Thumb { grab: i64 },
}

#[derive(Debug)]
pub struct ScrollBar {
    layout: Layout,
    range: u32,
    page: u32,
    line: u32,
    position: u32,
    held: Option<Held>,
    /// The last position of the finger.
    finger: i32,
    flash: Option<(Part, Instant)>,
}

impl ScrollBar {
    pub fn new(layout: Layout, range: u32, page: u32, line: u32, position: u32) -> Self {
        ScrollBar {
            layout,
            range,
            page,
            line,
            position,
            held: None,
            finger: 0,
            flash: None,
        }
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    #[cfg(test)]
    pub fn position(&self) -> u32 {
        self.position
    }

    /// Distance the thumb's left edge can move.
    fn travel(&self) -> u32 {
        self.layout.track_len - self.thumb_len()
    }

    fn thumb_len(&self) -> u32 {
        let t = self.layout.track_len;
        let proportional = t as u64 * self.page as u64 / (self.range as u64 + self.page as u64);
        (proportional as u32).max(MIN_THUMB).min(t)
    }

    pub fn thumb(&self) -> Thumb {
        let offset = (self.travel() as u64 * self.position as u64 + self.range as u64 / 2)
            / self.range as u64;
        Thumb {
            x: self.layout.track + offset as u32,
            len: self.thumb_len(),
        }
    }

    fn part_at(&self, x: i32) -> Part {
        let (x, l, thumb) = (x as i64, self.layout, self.thumb());
        if x < l.track as i64 {
            Part::Arrow(Dir::Left)
        } else if x >= (l.track + l.track_len) as i64 {
            Part::Arrow(Dir::Right)
        } else if x < thumb.x as i64 {
            Part::Page(Dir::Left)
        } else if x >= (thumb.x + thumb.len) as i64 {
            Part::Page(Dir::Right)
        } else {
            Part::Thumb
        }
    }

    fn step(&mut self, part: Part) {
        let (dir, by) = match part {
            Part::Arrow(d) => (d, self.line),
            Part::Page(d) => (d, self.page),
            Part::Thumb => return,
        };
        self.position = match dir {
            Dir::Left => self.position.saturating_sub(by),
            Dir::Right => self.position.saturating_add(by).min(self.range),
        };
    }

    fn drag_to(&mut self, x: i32, grab: i64) {
        let travel = self.travel() as i64;
        if travel == 0 {
            return;
        }
        let offset = (x as i64 - grab - self.layout.track as i64).clamp(0, travel);
        self.position = ((offset * self.range as i64 + travel / 2) / travel) as u32;
    }

    /// The held arrow or track side, if the finger is still on it. Paging
    /// stops once the thumb reaches the finger.
    fn active_step(&self) -> Option<(Part, Instant, Instant)> {
        match self.held? {
            Held::Step {
                part,
                since,
                next_repeat,
            } if self.part_at(self.finger) == part => Some((part, since, next_repeat)),
            _ => None,
        }
    }

    pub fn touch(&mut self, x: i32, phase: TouchPhase, now: Instant) {
        match phase {
            TouchPhase::DOWN => {
                self.finger = x;
                self.flash = None;
                self.held = Some(match self.part_at(x) {
                    Part::Thumb => Held::Thumb {
                        grab: x as i64 - self.thumb().x as i64,
                    },
                    part => {
                        self.step(part);
                        Held::Step {
                            part,
                            since: now,
                            next_repeat: now + REPEAT_DELAY,
                        }
                    }
                });
            }
            TouchPhase::MOVE | TouchPhase::UP => {
                self.finger = x;
                if let Some(Held::Thumb { grab }) = self.held {
                    self.drag_to(x, grab);
                }
                if phase == TouchPhase::UP
                    && let Some(Held::Step { part, since, .. }) = self.held.take()
                {
                    let until = since + FLASH;
                    self.flash = (now < until).then_some((part, until));
                }
            }
            // Act on nothing: not even the last position.
            TouchPhase::LOST => {
                self.held = None;
                self.flash = None;
            }
            _ => {}
        }
    }

    /// Repeat a held step if it is due, one step per call.
    pub fn tick(&mut self, now: Instant) {
        let Some((part, since, due)) = self.active_step() else {
            return;
        };
        if now >= due {
            self.step(part);
            self.held = Some(Held::Step {
                part,
                since,
                next_repeat: now + REPEAT_EVERY,
            });
        }
    }

    /// The part to draw pressed.
    pub fn pressed(&self, now: Instant) -> Option<Part> {
        if let Some(Held::Thumb { .. }) = self.held {
            return Some(Part::Thumb);
        }
        if let Some((part, ..)) = self.active_step() {
            return Some(part);
        }
        self.flash
            .filter(|&(_, until)| now < until)
            .map(|(part, _)| part)
    }

    /// Milliseconds (rounded up) until the next repeat or the end of a flash.
    pub fn next_render_ms(&self, now: Instant) -> u32 {
        let due = self.active_step().map(|(_, _, due)| due).or_else(|| {
            self.flash
                .map(|(_, until)| until)
                .filter(|&until| now < until)
        });
        due.map_or(0, |t| {
            t.saturating_duration_since(now)
                .as_micros()
                .div_ceil(1000)
                .max(1) as u32
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// 320 px: arrows at 3..35 and 285..317, track 35..285.
    fn bar(position: u32) -> ScrollBar {
        ScrollBar::new(Layout::new(320), 100, 10, 1, position)
    }

    #[test]
    fn layout() {
        assert_eq!(
            Layout::new(320),
            Layout {
                left: 3,
                arrow: 32,
                track: 35,
                track_len: 250
            }
        );
        assert_eq!(
            Layout::new(64),
            Layout {
                left: 3,
                arrow: 14,
                track: 17,
                track_len: 30
            }
        );
    }

    #[test]
    fn thumb_spans_the_track() {
        assert_eq!(bar(0).thumb(), Thumb { x: 35, len: 22 });
        let end = bar(100).thumb();
        assert_eq!(end.x + end.len, 285);
        let whole_page = ScrollBar::new(Layout::new(64), 1, 1, 1, 1).thumb();
        assert_eq!(whole_page, Thumb { x: 27, len: 20 });
    }

    #[test]
    fn arrows_move_a_line_and_stop_at_the_ends() {
        let now = Instant::now();
        let mut b = bar(0);
        for (x, want) in [(10, 0), (300, 1), (-50, 0), (400, 1)] {
            b.touch(x, TouchPhase::DOWN, now);
            b.touch(x, TouchPhase::UP, now);
            assert_eq!(b.position(), want, "x {x}");
        }
        let mut b = bar(100);
        b.touch(300, TouchPhase::DOWN, now);
        assert_eq!(b.position(), 100);
    }

    #[test]
    fn track_moves_a_page() {
        let now = Instant::now();
        let mut b = bar(50);
        b.touch(40, TouchPhase::DOWN, now);
        assert_eq!(b.position(), 40);
        b.touch(40, TouchPhase::UP, now);
        b.touch(280, TouchPhase::DOWN, now);
        assert_eq!(b.position(), 50);
    }

    #[test]
    fn held_arrow_repeats_after_a_delay_and_pauses_off_the_arrow() {
        let t = Instant::now();
        let mut b = bar(0);
        b.touch(300, TouchPhase::DOWN, t);
        assert_eq!(b.next_render_ms(t), 400);
        b.tick(t + 399 * MS);
        assert_eq!(b.position(), 1);
        b.tick(t + 400 * MS);
        assert_eq!(b.position(), 2);
        assert_eq!(b.next_render_ms(t + 400 * MS), 80);
        // A very late call still moves only once.
        b.tick(t + 2000 * MS);
        assert_eq!(b.position(), 3);

        b.touch(200, TouchPhase::MOVE, t + 2000 * MS);
        b.tick(t + 3000 * MS);
        assert_eq!((b.position(), b.next_render_ms(t + 3000 * MS)), (3, 0));
        assert_eq!(b.pressed(t + 3000 * MS), None);
        b.touch(300, TouchPhase::MOVE, t + 3000 * MS);
        b.tick(t + 3000 * MS);
        assert_eq!(b.position(), 4);
    }

    #[test]
    fn paging_stops_when_the_thumb_reaches_the_finger() {
        let t = Instant::now();
        let mut b = bar(0);
        b.touch(160, TouchPhase::DOWN, t);
        for i in 0..100 {
            b.tick(t + REPEAT_DELAY + i * REPEAT_EVERY);
        }
        let thumb = b.thumb();
        assert!((thumb.x..thumb.x + thumb.len).contains(&160), "{thumb:?}");
        assert_eq!(b.next_render_ms(t + Duration::from_secs(60)), 0);
    }

    #[test]
    fn thumb_drags_with_the_finger() {
        let t = Instant::now();
        let mut b = bar(0);
        b.touch(45, TouchPhase::DOWN, t); // 10 px into the thumb
        assert_eq!((b.position(), b.pressed(t)), (0, Some(Part::Thumb)));
        b.touch(45 + 114, TouchPhase::MOVE, t); // half of the 228 px travel
        assert_eq!(b.position(), 50);
        b.touch(1000, TouchPhase::MOVE, t);
        assert_eq!(b.position(), 100);
        b.touch(-1000, TouchPhase::UP, t);
        assert_eq!(
            (b.position(), b.pressed(t), b.next_render_ms(t)),
            (0, None, 0)
        );
    }

    #[test]
    fn lost_keeps_the_position_and_ends_the_gesture() {
        let t = Instant::now();
        let mut b = bar(0);
        b.touch(45, TouchPhase::DOWN, t);
        b.touch(159, TouchPhase::MOVE, t);
        b.touch(250, TouchPhase::LOST, t);
        b.touch(280, TouchPhase::MOVE, t);
        assert_eq!((b.position(), b.pressed(t)), (50, None));
    }

    #[test]
    fn quick_tap_flashes() {
        let t = Instant::now();
        let mut b = bar(0);
        b.touch(300, TouchPhase::DOWN, t);
        b.touch(300, TouchPhase::UP, t + 10 * MS);
        assert_eq!(b.pressed(t + 20 * MS), Some(Part::Arrow(Dir::Right)));
        assert_eq!(b.next_render_ms(t + 20 * MS), 130);
        assert_eq!(
            (b.pressed(t + FLASH), b.next_render_ms(t + FLASH)),
            (None, 0)
        );
    }
}
