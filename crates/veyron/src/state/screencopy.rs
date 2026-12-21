//! `wlr-screencopy-unstable-v1`: screenshots (`grim`) and screen sharing
//! through `xdg-desktop-portal-wlr` (OBS, browsers, Discord).
//!
//! Frames are offered as shared-memory buffers in `XRGB8888`/`ARGB8888`.
//! When a client asks for a copy, the next frame renders the scene a second
//! time into an offscreen buffer of the output's size, reads it back and
//! writes the requested region into the client's buffer. Only requests that
//! are pending cost anything; without screencopy clients nothing changes.
//!
//! Nothing is captured while the session is locked, and the headless backend
//! (which has no renderer) fails every copy.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            damage::OutputDamageTracker,
            element::RenderElement,
            gles::{GlesError, GlesRenderbuffer, GlesRenderer},
            Bind, ExportMem, Offscreen, TextureMapping,
        },
    },
    reexports::{
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Physical, Rectangle, Size, Transform},
    wayland::shm::with_buffer_contents_mut,
};

use super::Veyron;

/// Highest protocol version implemented (v3 adds `buffer_done`).
pub const VERSION: u32 = 3;

/// What a frame captures, fixed when the client creates it.
#[derive(Debug)]
pub struct FrameData {
    /// Captured area in output pixels; empty when nothing can be captured.
    region: Rectangle<i32, Physical>,
    /// The client asked for the pointer to be drawn into the image.
    overlay_cursor: bool,
    /// `copy` may be sent once per frame.
    used: AtomicBool,
}

/// A copy waiting for the next rendered frame.
#[derive(Debug)]
pub struct PendingCopy {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    region: Rectangle<i32, Physical>,
    with_damage: bool,
    overlay_cursor: bool,
}

impl PendingCopy {
    pub fn overlay_cursor(&self) -> bool {
        self.overlay_cursor
    }
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Veyron {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Veyron {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let output = state.output_size();
        let (frame, overlay_cursor, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput {
                frame,
                overlay_cursor,
                output: _,
            } => (frame, overlay_cursor, Rectangle::from_size(output)),
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output: _,
                x,
                y,
                width,
                height,
            } => {
                // There is one output at scale 1: logical is physical.
                let wanted = Rectangle::new((x, y).into(), (width, height).into());
                let region = wanted
                    .intersection(Rectangle::from_size(output))
                    .unwrap_or_default();
                (frame, overlay_cursor, region)
            }
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };
        let frame = data_init.init(
            frame,
            FrameData {
                region,
                overlay_cursor: overlay_cursor != 0,
                used: AtomicBool::new(false),
            },
        );
        if region.is_empty() {
            frame.failed();
            return;
        }
        let (width, height) = (region.size.w as u32, region.size.h as u32);
        frame.buffer(wl_shm::Format::Xrgb8888, width, height, width * 4);
        if frame.version() >= 3 {
            frame.buffer_done();
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Veyron {
    fn request(
        state: &mut Self,
        _: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (buffer, with_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            zwlr_screencopy_frame_v1::Request::Destroy => {
                state.screencopy.retain(|copy| copy.frame != *frame);
                return;
            }
            _ => return,
        };
        if data.used.swap(true, Ordering::Relaxed) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::AlreadyUsed,
                "copy was already requested for this frame",
            );
            return;
        }
        let region = data.region;
        let fits = with_buffer_contents_mut(&buffer, |_, len, info| {
            matches!(
                info.format,
                wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888
            ) && info.width == region.size.w
                && info.height == region.size.h
                && info.stride >= region.size.w * 4
                && (info.offset as usize)
                    .saturating_add(info.stride as usize * info.height as usize)
                    <= len
        });
        if !matches!(fits, Ok(true)) {
            frame.post_error(
                zwlr_screencopy_frame_v1::Error::InvalidBuffer,
                "the buffer must be wl_shm XRGB8888/ARGB8888 of the advertised size",
            );
            return;
        }
        state.screencopy.push(PendingCopy {
            frame: frame.clone(),
            buffer,
            region,
            with_damage,
            overlay_cursor: data.overlay_cursor,
        });
        state.needs_redraw = true;
    }
}

/// Fail every pending copy, for example while the session is locked or when
/// there is no renderer.
pub fn fail_all(pending: Vec<PendingCopy>) {
    for copy in pending {
        copy.frame.failed();
    }
}

/// Render `elements` into an offscreen buffer of `size`, then fill every
/// pending copy from it.
pub fn fulfil<E>(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    elements: &[E],
    background: [f32; 4],
    pending: Vec<PendingCopy>,
) where
    E: RenderElement<GlesRenderer>,
{
    let pixels = match capture(renderer, size, elements, background) {
        Ok(pixels) => pixels,
        Err(error) => {
            tracing::warn!(%error, "screen capture failed");
            fail_all(pending);
            return;
        }
    };
    let time = monotonic_now();
    for copy in pending {
        if write_region(&pixels, size, &copy) {
            if copy.with_damage {
                copy.frame
                    .damage(0, 0, copy.region.size.w as u32, copy.region.size.h as u32);
            }
            copy.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
            let secs = time.as_secs();
            copy.frame
                .ready((secs >> 32) as u32, secs as u32, time.subsec_nanos());
        } else {
            copy.frame.failed();
        }
    }
}

/// The whole output, top row first, 4 bytes per pixel in `R, G, B, A` order.
pub(super) fn capture<E>(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    elements: &[E],
    background: [f32; 4],
) -> Result<Vec<u8>, GlesError>
where
    E: RenderElement<GlesRenderer>,
{
    let buffer_size = size.to_logical(1).to_buffer(1, Transform::Normal);
    let mut target: GlesRenderbuffer = renderer.create_buffer(Fourcc::Abgr8888, buffer_size)?;
    let mut framebuffer = renderer.bind(&mut target)?;
    let mut tracker = OutputDamageTracker::new(size, 1.0, Transform::Normal);
    tracker
        .render_output(renderer, &mut framebuffer, 0, elements, background)
        .map_err(|error| match error {
            smithay::backend::renderer::damage::Error::Rendering(error) => error,
            smithay::backend::renderer::damage::Error::OutputNoMode(_) => GlesError::UnknownSize,
        })?;
    let mapping = renderer.copy_framebuffer(
        &framebuffer,
        Rectangle::from_size(buffer_size),
        Fourcc::Abgr8888,
    )?;
    // `flipped` means "flipped compared to OpenGL's lower-left origin", that
    // is, rows already run from the top.
    let top_down = mapping.flipped();
    let bytes = renderer.map_texture(&mapping)?;
    let row = size.w as usize * 4;
    let rows = size.h as usize;
    if bytes.len() < row * rows {
        return Err(GlesError::UnknownSize);
    }
    let mut pixels = Vec::with_capacity(row * rows);
    for y in 0..rows {
        let source = if top_down { y } else { rows - 1 - y };
        pixels.extend_from_slice(&bytes[source * row..(source + 1) * row]);
    }
    Ok(pixels)
}

/// Copy the requested region of `pixels` into the client's shm buffer,
/// converting `R, G, B, A` bytes to `XRGB8888` (`B, G, R, X` in memory).
fn write_region(pixels: &[u8], size: Size<i32, Physical>, copy: &PendingCopy) -> bool {
    let region = copy.region;
    let opaque = with_buffer_contents_mut(&copy.buffer, |base, len, info| {
        let stride = info.stride as usize;
        let offset = info.offset as usize;
        let (width, height) = (region.size.w as usize, region.size.h as usize);
        if offset + stride * height > len || stride < width * 4 {
            return false;
        }
        let xrgb = info.format == wl_shm::Format::Xrgb8888;
        // SAFETY: the pool mapping is `len` bytes long, and every write
        // below stays inside `offset .. offset + stride * height`, checked
        // just above.
        #[allow(unsafe_code)]
        let target = unsafe { std::slice::from_raw_parts_mut(base, len) };
        let source_row = size.w as usize * 4;
        for y in 0..height {
            let source = (region.loc.y as usize + y) * source_row + region.loc.x as usize * 4;
            let destination = offset + y * stride;
            for x in 0..width {
                let s = &pixels[source + x * 4..source + x * 4 + 4];
                let d = &mut target[destination + x * 4..destination + x * 4 + 4];
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = if xrgb { 0xff } else { s[3] };
            }
        }
        true
    });
    matches!(opaque, Ok(true))
}

/// `CLOCK_MONOTONIC`, which the protocol's `ready` timestamp uses.
fn monotonic_now() -> Duration {
    let time = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now();
    Duration::from(time)
}
