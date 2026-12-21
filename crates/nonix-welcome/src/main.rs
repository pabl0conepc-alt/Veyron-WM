//! nonix-welcome: first-boot welcome app for Nonix.
//!
//! Guides the user through initial setup: driver installation, theme
//! selection, default applications, and useful links.

mod app;
mod steps;
mod ui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(app::run())?;
    Ok(())
}
