use nexus_plugin_api as api;
use nexus_plugin_api::{Rect, Rgb, Status, Str};

use crate::{Error, Result, Surface};

/// How to draw one line of text.
#[derive(Debug, Clone, Copy)]
pub struct TextSpec<'a> {
    pub text: &'a str,
    /// Font family; empty for the system UI font.
    pub font: &'a str,
    pub px_height: u32,
    pub color: Rgb,
    /// The text is centred here.
    pub rect: Rect,
}

/// The host services for one instance. Held by the instance and dropped with
/// it, so it is never used after `shutdown`.
pub struct HostHandle(api::Host);

impl HostHandle {
    /// # Safety
    /// `host`'s functions and context must stay usable for as long as the
    /// handle lives.
    pub(crate) unsafe fn new(host: api::Host) -> Self {
        HostHandle(host)
    }

    /// Ask the host to call `render`.
    pub fn request_render(&self) {
        // SAFETY: guaranteed by `new`.
        unsafe { (self.0.request_render)(self.0.context) }
    }

    /// Draw text over what `surface` already holds, using the host's fonts.
    pub fn draw_text(&self, surface: &mut Surface, spec: &TextSpec) -> Result<()> {
        let borrow = |s: &str| Str {
            ptr: s.as_ptr(),
            len: s.len(),
        };
        let request = api::TextRequest {
            text: borrow(spec.text),
            font: borrow(spec.font),
            px_height: spec.px_height,
            color: spec.color,
            rect: spec.rect,
        };
        let mut canvas = surface.canvas();
        let mut message = [0u8; 256];
        let mut error = api::ErrorBuffer {
            data: message.as_mut_ptr(),
            capacity: message.len(),
            len: 0,
        };
        // SAFETY: every pointer refers to a live local or to `surface`, and
        // the host keeps none of them after returning.
        let status =
            unsafe { (self.0.draw_text)(self.0.context, &request, &mut canvas, &mut error) };
        if status == Status::OK {
            return Ok(());
        }
        let reason = String::from_utf8_lossy(&message[..error.len.min(message.len())]);
        Err(Error(format!("cannot draw text: {reason}")))
    }
}
