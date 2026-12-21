//! nonix-store: package manager TUI for Nonix.
//!
//! Wraps pacman and paru to search, install and remove packages from the Arch
//! and AUR repositories. Runs as a ratatui terminal application.

mod app;
mod backend;
mod ui;

use std::io;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(app::run())?;
    Ok(())
}
