//! Persistent user settings, stored as `rvw.toml` next to the executable
//! (falling back to the current directory). A missing or unparseable file
//! silently yields defaults.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "rvw.toml";

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
#[serde(default)]
pub struct Settings {
    pub show_thumbnails: bool,
    pub show_exif: bool,
    /// Slideshow advance interval, seconds (0.5..=30).
    pub slide_interval_secs: f64,
    /// Random (shuffled) slideshow playback order.
    pub slideshow_shuffle: bool,
    /// 100% zoom maps 1 image pixel to 1 physical (device) pixel instead of
    /// 1 logical point — crisp pixel-peeping on HiDPI monitors.
    pub physical_pixels: bool,
    /// Last window size in logical points; restored on startup.
    pub window_size: Option<(f32, f32)>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            show_thumbnails: true,
            show_exif: false,
            slide_interval_secs: 3.0,
            slideshow_shuffle: false,
            physical_pixels: false,
            window_size: None,
        }
    }
}

/// `rvw.toml` next to the exe, or in the current directory as fallback.
pub fn path() -> PathBuf {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    dir.join(FILE_NAME)
}

/// Load from the default location; any failure yields defaults.
pub fn load() -> Settings {
    load_from(&path()).unwrap_or_default()
}

/// Save to the default location; errors are logged, never fatal.
pub fn save(settings: &Settings) {
    if let Err(e) = save_to(&path(), settings) {
        log::warn!("failed to save settings: {e}");
    }
}

pub fn load_from(path: &std::path::Path) -> Option<Settings> {
    let text = std::fs::read_to_string(path).ok()?;
    toml::from_str(&text).ok()
}

pub fn save_to(path: &std::path::Path, settings: &Settings) -> std::io::Result<()> {
    let text = toml::to_string_pretty(settings)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rvw_settings_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(FILE_NAME)
    }

    #[test]
    fn round_trip() {
        let path = temp_path("rt");
        let s = Settings {
            show_thumbnails: false,
            show_exif: true,
            slide_interval_secs: 5.5,
            slideshow_shuffle: true,
            physical_pixels: true,
            window_size: Some((1280.0, 720.0)),
        };
        save_to(&path, &s).unwrap();
        assert_eq!(load_from(&path), Some(s));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn missing_file_yields_none() {
        assert_eq!(load_from(std::path::Path::new("no/such/rvw.toml")), None);
    }

    #[test]
    fn invalid_toml_yields_none() {
        let path = temp_path("bad");
        std::fs::write(&path, "this is [not toml").unwrap();
        assert_eq!(load_from(&path), None);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn partial_toml_fills_defaults() {
        let path = temp_path("partial");
        std::fs::write(&path, "show_exif = true\n").unwrap();
        let s = load_from(&path).unwrap();
        assert!(s.show_exif);
        assert!(s.show_thumbnails); // default
        assert_eq!(s.slide_interval_secs, 3.0); // default
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
