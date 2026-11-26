//! The `extern "C"` functions behind a [`Plugin`]'s vtable. Every one that
//! runs plugin code catches panics, since a panic crossing the boundary would
//! abort the host.

use std::any::Any;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::{ptr, slice};

use nexus_plugin_api as api;
use nexus_plugin_api::{ElementType, PluginKind, PluginVTable, Status, Str};

use crate::{Error, HostHandle, InstanceConfig, Plugin, Result, SeriesDesc, Values};

/// A borrowed view of static text.
pub const fn str_ref(s: &'static str) -> Str {
    Str {
        ptr: s.as_ptr(),
        len: s.len(),
    }
}

/// The function table for `P`. `touch` is only offered by interactive kinds.
pub const fn vtable<P: Plugin>() -> PluginVTable {
    let interactive = P::KIND.0 == PluginKind::BUTTON.0 || P::KIND.0 == PluginKind::SCROLL_BAR.0;
    PluginVTable {
        get_config: Some(get_config::<P>),
        init: Some(init::<P>),
        set_config: Some(set_config::<P>),
        get_series: None,
        start: Some(start::<P>),
        shutdown: Some(shutdown::<P>),
        poll: None,
        touch: if interactive { Some(touch::<P>) } else { None },
        render: Some(render::<P>),
    }
}

// ------------------------------------------------------------------ entry points

unsafe extern "C" fn get_config<P: Plugin>(_name: Str) -> Str {
    str_ref(P::DEFAULT_CONFIG)
}

unsafe extern "C" fn init<P: Plugin>(
    _name: Str,
    host: *const api::Host,
    instance: *mut *mut api::Instance,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: the host passes pointers that are valid for this call, and keeps
    // `Host` alive until `shutdown` returns.
    unsafe {
        guard(error, || {
            if host.is_null() || instance.is_null() {
                return Err(Error::new("init: null argument"));
            }
            let plugin = P::init(HostHandle::new(*host))?;
            *instance = Box::into_raw(Box::new(plugin)).cast();
            Ok(())
        })
    }
}

unsafe extern "C" fn set_config<P: Plugin>(
    instance: *mut api::Instance,
    config: *const api::InstanceConfig,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: `instance` came from `init`, and the arguments are valid for
    // this call.
    unsafe {
        guard(error, || {
            let plugin = plugin::<P>(instance)?;
            let raw = config
                .as_ref()
                .ok_or_else(|| Error::new("set_config: null config"))?;
            let series = array(raw.series.ptr, raw.series.len)?
                .iter()
                .map(|info| series_desc(info))
                .collect::<Result<Vec<_>>>()?;
            plugin.set_config(&InstanceConfig {
                yaml: text(raw.yaml)?,
                base_dir: PathBuf::from(text(raw.base_dir)?),
                width: raw.width,
                height: raw.height,
                update_interval_ms: raw.update_interval_ms,
                series,
            })
        })
    }
}

unsafe extern "C" fn start<P: Plugin>(
    instance: *mut api::Instance,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `set_config`.
    unsafe { guard(error, || plugin::<P>(instance)?.start()) }
}

unsafe extern "C" fn shutdown<P: Plugin>(instance: *mut api::Instance) {
    if instance.is_null() {
        return;
    }
    // SAFETY: `instance` came from `init`, and this is the last call for it.
    let boxed = unsafe { Box::from_raw(instance.cast::<P>()) };
    // There is no way to report a failure from here.
    let _ = catch_unwind(AssertUnwindSafe(move || drop(boxed)));
}

unsafe extern "C" fn touch<P: Plugin>(
    instance: *mut api::Instance,
    event: api::TouchEvent,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `set_config`.
    unsafe { guard(error, || plugin::<P>(instance)?.touch(event.x, event.phase)) }
}

unsafe extern "C" fn render<P: Plugin>(
    instance: *mut api::Instance,
    input: *const api::RenderInput,
    output: *mut api::RenderOutput,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `set_config`; series data is valid for this call.
    unsafe {
        guard(error, || {
            let plugin = plugin::<P>(instance)?;
            let input = input
                .as_ref()
                .ok_or_else(|| Error::new("render: null input"))?;
            if output.is_null() {
                return Err(Error::new("render: null output"));
            }
            let series = array(input.series.ptr, input.series.len)?
                .iter()
                .map(|s| values(s))
                .collect::<Result<Vec<_>>>()?;
            let frame = plugin.render(&series)?;
            *output = api::RenderOutput {
                pixels: frame.pixels.as_ptr(),
                len: frame.pixels.len(),
                next_render_ms: frame.next_render_ms,
            };
            Ok(())
        })
    }
}

// ----------------------------------------------------------------------- helpers

/// Run `f`, turning its error or panic into a status and a message.
///
/// # Safety
/// `error` must be null or point to a valid [`api::ErrorBuffer`].
unsafe fn guard(error: *mut api::ErrorBuffer, f: impl FnOnce() -> Result<()>) -> Status {
    // AssertUnwindSafe: after a panic the only further call is `shutdown`.
    let (status, message) = match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => return Status::OK,
        Ok(Err(e)) => (Status::ERROR, e.0),
        Err(payload) => (Status::PANIC, panic_message(payload)),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { write_error(error, &message) };
    status
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    let text = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    let message = format!("plugin panicked: {text}");
    // Dropping a payload can itself panic; leaking it cannot.
    std::mem::forget(payload);
    message
}

/// Copy as much of `message` as fits, cut at a character boundary.
///
/// # Safety
/// `error` must be null or point to a valid [`api::ErrorBuffer`].
unsafe fn write_error(error: *mut api::ErrorBuffer, message: &str) {
    // SAFETY: guaranteed by the caller; `data` has room for `capacity` bytes.
    unsafe {
        let Some(buffer) = error.as_mut() else { return };
        if buffer.data.is_null() {
            return;
        }
        let mut n = message.len().min(buffer.capacity);
        while !message.is_char_boundary(n) {
            n -= 1;
        }
        ptr::copy_nonoverlapping(message.as_ptr(), buffer.data, n);
        buffer.len = n;
    }
}

/// # Safety
/// `instance` must be null or a live pointer from `init::<P>`.
unsafe fn plugin<'a, P>(instance: *mut api::Instance) -> Result<&'a mut P> {
    // SAFETY: guaranteed by the caller; calls for one instance never overlap.
    unsafe { instance.cast::<P>().as_mut() }.ok_or_else(|| Error::new("null instance"))
}

/// # Safety
/// A non-empty array must be valid for reads for `'a`.
unsafe fn array<'a, T>(ptr: *const T, len: usize) -> Result<&'a [T]> {
    match (len, ptr.is_null()) {
        (0, _) => Ok(&[]),
        (_, true) => Err(Error::new("null array with a non-zero length")),
        // SAFETY: guaranteed by the caller.
        _ => Ok(unsafe { slice::from_raw_parts(ptr, len) }),
    }
}

/// # Safety
/// As for [`array`].
unsafe fn text<'a>(s: Str) -> Result<&'a str> {
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { array(s.ptr, s.len) }?;
    std::str::from_utf8(bytes).map_err(|_| Error::new("the host passed text that is not UTF-8"))
}

fn unknown_type(t: ElementType) -> Error {
    Error(format!("unknown element type {}", t.0))
}

/// # Safety
/// `info` must come from the host, with `min` and `max` set as its flags say.
unsafe fn series_desc(info: &api::SeriesInfo) -> Result<SeriesDesc> {
    let ty = info.element_type;
    // SAFETY (the union reads): the element type names the field in use.
    let number = |v: api::Value| unsafe {
        Ok::<f64, Error>(match ty {
            ElementType::U32 => v.u32.into(),
            ElementType::U64 => v.u64 as f64,
            ElementType::I32 => v.i32.into(),
            ElementType::I64 => v.i64 as f64,
            ElementType::F32 => v.f32.into(),
            ElementType::F64 => v.f64,
            other => return Err(unknown_type(other)),
        })
    };
    Ok(SeriesDesc {
        // SAFETY: guaranteed by the caller.
        name: unsafe { text(info.name) }?.to_string(),
        element_type: ty,
        min: (info.has_min != 0).then(|| number(info.min)).transpose()?,
        max: (info.has_max != 0).then(|| number(info.max)).transpose()?,
    })
}

/// # Safety
/// `s.values` must hold `s.len` aligned values of its element type for `'a`.
unsafe fn values<'a>(s: &api::Series) -> Result<Values<'a>> {
    let (p, n): (*const c_void, usize) = (s.values, s.len);
    // SAFETY: guaranteed by the caller.
    unsafe {
        Ok(match s.info.element_type {
            ElementType::U32 => Values::U32(array(p.cast(), n)?),
            ElementType::U64 => Values::U64(array(p.cast(), n)?),
            ElementType::I32 => Values::I32(array(p.cast(), n)?),
            ElementType::I64 => Values::I64(array(p.cast(), n)?),
            ElementType::F32 => Values::F32(array(p.cast(), n)?),
            ElementType::F64 => Values::F64(array(p.cast(), n)?),
            other => return Err(unknown_type(other)),
        })
    }
}
