//! The `extern "C"` functions behind the vtable of a [`Plugin`] or a
//! [`Source`]. Every one that runs plugin code catches panics, since a panic
//! crossing the boundary would abort the host.

use std::any::Any;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::{ptr, slice};

use nexus_plugin_api as api;
use nexus_plugin_api::{ElementType, PluginKind, PluginVTable, Status, Str};

use crate::{
    Error, HostHandle, InstanceConfig, Plugin, Result, SeriesDesc, SeriesSpec, Source, Values,
};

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
            plugin.set_config(&instance_config(config)?)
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
    // SAFETY: `instance` came from `init`, and this is the last call for it.
    unsafe { destroy::<P>(instance) }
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

// ------------------------------------------------------------------ data sources

/// The function table for the data source `S`.
pub const fn source_vtable<S: Source>() -> PluginVTable {
    PluginVTable {
        get_config: Some(source_get_config::<S>),
        init: Some(source_init::<S>),
        set_config: Some(source_set_config::<S>),
        get_series: Some(get_series::<S>),
        start: Some(source_start::<S>),
        shutdown: Some(source_shutdown::<S>),
        poll: Some(poll::<S>),
        touch: None,
        render: None,
    }
}

/// A source and what it has handed to the host, which must outlive the call
/// that returned it.
struct SourceInstance<S> {
    source: S,
    /// The strings `infos` points to. Not changed once `infos` is built.
    specs: Vec<SeriesSpec>,
    infos: Vec<api::SeriesInfo>,
    list: Vec<api::Series>,
}

unsafe extern "C" fn source_get_config<S: Source>(_name: Str) -> Str {
    str_ref(S::DEFAULT_CONFIG)
}

unsafe extern "C" fn source_init<S: Source>(
    _name: Str,
    host: *const api::Host,
    instance: *mut *mut api::Instance,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `init`.
    unsafe {
        guard(error, || {
            if host.is_null() || instance.is_null() {
                return Err(Error::new("init: null argument"));
            }
            let created = SourceInstance {
                source: S::init(HostHandle::new(*host))?,
                specs: Vec::new(),
                infos: Vec::new(),
                list: Vec::new(),
            };
            *instance = Box::into_raw(Box::new(created)).cast();
            Ok(())
        })
    }
}

unsafe extern "C" fn source_set_config<S: Source>(
    instance: *mut api::Instance,
    config: *const api::InstanceConfig,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `set_config`.
    unsafe {
        guard(error, || {
            let this = plugin::<SourceInstance<S>>(instance)?;
            this.source.set_config(&instance_config(config)?)
        })
    }
}

unsafe extern "C" fn get_series<S: Source>(
    instance: *mut api::Instance,
    series: *mut api::Slice<api::SeriesInfo>,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `set_config`.
    unsafe {
        guard(error, || {
            let this = plugin::<SourceInstance<S>>(instance)?;
            if series.is_null() {
                return Err(Error::new("get_series: null output"));
            }
            this.specs = this.source.series();
            this.infos = this.specs.iter().map(series_info).collect::<Result<_>>()?;
            *series = api::Slice {
                ptr: this.infos.as_ptr(),
                len: this.infos.len(),
            };
            Ok(())
        })
    }
}

unsafe extern "C" fn source_start<S: Source>(
    instance: *mut api::Instance,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `set_config`.
    unsafe {
        guard(error, || {
            plugin::<SourceInstance<S>>(instance)?.source.start()
        })
    }
}

unsafe extern "C" fn source_shutdown<S: Source>(instance: *mut api::Instance) {
    // SAFETY: `instance` came from `source_init`, and this is its last call.
    unsafe { destroy::<SourceInstance<S>>(instance) }
}

unsafe extern "C" fn poll<S: Source>(
    instance: *mut api::Instance,
    series: *mut api::Slice<api::Series>,
    error: *mut api::ErrorBuffer,
) -> Status {
    // SAFETY: as for `set_config`.
    unsafe {
        guard(error, || {
            let this = plugin::<SourceInstance<S>>(instance)?;
            if series.is_null() {
                return Err(Error::new("poll: null output"));
            }
            let values = this.source.poll()?;
            if values.len() != this.infos.len() {
                return Err(Error(format!(
                    "poll gave {} series, but there are {}",
                    values.len(),
                    this.infos.len()
                )));
            }
            this.list.clear();
            for (values, info) in values.iter().zip(&this.infos) {
                if values.element_type() != info.element_type {
                    return Err(Error::new("poll gave a series of the wrong element type"));
                }
                let (ptr, len) = parts(values);
                this.list.push(api::Series {
                    info: *info,
                    values: ptr,
                    len,
                });
            }
            *series = api::Slice {
                ptr: this.list.as_ptr(),
                len: this.list.len(),
            };
            Ok(())
        })
    }
}

/// The description as the host sees it, borrowing from `spec`.
fn series_info(spec: &SeriesSpec) -> Result<api::SeriesInfo> {
    let borrow = |s: &str| Str {
        ptr: s.as_ptr(),
        len: s.len(),
    };
    let ty = spec.element_type;
    let value = |v: Option<f64>| {
        let v = v.unwrap_or(0.0);
        Ok::<_, Error>(match ty {
            ElementType::U32 => api::Value { u32: v as u32 },
            ElementType::U64 => api::Value { u64: v as u64 },
            ElementType::I32 => api::Value { i32: v as i32 },
            ElementType::I64 => api::Value { i64: v as i64 },
            ElementType::F32 => api::Value { f32: v as f32 },
            ElementType::F64 => api::Value { f64: v },
            other => return Err(unknown_type(other)),
        })
    };
    Ok(api::SeriesInfo {
        name: borrow(&spec.name),
        label: borrow(&spec.label),
        unit: borrow(&spec.unit),
        element_type: ty,
        has_min: spec.min.is_some().into(),
        has_max: spec.max.is_some().into(),
        min: value(spec.min)?,
        max: value(spec.max)?,
    })
}

fn parts(values: &Values) -> (*const c_void, usize) {
    fn of<T>(v: &[T]) -> (*const c_void, usize) {
        (v.as_ptr().cast(), v.len())
    }
    match values {
        Values::U32(v) => of(v),
        Values::U64(v) => of(v),
        Values::I32(v) => of(v),
        Values::I64(v) => of(v),
        Values::F32(v) => of(v),
        Values::F64(v) => of(v),
    }
}

// ----------------------------------------------------------------------- helpers

/// # Safety
/// `raw` must be null or valid for reads, as the interface requires, for `'a`.
unsafe fn instance_config<'a>(raw: *const api::InstanceConfig) -> Result<InstanceConfig<'a>> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let raw = raw
            .as_ref()
            .ok_or_else(|| Error::new("set_config: null config"))?;
        let series = array(raw.series.ptr, raw.series.len)?
            .iter()
            .map(|info| series_desc(info))
            .collect::<Result<Vec<_>>>()?;
        Ok(InstanceConfig {
            yaml: text(raw.yaml)?,
            base_dir: PathBuf::from(text(raw.base_dir)?),
            width: raw.width,
            height: raw.height,
            update_interval_ms: raw.update_interval_ms,
            series,
        })
    }
}

/// Free an instance.
///
/// # Safety
/// `instance` must be null or the pointer from a `Box<T>`, not used again.
unsafe fn destroy<T>(instance: *mut api::Instance) {
    if instance.is_null() {
        return;
    }
    // SAFETY: guaranteed by the caller.
    let boxed = unsafe { Box::from_raw(instance.cast::<T>()) };
    // There is no way to report a failure from here.
    let _ = catch_unwind(AssertUnwindSafe(move || drop(boxed)));
}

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
/// `instance` must be null or a live pointer to a `P` from `init`.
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
pub(crate) unsafe fn series_desc(info: &api::SeriesInfo) -> Result<SeriesDesc> {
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
pub(crate) unsafe fn values<'a>(s: &api::Series) -> Result<Values<'a>> {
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
