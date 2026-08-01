//! EXIF metadata extraction (kamadak-exif). Only a small set of common
//! fields is shown; missing fields are simply omitted.

use std::path::Path;

use exif::{Exif, In, Tag};

/// (label, value) rows for the panel, in display order.
pub fn read_exif_rows(path: &Path, width: u32, height: u32) -> Vec<(String, String)> {
    let mut rows = vec![("尺寸".to_string(), format!("{width} × {height}"))];
    let Some(exif) = read_exif(path) else {
        return rows;
    };

    let mut push = |label: &str, tags: &[Tag]| {
        for &tag in tags {
            if let Some(f) = exif.get_field(tag, In::PRIMARY) {
                let value = f.display_value().with_unit(&exif).to_string();
                let value = value.trim().to_string();
                if !value.is_empty() && !rows.iter().any(|(_, v)| *v == value) {
                    rows.push((label.to_string(), value));
                    return;
                }
            }
        }
    };

    push("相机", &[Tag::Model]);
    push("镜头", &[Tag::LensModel, Tag::LensSpecification]);
    push("光圈", &[Tag::FNumber]);
    push("快门", &[Tag::ExposureTime]);
    push("ISO", &[Tag::PhotographicSensitivity, Tag::ISOSpeed]);
    push("焦距", &[Tag::FocalLength]);
    push(
        "拍摄时间",
        &[Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime],
    );
    rows
}

fn read_exif(path: &Path) -> Option<Exif> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = std::io::BufReader::new(file);
    exif::Reader::new().read_from_container(&mut reader).ok()
}
