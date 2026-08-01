//! Directory scanning and in-directory navigation.
//!
//! Scans the directory of an opened image for other supported images,
//! sorts them naturally (number-aware: `img2` < `img10`), and provides
//! wrapping prev/next navigation.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

pub const SUPPORTED_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff",
];

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| SUPPORTED_EXTS.iter().any(|s| s.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

/// Number-aware ("natural") comparison: runs of ASCII digits compare by
/// numeric value, everything else compares case-insensitively.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let da = take_digits(&mut ai);
                    let db = take_digits(&mut bi);
                    // Compare as numbers without overflowing: strip leading
                    // zeros, then longer run wins, then lexicographic.
                    let ta = da.trim_start_matches('0');
                    let tb = db.trim_start_matches('0');
                    let ord = ta
                        .len()
                        .cmp(&tb.len())
                        .then_with(|| ta.cmp(tb))
                        // Stable tie-break: fewer leading zeros first.
                        .then_with(|| da.len().cmp(&db.len()));
                    if ord != Ordering::Equal {
                        return ord;
                    }
                } else {
                    let ord = ca.to_lowercase().cmp(cb.to_lowercase());
                    if ord != Ordering::Equal {
                        return ord;
                    }
                    ai.next();
                    bi.next();
                }
            }
        }
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut s = String::new();
    while let Some(&c) = it.peek() {
        if c.is_ascii_digit() {
            s.push(c);
            it.next();
        } else {
            break;
        }
    }
    s
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// A sorted list of images in one directory with a current position.
pub struct ImageList {
    pub files: Vec<PathBuf>,
    pub index: usize,
}

impl ImageList {
    /// Scan the parent directory of `path`; the list is positioned at `path`.
    /// Returns `None` if `path` itself is not among the supported images.
    pub fn open(path: &Path) -> Option<ImageList> {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && is_supported(p))
            .collect();
        files.sort_by(|a, b| {
            let fa = a
                .file_name()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            let fb = b
                .file_name()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            natural_cmp(&fa, &fb).then_with(|| a.cmp(b))
        });
        let index = files.iter().position(|p| same_file(p, path))?;
        Some(ImageList { files, index })
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn current(&self) -> Option<&PathBuf> {
        self.files.get(self.index)
    }

    /// Advance to the next image, wrapping around at the end.
    pub fn next(&mut self) -> Option<&PathBuf> {
        if self.files.is_empty() {
            return None;
        }
        self.index = (self.index + 1) % self.files.len();
        self.current()
    }

    /// Go back to the previous image, wrapping around at the start.
    pub fn prev(&mut self) -> Option<&PathBuf> {
        if self.files.is_empty() {
            return None;
        }
        self.index = (self.index + self.files.len() - 1) % self.files.len();
        self.current()
    }

    /// Remove the current entry; the image after it becomes current (or the
    /// new last entry if the removed one was the tail). Returns the removed
    /// path, or `None` for an empty list.
    pub fn remove_current(&mut self) -> Option<PathBuf> {
        if self.index >= self.files.len() {
            return None;
        }
        let removed = self.files.remove(self.index);
        if self.index >= self.files.len() {
            self.index = self.files.len().saturating_sub(1);
        }
        Some(removed)
    }

    /// Paths within `radius` of the current index (wrapping), for prefetch.
    pub fn neighbors(&self, radius: usize) -> Vec<PathBuf> {
        let n = self.files.len();
        if n == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for d in 1..=radius {
            out.push(self.files[(self.index + d) % n].clone());
            out.push(self.files[(self.index + n - d) % n].clone());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut v: Vec<&str>) -> Vec<&str> {
        v.sort_by(|a, b| natural_cmp(a, b));
        v
    }

    #[test]
    fn natural_sort_numbers() {
        assert_eq!(
            sorted(vec!["img10.png", "img2.png", "img1.png", "img20.png"]),
            vec!["img1.png", "img2.png", "img10.png", "img20.png"]
        );
    }

    #[test]
    fn natural_sort_mixed_and_case() {
        assert_eq!(
            sorted(vec!["B1.png", "a10.png", "A2.png", "b0.png"]),
            vec!["A2.png", "a10.png", "b0.png", "B1.png"]
        );
    }

    #[test]
    fn natural_sort_leading_zeros() {
        assert_eq!(natural_cmp("img2.png", "img02.png"), Ordering::Less);
        assert_eq!(
            sorted(vec!["img02.png", "img1.png", "img2.png"]),
            vec!["img1.png", "img2.png", "img02.png"]
        );
    }

    fn make_list(names: &[&str], index: usize) -> ImageList {
        ImageList {
            files: names.iter().map(PathBuf::from).collect(),
            index,
        }
    }

    #[test]
    fn next_wraps_around() {
        let mut l = make_list(&["a.png", "b.png", "c.png"], 2);
        assert_eq!(l.next().unwrap(), &PathBuf::from("a.png"));
        assert_eq!(l.next().unwrap(), &PathBuf::from("b.png"));
    }

    #[test]
    fn prev_wraps_around() {
        let mut l = make_list(&["a.png", "b.png", "c.png"], 0);
        assert_eq!(l.prev().unwrap(), &PathBuf::from("c.png"));
        assert_eq!(l.prev().unwrap(), &PathBuf::from("b.png"));
    }

    #[test]
    fn empty_list_navigation_is_none() {
        let mut l = make_list(&[], 0);
        assert!(l.next().is_none());
        assert!(l.prev().is_none());
        assert!(l.current().is_none());
        assert!(l.neighbors(2).is_empty());
    }

    #[test]
    fn remove_current_keeps_next_image() {
        let mut l = make_list(&["a.png", "b.png", "c.png"], 1);
        assert_eq!(l.remove_current(), Some(PathBuf::from("b.png")));
        assert_eq!(l.current(), Some(&PathBuf::from("c.png")));
        assert_eq!(l.len(), 2);
    }

    #[test]
    fn remove_current_tail_backs_up() {
        let mut l = make_list(&["a.png", "b.png"], 1);
        assert_eq!(l.remove_current(), Some(PathBuf::from("b.png")));
        assert_eq!(l.current(), Some(&PathBuf::from("a.png")));
        // Removing the last entry empties the list.
        l.remove_current();
        assert!(l.current().is_none());
        assert!(l.remove_current().is_none());
    }

    #[test]
    fn neighbors_wrap() {
        let l = make_list(&["a.png", "b.png", "c.png", "d.png", "e.png"], 0);
        let n = l.neighbors(2);
        assert_eq!(
            n,
            vec![
                PathBuf::from("b.png"),
                PathBuf::from("e.png"),
                PathBuf::from("c.png"),
                PathBuf::from("d.png")
            ]
        );
    }
}
