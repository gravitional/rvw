//! Application state, the eframe update loop and all input handling.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::emath::Rot2;
use eframe::egui::epaint::{Mesh, Vertex};
use eframe::egui::{
    self, Align2, Color32, FontId, Key, PointerButton, Pos2, Rect, Sense, Vec2,
};

use crate::animation::Animation;
use crate::imagelist::{ImageList, SUPPORTED_EXTS};
use crate::loader::{DecodedImage, Loader, WORKER_COUNT};
use crate::view::ViewTransform;

const PREFETCH_RADIUS: usize = 2;
const OVERLAY_VISIBLE: Duration = Duration::from_secs(3);
const OVERLAY_FADE: Duration = Duration::from_secs(1);

struct CurrentImage {
    #[allow(dead_code)] // kept alive so the cache entry stays referenced
    decoded: Arc<DecodedImage>,
    textures: Vec<egui::TextureHandle>,
    anim: Animation,
}

#[derive(Default)]
struct Actions {
    next: bool,
    prev: bool,
    open: bool,
    one_to_one: bool,
    fit: bool,
    rotate: bool,
    fullscreen_toggle: bool,
    escape: bool,
    fullscreen_state: bool,
    dropped: Option<PathBuf>,
    any_activity: bool,
}

pub struct RvwApp {
    list: Option<ImageList>,
    loader: Loader,
    /// Path we are waiting on the loader for, if any.
    pending_path: Option<PathBuf>,
    current: Option<CurrentImage>,
    current_name: String,
    error: Option<String>,
    view: ViewTransform,
    last_activity: Instant,
    last_tick: Instant,
}

impl RvwApp {
    pub fn new(cc: &eframe::CreationContext, initial: Option<PathBuf>) -> Self {
        let mut app = RvwApp {
            list: None,
            loader: Loader::new(WORKER_COUNT, cc.egui_ctx.clone()),
            pending_path: None,
            current: None,
            current_name: String::new(),
            error: None,
            view: ViewTransform::new(),
            last_activity: Instant::now(),
            last_tick: Instant::now(),
        };
        if let Some(path) = initial {
            app.open_path(&cc.egui_ctx, path);
        }
        app
    }

    fn open_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        match ImageList::open(&path) {
            Some(list) => {
                self.list = Some(list);
                self.load_current(ctx);
            }
            None => {
                self.error = Some(format!("无法打开图片: {}", path.display()));
            }
        }
    }

    /// Start showing `list.current()`: instant from cache, else background.
    fn load_current(&mut self, ctx: &egui::Context) {
        let Some(list) = &self.list else { return };
        let Some(path) = list.current().cloned() else { return };
        self.current = None;
        self.pending_path = None;
        self.error = None;
        self.view.reset();
        self.current_name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{} - rvw",
            self.current_name
        )));
        if let Some(img) = self.loader.get(&path) {
            self.set_current(ctx, img);
        } else {
            self.loader.request(&path);
            self.pending_path = Some(path);
        }
        self.prefetch_neighbors();
    }

    fn prefetch_neighbors(&mut self) {
        let Some(list) = &self.list else { return };
        for p in list.neighbors(PREFETCH_RADIUS) {
            self.loader.request(&p);
        }
    }

    fn set_current(&mut self, ctx: &egui::Context, img: Arc<DecodedImage>) {
        let textures = img
            .frames
            .iter()
            .enumerate()
            .map(|(i, f)| {
                ctx.load_texture(
                    format!("frame{i}"),
                    f.color.clone(),
                    egui::TextureOptions::LINEAR,
                )
            })
            .collect();
        let anim = Animation::new(img.frames.iter().map(|f| f.delay).collect());
        self.current = Some(CurrentImage {
            decoded: img,
            textures,
            anim,
        });
        self.pending_path = None;
        self.last_tick = Instant::now();
    }

    fn handle_input(&mut self, ctx: &egui::Context, now: Instant) {
        let a = ctx.input(|i| {
            let mut a = Actions {
                fullscreen_state: i.viewport().fullscreen.unwrap_or(false),
                dropped: i.raw.dropped_files.iter().find_map(|f| f.path.clone()),
                any_activity: !i.raw.events.is_empty(),
                ..Default::default()
            };
            if i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::PageDown) || i.key_pressed(Key::Space) {
                a.next = true;
            }
            if i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::PageUp) || i.key_pressed(Key::Backspace) {
                a.prev = true;
            }
            if i.modifiers.ctrl && i.key_pressed(Key::O) {
                a.open = true;
            }
            if i.key_pressed(Key::Num1) {
                a.one_to_one = true;
            }
            if i.key_pressed(Key::Num0) {
                a.fit = true;
            }
            if i.key_pressed(Key::R) {
                a.rotate = true;
            }
            if i.key_pressed(Key::F11) {
                a.fullscreen_toggle = true;
            }
            if i.key_pressed(Key::Escape) {
                a.escape = true;
            }
            a
        });

        if a.any_activity {
            self.last_activity = now;
        }
        if a.fullscreen_toggle {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!a.fullscreen_state));
        }
        if a.escape {
            if a.fullscreen_state {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if a.next {
            if let Some(list) = &mut self.list {
                list.next();
            }
            if self.list.is_some() {
                self.load_current(ctx);
            }
        }
        if a.prev {
            if let Some(list) = &mut self.list {
                list.prev();
            }
            if self.list.is_some() {
                self.load_current(ctx);
            }
        }
        if a.one_to_one {
            self.view.set_one_to_one();
        }
        if a.fit {
            self.view.set_fit();
        }
        if a.rotate {
            self.view.rotate_cw();
        }
        if let Some(path) = a.dropped {
            self.open_path(ctx, path);
        }
        if a.open {
            let file = rfd::FileDialog::new()
                .add_filter("Images", SUPPORTED_EXTS)
                .pick_file();
            if let Some(path) = file {
                self.open_path(ctx, path);
            }
        }
    }

    fn draw_image_area(&mut self, ui: &mut egui::Ui, now: Instant) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter();

        let tex_and_size = self.current.as_ref().and_then(|c| {
            c.textures
                .get(c.anim.current_index())
                .map(|t| (t.id(), Vec2::new(c.decoded.width as f32, c.decoded.height as f32)))
        });

        let Some((tex_id, img_size)) = tex_and_size else {
            // Start / loading / error screen.
            let (text, color) = if let Some(err) = &self.error {
                (err.clone(), Color32::from_rgb(255, 120, 120))
            } else if self.pending_path.is_some() {
                ("加载中…".to_string(), Color32::GRAY)
            } else {
                (
                    "拖入图片到窗口，或按 Ctrl+O 打开".to_string(),
                    Color32::GRAY,
                )
            };
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(20.0),
                color,
            );
            return;
        };

        // Pointer interactions with the image area.
        if response.double_clicked() {
            self.view.toggle_fit_100();
        }
        if response.dragged_by(PointerButton::Primary) {
            self.view.pan_by(response.drag_delta());
        }
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            if let Some(pointer) = ui.input(|i| i.pointer.latest_pos()) {
                if rect.contains(pointer) {
                    // A standard wheel notch is 120 units -> ~1.27x zoom.
                    let factor = 1.002f32.powf(scroll);
                    self.view
                        .zoom_at(rect.center(), pointer, factor, img_size, rect.size());
                }
            }
        }

        let zoom = self.view.effective_zoom(img_size, rect.size());
        let target = self.view.image_rect(img_size, rect);

        // Rotated textured quad. Positive angles are clockwise in egui's
        // y-down screen space.
        let rot = Rot2::from_angle(self.view.angle());
        let center = target.center();
        let half = target.size() / 2.0;
        let corners = [
            Vec2::new(-half.x, -half.y),
            Vec2::new(half.x, -half.y),
            Vec2::new(half.x, half.y),
            Vec2::new(-half.x, half.y),
        ];
        let uvs = [
            Pos2::new(0.0, 0.0),
            Pos2::new(1.0, 0.0),
            Pos2::new(1.0, 1.0),
            Pos2::new(0.0, 1.0),
        ];
        let mut mesh = Mesh::with_texture(tex_id);
        for i in 0..4 {
            mesh.vertices.push(Vertex {
                pos: center + rot * corners[i],
                uv: uvs[i],
                color: Color32::WHITE,
            });
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));

        self.draw_overlay(painter, rect, zoom, now);
    }

    /// Bottom status bar that fades out after a few idle seconds.
    fn draw_overlay(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        zoom: f32,
        now: Instant,
    ) {
        let elapsed = now.duration_since(self.last_activity);
        let total = OVERLAY_VISIBLE + OVERLAY_FADE;
        if elapsed >= total {
            return;
        }
        painter.ctx().request_repaint_after(Duration::from_millis(100));
        let alpha = if elapsed <= OVERLAY_VISIBLE {
            1.0
        } else {
            1.0 - (elapsed - OVERLAY_VISIBLE).as_secs_f32() / OVERLAY_FADE.as_secs_f32()
        }
        .clamp(0.0, 1.0);

        let Some(list) = &self.list else { return };
        let (pos, len) = (list.index + 1, list.len());
        let (w, h) = self
            .current
            .as_ref()
            .map(|c| (c.decoded.width, c.decoded.height))
            .unwrap_or((0, 0));
        let text = format!(
            "{}    {}/{}    {}×{}    {:.0}%",
            self.current_name,
            pos,
            len,
            w,
            h,
            zoom * 100.0
        );

        let bar_h = 26.0;
        let bar = Rect::from_min_max(
            Pos2::new(rect.left(), rect.bottom() - bar_h),
            rect.right_bottom(),
        );
        let a = |base: u8| (base as f32 * alpha) as u8;
        painter.rect_filled(bar, 0.0, Color32::from_black_alpha(a(180)));
        painter.text(
            bar.left_center() + egui::vec2(8.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(14.0),
            Color32::from_white_alpha(a(255)),
        );
    }
}

impl eframe::App for RvwApp {
    /// Non-painting work: loader results, input, animation clock.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick);
        self.last_tick = now;

        // Receive background decode results.
        let loaded = self.loader.poll();
        if !loaded.is_empty() {
            self.prefetch_neighbors();
        }
        if let Some(path) = self.pending_path.clone() {
            if let Some(img) = self.loader.get(&path) {
                self.set_current(ctx, img);
            } else if let Some(err) = self.loader.get_error(&path) {
                if !self.loader.is_pending(&path) {
                    self.error = Some(err);
                    self.pending_path = None;
                }
            }
        }

        self.handle_input(ctx, now);

        // Advance animations; schedule the next frame precisely.
        if let Some(cur) = &mut self.current {
            if cur.anim.is_animated() {
                cur.anim.tick(dt);
                ctx.request_repaint_after(cur.anim.time_to_next().max(Duration::from_millis(1)));
            }
        }
    }

    /// Painting only (the eframe 0.35 split): the given root `Ui` has no
    /// margin or background, so we fill it black ourselves.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, Color32::BLACK);
        self.draw_image_area(ui, Instant::now());
    }
}
