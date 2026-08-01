//! rvw — a fast, minimal image viewer.
//!
//! Usage: `rvw [image-path]`
//! Keys: Left/Right/PgUp/PgDn/Space/Backspace navigate, wheel zooms around
//! the cursor, =/- zoom around the window centre, double-click toggles
//! fit/100%, 1 = 100%, 0 = fit, P toggles physical-pixel 1:1, R/Up rotates
//! clockwise, Down rotates counter-clockwise, Ctrl+C copies the image,
//! Delete moves the file to the recycle bin, T thumbnails, I EXIF panel,
//! S/F5 slideshow, X shuffled slideshow, [ ] slideshow interval, F1/H help,
//! F11 fullscreen, Esc exits fullscreen or quits, Ctrl+O opens a file.

#![windows_subsystem = "windows"]

mod animation;
mod app;
mod exif;
mod fonts;
mod imagelist;
mod loader;
mod settings;
mod slideshow;
mod thumbs;
mod view;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    env_logger::init();

    let initial = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .filter(|p| p.exists());
    let settings = settings::load();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("rvw")
        .with_drag_and_drop(true);
    viewport = match settings.window_size {
        Some((w, h)) => viewport.with_inner_size([w, h]),
        None => viewport.with_inner_size([1024.0, 768.0]),
    };

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "rvw",
        options,
        Box::new(move |cc| Ok(Box::new(app::RvwApp::new(cc, initial, settings)))),
    )
}
