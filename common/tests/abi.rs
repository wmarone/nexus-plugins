//! The ABI glue: errors and panics become a status and a message.

use nexus_plugin_common::testing::Harness;
use nexus_plugin_common::*;

struct Faulty(Surface);

impl Plugin for Faulty {
    const NAME: &'static str = "faulty";
    const KIND: PluginKind = PluginKind::VISUAL;
    const DEFAULT_CONFIG: &'static str = "";

    fn init(_: HostHandle) -> Result<Self> {
        Ok(Faulty(Surface::new(10, 10)))
    }

    fn set_config(&mut self, config: &InstanceConfig) -> Result<()> {
        match config.yaml {
            "panic" => panic!("boom {}", config.width),
            "error" => Err(Error::new("no thanks")),
            _ => Ok(()),
        }
    }

    fn render(&mut self, _: &[Values<'_>]) -> Result<Frame<'_>> {
        Ok(Frame {
            pixels: self.0.pixels(),
            next_render_ms: 7,
        })
    }
}

#[test]
fn errors_carry_their_message() {
    let mut h = Harness::<Faulty>::new();
    assert_eq!(
        h.set_config("error", 10, 10, &[]),
        Err("no thanks".to_string())
    );
}

#[test]
fn panics_are_caught() {
    let mut h = Harness::<Faulty>::new();
    assert_eq!(
        h.set_config("panic", 10, 10, &[]),
        Err("plugin panicked: boom 10".to_string())
    );
}

#[test]
fn render_returns_the_buffer_and_delay() {
    let mut h = Harness::<Faulty>::started("", 10, 10, &[]);
    assert_eq!(h.render(&[]).unwrap().next_render_ms, 7);
}

#[test]
fn only_interactive_kinds_take_touch() {
    let table = vtable::<Faulty>();
    assert!(table.touch.is_none() && table.poll.is_none() && table.get_series.is_none());
}
