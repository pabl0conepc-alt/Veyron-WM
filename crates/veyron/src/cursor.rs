//! The pointer image of a standalone session.
//!
//! Nested, the host compositor draws the pointer. On a bare output nobody
//! does, so Veyron draws the client's cursor surface or a named icon from the
//! XCursor theme (`XCURSOR_THEME`, `XCURSOR_SIZE`), falling back to a built-in
//! arrow when no theme is installed.
//!
//! Elements are marked [`Kind::Cursor`], so the DRM compositor puts them on
//! the hardware cursor plane when the device has one: moving the pointer then
//! flips a plane position instead of recompositing the scene.

use std::{collections::HashMap, io::Cursor as Reader, sync::Mutex};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                Kind,
            },
            gles::GlesRenderer,
        },
    },
    input::pointer::{CursorIcon, CursorImageAttributes, CursorImageStatus},
    reexports::wayland_server::Resource,
    utils::{Logical, Physical, Point, Scale, Transform},
    wayland::compositor::with_states,
};

/// Default pointer size when `XCURSOR_SIZE` is unset or invalid.
const DEFAULT_SIZE: u32 = 24;

/// One decoded cursor image ready for the renderer.
#[derive(Debug, Clone)]
struct Image {
    buffer: MemoryRenderBuffer,
    hotspot: Point<i32, Logical>,
}

/// Loaded XCursor icons, decoded once per name.
#[derive(Debug)]
pub struct Cursors {
    theme: xcursor::CursorTheme,
    size: u32,
    icons: HashMap<CursorIcon, Image>,
    fallback: Image,
}

impl Default for Cursors {
    fn default() -> Self {
        Self::load()
    }
}

impl Cursors {
    /// Load the theme named by `XCURSOR_THEME` (default `default`).
    pub fn load() -> Self {
        let name = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".to_string());
        let size = std::env::var("XCURSOR_SIZE")
            .ok()
            .and_then(|size| size.parse::<u32>().ok())
            .filter(|size| (8..=256).contains(size))
            .unwrap_or(DEFAULT_SIZE);
        Self {
            theme: xcursor::CursorTheme::load(&name),
            size,
            icons: HashMap::new(),
            fallback: fallback_arrow(),
        }
    }

    /// The image for `icon`, trying its alternative names, then the default
    /// arrow, then the built-in one.
    fn image(&mut self, icon: CursorIcon) -> Image {
        if let Some(image) = self.icons.get(&icon) {
            return image.clone();
        }
        let image = std::iter::once(icon.name())
            .chain(icon.alt_names().iter().copied())
            .find_map(|name| self.decode(name))
            .or_else(|| (icon != CursorIcon::Default).then(|| self.image(CursorIcon::Default)))
            .unwrap_or_else(|| self.fallback.clone());
        self.icons.insert(icon, image.clone());
        image
    }

    /// Decode the first frame of `name` closest to the configured size.
    /// Animated cursors (busy, progress) show their first frame: animating
    /// them would wake the compositor every few milliseconds.
    fn decode(&self, name: &str) -> Option<Image> {
        let path = self.theme.load_icon(name)?;
        let bytes = std::fs::read(path).ok()?;
        let images = xcursor::parser::parse_xcursor_stream(&mut Reader::new(bytes)).ok()?;
        let nearest = images
            .iter()
            .min_by_key(|image| (i64::from(image.size) - i64::from(self.size)).abs())?;
        let frame = images
            .iter()
            .find(|image| image.size == nearest.size && image.width > 0 && image.height > 0)?;
        let (width, height) = (
            i32::try_from(frame.width).ok()?,
            i32::try_from(frame.height).ok()?,
        );
        if frame.pixels_rgba.len() < (frame.width * frame.height * 4) as usize {
            return None;
        }
        Some(Image {
            // XCursor pixels are little-endian ARGB words, which is the
            // byte order DRM calls Argb8888.
            buffer: MemoryRenderBuffer::from_slice(
                &frame.pixels_rgba,
                Fourcc::Argb8888,
                (width, height),
                1,
                Transform::Normal,
                None,
            ),
            hotspot: Point::from((frame.xhot as i32, frame.yhot as i32)),
        })
    }
}

/// Render elements for the pointer at `location`, front first: a client's
/// cursor surface, a named icon, or nothing when the client hid it.
// Built and consumed once per frame on the stack; boxing the large variant
// would only add an allocation per frame.
#[allow(clippy::large_enum_variant)]
pub enum CursorElements {
    Surface(Vec<WaylandSurfaceRenderElement<GlesRenderer>>),
    Memory(MemoryRenderBufferRenderElement<GlesRenderer>),
}

impl Cursors {
    pub fn elements(
        &mut self,
        renderer: &mut GlesRenderer,
        status: &CursorImageStatus,
        location: Point<f64, Logical>,
    ) -> Option<CursorElements> {
        match status {
            CursorImageStatus::Hidden => None,
            CursorImageStatus::Surface(surface) => {
                if !surface.is_alive() {
                    return self.named(renderer, CursorIcon::Default, location);
                }
                let hotspot = with_states(surface, |states| {
                    states
                        .data_map
                        .get::<Mutex<CursorImageAttributes>>()
                        .and_then(|attributes| attributes.lock().ok().map(|a| a.hotspot))
                        .unwrap_or_default()
                });
                let origin: Point<i32, Physical> =
                    (location - hotspot.to_f64()).to_physical_precise_round(1.0);
                Some(CursorElements::Surface(render_elements_from_surface_tree(
                    renderer,
                    surface,
                    origin,
                    Scale::from(1.0),
                    1.0,
                    Kind::Cursor,
                )))
            }
            CursorImageStatus::Named(icon) => self.named(renderer, *icon, location),
        }
    }

    fn named(
        &mut self,
        renderer: &mut GlesRenderer,
        icon: CursorIcon,
        location: Point<f64, Logical>,
    ) -> Option<CursorElements> {
        let image = self.image(icon);
        let origin = (location - image.hotspot.to_f64()).to_physical(1.0);
        match MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            origin,
            &image.buffer,
            None,
            None,
            None,
            Kind::Cursor,
        ) {
            Ok(element) => Some(CursorElements::Memory(element)),
            Err(error) => {
                tracing::warn!(?error, "could not upload the cursor image");
                None
            }
        }
    }
}

/// A 12×19 arrow bitmap used when no XCursor theme exists: `#` outline,
/// `.` fill, space transparent.
const ARROW: [&str; 19] = [
    "#           ",
    "##          ",
    "#.#         ",
    "#..#        ",
    "#...#       ",
    "#....#      ",
    "#.....#     ",
    "#......#    ",
    "#.......#   ",
    "#........#  ",
    "#.........# ",
    "#......#####",
    "#...#..#    ",
    "#..# #..#   ",
    "#.#  #..#   ",
    "##    #..#  ",
    "#     #..#  ",
    "       #..# ",
    "       ###  ",
];

/// Argb8888 pixels of [`ARROW`] (B, G, R, A in memory).
fn arrow_pixels() -> Vec<u8> {
    ARROW
        .iter()
        .flat_map(|row| row.bytes())
        .flat_map(|cell| match cell {
            b'#' => [0, 0, 0, 255],
            b'.' => [255, 255, 255, 255],
            _ => [0, 0, 0, 0],
        })
        .collect()
}

fn fallback_arrow() -> Image {
    Image {
        buffer: MemoryRenderBuffer::from_slice(
            &arrow_pixels(),
            Fourcc::Argb8888,
            (ARROW[0].len() as i32, ARROW.len() as i32),
            1,
            Transform::Normal,
            None,
        ),
        hotspot: Point::from((0, 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fallback_arrow_is_a_complete_bitmap() {
        // Every row has the same width, or the buffer would be skewed.
        assert!(ARROW.iter().all(|row| row.len() == ARROW[0].len()));
        assert_eq!(arrow_pixels().len(), ARROW[0].len() * ARROW.len() * 4);
        // The hotspot pixel is the opaque tip.
        assert_eq!(&arrow_pixels()[..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn unknown_themes_and_icons_fall_back_instead_of_failing() {
        let mut cursors = Cursors {
            theme: xcursor::CursorTheme::load("veyron-no-such-theme"),
            size: DEFAULT_SIZE,
            icons: HashMap::new(),
            fallback: fallback_arrow(),
        };
        // Whatever the lookup ends at (an inherited theme or the built-in
        // arrow), it succeeds and is cached, so the next frame does no file
        // system work.
        let _ = cursors.image(CursorIcon::Pointer);
        assert!(cursors.icons.contains_key(&CursorIcon::Pointer));
    }
}
