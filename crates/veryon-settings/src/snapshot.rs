//! `VERYON_SETTINGS_SNAPSHOT=page.png`: draw the window once with Slint's
//! software renderer, without a display, and save it as a PNG. Used to look
//! at a page (docs, reviews) on a machine with no session to open it in.
//! `VERYON_SETTINGS_SNAPSHOT_SIZE=1180x800` sets the size.

use std::{path::Path, rc::Rc};

use slint::{
    platform::{
        software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
        Platform, WindowAdapter,
    },
    PhysicalSize, PlatformError,
};

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

/// Route Slint to an off-screen window; call before the first component.
pub fn install() -> Result<Rc<MinimalSoftwareWindow>, PlatformError> {
    let (width, height) = std::env::var("VERYON_SETTINGS_SNAPSHOT_SIZE")
        .ok()
        .and_then(|size| {
            let (width, height) = size.split_once('x')?;
            Some((width.parse().ok()?, height.parse().ok()?))
        })
        .unwrap_or((1180, 800));
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(PhysicalSize::new(width, height));
    slint::platform::set_platform(Box::new(Headless(window.clone())))
        .map_err(|error| PlatformError::Other(error.to_string()))?;
    Ok(window)
}

/// Draw the shown window and write it to `path`.
pub fn save(window: &MinimalSoftwareWindow, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    slint::platform::update_timers_and_animations();
    let size = window.size();
    let (width, height) = (size.width as usize, size.height as usize);
    let mut pixels = vec![PremultipliedRgbaColor::default(); width * height];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, width);
    });
    let mut bytes = Vec::with_capacity(width * height * 4);
    for pixel in pixels {
        let alpha = pixel.alpha.max(1) as u32;
        let straight = |channel: u8| ((channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
        bytes.extend([
            straight(pixel.red),
            straight(pixel.green),
            straight(pixel.blue),
            pixel.alpha,
        ]);
    }
    image::save_buffer(
        path,
        &bytes,
        width as u32,
        height as u32,
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(())
}
