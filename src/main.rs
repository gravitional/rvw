//! rvw — a fast, minimal image viewer.
//!
//! Usage: `rvw [image-path]`
//! Keys: Left/Right/PgUp/PgDn/Space/Backspace navigate, wheel zooms around
//! the cursor, double-click toggles fit/100%, 1 = 100%, 0 = fit, R rotates,
//! F11 fullscreen, Esc exits fullscreen or quits, Ctrl+O opens a file.

#![windows_subsystem = "windows"]

mod animation;
mod app;
mod imagelist;
mod loader;
mod view;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    env_logger::init();

    let initial = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|p| p.exists());

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("rvw")
            .with_inner_size([1024.0, 768.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    eframe::run_native(
        "rvw",
        options,
        Box::new(move |cc| Ok(Box::new(app::RvwApp::new(cc, initial)))),
    )
}
