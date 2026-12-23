//! Windows for the media plugins (Image/GIF Optimiser, Batch Converter, WebP to GIF, WebP Flipbook, Overlay
//! Studio, Video to GIF/Image). Lumen draws the window and reads/writes the files you choose; the plugin does
//! the work in its sandbox, getting the file's bytes and giving back the result's bytes.

pub mod converter;
pub mod flipbook;
pub mod optimiser;
pub mod overlay;
pub mod ai_runtime;
pub mod ai_tool;
pub mod video;
pub mod video_reader;
pub mod video_writer;
pub mod mov_writer;
pub mod video_cutout;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Instant;

use egui::{Color32, RichText, TextureHandle, Vec2};
use lumen_plugin_sdk::envelope::{pack, unpack};
use lumen_plugins::runtime::Progress;
use serde_json::Value;

use crate::theme::Theme;
use crate::web_images::WebAction;

/// How a plugin's work is reached.
#[derive(Clone)]
pub enum Logic {
    Wasm(lumen_plugins::runtime::Plugin),
    /// Tests only: the same code, run directly (LUMEN_NATIVE_PLUGINS).
    #[cfg(feature = "native-plugins")]
    Native(String),
}

impl Logic {
    /// Send settings and files; get back the answer's settings and files.
    pub fn request(&self, cmd: &str, json: &Value, files: &[&[u8]], prog: Arc<Progress>) -> Result<(Value, Vec<Vec<u8>>), String> {
        let input = pack(json, files);
        let out = match self {
            Logic::Wasm(p) => p.call(cmd, &input, prog).map_err(|e| e.to_string())?,
            #[cfg(feature = "native-plugins")]
            Logic::Native(id) => {
                let p2 = prog.clone();
                let progress = move |f: f32| p2.set(f);
                let cancelled = move || prog.is_cancelled();
                let ctx = lumen_media::tools::Ctx { progress: &progress, cancelled: &cancelled };
                lumen_media::calls::call(id, cmd, &input, &ctx)?
            }
        };
        let (j, blobs) = unpack(&out).map_err(|e| format!("The plugin gave a bad answer: {e}"))?;
        Ok((j, blobs.into_iter().map(|b| b.to_vec()).collect()))
    }
}

pub type Answer = Result<(Value, Vec<Vec<u8>>), String>;

/// Work running in the background, with a progress bar and Cancel.
pub struct Work<T> {
    rx: Receiver<T>,
    pub progress: Arc<Progress>,
    pub started: Instant,
    pub label: String,
}

impl<T: Send + 'static> Work<T> {
    pub fn start(ctx: &egui::Context, label: impl Into<String>, f: impl FnOnce(Arc<Progress>) -> T + Send + 'static) -> Work<T> {
        let (tx, rx) = channel();
        let progress = Progress::new();
        let p = progress.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // a panic in the work becomes nothing sent; `poll` reports it
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(p)));
            if let Ok(r) = r {
                let _ = tx.send(r);
            }
            ctx.request_repaint();
        });
        Work { rx, progress, started: Instant::now(), label: label.into() }
    }

    /// Some(Ok(result)) when done, Some(Err) if it crashed, None while running.
    pub fn poll(&self) -> Option<Result<T, String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(Ok(r)),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err("Something went wrong while working on that.".into())),
        }
    }

    pub fn cancel(&self) {
        self.progress.cancel();
    }
}

/// A progress row: bar, time so far and Cancel. Returns true if Cancel was pressed.
pub fn progress_row<T: Send + 'static>(ui: &mut egui::Ui, w: &Work<T>) -> bool {
    let mut cancel = false;
    ui.horizontal(|ui| {
        let f = w.progress.fraction();
        let bar = egui::ProgressBar::new(f).desired_width(220.0).animate(true)
            .text(format!("{}… {}s", w.label, w.started.elapsed().as_secs()));
        ui.add(bar);
        cancel = ui.button("Cancel").clicked();
    });
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    cancel
}

// --------------------------------------------------------------------------------------------- files and sizes
pub fn human_size(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.2} MB", n as f64 / 1_048_576.0)
    } else {
        format!("{:.1} KB", n as f64 / 1024.0)
    }
}

/// "1.2 MB (−63%)"
pub fn size_change(new: u64, old: u64) -> String {
    if old == 0 {
        return human_size(new);
    }
    let pct = (new as f64 / old as f64 - 1.0) * 100.0;
    format!("{} ({}{:.0}%)", human_size(new), if pct > 0.0 { "+" } else { "−" }, pct.abs())
}

pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "psd"];

pub fn is_image(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn last_dir() -> Option<PathBuf> {
    LAST_DIR.lock().ok().and_then(|d| d.clone())
}

static LAST_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

fn remember_dir(p: &Path) {
    if let (Ok(mut d), Some(parent)) = (LAST_DIR.lock(), p.parent()) {
        *d = Some(parent.to_path_buf());
    }
}

/// Debug builds only: the answer to the next file dialog, from the file named in LUMEN_TEST_PICK (one path a line).
fn test_pick() -> Option<Vec<PathBuf>> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let f = std::env::var_os("LUMEN_TEST_PICK")?;
    let text = std::fs::read_to_string(f).ok()?;
    Some(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).collect())
}

pub fn pick_files(title: &str, label: &str, exts: &[&str], many: bool) -> Vec<PathBuf> {
    if let Some(p) = test_pick() {
        return p;
    }
    let mut d = rfd::FileDialog::new().set_title(title).add_filter(label, exts).add_filter("All files", &["*"]);
    if let Some(dir) = last_dir() {
        d = d.set_directory(dir);
    }
    let out: Vec<PathBuf> = if many { d.pick_files().unwrap_or_default() } else { d.pick_file().into_iter().collect() };
    if let Some(p) = out.first() {
        remember_dir(p);
    }
    out
}

pub fn pick_folder(title: &str) -> Option<PathBuf> {
    if let Some(p) = test_pick() {
        return p.into_iter().next();
    }
    let mut d = rfd::FileDialog::new().set_title(title);
    if let Some(dir) = last_dir() {
        d = d.set_directory(dir);
    }
    d.pick_folder()
}

pub fn save_dialog(title: &str, suggested: &Path, ext: &str) -> Option<PathBuf> {
    if let Some(p) = test_pick() {
        return p.into_iter().next().map(|p| p.with_extension(ext));
    }
    let mut d = rfd::FileDialog::new().set_title(title).add_filter(ext.to_uppercase(), &[ext]);
    if let Some(dir) = suggested.parent() {
        d = d.set_directory(dir);
    }
    if let Some(n) = suggested.file_name() {
        d = d.set_file_name(n.to_string_lossy());
    }
    let p = d.save_file()?;
    remember_dir(&p);
    // make sure the extension matches what's being written
    Some(if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) { p } else { p.with_extension(ext) })
}

/// `path`, or "name (2).ext", "name (3).ext"… if it's taken.
pub fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 2..10_000 {
        let p = path.with_file_name(format!("{stem} ({n}){ext}"));
        if !p.exists() {
            return p;
        }
    }
    path.to_path_buf()
}

/// Write safely (to a temporary file first, so a failed save never leaves half a file).
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    lumen_core::io::write_atomic(path, bytes).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

pub fn pictures_dir() -> PathBuf {
    dirs::picture_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."))
}

/// Read a file for a plugin. PSD (which plugins can't read) is flattened to PNG here first.
pub fn read_for_plugin(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    if meta.len() > 512 * 1024 * 1024 {
        return Err(format!("{} is too big (over 512 MB).", file_name(path)));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("psd")) {
        let (w, h, px, _) = lumen_core::io::decode(&bytes, None).map_err(|e| format!("Couldn't read {}: {e}", file_name(path)))?;
        let img = image::RgbaImage::from_raw(w, h, px).ok_or("Couldn't read that PSD.")?;
        return lumen_media::encode_still(&img, "png", 0);
    }
    Ok(bytes)
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into())
}

pub fn stem(p: &Path) -> String {
    p.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "image".into())
}

/// A result as an Open-in-Lumen action (first frame).
pub fn open_action(name: &str, bytes: &[u8]) -> Result<WebAction, String> {
    let a = lumen_media::decode(bytes, 1)?;
    let f = &a.frames[0];
    Ok(WebAction::Open(vec![(name.to_string(), f.width(), f.height(), f.as_raw().clone())]))
}

/// Section heading in a tool window.
pub fn heading(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).strong().color(theme.c("text")));
    ui.add_space(2.0);
}

pub fn dim(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    ui.label(RichText::new(text).color(theme.c("text_dim")).small());
}

pub fn primary(ui: &mut egui::Ui, theme: &Theme, enabled: bool, text: &str) -> egui::Response {
    if !enabled {
        return ui.add_enabled(false, egui::Button::new(text).min_size(Vec2::new(0.0, 28.0)));
    }
    ui.add_enabled(enabled, egui::Button::new(RichText::new(text).color(theme.c("accent_text"))).fill(theme.c("accent")).min_size(Vec2::new(0.0, 28.0)))
}

/// Which window gets files dropped on Lumen: the one under the pointer.
pub fn dropped_on(ctx: &egui::Context, rect: Option<egui::Rect>) -> Vec<PathBuf> {
    let Some(rect) = rect else { return Vec::new() };
    let over = ctx.input(|i| i.pointer.latest_pos()).is_some_and(|p| rect.contains(p));
    if !over {
        return Vec::new();
    }
    ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect())
}

// ------------------------------------------------------------------------------------------ the output size box
pub const SIZE_PRESETS: &[(&str, u32, u32)] = &[
    ("Square 1:1 — 1080 × 1080", 1080, 1080),
    ("Portrait 4:5 — 1080 × 1350", 1080, 1350),
    ("Story / Reel 9:16 — 1080 × 1920", 1080, 1920),
    ("Landscape 16:9 — 1920 × 1080", 1920, 1080),
    ("Landscape 16:9 — 1280 × 720", 1280, 720),
    ("Link preview 1.91:1 — 1200 × 630", 1200, 630),
    ("Banner 3:1 — 1500 × 500", 1500, 500),
    ("Icon 1:1 — 512 × 512", 512, 512),
];

/// "Original size", a preset, or a custom size; how to fit; whether small pictures are enlarged.
#[derive(Clone)]
pub struct SizeBox {
    /// 0 = original, 1..=presets, presets+1 = custom
    pub choice: usize,
    pub w: u32,
    pub h: u32,
    pub mode: usize,
    pub upscale: bool,
}

impl Default for SizeBox {
    fn default() -> Self {
        SizeBox { choice: 0, w: 800, h: 600, mode: 0, upscale: true }
    }
}

const MODES: [(&str, &str); 3] = [("Fit — whole picture, padded", "fit"), ("Fill — crop to fill", "fill"), ("Stretch — ignore shape", "stretch")];

impl SizeBox {
    /// The size as the plugins expect it, or None for "original".
    pub fn spec(&self) -> Option<Value> {
        let (w, h) = match self.choice {
            0 => return None,
            c if c <= SIZE_PRESETS.len() => (SIZE_PRESETS[c - 1].1, SIZE_PRESETS[c - 1].2),
            _ => (self.w, self.h),
        };
        Some(serde_json::json!({"w": w, "h": h, "mode": MODES[self.mode].1, "upscale": self.upscale}))
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, id: &str) -> bool {
        let before = (self.choice, self.w, self.h, self.mode, self.upscale);
        let label = |c: usize| match c {
            0 => "Original size".to_string(),
            c if c <= SIZE_PRESETS.len() => SIZE_PRESETS[c - 1].0.to_string(),
            _ => "Custom…".to_string(),
        };
        egui::ComboBox::from_id_salt((id, "size")).width(260.0).selected_text(label(self.choice)).show_ui(ui, |ui| {
            for c in 0..=SIZE_PRESETS.len() + 1 {
                ui.selectable_value(&mut self.choice, c, label(c));
            }
        });
        if self.choice > SIZE_PRESETS.len() {
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.w).range(1..=16384).suffix(" px"));
                ui.label("×");
                ui.add(egui::DragValue::new(&mut self.h).range(1..=16384).suffix(" px"));
            });
        }
        if self.choice > 0 {
            egui::ComboBox::from_id_salt((id, "mode")).width(260.0).selected_text(MODES[self.mode].0).show_ui(ui, |ui| {
                for (i, m) in MODES.iter().enumerate() {
                    ui.selectable_value(&mut self.mode, i, m.0);
                }
            });
            ui.checkbox(&mut self.upscale, "Enlarge smaller pictures");
        }
        before != (self.choice, self.w, self.h, self.mode, self.upscale)
    }
}

// ----------------------------------------------------------------------------------------- the animation viewer
/// Most frames kept for a preview, and its largest side.
const PREVIEW_FRAMES: usize = 400;
const PREVIEW_SIDE: u32 = 900;

type Decoded = Result<(Vec<(egui::ColorImage, f32)>, u32, u32, usize), String>;

/// Plays a picture or animation from its bytes (decoded in the background).
pub struct AnimView {
    frames: Vec<(TextureHandle, f32)>,
    total: f32,
    pub size: (u32, u32),
    pub frame_count: usize,
    loading: Option<Receiver<Decoded>>,
    pub error: Option<String>,
    playing: bool,
    clock: f32,
    last: Option<Instant>,
    placeholder: String,
    key: String,
}

impl AnimView {
    pub fn new(placeholder: &str) -> AnimView {
        AnimView { frames: Vec::new(), total: 0.0, size: (0, 0), frame_count: 0, loading: None, error: None, playing: true, clock: 0.0,
                   last: None, placeholder: placeholder.into(), key: String::new() }
    }

    pub fn clear(&mut self) {
        *self = AnimView::new(&self.placeholder.clone());
    }

    /// Show these bytes (`key` names them so the textures are unique).
    pub fn load(&mut self, ctx: &egui::Context, key: &str, bytes: Arc<Vec<u8>>) {
        let (tx, rx) = channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(|| decode_preview(&bytes)).unwrap_or_else(|_| Err("This picture couldn't be shown.".into()));
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        self.frames.clear();
        self.error = None;
        self.loading = Some(rx);
        self.key = key.into();
        self.clock = 0.0;
    }

    /// Show RGBA pixels straight away.
    pub fn set_frames(&mut self, ctx: &egui::Context, key: &str, frames: Vec<(egui::ColorImage, f32)>, size: (u32, u32)) {
        self.frame_count = frames.len();
        self.total = frames.iter().map(|f| f.1).sum();
        self.frames = frames.into_iter().enumerate()
            .map(|(i, (img, d))| (ctx.load_texture(format!("{key}-{i}"), img, egui::TextureOptions::LINEAR), d)).collect();
        self.size = size;
        self.loading = None;
        self.error = None;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.loading else { return };
        if let Ok(r) = rx.try_recv() {
            self.loading = None;
            match r {
                Ok((frames, w, h, count)) => {
                    let key = self.key.clone();
                    self.set_frames(ctx, &key, frames, (w, h));
                    self.frame_count = count;
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    /// The frame to show now (advancing the clock), for drawing it yourself.
    pub fn frame_now(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        self.poll(ctx);
        if self.frames.is_empty() {
            return None;
        }
        let now = Instant::now();
        if self.playing && self.frames.len() > 1 {
            if let Some(l) = self.last {
                self.clock += (now - l).as_secs_f32();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
        self.last = Some(now);
        let mut t = if self.total > 0.0 { self.clock % self.total } else { 0.0 };
        for (tex, d) in &self.frames {
            if t < *d {
                return Some(tex.id());
            }
            t -= d;
        }
        self.frames.last().map(|f| f.0.id())
    }

    /// Draw it to fill `size`; a checkerboard shows see-through parts. Returns the rect the picture was drawn in.
    pub fn show(&mut self, ui: &mut egui::Ui, theme: &Theme, size: Vec2) -> Option<egui::Rect> {
        self.poll(ui.ctx());
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 8.0, theme.c("pasteboard"));
        if self.loading.is_some() {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, "Loading…", egui::FontId::proportional(14.0), theme.c("text_dim"));
            return None;
        }
        if let Some(e) = &self.error {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, e, egui::FontId::proportional(13.0), ui.visuals().error_fg_color);
            return None;
        }
        if self.frames.is_empty() {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, &self.placeholder, egui::FontId::proportional(14.0), theme.c("text_dim"));
            return None;
        }
        let tex = &self.frames[0].0;
        let ts = tex.size_vec2();
        let k = ((rect.width() - 12.0) / ts.x).min((rect.height() - 12.0) / ts.y).min(4.0).max(0.01);
        let img_rect = egui::Rect::from_center_size(rect.center(), ts * k);
        checker(&p, img_rect);
        // which frame
        let now = Instant::now();
        if self.playing && self.frames.len() > 1 {
            if let Some(l) = self.last {
                self.clock += (now - l).as_secs_f32();
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(15));
        }
        self.last = Some(now);
        let mut t = if self.total > 0.0 { self.clock % self.total } else { 0.0 };
        let mut idx = 0;
        for (i, (_, d)) in self.frames.iter().enumerate() {
            if t < *d {
                idx = i;
                break;
            }
            t -= d;
            idx = i;
        }
        p.image(self.frames[idx].0.id(), img_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        if self.frames.len() > 1 {
            if resp.clicked() {
                self.playing = !self.playing;
            }
            let label = format!("{} {}/{}", if self.playing { "⏸" } else { "▶" }, idx + 1, self.frames.len());
            let at = rect.left_bottom() + egui::vec2(8.0, -8.0);
            let galley = p.layout_no_wrap(label, egui::FontId::proportional(12.0), Color32::WHITE);
            let bg = egui::Rect::from_min_size(at - egui::vec2(0.0, galley.size().y + 4.0), galley.size() + egui::vec2(10.0, 4.0));
            p.rect_filled(bg, 6.0, Color32::from_black_alpha(160));
            p.galley(bg.min + egui::vec2(5.0, 2.0), galley, Color32::WHITE);
        }
        Some(img_rect)
    }
}

/// A grey checkerboard behind see-through pixels.
pub fn checker(p: &egui::Painter, r: egui::Rect) {
    p.rect_filled(r, 0.0, Color32::from_gray(205));
    let s = 8.0;
    let (nx, ny) = ((r.width() / s).ceil() as i32, (r.height() / s).ceil() as i32);
    if nx * ny > 40_000 {
        return;
    }
    for y in 0..ny {
        for x in 0..nx {
            if (x + y) % 2 == 0 {
                let a = r.min + egui::vec2(x as f32 * s, y as f32 * s);
                p.rect_filled(egui::Rect::from_min_max(a, (a + egui::vec2(s, s)).min(r.max)), 0.0, Color32::from_gray(245));
            }
        }
    }
}

fn decode_preview(bytes: &[u8]) -> Decoded {
    let a = lumen_media::decode(bytes, PREVIEW_FRAMES)?;
    let (w, h) = (a.width(), a.height());
    let k = (PREVIEW_SIDE as f64 / w.max(h) as f64).min(1.0);
    let count = a.frames.len();
    let frames = a.frames.iter().zip(&a.delays).map(|(f, d)| {
        let f = if k < 1.0 { lumen_media::scale(f, k) } else { f.clone() };
        (egui::ColorImage::from_rgba_unmultiplied([f.width() as usize, f.height() as usize], f.as_raw()), *d as f32 / 1000.0)
    }).collect();
    Ok((frames, w, h, count))
}

// ------------------------------------------------------------------------------------------------- all windows
/// The media tool windows, each opened by its plugin.
#[derive(Default)]
pub struct MediaTools {
    pub optimiser: Option<optimiser::Optimiser>,
    pub gif_optimiser: Option<optimiser::Optimiser>,
    pub converter: Option<converter::Converter>,
    pub webp_to_gif: Option<converter::Converter>,
    pub flipbook: Option<flipbook::Flipbook>,
    pub overlay: Option<overlay::Overlay>,
    pub video_gif: Option<video::Video>,
    pub video_image: Option<video::Video>,
    pub background: Option<ai_tool::AiTool>,
    pub watermark: Option<ai_tool::AiTool>,
}

/// What the app passes in each frame: the picture that's open (for "Use Lumen Image").
pub struct Host<'a> {
    pub theme: &'a Theme,
    pub lumen_image: &'a dyn Fn() -> Option<(String, image::RgbaImage)>,
}

impl MediaTools {
    /// Open the window for a plugin's panel. False if Lumen doesn't have it.
    pub fn open(&mut self, panel: &str, plugin_id: &str, logic: Logic) -> bool {
        match (panel, plugin_id) {
            ("optimiser", "gif-optimiser") => reopen(&mut self.gif_optimiser, || optimiser::Optimiser::new(optimiser::Kind::Gif, logic)),
            ("optimiser", _) => reopen(&mut self.optimiser, || optimiser::Optimiser::new(optimiser::Kind::Image, logic)),
            ("converter", "webp-to-gif") => reopen(&mut self.webp_to_gif, || converter::Converter::new(converter::Kind::WebpToGif, logic)),
            ("converter", _) => reopen(&mut self.converter, || converter::Converter::new(converter::Kind::Batch, logic)),
            ("flipbook", _) => reopen(&mut self.flipbook, || flipbook::Flipbook::new(logic)),
            ("overlay", _) => reopen(&mut self.overlay, || overlay::Overlay::new(logic)),
            ("video", "video-to-image") => reopen(&mut self.video_image, || video::Video::new(video::Kind::Image, logic)),
            ("video", _) => reopen(&mut self.video_gif, || video::Video::new(video::Kind::Gif, logic)),
            ("background-remover", _) => reopen(&mut self.background, || ai_tool::AiTool::new(ai_tool::Kind::Background, logic)),
            ("watermark-remover", _) => reopen(&mut self.watermark, || ai_tool::AiTool::new(ai_tool::Kind::Watermark, logic)),
            _ => return false,
        }
        true
    }

    /// Is the pointer over one of the tool windows (so files dropped there are theirs)?
    pub fn pointer_over(&self, ctx: &egui::Context) -> bool {
        let Some(p) = ctx.input(|i| i.pointer.latest_pos()) else { return false };
        let rects = [
            self.optimiser.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.gif_optimiser.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.converter.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.webp_to_gif.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.flipbook.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.overlay.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.video_gif.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.video_image.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.background.as_ref().filter(|w| w.open).and_then(|w| w.rect),
            self.watermark.as_ref().filter(|w| w.open).and_then(|w| w.rect),
        ];
        rects.iter().flatten().any(|r| r.contains(p))
    }

    /// Draw every open window; returns what they asked Lumen to do. `taken` = files dropped on a tool window.
    pub fn windows(&mut self, ctx: &egui::Context, host: &Host) -> (Vec<WebAction>, Vec<String>, bool) {
        let mut acts = Vec::new();
        let mut msgs = Vec::new();
        let mut took = false;
        let mut out = |r: (Option<WebAction>, Option<String>, bool)| {
            if let Some(a) = r.0 {
                acts.push(a);
            }
            if let Some(m) = r.1 {
                msgs.push(m);
            }
            took |= r.2;
        };
        if let Some(w) = self.optimiser.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.gif_optimiser.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.converter.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.webp_to_gif.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.flipbook.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.overlay.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.video_gif.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.video_image.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.background.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        if let Some(w) = self.watermark.as_mut().filter(|w| w.open) {
            out(w.window(ctx, host));
        }
        (acts, msgs, took)
    }
}

fn reopen<T: HasOpen>(slot: &mut Option<T>, make: impl FnOnce() -> T) {
    match slot {
        Some(w) => w.set_open(),
        None => *slot = Some(make()),
    }
}

pub trait HasOpen {
    fn set_open(&mut self);
}

/// The area tool windows live in: Lumen's window below its title bar, with a small gap all round.
pub fn window_area(ctx: &egui::Context) -> egui::Rect {
    let screen = ctx.screen_rect();
    egui::Rect::from_min_max(egui::pos2(screen.left() + 6.0, screen.top() + crate::menus::TITLE_H + 6.0), screen.max - Vec2::splat(6.0))
}

/// The usual window: sized to fit inside Lumen (however big it was made before, and however small Lumen's
/// window gets), never over the title bar, resizable.
pub fn tool_window<'a>(title: &'a str, open: &'a mut bool, ctx: &egui::Context, size: [f32; 2]) -> egui::Window<'a> {
    let area = window_area(ctx);
    // the window's frame: its margins on each side, and its title strip on top
    let margin = ctx.style().spacing.window_margin;
    let chrome = Vec2::new(margin.leftf() + margin.rightf() + 2.0, margin.topf() + margin.bottomf() + 52.0);
    let max = (area.size() - chrome).max(Vec2::new(200.0, 120.0));
    egui::Window::new(title).open(open)
        .default_size([size[0].min(max.x), size[1].min(max.y)])
        .min_width(420.0_f32.min(max.x)).min_height(320.0_f32.min(max.y))
        .max_width(max.x).max_height(max.y)
        .constrain_to(area)
        .resizable(true).collapsible(false)
}
