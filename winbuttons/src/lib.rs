//! `winbuttons`: push buttons in the style of Windows 3.0 through 7.

mod style;
mod verb;

use std::time::{Duration, Instant};

use nexus_plugin_common::{
    Color, Error, Frame, HostHandle, InstanceConfig, Plugin, PluginKind, Result, Surface, TextSpec,
    TouchPhase, Values, export_plugin, inset, parse_config,
};
use serde::Deserialize;

use crate::style::Style;
use crate::verb::{Action, Verb};

/// A tap shorter than this still shows the button pressed for this long.
const FLASH: Duration = Duration::from_millis(150);
/// Smallest and largest text `size` (the display is 48 px tall).
const TEXT_PX: std::ops::RangeInclusive<u32> = 6..=48;

#[derive(Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    style: Style,
    verb: Verb,
    /// `run`: the command line to start.
    target: Option<String>,
    /// Caption.
    text: String,
    /// Font family; empty is the system UI font.
    font: String,
    size: u32,
    color: Color,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            style: Style::Win95,
            verb: Verb::Run,
            target: None,
            text: String::new(),
            font: String::new(),
            size: 30,
            color: Color::new(0, 0, 0),
        }
    }
}

/// What the finger is doing, and what the button should look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Released,
    /// A finger is on the button.
    Held {
        since: Instant,
    },
    /// A quick tap has ended; stay down until `until`.
    Flash {
        until: Instant,
    },
}

pub struct Button {
    host: HostHandle,
    settings: Settings,
    action: Option<Action>,
    press: Press,
    surface: Surface,
}

impl Button {
    /// Advance the press state. Returns true if the button should fire.
    fn on_touch(&mut self, x: i32, phase: TouchPhase, now: Instant) -> bool {
        let inside = x >= 0 && (x as u32) < self.surface.width();
        match (phase, self.press) {
            (TouchPhase::DOWN, _) => {
                self.press = if inside {
                    Press::Held { since: now }
                } else {
                    Press::Released
                };
                false
            }
            // Sliding off releases the button for the rest of the gesture.
            (TouchPhase::MOVE, Press::Held { .. }) if !inside => {
                self.press = Press::Released;
                false
            }
            (TouchPhase::UP, Press::Held { since }) => {
                let until = since + FLASH;
                self.press = if inside && now < until {
                    Press::Flash { until }
                } else {
                    Press::Released
                };
                inside
            }
            (TouchPhase::LOST, _) => {
                self.press = Press::Released;
                false
            }
            _ => false,
        }
    }

    /// Whether to draw the button down, and how long until that changes.
    fn appearance(&mut self, now: Instant) -> (bool, u32) {
        match self.press {
            Press::Released => (false, 0),
            Press::Held { .. } => (true, 0),
            Press::Flash { until } if now < until => {
                // Rounded up, so the next call lands after the flash ends.
                (true, (until - now).as_micros().div_ceil(1000) as u32)
            }
            Press::Flash { .. } => {
                self.press = Press::Released;
                (false, 0)
            }
        }
    }

    fn draw(&mut self, pressed: bool) -> Result<()> {
        self.surface.clear();
        let face = inset(self.surface.bounds(), style::MARGIN);
        self.settings.style.draw(&mut self.surface, face, pressed);
        if self.settings.text.is_empty() {
            return Ok(());
        }
        let mut rect = inset(face, 2);
        if pressed {
            rect.x += 1;
            rect.y += 1;
        }
        let spec = TextSpec {
            text: &self.settings.text,
            font: &self.settings.font,
            px_height: self.settings.size,
            color: self.settings.color.0,
            rect,
        };
        self.host.draw_text(&mut self.surface, &spec)
    }
}

impl Plugin for Button {
    const NAME: &'static str = "winbuttons";
    const KIND: PluginKind = PluginKind::BUTTON;
    const DEFAULT_CONFIG: &'static str = "\
# win30, win31, win95 or win7
style: win95
verb: run
# Command line to start. Quote parts that contain spaces.
target: notepad.exe
# Caption. Optional: font (family name), size (6-48 px), color.
text: Notepad
size: 30
color: \"#000000\"
";

    fn init(host: HostHandle) -> Result<Self> {
        Ok(Button {
            host,
            settings: Settings::default(),
            action: None,
            press: Press::Released,
            surface: Surface::default(),
        })
    }

    fn set_config(&mut self, config: &InstanceConfig) -> Result<()> {
        config.check_size(nexus_plugin_common::MIN_WIDTH)?;
        let settings: Settings = parse_config(config.yaml)?;
        if !TEXT_PX.contains(&settings.size) {
            return Err(Error(format!(
                "config: size {} is outside {}..={}",
                settings.size,
                TEXT_PX.start(),
                TEXT_PX.end()
            )));
        }
        self.action = Some(Action::new(
            settings.verb,
            settings.target.as_deref(),
            &config.base_dir,
        )?);
        self.settings = settings;
        self.surface = Surface::new(config.width, config.height);
        Ok(())
    }

    fn touch(&mut self, x: i32, phase: TouchPhase) -> Result<()> {
        if let Some(action) = &mut self.action {
            action.reap();
        }
        if self.on_touch(x, phase, Instant::now())
            && let Some(action) = &mut self.action
        {
            action.fire()?;
        }
        Ok(())
    }

    fn render(&mut self, _: &[Values<'_>]) -> Result<Frame<'_>> {
        if let Some(action) = &mut self.action {
            action.reap();
        }
        let (pressed, next_render_ms) = self.appearance(Instant::now());
        self.draw(pressed)?;
        Ok(Frame {
            pixels: self.surface.pixels(),
            next_render_ms,
        })
    }
}

export_plugin!(Button);

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_plugin_common::testing::Harness;

    const GREY: [u8; 4] = [192, 192, 192, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    /// A target that cannot start, so a fired button shows up as an error.
    const MISSING: &str = "target: ./no-such-program-here";

    fn button() -> Harness<Button> {
        Harness::started(MISSING, 100, 48, &[])
    }

    fn fired(result: std::result::Result<(), String>) -> bool {
        match result {
            Ok(()) => false,
            Err(e) => {
                assert!(e.contains("cannot start"), "{e}");
                true
            }
        }
    }

    #[test]
    fn default_config_is_accepted() {
        Harness::<Button>::started(Button::DEFAULT_CONFIG, 160, 48, &[]);
    }

    #[test]
    fn bad_configs_are_rejected() {
        let cases = [
            ("", "'target' is required"),
            ("target: '  '", "'target' is required"),
            ("target: a\nstyle: macos7", "unknown variant `macos7`"),
            ("target: a\nverb: dance", "unknown variant `dance`"),
            ("target: a\nsize: 60", "size 60"),
            ("target: a\nbogus: 1", "unknown field `bogus`"),
        ];
        for (yaml, want) in cases {
            let e = Harness::<Button>::new()
                .set_config(yaml, 100, 48, &[])
                .unwrap_err();
            assert!(e.contains(want), "{yaml:?}: {e}");
        }
        assert!(
            Harness::<Button>::new()
                .set_config("target: a", 100, 49, &[])
                .is_err()
        );
    }

    #[test]
    fn every_style_draws_a_face_inside_a_clear_margin() {
        for style in ["win30", "win31", "win95", "win7"] {
            let mut h =
                Harness::<Button>::started(&format!("target: a\nstyle: {style}"), 100, 48, &[]);
            let up = h.render(&[]).unwrap();
            assert_eq!(up.pixel(1, 1), [0; 4], "{style}: margin");
            assert_eq!(up.pixel(50, 24)[3], 255, "{style}: face");
            h.touch(50, TouchPhase::DOWN).unwrap();
            assert_ne!(
                h.render(&[]).unwrap().pixels,
                up.pixels,
                "{style}: pressed looks the same"
            );
        }
    }

    #[test]
    fn win95_bevel_swaps_when_pressed() {
        let mut h = button();
        let up = h.render(&[]).unwrap();
        assert_eq!(
            (up.pixel(3, 20), up.pixel(96, 20), up.pixel(50, 24)),
            (WHITE, BLACK, GREY)
        );
        h.touch(50, TouchPhase::DOWN).unwrap();
        let down = h.render(&[]).unwrap();
        assert_eq!((down.pixel(3, 20), down.pixel(96, 20)), (BLACK, WHITE));
    }

    #[test]
    fn caption_is_drawn_by_the_host_and_moves_when_pressed() {
        let yaml = "target: a\ntext: Hi\nfont: Consolas\nsize: 20\ncolor: '#ff0000'";
        let mut h = Harness::<Button>::started(yaml, 100, 48, &[]);
        h.render(&[]).unwrap();
        h.touch(50, TouchPhase::DOWN).unwrap();
        h.render(&[]).unwrap();
        let calls = h.text_calls();
        assert_eq!(
            (
                calls[0].text.as_str(),
                calls[0].font.as_str(),
                calls[0].px_height
            ),
            ("Hi", "Consolas", 20)
        );
        assert_eq!(calls[0].color.r, 255);
        assert_eq!(
            (calls[1].rect.x, calls[1].rect.y),
            (calls[0].rect.x + 1, calls[0].rect.y + 1)
        );
    }

    #[test]
    fn fires_on_lift_over_the_button() {
        let mut h = button();
        assert!(!fired(h.touch(50, TouchPhase::DOWN)));
        assert!(!fired(h.touch(60, TouchPhase::MOVE)));
        assert!(fired(h.touch(60, TouchPhase::UP)));
        // The instance is still usable, and fires again.
        assert!(!fired(h.touch(50, TouchPhase::DOWN)));
        assert!(fired(h.touch(50, TouchPhase::UP)));
    }

    #[test]
    fn sliding_off_cancels_even_if_the_finger_returns() {
        let mut h = button();
        h.touch(50, TouchPhase::DOWN).unwrap();
        h.touch(120, TouchPhase::MOVE).unwrap();
        h.touch(50, TouchPhase::MOVE).unwrap();
        assert!(!fired(h.touch(50, TouchPhase::UP)));
    }

    #[test]
    fn lifting_off_the_button_does_not_fire() {
        for x in [-1, 100] {
            let mut h = button();
            h.touch(50, TouchPhase::DOWN).unwrap();
            assert!(!fired(h.touch(x, TouchPhase::UP)), "{x}");
        }
    }

    #[test]
    fn lost_releases_without_firing() {
        let mut h = button();
        let up = h.render(&[]).unwrap();
        h.touch(50, TouchPhase::DOWN).unwrap();
        assert!(!fired(h.touch(50, TouchPhase::LOST)));
        let after = h.render(&[]).unwrap();
        assert_eq!((after.pixels, after.next_render_ms), (up.pixels, 0));
    }

    #[test]
    fn quick_tap_flashes_then_releases() {
        let mut h = button();
        let up = h.render(&[]).unwrap();
        h.touch(50, TouchPhase::DOWN).unwrap();
        assert!(fired(h.touch(50, TouchPhase::UP)));
        // The flash shows even though the action failed.
        let flash = h.render(&[]).unwrap();
        assert_ne!(flash.pixels, up.pixels);
        assert!(
            (1..=150).contains(&flash.next_render_ms),
            "{}",
            flash.next_render_ms
        );
        std::thread::sleep(Duration::from_millis(flash.next_render_ms.into()));
        let done = h.render(&[]).unwrap();
        assert_eq!((done.pixels, done.next_render_ms), (up.pixels, 0));
    }
}
