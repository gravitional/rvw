//! CJK font support. egui's bundled fonts contain no CJK glyphs (Chinese
//! text renders as squares), so we load a system CJK font at startup and
//! append it to both the proportional and monospace families as a fallback.

use std::path::PathBuf;

/// Candidate system CJK fonts, tried in order; the first that exists and
/// parses wins. Windows uses %SystemRoot%\Fonts; macOS/Linux cover the
/// common Noto/PingFang locations for future cross-platform builds.
fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(root) = std::env::var("SystemRoot") {
        let dir = PathBuf::from(root).join("Fonts");
        v.push(dir.join("msyh.ttc")); // Microsoft YaHei
        v.push(dir.join("Deng.ttf")); // DengXian
        v.push(dir.join("simhei.ttf")); // SimHei
        v.push(dir.join("simsun.ttc")); // SimSun
    }
    v.push(PathBuf::from("/System/Library/Fonts/PingFang.ttc"));
    v.push(PathBuf::from(
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ));
    v.push(PathBuf::from(
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    ));
    v
}

/// TTC ("ttcf"), OpenType/CFF ("OTTO") and TrueType (0x00010000 / "true")
/// magic bytes — a cheap sanity check before handing the file to egui.
fn looks_like_font(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (&bytes[..4] == b"ttcf"
            || &bytes[..4] == b"OTTO"
            || &bytes[..4] == b"true"
            || bytes[..4] == [0x00, 0x01, 0x00, 0x00])
}

/// Install the first usable CJK font as a fallback family member. Safe to
/// skip: if no font is found the app still runs (CJK renders as squares).
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for path in candidates() {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if !looks_like_font(&bytes) {
            continue;
        }
        // Face index 0: fine for the .ttc files above (their first face is
        // the regular weight we want).
        let data = egui::FontData::from_owned(bytes);
        let name = "cjk-fallback".to_string();
        fonts.font_data.insert(name.clone(), data.into());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(name.clone());
        }
        log::info!("loaded CJK fallback font: {}", path.display());
        ctx.set_fonts(fonts);
        return;
    }
    log::warn!("no CJK font found; Chinese text will render as squares");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a normal desktop OS at least one candidate exists and passes the
    /// magic-bytes check. Skipped silently on bare CI containers.
    #[test]
    fn some_candidate_is_a_valid_font() {
        let mut found = false;
        for path in candidates() {
            if let Ok(bytes) = std::fs::read(&path) {
                assert!(
                    looks_like_font(&bytes),
                    "{} exists but fails the font magic check",
                    path.display()
                );
                found = true;
                break;
            }
        }
        if !found {
            eprintln!("no CJK font candidate present on this machine; skipping");
        }
    }
}
