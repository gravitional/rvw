//! Background image decoding.
//!
//! A small pool of worker threads decodes files off the UI thread; requests
//! and results travel over `std::sync::mpsc` channels so the egui update
//! loop never blocks on I/O or decoding. Decoded images are kept in an
//! LRU cache bounded by total decoded bytes (~512 MB), and the app asks the
//! loader to prefetch neighbours of the current image ahead of navigation.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use egui::ColorImage;
use image::AnimationDecoder;

pub const MAX_CACHE_BYTES: usize = 512 * 1024 * 1024;
pub const WORKER_COUNT: usize = 2;

/// One decoded animation frame (still images have exactly one).
pub struct DecodedFrame {
    pub color: ColorImage,
    pub delay: Duration,
}

/// A fully decoded image: RGBA pixels plus per-frame delays.
pub struct DecodedImage {
    pub frames: Vec<DecodedFrame>,
    pub width: u32,
    pub height: u32,
    /// Approximate memory footprint, used for cache eviction.
    pub byte_len: usize,
}

pub struct LoadResult {
    pub path: PathBuf,
    pub result: Result<DecodedImage, String>,
}

/// Decode `path` into RGBA frames. GIF and animated WebP are decoded
/// frame-by-frame; everything else yields a single static frame.
pub fn decode_file(path: &Path) -> Result<DecodedImage, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "gif" => {
            let file = open_file(path)?;
            let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(file))
                .map_err(|e| format!("{path:?}: {e}"))?;
            collect_frames(decoder.into_frames())
        }
        "webp" => {
            let file = open_file(path)?;
            let decoder = image::codecs::webp::WebPDecoder::new(BufReader::new(file))
                .map_err(|e| format!("{path:?}: {e}"))?;
            if decoder.has_animation() {
                collect_frames(decoder.into_frames())
            } else {
                decode_static(path)
            }
        }
        _ => decode_static(path),
    }
}

fn open_file(path: &Path) -> Result<std::fs::File, String> {
    std::fs::File::open(path).map_err(|e| format!("{path:?}: {e}"))
}

fn decode_static(path: &Path) -> Result<DecodedImage, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("{path:?}: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("{path:?}: {e}"))?
        .decode()
        .map_err(|e| format!("{path:?}: {e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(DecodedImage {
        frames: vec![DecodedFrame {
            color: ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()),
            delay: Duration::ZERO,
        }],
        width: w,
        height: h,
        byte_len: (w as usize) * (h as usize) * 4,
    })
}

/// Collect animation frames, normalizing every frame onto a common canvas.
/// GIF frames may cover only a sub-rectangle of the logical screen, so they
/// are composited onto a transparent canvas at their (left, top) offset.
fn collect_frames(raw: image::Frames) -> Result<DecodedImage, String> {
    struct Part {
        buf: image::RgbaImage,
        left: u32,
        top: u32,
        delay: Duration,
    }

    let mut parts: Vec<Part> = Vec::new();
    let mut canvas_w = 0u32;
    let mut canvas_h = 0u32;
    for f in raw.into_iter() {
        let f = f.map_err(|e| format!("decode frame: {e}"))?;
        let (n, d) = f.delay().numer_denom_ms();
        let delay = if d == 0 {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(f64::from(n) / f64::from(d) / 1000.0)
        };
        let (left, top) = (f.left(), f.top());
        let buf = f.into_buffer();
        canvas_w = canvas_w.max(left + buf.width());
        canvas_h = canvas_h.max(top + buf.height());
        parts.push(Part {
            buf,
            left,
            top,
            delay,
        });
    }
    if parts.is_empty() {
        return Err("animation has no frames".to_string());
    }

    let mut frames = Vec::with_capacity(parts.len());
    for p in parts {
        let color = if p.buf.width() == canvas_w && p.buf.height() == canvas_h {
            ColorImage::from_rgba_unmultiplied(
                [canvas_w as usize, canvas_h as usize],
                p.buf.as_raw(),
            )
        } else {
            let mut canvas =
                image::RgbaImage::from_pixel(canvas_w, canvas_h, image::Rgba([0, 0, 0, 0]));
            image::imageops::overlay(&mut canvas, &p.buf, i64::from(p.left), i64::from(p.top));
            ColorImage::from_rgba_unmultiplied(
                [canvas_w as usize, canvas_h as usize],
                canvas.as_raw(),
            )
        };
        frames.push(DecodedFrame {
            color,
            delay: p.delay,
        });
    }

    Ok(DecodedImage {
        byte_len: (canvas_w as usize) * (canvas_h as usize) * 4 * frames.len(),
        width: canvas_w,
        height: canvas_h,
        frames,
    })
}

/// Owns the worker threads, the channels, the pending set and the LRU cache.
pub struct Loader {
    req_tx: Sender<PathBuf>,
    res_rx: Receiver<LoadResult>,
    pending: HashSet<PathBuf>,
    cache: HashMap<PathBuf, Arc<DecodedImage>>,
    /// Usage order; back = most recently used.
    lru: VecDeque<PathBuf>,
    cache_bytes: usize,
    pub max_bytes: usize,
    errors: HashMap<PathBuf, String>,
}

impl Loader {
    /// Spawn `workers` decoder threads. `ctx` is only used to wake the UI
    /// when a decode finishes.
    pub fn new(workers: usize, ctx: egui::Context) -> Self {
        let (req_tx, req_rx) = channel::<PathBuf>();
        let (res_tx, res_rx) = channel::<LoadResult>();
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
                            Err(_) => break, // requester dropped
                        },
                        Err(_) => break,
                    };
                    let result = decode_file(&path);
                    if tx.send(LoadResult { path, result }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Loader {
            req_tx,
            res_rx,
            pending: HashSet::new(),
            cache: HashMap::new(),
            lru: VecDeque::new(),
            cache_bytes: 0,
            max_bytes: MAX_CACHE_BYTES,
            errors: HashMap::new(),
        }
    }

    /// Queue `path` for background decoding (no-op if cached or in flight).
    pub fn request(&mut self, path: &Path) {
        if self.cache.contains_key(path) || !self.pending.insert(path.to_path_buf()) {
            return;
        }
        if self.req_tx.send(path.to_path_buf()).is_err() {
            self.pending.remove(path);
        }
    }

    /// Look up a decoded image, marking it most-recently-used.
    pub fn get(&mut self, path: &Path) -> Option<Arc<DecodedImage>> {
        if !self.cache.contains_key(path) {
            return None;
        }
        self.touch(path);
        self.cache.get(path).cloned()
    }

    pub fn get_error(&self, path: &Path) -> Option<String> {
        self.errors.get(path).cloned()
    }

    pub fn is_pending(&self, path: &Path) -> bool {
        self.pending.contains(path)
    }

    /// Drop a path from the cache and bookkeeping (e.g. after the file was
    /// deleted). A decode already in flight may still complete and re-enter
    /// the cache; it ages out through normal LRU eviction.
    pub fn remove(&mut self, path: &Path) {
        if let Some(img) = self.cache.remove(path) {
            self.cache_bytes -= img.byte_len;
        }
        if let Some(pos) = self.lru.iter().position(|p| p == path) {
            self.lru.remove(pos);
        }
        self.pending.remove(path);
        self.errors.remove(path);
    }

    /// Drain finished decodes into the cache; returns the paths that arrived.
    pub fn poll(&mut self) -> Vec<PathBuf> {
        let mut done = Vec::new();
        while let Ok(res) = self.res_rx.try_recv() {
            self.pending.remove(&res.path);
            match res.result {
                Ok(img) => {
                    self.cache_bytes += img.byte_len;
                    self.cache.insert(res.path.clone(), Arc::new(img));
                    self.touch(&res.path);
                    self.errors.remove(&res.path);
                    done.push(res.path);
                }
                Err(e) => {
                    log::warn!("decode failed: {e}");
                    self.errors.insert(res.path, e);
                }
            }
        }
        self.evict();
        done
    }

    fn touch(&mut self, path: &Path) {
        if let Some(pos) = self.lru.iter().position(|p| p == path) {
            self.lru.remove(pos);
        }
        self.lru.push_back(path.to_path_buf());
    }

    /// Drop least-recently-used entries until the byte budget is met.
    fn evict(&mut self) {
        while self.cache_bytes > self.max_bytes {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(img) = self.cache.remove(&oldest) {
                self.cache_bytes -= img.byte_len;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rvw_test_{}_{}_{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decodes_generated_png() {
        let dir = temp_dir("png");
        let path = dir.join("test.png");
        let img =
            image::RgbaImage::from_fn(16, 12, |x, y| image::Rgba([x as u8, y as u8, 128, 255]));
        img.save(&path).unwrap();

        let decoded = decode_file(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (16, 12));
        assert_eq!(decoded.frames.len(), 1);
        assert_eq!(decoded.byte_len, 16 * 12 * 4);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn decodes_generated_animated_gif() {
        let dir = temp_dir("gif");
        let path = dir.join("anim.gif");
        {
            let file = std::fs::File::create(&path).unwrap();
            let mut enc = image::codecs::gif::GifEncoder::new(file);
            enc.set_repeat(image::codecs::gif::Repeat::Infinite)
                .unwrap();
            for i in 0..3u8 {
                let frame_img =
                    image::RgbaImage::from_pixel(8, 8, image::Rgba([i * 80, 0, 255 - i * 80, 255]));
                let frame = image::Frame::from_parts(
                    frame_img,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(50, 1),
                );
                enc.encode_frame(frame).unwrap();
            }
        }

        let decoded = decode_file(&path).unwrap();
        assert_eq!((decoded.width, decoded.height), (8, 8));
        assert_eq!(decoded.frames.len(), 3);
        for f in &decoded.frames {
            assert!(f.delay >= Duration::from_millis(40));
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn decode_error_is_reported() {
        assert!(decode_file(Path::new("does/not/exist.png")).is_err());
    }
}
