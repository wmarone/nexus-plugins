//! A stand-in host for tests. [`Harness`] drives a plugin through the same
//! C ABI the real host uses.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr;

use nexus_plugin_api as api;
use nexus_plugin_api::{ElementType, PluginVTable, Status, Str, TouchPhase};

use crate::{Plugin, vtable};

/// Text the plugin asked the host to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct TextCall {
    pub text: String,
    pub font: String,
    pub px_height: u32,
    pub color: api::Rgb,
    pub rect: api::Rect,
}

#[derive(Default)]
struct HostState {
    text: Vec<TextCall>,
}

/// A series to hand to a visual, with `f64` values.
pub struct TestSeries {
    pub name: &'static str,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub values: Vec<f64>,
}

impl TestSeries {
    pub fn new(values: &[f64]) -> Self {
        TestSeries {
            name: "total",
            min: None,
            max: None,
            values: values.to_vec(),
        }
    }

    fn info(&self) -> api::SeriesInfo {
        let text = Str {
            ptr: self.name.as_ptr(),
            len: self.name.len(),
        };
        api::SeriesInfo {
            name: text,
            label: text,
            unit: Str {
                ptr: ptr::null(),
                len: 0,
            },
            element_type: ElementType::F64,
            has_min: self.min.is_some().into(),
            has_max: self.max.is_some().into(),
            min: api::Value {
                f64: self.min.unwrap_or(0.0),
            },
            max: api::Value {
                f64: self.max.unwrap_or(0.0),
            },
        }
    }
}

/// A rendered frame, copied as the host would.
pub struct Picture {
    pub width: u32,
    pub pixels: Vec<u8>,
    pub next_render_ms: u32,
}

impl Picture {
    /// The pixel at (x, y) as `[b, g, r, a]`.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels[i..i + 4].try_into().expect("four bytes")
    }
}

/// One instance of `P`. Dropping it calls `shutdown`.
pub struct Harness<P: Plugin> {
    table: PluginVTable,
    instance: *mut api::Instance,
    state: *mut HostState,
    // Boxed so the pointer given to `init` stays valid.
    _host: Box<api::Host>,
    width: u32,
    height: u32,
    plugin: PhantomData<P>,
}

unsafe extern "C" fn request_render(_: *mut api::HostContext) {}

unsafe extern "C" fn draw_text(
    context: *mut api::HostContext,
    request: *const api::TextRequest,
    _canvas: *mut api::Canvas,
    _error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: `context` is the harness's `HostState`, and `request` is valid
    // for this call.
    unsafe {
        let r = &*request;
        let s = |s: Str| match s.len {
            0 => String::new(),
            n => String::from_utf8_lossy(std::slice::from_raw_parts(s.ptr, n)).into_owned(),
        };
        (*context.cast::<HostState>()).text.push(TextCall {
            text: s(r.text),
            font: s(r.font),
            px_height: r.px_height,
            color: r.color,
            rect: r.rect,
        });
    }
    Status::OK
}

/// Call `f` with an error buffer, returning the message if it fails.
fn call(f: impl FnOnce(*mut api::ErrorBuffer) -> Status) -> Result<(), String> {
    let mut message = [0u8; 512];
    let mut error = api::ErrorBuffer {
        data: message.as_mut_ptr(),
        capacity: message.len(),
        len: 0,
    };
    match f(&mut error) {
        Status::OK => Ok(()),
        _ => Err(String::from_utf8_lossy(&message[..error.len]).into_owned()),
    }
}

impl<P: Plugin> Harness<P> {
    /// `init` an instance.
    pub fn new() -> Self {
        let table = vtable::<P>();
        let state = Box::into_raw(Box::<HostState>::default());
        let host = Box::new(api::Host {
            interface_version: api::INTERFACE_VERSION,
            context: state.cast::<c_void>().cast(),
            request_render,
            draw_text,
        });
        let mut instance = ptr::null_mut();
        let name = Str {
            ptr: P::NAME.as_ptr(),
            len: P::NAME.len(),
        };
        // SAFETY: all pointers are live, and `host` outlives the instance.
        call(|e| unsafe { table.init.expect("init")(name, &*host, &mut instance, e) })
            .expect("init failed");
        Harness {
            table,
            instance,
            state,
            _host: host,
            width: 0,
            height: 0,
            plugin: PhantomData,
        }
    }

    /// An instance that has been configured and started.
    pub fn started(yaml: &str, width: u32, height: u32, series: &[TestSeries]) -> Self {
        let mut h = Self::new();
        h.set_config(yaml, width, height, series)
            .expect("set_config failed");
        h.start().expect("start failed");
        h
    }

    pub fn set_config(
        &mut self,
        yaml: &str,
        width: u32,
        height: u32,
        series: &[TestSeries],
    ) -> Result<(), String> {
        let infos: Vec<_> = series.iter().map(TestSeries::info).collect();
        let config = api::InstanceConfig {
            yaml: Str {
                ptr: yaml.as_ptr(),
                len: yaml.len(),
            },
            base_dir: Str {
                ptr: b".".as_ptr(),
                len: 1,
            },
            width,
            height,
            update_interval_ms: 0,
            series: api::Slice {
                ptr: infos.as_ptr(),
                len: infos.len(),
            },
        };
        (self.width, self.height) = (width, height);
        let f = self.table.set_config.expect("set_config");
        // SAFETY: the instance is live and `config` outlives the call.
        call(|e| unsafe { f(self.instance, &config, e) })
    }

    pub fn start(&mut self) -> Result<(), String> {
        let f = self.table.start.expect("start");
        // SAFETY: the instance is live.
        call(|e| unsafe { f(self.instance, e) })
    }

    pub fn touch(&mut self, x: i32, phase: TouchPhase) -> Result<(), String> {
        let f = self.table.touch.expect("touch");
        // SAFETY: the instance is live.
        call(|e| unsafe { f(self.instance, api::TouchEvent { x, phase }, e) })
    }

    /// Render, checking that the buffer has the configured size.
    pub fn render(&mut self, series: &[TestSeries]) -> Result<Picture, String> {
        let data: Vec<_> = series
            .iter()
            .map(|s| api::Series {
                info: s.info(),
                values: s.values.as_ptr().cast(),
                len: s.values.len(),
            })
            .collect();
        let input = api::RenderInput {
            series: api::Slice {
                ptr: data.as_ptr(),
                len: data.len(),
            },
        };
        let mut out = api::RenderOutput {
            pixels: ptr::null(),
            len: 0,
            next_render_ms: 0,
        };
        let f = self.table.render.expect("render");
        // SAFETY: the instance is live; `input` and `out` outlive the call.
        call(|e| unsafe { f(self.instance, &input, &mut out, e) })?;
        assert_eq!(
            out.len,
            self.width as usize * self.height as usize * 4,
            "buffer size"
        );
        // SAFETY: the buffer is valid until the next call to the instance.
        let pixels = unsafe { std::slice::from_raw_parts(out.pixels, out.len) }.to_vec();
        Ok(Picture {
            width: self.width,
            pixels,
            next_render_ms: out.next_render_ms,
        })
    }

    /// Every `draw_text` request so far.
    pub fn text_calls(&self) -> Vec<TextCall> {
        // SAFETY: `state` lives until drop, and no plugin call is running.
        unsafe { (*self.state).text.clone() }
    }
}

impl<P: Plugin> Default for Harness<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Plugin> Drop for Harness<P> {
    fn drop(&mut self) {
        // SAFETY: the last call for the instance; the host state is freed
        // only after `shutdown` has returned.
        unsafe {
            self.table.shutdown.expect("shutdown")(self.instance);
            drop(Box::from_raw(self.state));
        }
    }
}
