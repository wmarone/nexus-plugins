//! Reading a plugin's `config` block.

use nexus_plugin_api::Rgb;
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer};

use crate::{Error, Result};

/// Parse a `config` block. A missing or empty block means all defaults. `T`
/// should use `#[serde(default, deny_unknown_fields)]`.
pub fn parse_config<T: DeserializeOwned + Default>(yaml: &str) -> Result<T> {
    let bad = |e: serde_yaml_ng::Error| Error(format!("config: {e}"));
    if yaml.trim().is_empty() {
        return Ok(T::default());
    }
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(yaml).map_err(bad)?;
    if value.is_null() {
        return Ok(T::default());
    }
    // From the text rather than `value`, so errors carry a line number.
    serde_yaml_ng::from_str(yaml).map_err(bad)
}

/// A color written `"#RRGGBB"` or `"#RGB"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub Rgb);

impl Color {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Color(Rgb { r, g, b })
    }

    pub fn parse(s: &str) -> Option<Color> {
        let h = s.strip_prefix('#').unwrap_or(s);
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).ok();
        match h.len() {
            6 => Some(Color::new(v(0, 2)?, v(2, 2)?, v(4, 2)?)),
            3 => Some(Color::new(v(0, 1)? * 17, v(1, 1)? * 17, v(2, 1)? * 17)),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Color::parse(&s)
            .ok_or_else(|| de::Error::custom(format!("color '{s}' is not #RRGGBB or #RGB")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize, Default, Debug, PartialEq)]
    #[serde(default, deny_unknown_fields)]
    struct Sample {
        n: u32,
        color: Option<Color>,
    }

    #[test]
    fn empty_blocks_give_defaults() {
        for yaml in ["", "  \n", "~", "{}", "# nothing\n"] {
            assert_eq!(
                parse_config::<Sample>(yaml),
                Ok(Sample::default()),
                "{yaml:?}"
            );
        }
    }

    #[test]
    fn unknown_keys_and_bad_colors_are_readable_errors() {
        let e = parse_config::<Sample>("nn: 1").unwrap_err();
        assert!(e.0.contains("unknown field `nn`"), "{e}");
        let e = parse_config::<Sample>("color: red").unwrap_err();
        assert!(e.0.contains("color 'red'"), "{e}");
    }

    #[test]
    fn colors() {
        assert_eq!(Color::parse("#0a141E"), Some(Color::new(10, 20, 30)));
        assert_eq!(Color::parse("#f0a"), Some(Color::new(255, 0, 170)));
        assert_eq!(Color::parse("#ff"), None);
        assert_eq!(Color::parse("#gggggg"), None);
    }
}
