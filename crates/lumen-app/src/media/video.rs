//! Video to GIF and Video to Image. Open a video (MP4, MOV, M4V, WebM, MKV), then either pick one exact frame
//! to save, copy or open in Lumen, or turn a clip of it into a GIF or WebP you can preview before saving.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{RichText, Vec2};
use serde_json::json;

use super::video_reader::{Info, Reply, Request, VideoReader};
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Gif,
    Image,
}

pub const VIDEO_EXTS: &[&str] = &["mp4", "mov", "m4v", "webm", "mkv"];
const MAX_LENGTH: f64 = 20.0;

pub struct Video {
    pub open: bool,
    kind: Kind,
    logic: Logic,
    path: Option<PathBuf>,
    reader: Option<VideoReader>,
    info: Option<Info>,
    opening: bool,
    // the frame on show
    index: usize,
    shown: Option<usize>,
    frame: Option<(egui::TextureHandle, (u32, u32))>,
    want_full: Option<(u64, Purpose)>,
    tag: u64,
    // GIF settings
    start: f64,
    length: f64,
    fps: u32,
    keep_width: bool,
    width: u32,
    webp: bool,
    clip_tag: Option<u64>,
    clip_progress: f32,
    encode: Option<Work<Answer>>,
    result: Option<Arc<Vec<u8>>>,
    result_view: AnimView,
    message: Option<(String, bool)>,
    pub rect: Option<egui::Rect>,
    clipboard: Option<arboard::Clipboard>,
}

#[derive(Clone)]
enum Purpose {
    Save(PathBuf, &'static str),
    Copy,
    Open,
}

impl HasOpen for Video {
    fn set_open(&mut self) {
        self.open = true;
    }
}

impl Video {
    pub fn new(kind: Kind, logic: Logic) -> Video {
        Video {
            open: true, kind, logic, path: None, reader: None, info: None, opening: false, index: 0, shown: None, frame: None,
            want_full: None, tag: 0, start: 0.0, length: 3.0, fps: 10, keep_width: false, width: 320, webp: false, clip_tag: None,
            clip_progress: 0.0, encode: None, result: None, result_view: AnimView::new("Press Make Preview to see the GIF"),
            message: None, rect: None, clipboard: None,
        }
    }

    fn title(&self) -> &'static str {
        match self.kind {
            Kind::Gif => "Video to GIF",
            Kind::Image => "Video to Image",
        }
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str())) {
            self.message = Some((format!("{} isn't a video Lumen can read (MP4, MOV, M4V, WebM or MKV).", file_name(&path)), true));
            return;
        }
        if let Some(r) = &self.reader {
            r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.reader = Some(VideoReader::open(path.clone(), ctx.clone()));
        self.path = Some(path);
        self.info = None;
        self.opening = true;
        self.frame = None;
        self.shown = None;
        self.index = 0;
        self.start = 0.0;
        self.result = None;
        self.result_view.clear();
        self.message = None;
    }

    fn request_frame(&mut self) {
        let (Some(r), Some(_)) = (&self.reader, &self.info) else { return };
        if self.shown == Some(self.index) {
            return;
        }
        self.tag += 1;
        r.send(Request::Frame { index: self.index, max_side: 1280, tag: self.tag });
        self.shown = Some(self.index);
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<WebAction> {
        let mut action = None;
        let replies: Vec<Reply> = match &self.reader {
            Some(r) => r.rx.try_iter().collect(),
            None => Vec::new(),
        };
        for rep in replies {
            match rep {
                Reply::Opened(Ok(info)) => {
                    self.opening = false;
                    self.length = self.length.min(info.duration).max(0.1);
                    if !self.keep_width {
                        self.width = self.width.min(info.width);
                    }
                    self.info = Some(info);
                    self.request_frame();
                }
                Reply::Opened(Err(e)) => {
                    self.opening = false;
                    self.reader = None;
                    self.message = Some((e, true));
                }
                Reply::Frame { tag, index, image } => match (image, &self.want_full) {
                    (Ok(img), Some((t, purpose))) if *t == tag => {
                        let purpose = purpose.clone();
                        self.want_full = None;
                        action = self.use_full(img, index, purpose);
                    }
                    (Ok(img), _) if tag == self.tag => {
                        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                        let size = self.info.as_ref().map(|i| (i.width, i.height)).unwrap_or((img.width(), img.height()));
                        self.frame = Some((ctx.load_texture("video-frame", ci, egui::TextureOptions::LINEAR), size));
                    }
                    (Err(e), _) => self.message = Some((e, true)),
                    _ => {}
                },
                Reply::Progress { tag, done } => {
                    if Some(tag) == self.clip_tag {
                        self.clip_progress = done;
                    }
                }
                Reply::Clip { tag, frames } => {
                    if Some(tag) != self.clip_tag {
                        continue;
                    }
                    self.clip_tag = None;
                    match frames {
                        Ok((frames, delay)) => self.encode_clip(ctx, frames, delay),
                        Err(e) => {
                            let bad = e != "Cancelled";
                            self.message = Some((e, bad));
                        }
                    }
                }
            }
        }
        if let Some(w) = &self.encode {
            if let Some(r) = w.poll() {
                let cancelled = w.progress.is_cancelled();
                self.encode = None;
                match r.and_then(|a| a) {
                    Ok((_, mut files)) if !files.is_empty() => {
                        let b = Arc::new(files.swap_remove(0));
                        self.result_view.load(ctx, &format!("video-gif-{}", self.tag), b.clone());
                        self.result = Some(b);
                        self.message = None;
                    }
                    Ok(_) => self.message = Some(("The plugin gave back nothing.".into(), true)),
                    Err(_) if cancelled => self.message = Some(("Cancelled.".into(), false)),
                    Err(e) => self.message = Some((e, true)),
                }
            }
        }
        action
    }

    /// A full-size frame arrived for saving, copying or opening.
    fn use_full(&mut self, img: image::RgbaImage, index: usize, purpose: Purpose) -> Option<WebAction> {
        let name = format!("{} frame {}", self.path.as_ref().map(|p| stem(p)).unwrap_or_default(), index + 1);
        match purpose {
            Purpose::Open => return Some(WebAction::Open(vec![(name, img.width(), img.height(), img.into_raw())])),
            Purpose::Copy => {
                if self.clipboard.is_none() {
                    self.clipboard = arboard::Clipboard::new().ok();
                }
                let data = arboard::ImageData { width: img.width() as usize, height: img.height() as usize, bytes: img.as_raw().clone().into() };
                self.message = Some(match self.clipboard.as_mut().map(|c| c.set_image(data)) {
                    Some(Ok(())) => ("Copied the frame.".into(), false),
                    _ => ("Couldn't copy to the clipboard.".into(), true),
                });
            }
            Purpose::Save(path, fmt) => {
                let logic = self.logic.clone();
                let r = logic.request("encode", &json!({"format": fmt, "w": img.width(), "h": img.height(), "quality": 95}), &[img.as_raw()], Progress::new());
                self.message = Some(match r {
                    Ok((_, files)) if !files.is_empty() => match write_file(&path, &files[0]) {
                        Ok(()) => (format!("Saved {}", path.display()), false),
                        Err(e) => (e, true),
                    },
                    Ok(_) => ("The plugin gave back nothing.".into(), true),
                    Err(e) => (e, true),
                });
            }
        }
        None
    }

    fn full_frame(&mut self, purpose: Purpose) {
        let Some(r) = &self.reader else { return };
        self.tag += 1;
        self.want_full = Some((self.tag, purpose));
        r.send(Request::Frame { index: self.index, max_side: 0, tag: self.tag });
        self.shown = None;
    }

    fn make_clip(&mut self) {
        let Some(r) = &self.reader else { return };
        self.tag += 1;
        self.clip_tag = Some(self.tag);
        self.clip_progress = 0.0;
        self.result = None;
        self.result_view.clear();
        r.send(Request::Clip { start: self.start, length: self.length, fps: self.fps as f64, width: if self.keep_width { 0 } else { self.width }, tag: self.tag });
    }

    fn encode_clip(&mut self, ctx: &egui::Context, frames: Vec<image::RgbaImage>, delay: u32) {
        let (w, h) = (frames[0].width(), frames[0].height());
        let j = json!({"format": if self.webp { "webp" } else { "gif" }, "w": w, "h": h, "delays": vec![delay; frames.len()]});
        let logic = self.logic.clone();
        self.encode = Some(Work::start(ctx, "Making the animation", move |p| {
            let refs: Vec<&[u8]> = frames.iter().map(|f| f.as_raw().as_slice()).collect();
            logic.request("encode", &j, &refs, p)
        }));
    }

    fn time_label(t: f64) -> String {
        let m = (t / 60.0).floor();
        format!("{}:{:05.2}", m, t - m * 60.0)
    }

    pub fn window(&mut self, ctx: &egui::Context, host: &Host) -> (Option<WebAction>, Option<String>, bool) {
        let mut action = self.poll(ctx);
        let theme = host.theme;
        let mut open = self.open;
        let dropped = dropped_on(ctx, self.rect);
        let took = !dropped.is_empty();
        if let Some(p) = dropped.into_iter().next() {
            self.load(ctx, p);
        }
        let busy = self.clip_tag.is_some() || self.encode.is_some() || self.want_full.is_some();
        let resp = tool_window(self.title(), &mut open, ctx, [1000.0, 700.0]).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(320.0);
                    egui::ScrollArea::vertical().id_salt("video-left").show(ui, |ui| {
                        heading(ui, theme, "Video");
                        if primary(ui, theme, !busy, "Open video…").clicked() {
                            if let Some(p) = pick_files("Choose a video", "Videos", VIDEO_EXTS, false).into_iter().next() {
                                self.load(ctx, p);
                            }
                        }
                        if self.opening {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Opening…");
                            });
                        }
                        if let (Some(i), Some(p)) = (&self.info, &self.path) {
                            ui.label(file_name(p));
                            dim(ui, theme, &format!("{} × {}, {}, {:.1} fps, {} ({} frames)", i.width, i.height, Self::time_label(i.duration), i.fps, i.codec, i.frames));
                        } else if !self.opening {
                            dim(ui, theme, "MP4, MOV, M4V, WebM or MKV (H.264, HEVC, VP8, VP9 or AV1). Or drop one here.");
                        }
                        let Some(info) = self.info.clone() else { return };
                        match self.kind {
                            Kind::Image => {
                                heading(ui, theme, "Frame");
                                let max = info.frames.saturating_sub(1);
                                ui.add(egui::Slider::new(&mut self.index, 0..=max).text("frame").custom_formatter(|v, _| format!("{}", v as usize + 1)));
                                ui.horizontal(|ui| {
                                    for (label, d) in [("⏮", -10i64), ("◀", -1), ("▶", 1), ("⏭", 10)] {
                                        if ui.button(label).on_hover_text(format!("{d:+} frames")).clicked() {
                                            self.index = (self.index as i64 + d).clamp(0, max as i64) as usize;
                                        }
                                    }
                                    ui.label(Self::time_label(info.times.get(self.index).copied().unwrap_or(0.0)));
                                });
                                dim(ui, theme, "Point at the picture and press the Left or Right arrow key to step one frame.");
                                heading(ui, theme, "Use this frame");
                                ui.horizontal(|ui| {
                                    if primary(ui, theme, !busy, "Save PNG…").clicked() {
                                        let base = self.path.as_ref().map(|p| p.with_file_name(format!("{} frame {}.png", stem(p), self.index + 1))).unwrap_or_default();
                                        if let Some(p) = save_dialog("Save the frame", &unique_path(&base), "png") {
                                            self.full_frame(Purpose::Save(p, "png"));
                                        }
                                    }
                                    if ui.add_enabled(!busy, egui::Button::new("Save JPEG…")).clicked() {
                                        let base = self.path.as_ref().map(|p| p.with_file_name(format!("{} frame {}.jpg", stem(p), self.index + 1))).unwrap_or_default();
                                        if let Some(p) = save_dialog("Save the frame", &unique_path(&base), "jpg") {
                                            self.full_frame(Purpose::Save(p, "jpg"));
                                        }
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if ui.add_enabled(!busy, egui::Button::new("Copy")).clicked() {
                                        self.full_frame(Purpose::Copy);
                                    }
                                    if ui.add_enabled(!busy, egui::Button::new("Open in Lumen")).clicked() {
                                        self.full_frame(Purpose::Open);
                                    }
                                });
                            }
                            Kind::Gif => {
                                heading(ui, theme, "Clip");
                                let before = (self.start, self.length);
                                ui.add(egui::Slider::new(&mut self.start, 0.0..=(info.duration - 0.05).max(0.0)).text("Start").custom_formatter(|v, _| Self::time_label(v)));
                                let max_len = (info.duration - self.start).clamp(0.1, MAX_LENGTH);
                                self.length = self.length.clamp(0.1, max_len);
                                ui.add(egui::Slider::new(&mut self.length, 0.1..=max_len).text("Length").suffix(" s").fixed_decimals(1));
                                if (self.start, self.length) != before {
                                    self.index = info.frame_at(self.start);
                                }
                                ui.add(egui::Slider::new(&mut self.fps, 5..=30).text("Frame rate").suffix(" fps"));
                                ui.checkbox(&mut self.keep_width, format!("Full width ({} px)", info.width));
                                if !self.keep_width {
                                    ui.add(egui::Slider::new(&mut self.width, 100..=info.width.clamp(100, 800)).text("Width").suffix(" px"));
                                }
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut self.webp, false, "GIF");
                                    ui.radio_value(&mut self.webp, true, "Animated WebP");
                                });
                                let w = if self.keep_width { info.width } else { self.width };
                                let frames = (self.length * self.fps as f64).round();
                                dim(ui, theme, &format!("{} frames, {} × {} px. Up to {} seconds.", frames, w, (info.height as f64 * w as f64 / info.width as f64).round(), MAX_LENGTH));
                                ui.add_space(6.0);
                                if primary(ui, theme, !busy, "Make Preview").clicked() {
                                    self.make_clip();
                                }
                                if let Some(r) = &self.result {
                                    ui.label(RichText::new(format!("{} — {}", if self.webp { "WebP" } else { "GIF" }, human_size(r.len() as u64))).strong());
                                }
                                ui.horizontal(|ui| {
                                    let has = self.result.is_some() && !busy;
                                    if primary(ui, theme, has, "Save…").clicked() {
                                        let ext = if self.webp { "webp" } else { "gif" };
                                        let base = self.path.as_ref().map(|p| p.with_extension(ext)).unwrap_or_default();
                                        if let (Some(p), Some(r)) = (save_dialog("Save the animation", &unique_path(&base), ext), &self.result) {
                                            self.message = Some(match write_file(&p, r) {
                                                Ok(()) => (format!("Saved {}", p.display()), false),
                                                Err(e) => (e, true),
                                            });
                                        }
                                    }
                                    if ui.add_enabled(has, egui::Button::new("Open first frame in Lumen")).clicked() {
                                        if let Some(r) = &self.result {
                                            match open_action(&self.path.as_ref().map(|p| stem(p)).unwrap_or_default(), r) {
                                                Ok(a) => action = Some(a),
                                                Err(e) => self.message = Some((e, true)),
                                            }
                                        }
                                    }
                                });
                            }
                        }
                        if self.clip_tag.is_some() {
                            ui.horizontal(|ui| {
                                ui.add(egui::ProgressBar::new(self.clip_progress).desired_width(200.0).text("Reading the video…"));
                                if ui.button("Cancel").clicked() {
                                    if let Some(r) = &self.reader {
                                        r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                                    }
                                }
                            });
                            ctx.request_repaint_after(std::time::Duration::from_millis(100));
                        }
                        if let Some(w) = &self.encode {
                            if progress_row(ui, w) {
                                w.cancel();
                            }
                        }
                        if let Some((m, err)) = &self.message {
                            if *err { ui.colored_label(ui.visuals().error_fg_color, m) } else { ui.colored_label(theme.c("accent"), m) };
                        }
                    });
                });
                ui.separator();
                ui.vertical(|ui| {
                    let avail = ui.available_size();
                    let h = if self.kind == Kind::Gif { ((avail.y - 50.0) / 2.0).max(120.0) } else { avail.y - 24.0 };
                    ui.label(RichText::new(match self.kind {
                        Kind::Image => format!("Frame {}", self.index + 1),
                        Kind::Gif => "Start frame".into(),
                    }).color(theme.c("text_dim")));
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail.x, h), egui::Sense::click());
                    let p = ui.painter_at(rect);
                    p.rect_filled(rect, 8.0, theme.c("pasteboard"));
                    match &self.frame {
                        Some((tex, _)) => {
                            let ts = tex.size_vec2();
                            let k = ((rect.width() - 12.0) / ts.x).min((rect.height() - 12.0) / ts.y).min(4.0);
                            p.image(tex.id(), egui::Rect::from_center_size(rect.center(), ts * k), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                        }
                        None => {
                            p.text(rect.center(), egui::Align2::CENTER_CENTER, if self.opening { "Opening…" } else { "Open a video, or drop one here" }, egui::FontId::proportional(14.0), theme.c("text_dim"));
                        }
                    }
                    // arrow keys step through frames
                    if self.kind == Kind::Image && resp.hovered() {
                        let max = self.info.as_ref().map_or(0, |i| i.frames.saturating_sub(1));
                        let d = ui.input(|i| i.key_pressed(egui::Key::ArrowRight) as i64 - i.key_pressed(egui::Key::ArrowLeft) as i64);
                        self.index = (self.index as i64 + d).clamp(0, max as i64) as usize;
                    }
                    if self.kind == Kind::Gif {
                        ui.label(RichText::new(self.result.as_ref().map(|r| format!("Preview — {}", human_size(r.len() as u64))).unwrap_or_else(|| "Preview".into())).color(theme.c("text_dim")));
                        self.result_view.show(ui, theme, Vec2::new(avail.x, h));
                    }
                });
            });
        });
        self.request_frame();
        self.rect = resp.map(|r| r.response.rect);
        if !open {
            if let Some(r) = &self.reader {
                r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            if let Some(w) = &self.encode {
                w.cancel();
            }
        }
        self.open = open;
        (action.take(), None, took)
    }
}
