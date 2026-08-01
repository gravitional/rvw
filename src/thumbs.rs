//! Background thumbnail decoding with its own byte-bounded LRU cache,
//! mirroring `loader.rs` but producing small (≤128 px) downsampled images.
//! The app only requests thumbnails for cells currently visible in the
//! thumbnail bar (lazy loading).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use egui::ColorImage;

pub const THUMB_MAX_SIDE: u32 = 128;
pub const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
pub const WORKER_COUNT: usize = 2;

pub struct Thumb {
    pub color: ColorImage,
    pub byte_len: usize,
}

pub struct ThumbResult {
    pub path: PathBuf,
    pub result: Result<Thumb, String>,
}

/// Outcome of one `poll`: newly decoded thumbnails and cache entries that
/// were evicted to stay within the byte budget.
pub struct PollOutcome {
    pub loaded: Vec<PathBuf>,
    pub evicted: Vec<PathBuf>,
}

/// Decode `path` and downsample to fit within `THUMB_MAX_SIDE`.
pub fn decode_thumb(path: &Path) -> Result<Thumb, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("{path:?}: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("{path:?}: {e}"))?
        .decode()
        .map_err(|e| format!("{path:?}: {e}"))?;
    let rgba = img.to_rgba8();
    // `imageops::thumbnail` resizes to the exact given dimensions (it does
    // NOT preserve aspect ratio), so compute the aspect-correct box first.
    let (w, h) = rgba.dimensions();
    let scale = (THUMB_MAX_SIDE as f32 / w as f32)
        .min(THUMB_MAX_SIDE as f32 / h as f32)
        .min(1.0);
    let tw = ((w as f32 * scale).round() as u32).max(1);
    let th = ((h as f32 * scale).round() as u32).max(1);
    let thumb = image::imageops::thumbnail(&rgba, tw, th);
    let (w, h) = thumb.dimensions();
    Ok(Thumb {
        color: ColorImage::from_rgba_unmultiplied([w as usize, h as usize], thumb.as_raw()),
        byte_len: (w as usize) * (h as usize) * 4,
    })
}

pub struct ThumbLoader {
    req_tx: Sender<PathBuf>,
    res_rx: Receiver<ThumbResult>,
    pending: HashSet<PathBuf>,
    cache: HashMap<PathBuf, Arc<Thumb>>,
    /// Usage order; back = most recently used.
    lru: VecDeque<PathBuf>,
    cache_bytes: usize,
    pub max_bytes: usize,
}

impl ThumbLoader {
    pub fn new(workers: usize, ctx: egui::Context) -> Self {
        let (req_tx, req_rx) = channel::<PathBuf>();
        let (res_tx, res_rx) = channel::<ThumbResult>();
        let shared_rx = Arc::new(Mutex::new(req_rx));
        for _ in 0..workers.max(1) {
            let rx = Arc::clone(&shared_rx);
            let tx = res_tx.clone();
            let ctx = ctx.clone();
            thread::spawn(move || {
                loop {
                    let path = match rx.lock() {
                        Ok(guard) => match guard.recv() {
                            Ok(p) => p,
                            Err(_) => break,
                        },
                        Err(_) => break,
                    };
                    let result = decode_thumb(&path);
                    if tx.send(ThumbResult { path, result }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        ThumbLoader {
            req_tx,
            res_rx,
            pending: HashSet::new(),
            cache: HashMap::new(),
            lru: VecDeque::new(),
            cache_bytes: 0,
            max_bytes: MAX_CACHE_BYTES,
        }
    }

    pub fn request(&mut self, path: &Path) {
        if self.cache.contains_key(path) || !self.pending.insert(path.to_path_buf()) {
            return;
        }
        if self.req_tx.send(path.to_path_buf()).is_err() {
            self.pending.remove(path);
        }
    }

    pub fn get(&mut self, path: &Path) -> Option<Arc<Thumb>> {
        if !self.cache.contains_key(path) {
            return None;
        }
        self.touch(path);
        self.cache.get(path).cloned()
    }

    /// Drop a path from the cache and bookkeeping (e.g. after the file was
    /// deleted). A decode already in flight may still re-enter the cache and
    /// will age out through normal LRU eviction.
    pub fn remove(&mut self, path: &Path) {
        if let Some(thumb) = self.cache.remove(path) {
            self.cache_bytes -= thumb.byte_len;
        }
        if let Some(pos) = self.lru.iter().position(|p| p == path) {
            self.lru.remove(pos);
        }
        self.pending.remove(path);
    }

    pub fn poll(&mut self) -> PollOutcome {
        let mut loaded = Vec::new();
        while let Ok(res) = self.res_rx.try_recv() {
            self.pending.remove(&res.path);
            match res.result {
                Ok(thumb) => {
                    self.cache_bytes += thumb.byte_len;
                    self.cache.insert(res.path.clone(), Arc::new(thumb));
                    self.touch(&res.path);
                    loaded.push(res.path);
                }
                Err(e) => {
                    log::warn!("thumbnail decode failed: {e}");
                }
            }
        }
        PollOutcome {
            loaded,
            evicted: self.evict(),
        }
    }

    fn touch(&mut self, path: &Path) {
        if let Some(pos) = self.lru.iter().position(|p| p == path) {
            self.lru.remove(pos);
        }
        self.lru.push_back(path.to_path_buf());
    }

    fn evict(&mut self) -> Vec<PathBuf> {
        let mut evicted = Vec::new();
        while self.cache_bytes > self.max_bytes {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(thumb) = self.cache.remove(&oldest) {
                self.cache_bytes -= thumb.byte_len;
                evicted.push(oldest);
            }
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_fits_max_side() {
        let dir = std::env::temp_dir().join(format!(
            "rvw_thumb_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.png");
        let img = image::RgbaImage::from_pixel(800, 400, image::Rgba([10, 20, 30, 255]));
        img.save(&path).unwrap();

        let thumb = decode_thumb(&path).unwrap();
        let [w, h] = thumb.color.size;
        assert_eq!((w, h), (128, 64));
        assert_eq!(thumb.byte_len, 128 * 64 * 4);

        std::fs::remove_dir_all(&dir).ok();
    }
}
