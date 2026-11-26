//! What every plugin in this workspace shares: a safe [`Plugin`] trait, the C
//! ABI glue behind it, config parsing and a small drawing surface.
//!
//! A plugin library implements [`Plugin`] and calls [`export_plugin!`]. All
//! `unsafe` code lives in this crate.

mod config;
mod draw;
mod ffi;
mod host;
#[cfg(feature = "testing")]
pub mod testing;

use std::fmt;
use std::path::PathBuf;

pub use config::{Color, parse_config};
pub use draw::{Surface, inset, lerp};
pub use ffi::{str_ref, vtable};
pub use host::{HostHandle, TextSpec};
pub use nexus_plugin_api as api;
pub use nexus_plugin_api::{ElementType, PluginKind, Rect, Rgb, TouchPhase};

/// A readable failure, passed to the host in its error buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Error(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// What `set_config` receives.
#[derive(Debug)]
pub struct InstanceConfig<'a> {
    /// The instance's `config` block. Empty if there is none.
    pub yaml: &'a str,
    /// The app config file's folder, for resolving relative paths.
    pub base_dir: PathBuf,
    pub width: u32,
    pub height: u32,
    pub update_interval_ms: u32,
    /// Visuals: the series selected by `source`, in the order named there.
    pub series: Vec<SeriesDesc>,
}

impl InstanceConfig<'_> {
    /// Reject areas outside `min_width..=640` by `10..=48`.
    pub fn check_size(&self, min_width: u32) -> Result<()> {
        let (w, h) = (self.width, self.height);
        if !(min_width..=api::MAX_WIDTH).contains(&w) {
            return Err(Error(format!(
                "width {w} is outside {min_width}..={}",
                api::MAX_WIDTH
            )));
        }
        if !(MIN_HEIGHT..=api::MAX_HEIGHT).contains(&h) {
            return Err(Error(format!(
                "height {h} is outside {MIN_HEIGHT}..={}",
                api::MAX_HEIGHT
            )));
        }
        Ok(())
    }
}

/// The narrowest section, and the shortest stacked item.
pub const MIN_WIDTH: u32 = 10;
pub const MIN_HEIGHT: u32 = 10;

/// The parts of a series description that a visual draws from.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesDesc {
    pub name: String,
    pub element_type: ElementType,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// One series' values, oldest first, borrowed for the length of a `render`.
#[derive(Debug, Clone, Copy)]
pub enum Values<'a> {
    U32(&'a [u32]),
    U64(&'a [u64]),
    I32(&'a [i32]),
    I64(&'a [i64]),
    F32(&'a [f32]),
    F64(&'a [f64]),
}

impl Values<'_> {
    pub fn len(&self) -> usize {
        match self {
            Values::U32(v) => v.len(),
            Values::U64(v) => v.len(),
            Values::I32(v) => v.len(),
            Values::I64(v) => v.len(),
            Values::F32(v) => v.len(),
            Values::F64(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value `age` samples before the newest one (0 is the newest). Large
    /// 64-bit integers lose precision.
    pub fn newest(&self, age: usize) -> Option<f64> {
        let i = self.len().checked_sub(age + 1)?;
        Some(match self {
            Values::U32(v) => v[i].into(),
            Values::U64(v) => v[i] as f64,
            Values::I32(v) => v[i].into(),
            Values::I64(v) => v[i] as f64,
            Values::F32(v) => v[i].into(),
            Values::F64(v) => v[i],
        })
    }
}

/// A rendered picture, borrowed from the instance.
#[derive(Debug)]
pub struct Frame<'a> {
    /// Premultiplied BGRA, the instance's width x height.
    pub pixels: &'a [u8],
    /// Milliseconds until `render` should be called again; 0 for no timed
    /// call.
    pub next_render_ms: u32,
}

/// One plugin: a button, scroll bar or visual. The methods are the host's
/// calls, and arrive in the order the interface describes, all on one thread.
/// A panic in any of them is caught and reported to the host.
pub trait Plugin: Sized {
    /// What `plugin:` names in the app config.
    const NAME: &'static str;
    const KIND: PluginKind;
    /// The default `config` block, as YAML.
    const DEFAULT_CONFIG: &'static str;

    fn init(host: HostHandle) -> Result<Self>;

    fn set_config(&mut self, config: &InstanceConfig) -> Result<()>;

    fn start(&mut self) -> Result<()> {
        Ok(())
    }

    /// Only called for buttons and scroll bars.
    fn touch(&mut self, _x: i32, _phase: TouchPhase) -> Result<()> {
        Ok(())
    }

    /// `series` is empty except for visuals.
    fn render(&mut self, series: &[Values<'_>]) -> Result<Frame<'_>>;
}

/// Export `$plugin` as this library's only plugin.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:ty) => {
        const _: () = {
            use $crate::api::{PluginDescriptor, PluginVTable, Slice, Version, Versions};

            static VTABLE: PluginVTable = $crate::vtable::<$plugin>();
            static PLUGINS: [PluginDescriptor; 1] = [PluginDescriptor {
                name: $crate::str_ref(<$plugin as $crate::Plugin>::NAME),
                kind: <$plugin as $crate::Plugin>::KIND,
                vtable: &VTABLE,
            }];

            const fn part(s: &str) -> u8 {
                match u8::from_str_radix(s, 10) {
                    Ok(v) => v,
                    Err(_) => panic!("version part does not fit in a u8"),
                }
            }
            const VERSION: Version = [
                0,
                part(env!("CARGO_PKG_VERSION_MAJOR")),
                part(env!("CARGO_PKG_VERSION_MINOR")),
                part(env!("CARGO_PKG_VERSION_PATCH")),
            ];

            #[unsafe(no_mangle)]
            pub extern "C" fn nexus_get_version() -> Versions {
                Versions {
                    plugin: VERSION,
                    interface: $crate::api::INTERFACE_VERSION,
                }
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn nexus_get_capabilities() -> Slice<PluginDescriptor> {
                Slice {
                    ptr: PLUGINS.as_ptr(),
                    len: PLUGINS.len(),
                }
            }
        };
    };
}
