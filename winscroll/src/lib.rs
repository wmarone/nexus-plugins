//! `winscroll`: a horizontal scroll bar in the style of Windows 3.0 through 7.
//!
//! So far it only draws and tracks its own position. Nothing outside the
//! plugin changes when it moves.

mod bar;
mod style;

use std::time::Instant;

use nexus_plugin_common::{
    Error, Frame, HostHandle, InstanceConfig, Plugin, PluginKind, Result, Surface, TouchPhase,
    Values, export_plugin, parse_config,
};
use serde::Deserialize;

use crate::bar::{Layout, ScrollBar};
use crate::style::Style;

/// Narrower than this there is no room for two arrows and a thumb.
const MIN_BAR_SECTION: u32 = 64;
const MAX_RANGE: u32 = 1_000_000;

#[derive(Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    style: Style,
    /// Positions run from 0 to `range`.
    range: u32,
    /// How far a tap on the track moves. Also sets the thumb's size.
    page: u32,
    /// How far an arrow moves.
    line: u32,
    /// Where the thumb starts.
    position: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            style: Style::Win95,
            range: 100,
            page: 10,
            line: 1,
            position: 0,
        }
    }
}

impl Settings {
    fn check(&self) -> Result<()> {
        let within = |key: &str, v: u32, lo: u32, hi: u32| {
            if (lo..=hi).contains(&v) {
                Ok(())
            } else {
                Err(Error(format!("config: {key} {v} is outside {lo}..={hi}")))
            }
        };
        within("range", self.range, 1, MAX_RANGE)?;
        within("page", self.page, 1, self.range)?;
        within("line", self.line, 1, self.range)?;
        within("position", self.position, 0, self.range)
    }
}

pub struct WinScroll {
    style: Style,
    bar: Option<ScrollBar>,
    surface: Surface,
}

impl WinScroll {
    fn bar(&mut self) -> Result<&mut ScrollBar> {
        self.bar
            .as_mut()
            .ok_or_else(|| Error::new("called before set_config"))
    }
}

impl Plugin for WinScroll {
    const NAME: &'static str = "winscroll";
    const KIND: PluginKind = PluginKind::SCROLL_BAR;
    const DEFAULT_CONFIG: &'static str = "\
# win30, win31, win95 or win7
style: win95
# Positions run from 0 to range.
range: 100
# Distance for a tap on the track (also sizes the thumb) and on an arrow.
page: 10
line: 1
position: 0
";

    fn init(_: HostHandle) -> Result<Self> {
        Ok(WinScroll {
            style: Style::Win95,
            bar: None,
            surface: Surface::default(),
        })
    }

    fn set_config(&mut self, config: &InstanceConfig) -> Result<()> {
        config.check_size(MIN_BAR_SECTION)?;
        let s: Settings = parse_config(config.yaml)?;
        s.check()?;
        self.style = s.style;
        self.bar = Some(ScrollBar::new(
            Layout::new(config.width),
            s.range,
            s.page,
            s.line,
            s.position,
        ));
        self.surface = Surface::new(config.width, config.height);
        Ok(())
    }

    fn touch(&mut self, x: i32, phase: TouchPhase) -> Result<()> {
        self.bar()?.touch(x, phase, Instant::now());
        Ok(())
    }

    fn render(&mut self, _: &[Values<'_>]) -> Result<Frame<'_>> {
        let now = Instant::now();
        let bar = self
            .bar
            .as_mut()
            .ok_or_else(|| Error::new("render before set_config"))?;
        bar.tick(now);
        let next_render_ms = bar.next_render_ms(now);
        self.surface.clear();
        self.style.draw(
            &mut self.surface,
            &bar.layout(),
            bar.thumb(),
            bar.pressed(now),
        );
        Ok(Frame {
            pixels: self.surface.pixels(),
            next_render_ms,
        })
    }
}

export_plugin!(WinScroll);

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_plugin_common::testing::Harness;

    #[test]
    fn default_config_is_accepted() {
        Harness::<WinScroll>::started(WinScroll::DEFAULT_CONFIG, 640, 48, &[]);
    }

    #[test]
    fn bad_configs_are_rejected() {
        let cases = [
            ("style: macos8", "unknown variant `macos8`"),
            ("bogus: 1", "unknown field `bogus`"),
            ("range: 0", "range 0"),
            ("page: 101", "page 101"),
            ("line: 0", "line 0"),
            ("position: 101", "position 101"),
        ];
        for (yaml, want) in cases {
            let e = Harness::<WinScroll>::new()
                .set_config(yaml, 320, 48, &[])
                .unwrap_err();
            assert!(e.contains(want), "{yaml:?}: {e}");
        }
        let e = Harness::<WinScroll>::new()
            .set_config("", 63, 48, &[])
            .unwrap_err();
        assert!(e.contains("width 63"), "{e}");
    }

    #[test]
    fn every_style_draws_at_every_size_and_reacts_to_touch() {
        for style in ["win30", "win31", "win95", "win7"] {
            for (width, height) in [(64, 10), (64, 48), (640, 48)] {
                let mut h = Harness::<WinScroll>::started(
                    &format!("style: {style}\nposition: 50"),
                    width,
                    height,
                    &[],
                );
                let rest = h.render(&[]).unwrap();
                assert_eq!(rest.next_render_ms, 0);
                assert_eq!(rest.pixel(width / 2, height / 2)[3], 255);
                // Hold the right arrow.
                h.touch(width as i32 - 5, TouchPhase::DOWN).unwrap();
                let held = h.render(&[]).unwrap();
                assert_ne!(held.pixels, rest.pixels, "{style} {width}x{height}");
                assert!(held.next_render_ms > 0, "an arrow repeats while held");
                h.touch(width as i32 - 5, TouchPhase::LOST).unwrap();
                assert_eq!(h.render(&[]).unwrap().next_render_ms, 0);
            }
        }
    }
}
