//! Application state, the eframe logic/ui split and all input handling.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::emath::Rot2;
use eframe::egui::epaint::{Mesh, Vertex};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Key, PointerButton, Pos2, Rect, Sense, Vec2,
};

use crate::animation::Animation;
use crate::exif;
use crate::imagelist::{ImageList, SUPPORTED_EXTS};
use crate::loader::{DecodedImage, Loader, WORKER_COUNT};
use crate::settings::Settings;
use crate::slideshow::{PlayOrder, Slideshow, seed};
use crate::thumbs::{ThumbLoader, WORKER_COUNT as THUMB_WORKERS};
use crate::view::{ViewTransform, ZoomMode};

const PREFETCH_RADIUS: usize = 3;
const OVERLAY_VISIBLE: Duration = Duration::from_secs(3);
const OVERLAY_FADE: Duration = Duration::from_secs(1);
/// Keyboard zoom step, matching one wheel notch (~1.27x).
const ZOOM_STEP: f32 = 1.25;
const THUMB_CELL: f32 = 132.0;
const THUMB_BAR_H: f32 = 148.0;
const EXIF_PANEL_W: f32 = 240.0;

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
    rotate_ccw: bool,
    zoom_in: bool,
    zoom_out: bool,
    fullscreen_toggle: bool,
    escape: bool,
    toggle_thumbs: bool,
    toggle_exif: bool,
    toggle_slideshow: bool,
    toggle_shuffle: bool,
    slide_faster: bool,
    slide_slower: bool,
    toggle_help: bool,
    copy: bool,
    delete: bool,
    confirm: bool,
    toggle_physical: bool,
    fullscreen_state: bool,
    dropped: Option<PathBuf>,
    any_activity: bool,
}

pub struct RvwApp {
    list: Option<ImageList>,
    loader: Loader,
    thumbs: ThumbLoader,
    thumb_textures: HashMap<PathBuf, egui::TextureHandle>,
    /// Scroll the thumbnail bar so the current cell becomes visible.
    thumb_scroll_pending: bool,
    /// Path we are waiting on the loader for, if any.
    pending_path: Option<PathBuf>,
    current: Option<CurrentImage>,
    current_path: Option<PathBuf>,
    current_name: String,
    error: Option<String>,
    view: ViewTransform,
    settings: Settings,
    slideshow: Slideshow,
    /// Shuffled playback order while random slideshow mode is on.
    play_order: Option<PlayOrder>,
    exif_rows: Vec<(String, String)>,
    show_help: bool,
    /// Delete-to-recycle-bin confirmation overlay is showing.
    confirm_delete: bool,
    /// Transient toast message (copy/delete feedback) with its start time.
    notice: Option<(String, Instant)>,
    /// Last drawn image area, for centre-zoom keyboard input.
    image_rect: Option<Rect>,
    last_activity: Instant,
    last_tick: Instant,
}

impl RvwApp {
    pub fn new(cc: &eframe::CreationContext, initial: Option<PathBuf>, settings: Settings) -> Self {
        crate::fonts::install(&cc.egui_ctx);
        let mut app = RvwApp {
            list: None,
            loader: Loader::new(WORKER_COUNT, cc.egui_ctx.clone()),
            thumbs: ThumbLoader::new(THUMB_WORKERS, cc.egui_ctx.clone()),
            thumb_textures: HashMap::new(),
            thumb_scroll_pending: false,
            pending_path: None,
            current: None,
            current_path: None,
            current_name: String::new(),
            error: None,
            view: ViewTransform::new(),
            slideshow: Slideshow::new(Duration::from_secs_f64(settings.slide_interval_secs)),
            play_order: None,
            settings,
            exif_rows: Vec::new(),
            show_help: false,
            confirm_delete: false,
            notice: None,
            image_rect: None,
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
                self.rebuild_play_order();
            }
            None => {
                self.error = Some(format!("无法打开图片: {}", path.display()));
            }
        }
    }

    /// Rebuild the shuffled playback order from the current position.
    /// Called whenever the list or current index changes for any reason
    /// other than a shuffle-mode slideshow advance.
    fn rebuild_play_order(&mut self) {
        self.play_order = if self.settings.slideshow_shuffle {
            self.list
                .as_ref()
                .and_then(|l| PlayOrder::new(l.len(), l.index, seed()))
        } else {
            None
        };
    }

    /// Start showing `list.current()`: instant from cache, else background.
    fn load_current(&mut self, ctx: &egui::Context) {
        let Some(list) = &self.list else { return };
        let Some(path) = list.current().cloned() else {
            return;
        };
        self.current = None;
        self.pending_path = None;
        self.error = None;
        self.view.reset();
        self.current_path = Some(path.clone());
        self.current_name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{} - rvw",
            self.current_name
        )));
        self.thumb_scroll_pending = true;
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
        if self.settings.show_exif {
            if let Some(path) = &self.current_path {
                self.exif_rows = exif::read_exif_rows(path, img.width, img.height);
            }
        }
        self.current = Some(CurrentImage {
            decoded: img,
            textures,
            anim,
        });
        self.pending_path = None;
        self.last_tick = Instant::now();
    }

    fn go_next(&mut self, ctx: &egui::Context) {
        if let Some(list) = &mut self.list {
            list.next();
        }
        if self.list.is_some() {
            self.load_current(ctx);
            self.rebuild_play_order();
        }
    }

    fn go_prev(&mut self, ctx: &egui::Context) {
        if let Some(list) = &mut self.list {
            list.prev();
        }
        if self.list.is_some() {
            self.load_current(ctx);
            self.rebuild_play_order();
        }
    }

    /// Slideshow advance: shuffled order when random mode is on.
    fn slide_advance(&mut self, ctx: &egui::Context) {
        let shuffled = self
            .settings
            .slideshow_shuffle
            .then(|| self.play_order.as_mut().map(|po| po.advance(seed())))
            .flatten();
        match (shuffled, &mut self.list) {
            (Some(idx), Some(list)) if idx < list.files.len() => {
                list.index = idx;
                self.load_current(ctx);
            }
            _ => self.go_next(ctx),
        }
    }

    /// Keyboard zoom around the window (image area) centre.
    fn zoom_key(&mut self, in_: bool) {
        let img = self
            .current
            .as_ref()
            .map(|c| Vec2::new(c.decoded.width as f32, c.decoded.height as f32));
        if let (Some(rect), Some(img)) = (self.image_rect, img) {
            let factor = if in_ { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
            self.view
                .zoom_at(rect.center(), rect.center(), factor, img, rect.size());
        }
    }

    fn refresh_exif(&mut self) {
        if let (Some(path), Some(cur)) = (&self.current_path, &self.current) {
            self.exif_rows = exif::read_exif_rows(path, cur.decoded.width, cur.decoded.height);
        }
    }

    /// Zoom for the 100% view: `1.0` normally, or `1 / pixels_per_point`
    /// when physical-pixel mode is on (1 image px = 1 device px on HiDPI).
    fn one_to_one_zoom(&self, ctx: &egui::Context) -> f32 {
        if self.settings.physical_pixels {
            1.0 / ctx.pixels_per_point()
        } else {
            1.0
        }
    }

    /// Copy the currently displayed frame to the system clipboard (Ctrl+C).
    fn copy_image_to_clipboard(&mut self) {
        let Some(cur) = &self.current else { return };
        let Some(frame) = cur.decoded.frames.get(cur.anim.current_index()) else {
            return;
        };
        let img = arboard::ImageData {
            width: frame.color.width(),
            height: frame.color.height(),
            bytes: std::borrow::Cow::Borrowed(frame.color.as_raw()),
        };
        let result = arboard::Clipboard::new().and_then(|mut cb| cb.set_image(img));
        let msg = match result {
            Ok(()) => "已复制到剪贴板".to_string(),
            Err(e) => format!("复制失败: {e}"),
        };
        self.notice = Some((msg, Instant::now()));
    }

    /// Move the current file to the recycle bin, drop it from every cache
    /// and show the next image (trash crate: SHFileOperation on Windows).
    fn delete_current(&mut self, ctx: &egui::Context) {
        let Some(list) = &mut self.list else { return };
        let Some(path) = list.current().cloned() else {
            return;
        };
        match trash::delete(&path) {
            Ok(()) => {
                self.loader.remove(&path);
                self.thumbs.remove(&path);
                self.thumb_textures.remove(&path);
                if let Some(list) = &mut self.list {
                    list.remove_current();
                }
                self.notice = Some((
                    format!("已删除（回收站）: {}", self.current_name),
                    Instant::now(),
                ));
                if self.list.as_ref().is_none_or(|l| l.len() == 0) {
                    self.list = None;
                    self.current = None;
                    self.current_path = None;
                    self.current_name = String::new();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title("rvw".to_string()));
                } else {
                    self.load_current(ctx);
                }
                self.rebuild_play_order();
            }
            Err(e) => {
                self.notice = Some((format!("删除失败: {e}"), Instant::now()));
            }
        }
    }

    /// Modal delete confirmation drawn on top of everything else.
    fn draw_delete_confirm(&self, ui: &mut egui::Ui, full: Rect) {
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, Color32::from_black_alpha(160));
        let panel = Rect::from_center_size(full.center(), Vec2::new(420.0, 110.0));
        painter.rect_filled(panel, 6.0, Color32::from_gray(30));
        painter.rect_stroke(
            panel,
            6.0,
            egui::Stroke::new(1.0, Color32::from_gray(80)),
            egui::StrokeKind::Outside,
        );
        painter.text(
            panel.center_top() + Vec2::new(0.0, 24.0),
            Align2::CENTER_TOP,
            format!("删除到回收站？\n{}", self.current_name),
            FontId::proportional(15.0),
            Color32::WHITE,
        );
        painter.text(
            panel.center_bottom() + Vec2::new(0.0, -18.0),
            Align2::CENTER_BOTTOM,
            "Enter 确认    Esc 取消",
            FontId::proportional(13.0),
            Color32::LIGHT_GRAY,
        );
    }

    fn handle_input(&mut self, ctx: &egui::Context, now: Instant) {
        let a = ctx.input(|i| {
            let mut a = Actions {
                fullscreen_state: i.viewport().fullscreen.unwrap_or(false),
                dropped: i.raw.dropped_files.iter().find_map(|f| f.path.clone()),
                any_activity: !i.raw.events.is_empty(),
                ..Default::default()
            };
            if i.key_pressed(Key::ArrowRight)
                || i.key_pressed(Key::PageDown)
                || i.key_pressed(Key::Space)
            {
                a.next = true;
            }
            if i.key_pressed(Key::ArrowLeft)
                || i.key_pressed(Key::PageUp)
                || i.key_pressed(Key::Backspace)
            {
                a.prev = true;
            }
            if i.modifiers.ctrl && i.key_pressed(Key::O) {
                a.open = true;
            }
            if i.modifiers.ctrl && i.key_pressed(Key::C) {
                a.copy = true;
            }
            if i.key_pressed(Key::Delete) {
                a.delete = true;
            }
            if i.key_pressed(Key::Enter) {
                a.confirm = true;
            }
            if i.key_pressed(Key::P) {
                a.toggle_physical = true;
            }
            if i.key_pressed(Key::Num1) {
                a.one_to_one = true;
            }
            if i.key_pressed(Key::Num0) {
                a.fit = true;
            }
            if i.key_pressed(Key::R) || i.key_pressed(Key::ArrowUp) {
                a.rotate = true;
            }
            if i.key_pressed(Key::ArrowDown) {
                a.rotate_ccw = true;
            }
            // egui-winit maps NumpadAdd -> Plus and NumpadSubtract -> Minus,
            // so these cover both the main row and the numpad.
            if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) {
                a.zoom_in = true;
            }
            if i.key_pressed(Key::Minus) {
                a.zoom_out = true;
            }
            if i.key_pressed(Key::T) {
                a.toggle_thumbs = true;
            }
            if i.key_pressed(Key::I) {
                a.toggle_exif = true;
            }
            if i.key_pressed(Key::S) || i.key_pressed(Key::F5) {
                a.toggle_slideshow = true;
            }
            if i.key_pressed(Key::X) {
                a.toggle_shuffle = true;
            }
            if i.key_pressed(Key::OpenBracket) {
                a.slide_faster = true;
            }
            if i.key_pressed(Key::CloseBracket) {
                a.slide_slower = true;
            }
            if i.key_pressed(Key::F1) || i.key_pressed(Key::H) {
                a.toggle_help = true;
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
        if a.toggle_help {
            self.show_help = !self.show_help;
        }
        if a.fullscreen_toggle {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!a.fullscreen_state));
        }
        if a.escape {
            if self.confirm_delete {
                self.confirm_delete = false;
            } else if self.show_help {
                self.show_help = false;
            } else if a.fullscreen_state {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if a.confirm && self.confirm_delete {
            self.confirm_delete = false;
            self.delete_current(ctx);
        }
        if a.delete && self.current.is_some() {
            self.confirm_delete = true;
        }
        if a.copy {
            self.copy_image_to_clipboard();
        }
        if a.toggle_physical {
            self.settings.physical_pixels = !self.settings.physical_pixels;
            // Re-apply immediately if we are currently at 100%.
            if self.view.mode == ZoomMode::OneToOne {
                self.view.set_one_to_one_at(self.one_to_one_zoom(ctx));
            }
            let state = if self.settings.physical_pixels {
                "物理像素 1:1 开"
            } else {
                "物理像素 1:1 关"
            };
            self.notice = Some((state.to_string(), now));
        }
        if a.next {
            self.go_next(ctx);
        }
        if a.prev {
            self.go_prev(ctx);
        }
        if a.one_to_one {
            self.view.set_one_to_one_at(self.one_to_one_zoom(ctx));
        }
        if a.fit {
            self.view.set_fit();
        }
        if a.rotate {
            self.view.rotate_cw();
        }
        if a.rotate_ccw {
            self.view.rotate_ccw();
        }
        if a.zoom_in {
            self.zoom_key(true);
        }
        if a.zoom_out {
            self.zoom_key(false);
        }
        if a.toggle_thumbs {
            self.settings.show_thumbnails = !self.settings.show_thumbnails;
            if self.settings.show_thumbnails {
                self.thumb_scroll_pending = true;
            }
        }
        if a.toggle_exif {
            self.settings.show_exif = !self.settings.show_exif;
            if self.settings.show_exif {
                self.refresh_exif();
            }
        }
        if a.toggle_slideshow {
            self.slideshow.toggle();
        }
        if a.toggle_shuffle {
            self.settings.slideshow_shuffle = !self.settings.slideshow_shuffle;
            self.rebuild_play_order();
            let state = if self.settings.slideshow_shuffle {
                "随机播放 开"
            } else {
                "随机播放 关"
            };
            self.notice = Some((state.to_string(), now));
        }
        if a.slide_faster {
            self.slideshow.adjust(-1);
        }
        if a.slide_slower {
            self.slideshow.adjust(1);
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

    fn draw_image_area(&mut self, ui: &mut egui::Ui, rect: Rect, now: Instant) {
        self.image_rect = Some(rect);
        let response = ui.interact(rect, ui.id().with("image_area"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);

        let tex_and_size = self.current.as_ref().and_then(|c| {
            c.textures.get(c.anim.current_index()).map(|t| {
                (
                    t.id(),
                    Vec2::new(c.decoded.width as f32, c.decoded.height as f32),
                )
            })
        });

        let Some((tex_id, img_size)) = tex_and_size else {
            // Start / loading / error screen.
            let (text, color) = if let Some(err) = &self.error {
                (err.clone(), Color32::from_rgb(255, 120, 120))
            } else if self.pending_path.is_some() {
                ("加载中…".to_string(), Color32::GRAY)
            } else {
                (
                    "拖入图片到窗口，或按 Ctrl+O 打开\n按 F1 查看快捷键".to_string(),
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
            let z = self.one_to_one_zoom(ui.ctx());
            self.view.toggle_fit_100(z);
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

        self.draw_overlay(&painter, rect, zoom, now);
    }

    /// Bottom status bar that fades out after a few idle seconds, plus the
    /// transient toast (copy/delete feedback) which ignores the idle fade.
    fn draw_overlay(&mut self, painter: &egui::Painter, rect: Rect, zoom: f32, now: Instant) {
        // Toast at the top; lives for 2 s regardless of user activity.
        if let Some((msg, t)) = &self.notice {
            if now.duration_since(*t) >= Duration::from_secs(2) {
                self.notice = None;
            } else {
                painter
                    .ctx()
                    .request_repaint_after(Duration::from_millis(200));
                let pos = rect.center_top() + Vec2::new(0.0, 16.0);
                painter.text(
                    pos + Vec2::new(1.0, 1.0),
                    Align2::CENTER_TOP,
                    msg,
                    FontId::proportional(15.0),
                    Color32::BLACK,
                );
                painter.text(
                    pos,
                    Align2::CENTER_TOP,
                    msg,
                    FontId::proportional(15.0),
                    Color32::WHITE,
                );
            }
        }

        let elapsed = now.duration_since(self.last_activity);
        let total = OVERLAY_VISIBLE + OVERLAY_FADE;
        // While a slideshow is running the status stays visible.
        if elapsed >= total && !self.slideshow.active {
            return;
        }
        painter
            .ctx()
            .request_repaint_after(Duration::from_millis(100));
        let alpha = if elapsed <= OVERLAY_VISIBLE || self.slideshow.active {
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
        let mut text = format!(
            "{}    {}/{}    {}×{}    {:.0}%",
            self.current_name,
            pos,
            len,
            w,
            h,
            zoom * 100.0
        );
        if self.slideshow.active {
            text.push_str(&format!(
                "    ▶ 幻灯片 {:.1}s{}",
                self.slideshow.interval().as_secs_f64(),
                if self.settings.slideshow_shuffle {
                    " 随机"
                } else {
                    ""
                }
            ));
        }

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

    /// Bottom thumbnail strip: lazy-loaded, click to jump, auto-scrolls.
    fn draw_thumb_bar(&mut self, ui: &mut egui::Ui, bar: Rect) {
        ui.painter_at(bar)
            .rect_filled(bar, 0.0, Color32::from_gray(16));

        let Some(list) = &self.list else { return };
        let files = &list.files;
        let current = list.index;
        let thumbs = &mut self.thumbs;
        let textures = &mut self.thumb_textures;
        let mut scroll_pending = self.thumb_scroll_pending;
        let mut clicked: Option<usize> = None;

        let mut builder = egui::UiBuilder::new().max_rect(bar);
        builder.layout = Some(egui::Layout::left_to_right(Align::Center));
        ui.scope_builder(builder, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("thumb_bar")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.horizontal(|ui| {
                        for (i, path) in files.iter().enumerate() {
                            let (cell, resp) =
                                ui.allocate_exact_size(Vec2::splat(THUMB_CELL), Sense::click());
                            if resp.clicked() {
                                clicked = Some(i);
                            }
                            if i == current && scroll_pending {
                                resp.scroll_to_me(Some(Align::Center));
                                scroll_pending = false;
                            }
                            if !ui.is_rect_visible(cell) {
                                continue;
                            }
                            thumbs.request(path);
                            let painter = ui.painter();
                            if let Some(tex) = textures.get(path) {
                                // Centre the aspect-preserving thumb in the cell.
                                let size = tex.size_vec2();
                                let scale = (128.0 / size.x).min(128.0 / size.y);
                                let dest = Rect::from_center_size(cell.center(), size * scale);
                                painter.image(
                                    tex.id(),
                                    dest,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                painter.rect_filled(cell.shrink(4.0), 2.0, Color32::from_gray(40));
                            }
                            if i == current {
                                painter.rect_stroke(
                                    cell.shrink(1.0),
                                    2.0,
                                    egui::Stroke::new(2.0, Color32::from_rgb(100, 160, 255)),
                                    egui::StrokeKind::Outside,
                                );
                            }
                        }
                    });
                });
        });

        self.thumb_scroll_pending = scroll_pending;
        if let Some(i) = clicked {
            if let Some(list) = &mut self.list {
                if i < list.files.len() {
                    list.index = i;
                }
            }
            self.load_current(ui.ctx());
            self.rebuild_play_order();
        }
    }

    /// Right-side EXIF panel.
    fn draw_exif_panel(&self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(20));
        let x = rect.left() + 12.0;
        let mut y = rect.top() + 12.0;
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_TOP,
            "EXIF",
            FontId::proportional(15.0),
            Color32::WHITE,
        );
        y += 30.0;
        for (label, value) in &self.exif_rows {
            painter.text(
                Pos2::new(x, y),
                Align2::LEFT_TOP,
                label,
                FontId::proportional(13.0),
                Color32::GRAY,
            );
            painter.text(
                Pos2::new(x + 72.0, y),
                Align2::LEFT_TOP,
                value,
                FontId::proportional(13.0),
                Color32::LIGHT_GRAY,
            );
            y += 22.0;
        }
    }

    /// Centred keyboard-shortcut help overlay (F1 / H).
    fn draw_help(&self, ui: &mut egui::Ui, full: Rect) {
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, Color32::from_black_alpha(160));

        const LINES: &[&str] = &[
            "← / → / PgUp / PgDn / Space / Backspace    上一张 / 下一张",
            "滚轮 / = / -                              缩放（滚轮以光标为中心）",
            "双击 / 0 / 1                              fit ↔ 100%",
            "P                                         物理像素 1:1 开关（HiDPI）",
            "左键拖拽                                  平移",
            "R / ↑                                     顺时针旋转 90°",
            "↓                                         逆时针旋转 90°",
            "Ctrl+C                                    复制图片到剪贴板",
            "Delete                                    删除到回收站",
            "T                                         缩略图栏",
            "I                                         EXIF 面板",
            "S / F5                                    幻灯片 开始/停止",
            "X                                         幻灯片随机播放 开/关",
            "[ / ]                                     幻灯片间隔 -/+",
            "Ctrl+O                                    打开图片",
            "F11                                       全屏",
            "F1 / H                                    帮助",
            "Esc                                       退出全屏 / 退出",
        ];
        let line_h = 24.0;
        let width = 560.0;
        let height = 60.0 + LINES.len() as f32 * line_h;
        let panel = Rect::from_center_size(full.center(), Vec2::new(width, height));
        painter.rect_filled(panel, 6.0, Color32::from_gray(30));
        painter.rect_stroke(
            panel,
            6.0,
            egui::Stroke::new(1.0, Color32::from_gray(80)),
            egui::StrokeKind::Outside,
        );
        let mut y = panel.top() + 16.0;
        painter.text(
            Pos2::new(panel.left() + 20.0, y),
            Align2::LEFT_TOP,
            "快捷键",
            FontId::proportional(17.0),
            Color32::WHITE,
        );
        y += 36.0;
        for line in LINES {
            painter.text(
                Pos2::new(panel.left() + 20.0, y),
                Align2::LEFT_TOP,
                line,
                FontId::monospace(13.0),
                Color32::LIGHT_GRAY,
            );
            y += line_h;
        }
    }
}

impl eframe::App for RvwApp {
    /// Non-painting work: loader results, input, slideshow/animation clocks.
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

        // Receive thumbnails; upload/drop the matching GPU textures.
        let outcome = self.thumbs.poll();
        for path in outcome.loaded {
            if let Some(thumb) = self.thumbs.get(&path) {
                let tex = ctx.load_texture(
                    format!("thumb:{}", path.display()),
                    thumb.color.clone(),
                    egui::TextureOptions::LINEAR,
                );
                self.thumb_textures.insert(path, tex);
            }
        }
        for path in outcome.evicted {
            self.thumb_textures.remove(&path);
        }

        self.handle_input(ctx, now);

        // Slideshow clock.
        if self.slideshow.active {
            if self.slideshow.tick(dt) {
                self.slide_advance(ctx);
            }
            ctx.request_repaint_after(self.slideshow.time_to_next().max(Duration::from_millis(16)));
        }

        // Advance animations; schedule the next frame precisely.
        if let Some(cur) = &mut self.current {
            if cur.anim.is_animated() {
                cur.anim.tick(dt);
                ctx.request_repaint_after(cur.anim.time_to_next().max(Duration::from_millis(1)));
            }
        }

        // Track the window size for persistence (skip fullscreen).
        let (size, fullscreen) = ctx.input(|i| {
            (
                i.viewport().inner_rect.map(|r| r.size()),
                i.viewport().fullscreen.unwrap_or(false),
            )
        });
        if let Some(size) = size {
            if !fullscreen && size.x > 0.0 && size.y > 0.0 {
                self.settings.window_size = Some((size.x, size.y));
            }
        }
        self.settings.slide_interval_secs = self.slideshow.interval().as_secs_f64();
    }

    /// Painting only (the eframe 0.35 split): manual layout of the image
    /// area, thumbnail bar and EXIF panel inside the root `Ui`.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, Color32::BLACK);

        let mut content = full;
        if self.settings.show_thumbnails && self.list.is_some() {
            let bar = Rect::from_min_max(
                Pos2::new(full.left(), full.bottom() - THUMB_BAR_H),
                full.right_bottom(),
            );
            content = Rect::from_min_max(full.min, Pos2::new(full.right(), bar.top()));
            self.draw_thumb_bar(ui, bar);
        }
        if self.settings.show_exif && self.current.is_some() {
            let panel = Rect::from_min_max(
                Pos2::new(full.right() - EXIF_PANEL_W, content.top()),
                Pos2::new(full.right(), content.bottom()),
            );
            content = Rect::from_min_max(content.min, Pos2::new(panel.left(), content.bottom()));
            self.draw_exif_panel(ui, panel);
        }

        self.draw_image_area(ui, content, Instant::now());

        if self.show_help {
            self.draw_help(ui, full);
        }
        if self.confirm_delete {
            self.draw_delete_confirm(ui, full);
        }
    }

    /// Persist settings on shutdown (wgpu backend: no-GL `on_exit`).
    fn on_exit(&mut self) {
        crate::settings::save(&self.settings);
    }
}
