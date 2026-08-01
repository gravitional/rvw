//! View transform: fit-to-window / 100% / free zoom, cursor-centred wheel
//! zoom, drag panning and 90° rotation. Purely a drawing transform — the
//! decoded pixels are never resampled or re-decoded.

use egui::{Pos2, Rect, Vec2};

pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 64.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ZoomMode {
    /// Fit the whole image inside the window (recomputed on resize).
    Fit,
    /// 1 image pixel = 1 screen point.
    OneToOne,
    /// User-controlled zoom via the wheel.
    Free,
}

pub struct ViewTransform {
    /// Zoom factor relative to raw image pixels. Meaningless while
    /// `mode == Fit` (recomputed every frame from the window size).
    pub zoom: f32,
    /// Screen-space offset of the image centre from the area centre.
    pub pan: Vec2,
    pub mode: ZoomMode,
    /// Clockwise quarter-turns, 0..=3.
    pub rotation: u8,
}

impl Default for ViewTransform {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            mode: ZoomMode::Fit,
            rotation: 0,
        }
    }
}

impl ViewTransform {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Image dimensions as displayed after rotation.
    pub fn rotated_dims(&self, w: f32, h: f32) -> Vec2 {
        if self.rotation % 2 == 1 {
            Vec2::new(h, w)
        } else {
            Vec2::new(w, h)
        }
    }

    pub fn fit_zoom(&self, img: Vec2, avail: Vec2) -> f32 {
        let d = self.rotated_dims(img.x, img.y);
        if d.x <= 0.0 || d.y <= 0.0 || avail.x <= 0.0 || avail.y <= 0.0 {
            return 1.0;
        }
        (avail.x / d.x).min(avail.y / d.y).clamp(MIN_ZOOM, MAX_ZOOM)
    }

    /// The zoom to draw with this frame; recomputes `Fit` from the current
    /// window size so resizing just works.
    pub fn effective_zoom(&mut self, img: Vec2, avail: Vec2) -> f32 {
        if self.mode == ZoomMode::Fit {
            self.zoom = self.fit_zoom(img, avail);
        }
        self.zoom
    }

    /// Multiply the zoom by `factor`, keeping the image point under
    /// `pointer` stationary. `center` is the centre of the drawing area.
    pub fn zoom_at(&mut self, center: Pos2, pointer: Pos2, factor: f32, img: Vec2, avail: Vec2) {
        let old = self.effective_zoom(img, avail);
        let new = (old * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if (new - old).abs() < f32::EPSILON {
            return;
        }
        // screen = center + pan + img_point * zoom  =>  keep pointer fixed:
        let rel = pointer - center - self.pan;
        self.pan = pointer - center - rel * (new / old);
        self.zoom = new;
        self.mode = ZoomMode::Free;
    }

    /// 100% view at an explicit zoom — `1.0` for logical pixels, or
    /// `1.0 / pixels_per_point` for physical (device-pixel) 1:1 on HiDPI.
    pub fn set_one_to_one_at(&mut self, zoom: f32) {
        self.zoom = zoom;
        self.pan = Vec2::ZERO;
        self.mode = ZoomMode::OneToOne;
    }

    pub fn set_fit(&mut self) {
        self.mode = ZoomMode::Fit;
        self.pan = Vec2::ZERO;
    }

    pub fn toggle_fit_100(&mut self, one_to_one_zoom: f32) {
        match self.mode {
            ZoomMode::Fit => self.set_one_to_one_at(one_to_one_zoom),
            _ => self.set_fit(),
        }
    }

    /// Drag panning; disabled while fitting (the image is always centred).
    pub fn pan_by(&mut self, delta: Vec2) {
        if self.mode != ZoomMode::Fit {
            self.pan += delta;
        }
    }

    pub fn rotate_cw(&mut self) {
        self.rotation = (self.rotation + 1) % 4;
    }

    pub fn rotate_ccw(&mut self) {
        self.rotation = (self.rotation + 3) % 4;
    }

    /// Screen rect of the unrotated image; the mesh applies the rotation
    /// around this rect's centre.
    pub fn image_rect(&self, img: Vec2, avail: Rect) -> Rect {
        Rect::from_center_size(avail.center() + self.pan, img * self.zoom)
    }

    /// Rotation angle; egui screen coordinates are y-down, so positive
    /// angles are already clockwise.
    pub fn angle(&self) -> f32 {
        self.rotation as f32 * std::f32::consts::FRAC_PI_2
    }
}
