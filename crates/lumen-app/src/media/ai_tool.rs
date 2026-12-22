//! Background Remover and Watermark Remover. Open a picture (or use the one open in Lumen); the AI finds the
//! subject or the text watermark, you touch up the mask with a brush, then save the result or bring it into
//! Lumen. The AI engine and each model download once, the first time they're needed.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use egui::{Color32, RichText, Vec2};
use image::{GrayImage, Luma, RgbaImage};
use serde_json::json;

use super::ai_runtime as rt;
use super::video_reader::{Info, Reply, Request, VideoReader};
use super::video_cutout::{self as vc, Format};
use super::video_writer::{self as vw, Fill};
use super::*;

/// A short video (Watermark Remover: cleaned; Background Remover: cut out): the frame on show is `AiTool::image`.
struct VideoSrc {
    path: PathBuf,
    reader: VideoReader,
    info: Option<Info>,
    index: usize,
    shown: Option<usize>,
    tag: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Background,
    Watermark,
}

const BG_MODELS: [&str; 5] = ["silueta", "isnet-general-use", "u2net_human_seg", "u2net", "u2netp"];

/// Video save formats for the Background Remover, in the order they're offered.
const CUT_FORMATS: [(&str, &str); 5] = [
    ("MOV — transparent, with sound", "For video editors: Premiere, After Effects, DaVinci Resolve, Vegas, Final Cut. Lossless, so files are large."),
    ("WebP — transparent animation", "Small, plays in browsers and Discord. Made at up to 640 px and 24 frames a second, no sound."),
    ("GIF — transparent animation", "Works everywhere, but edges are hard and colours limited. Up to 480 px and 15 frames a second."),
    ("PNG frames — a folder", "One transparent picture per frame, for any editor that takes image sequences."),
    ("MP4 — on a solid colour, with sound", "For apps without transparency (like CapCut on phones): key out the colour there. Green by default."),
];

enum Done {
    Mask(GrayImage),
    Image(RgbaImage),
    Bytes(Vec<u8>),
    Video(vw::Report, PathBuf),
    Cut(vc::Report, PathBuf, Format),
}

pub struct AiTool {
    pub open: bool,
    kind: Kind,
    logic: Logic,
    name: String,
    path: Option<PathBuf>,
    /// The picture being worked on (Watermark: after each removal).
    image: Option<Arc<RgbaImage>>,
    original: Option<Arc<RgbaImage>>,
    mask: Option<GrayImage>,
    tex: Option<egui::TextureHandle>,
    overlay: Option<egui::TextureHandle>,
    dirty: bool,
    model: usize,
    hardness: f32,
    shrink: i32,
    brush: f32,
    erase: bool,
    last_pt: Option<egui::Pos2>,
    work: Option<(Work<Result<Done, String>>, Option<Out>)>,
    message: Option<(String, bool)>,
    pub rect: Option<egui::Rect>,
    video: Option<VideoSrc>,
    effective: bool,
    keep_sound: bool,
    /// Background video: brush marks that apply to every frame (255 keep, 0 remove, 128 the AI decides)
    marks: Option<GrayImage>,
    /// Background video: the cut-out has been previewed, so each new frame shown is cut out too
    live: bool,
    cut_format: usize,
    colour: [u8; 3],
}

#[derive(Clone)]
enum Out {
    Save(PathBuf),
    Open,
    Layer,
}

impl HasOpen for AiTool {
    fn set_open(&mut self) {
        self.open = true;
    }
}

/// Downscaled copy for the screen (longest side ≤ 1600).
fn screen_size(w: u32, h: u32) -> (u32, u32) {
    let k = (1600.0 / w.max(h) as f32).min(1.0);
    (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1))
}

impl AiTool {
    pub fn new(kind: Kind, logic: Logic) -> AiTool {
        AiTool {
            open: true, kind, logic, name: String::new(), path: None, image: None, original: None, mask: None, tex: None, overlay: None,
            dirty: false, model: 0, hardness: 50.0, shrink: 0, brush: 30.0, erase: false, last_pt: None, work: None, message: None, rect: None,
            video: None, effective: false, keep_sound: true, marks: None, live: false, cut_format: 0, colour: [0, 255, 0],
        }
    }

    fn title(&self) -> &'static str {
        match self.kind {
            Kind::Background => "Background Remover",
            Kind::Watermark => "Watermark Remover",
        }
    }

    fn set_image(&mut self, ctx: &egui::Context, img: RgbaImage, name: String, path: Option<PathBuf>) {
        let (w, h) = img.dimensions();
        if w as u64 * h as u64 > 80_000_000 {
            self.message = Some((format!("{w} × {h} is too big for the AI tools (80 megapixels at most)."), true));
            return;
        }
        let img = Arc::new(img);
        self.original = Some(img.clone());
        // a new frame of the same video keeps its marks
        let keep = self.video.is_some() && self.mask.as_ref().is_some_and(|m| m.dimensions() == (w, h));
        if keep {
            self.image = Some(img);
            if self.kind == Kind::Background {
                // cut the new frame out too (once the cut-out has been previewed)
                self.mask = Some(GrayImage::from_pixel(w, h, Luma([255])));
                if self.live && self.work.is_none() {
                    self.find(ctx);
                }
            }
            self.refresh(ctx);
            return;
        }
        if self.kind == Kind::Background {
            self.live = false;
            self.marks = self.video.as_ref().map(|_| GrayImage::from_pixel(w, h, Luma([vc::MARK_NONE])));
        }
        self.mask = Some(match self.kind {
            // background: everything kept until the AI (or the brush) says otherwise
            Kind::Background => GrayImage::from_pixel(w, h, Luma([255])),
            Kind::Watermark => GrayImage::new(w, h),
        });
        self.image = Some(img);
        self.name = name;
        self.path = path;
        self.refresh(ctx);
        self.message = None;
    }

    fn load_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        let is_video = path.extension().and_then(|e| e.to_str()).is_some_and(|e| super::video::VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()));
        if is_video {
            self.video = Some(VideoSrc { reader: VideoReader::open(path.clone(), ctx.clone()), path: path.clone(), info: None, index: 0, shown: None, tag: 0 });
            self.image = None;
            self.mask = None;
            self.tex = None;
            self.name = stem(&path);
            self.path = Some(path);
            self.message = Some(("Opening the video…".into(), false));
            return;
        }
        self.video = None;
        match read_for_plugin(&path).and_then(|b| lumen_media::decode(&b, 1)) {
            Ok(mut a) => {
                let name = stem(&path);
                self.set_image(ctx, a.frames.swap_remove(0), name, Some(path));
            }
            Err(e) => self.message = Some((e, true)),
        }
    }

    /// Rebuild the screen textures from the picture and mask.
    fn refresh(&mut self, ctx: &egui::Context) {
        let (Some(img), Some(mask)) = (&self.image, &self.mask) else { return };
        let (sw, sh) = screen_size(img.width(), img.height());
        let small = image::imageops::resize(img.as_ref(), sw, sh, image::imageops::FilterType::Triangle);
        let m = image::imageops::resize(mask, sw, sh, image::imageops::FilterType::Triangle);
        let ci = match self.kind {
            // the cut-out as it will be
            Kind::Background => {
                let c = lumen_media::ai::cutout(&small, &m, self.hardness, (self.shrink as f32 * sw as f32 / img.width() as f32).round() as i32);
                egui::ColorImage::from_rgba_unmultiplied([sw as usize, sh as usize], c.as_raw())
            }
            Kind::Watermark => egui::ColorImage::from_rgba_unmultiplied([sw as usize, sh as usize], small.as_raw()),
        };
        self.tex = Some(ctx.load_texture("ai-tool-image", ci, egui::TextureOptions::LINEAR));
        if self.kind == Kind::Watermark {
            let mut ov = vec![0u8; (sw * sh * 4) as usize];
            for (i, p) in m.pixels().enumerate() {
                if p[0] > 127 {
                    ov[i * 4..i * 4 + 4].copy_from_slice(&[255, 40, 80, 140]);
                }
            }
            self.overlay = Some(ctx.load_texture("ai-tool-mask", egui::ColorImage::from_rgba_unmultiplied([sw as usize, sh as usize], &ov), egui::TextureOptions::NEAREST));
        }
        self.dirty = false;
    }

    fn paint(&mut self, from: (f32, f32), to: (f32, f32)) {
        let Some(mask) = &mut self.mask else { return };
        // Keep / Mark paint 255; Erase / Unmark paint 0
        let v = if self.erase { 0u8 } else { 255u8 };
        let r = self.brush.max(1.0);
        let steps = (((to.0 - from.0).hypot(to.1 - from.1) / (r * 0.3)).ceil() as usize).max(1);
        let (w, h) = mask.dimensions();
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let (cx, cy) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            let (x0, x1) = ((cx - r).max(0.0) as u32, ((cx + r) as u32).min(w.saturating_sub(1)));
            let (y0, y1) = ((cy - r).max(0.0) as u32, ((cy + r) as u32).min(h.saturating_sub(1)));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    if (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) <= r {
                        mask.put_pixel(x, y, Luma([v]));
                        if let Some(m) = &mut self.marks {
                            m.put_pixel(x, y, Luma([v]));
                        }
                    }
                }
            }
        }
        self.dirty = true;
    }

    /// Run the AI: subject mask (Background) or text mask (Watermark).
    fn find(&mut self, ctx: &egui::Context) {
        let Some(img) = self.image.clone() else { return };
        let (kind, model) = (self.kind, if self.kind == Kind::Background { BG_MODELS[self.model] } else { "text-det" });
        let video = self.video.is_some();
        let marks = self.marks.clone();
        self.message = None;
        self.work = Some((Work::start(ctx, "Getting the AI ready", move |p| {
            let cancel = AtomicBool::new(false);
            let prog = |f: f32| p.set(f * 0.5);
            rt::ensure_runtime(&cancel, &prog)?;
            let path = rt::ensure_model(model, &cancel, &prog)?;
            p.set(0.6);
            let (w, h) = img.dimensions();
            match kind {
                Kind::Background => {
                    let spec = rt::seg_spec(model);
                    let s = spec.size as i64;
                    let (_, out) = rt::run(&path, vec![(vec![1, 3, s, s], lumen_media::ai::seg_input(&img, spec))])?;
                    if video {
                        // exactly as the saved video will have it
                        let mut m = vc::Matte::new(spec).next(&img, &out);
                        vc::apply_marks(&mut m, marks.as_ref());
                        return Ok(Done::Mask(m));
                    }
                    let prob = lumen_media::ai::seg_prob(&out, spec, true);
                    let small = GrayImage::from_fn(spec.size, spec.size, |x, y| Luma([(prob[(y * spec.size + x) as usize] * 255.0).round() as u8]));
                    Ok(Done::Mask(image::imageops::resize(&small, w, h, image::imageops::FilterType::Triangle)))
                }
                Kind::Watermark => {
                    let (x, pw, ph) = lumen_media::ai::det_input(&img, 960);
                    let (_, out) = rt::run(&path, vec![(vec![1, 3, ph as i64, pw as i64], x)])?;
                    Ok(Done::Mask(lumen_media::ai::det_mask(&out, pw, ph, w, h, 0.3, 4)))
                }
            }
        }), None));
    }

    /// Watermark: fill the marked areas (Fast in the plugin, Effective with the LaMa model).
    fn remove(&mut self, ctx: &egui::Context, effective: bool) {
        let (Some(img), Some(mask)) = (self.image.clone(), self.mask.clone()) else { return };
        if lumen_media::ai::mask_bounds(&mask).is_none() {
            self.message = Some(("Mark the watermark first: press Find Text, or paint over it.".into(), true));
            return;
        }
        let logic = self.logic.clone();
        self.message = None;
        self.work = Some((Work::start(ctx, if effective { "Rebuilding what was behind it" } else { "Filling it in" }, move |p| {
            if !effective {
                let png = lumen_media::encode_still(&img, "png", 0)?;
                let m = lumen_media::encode_still(&image::DynamicImage::ImageLuma8(mask).to_rgba8(), "png", 0)?;
                let (_, files) = logic.request("fill-fast", &json!({}), &[&png, &m], p)?;
                let out = lumen_media::decode(files.first().ok_or("The plugin gave back nothing.")?, 1)?;
                return Ok(Done::Image(out.frames.into_iter().next().unwrap()));
            }
            let cancel = AtomicBool::new(false);
            let prog = |f: f32| p.set(f * 0.4);
            rt::ensure_runtime(&cancel, &prog)?;
            let path = rt::ensure_model("lama", &cancel, &prog)?;
            let mut out = img.as_ref().clone();
            let boxes = lumen_media::ai::lama_boxes(&mask);
            for (n, b) in boxes.iter().enumerate() {
                if p.is_cancelled() {
                    return Err("Cancelled".into());
                }
                p.set(0.4 + 0.6 * n as f32 / boxes.len().max(1) as f32);
                let (x, m) = lumen_media::ai::lama_input(&out, &mask, *b);
                let (_, res) = rt::run(&path, vec![(vec![1, 3, 512, 512], x), (vec![1, 1, 512, 512], m)])?;
                lumen_media::ai::lama_apply(&mut out, &mask, *b, &res);
            }
            Ok(Done::Image(out))
        }), None));
    }

    /// The finished picture as PNG (Background: the cut-out from the plugin).
    fn export(&mut self, ctx: &egui::Context, out: Out) {
        let (Some(img), Some(mask)) = (self.image.clone(), self.mask.clone()) else { return };
        let (kind, logic, hardness, shrink) = (self.kind, self.logic.clone(), self.hardness, self.shrink);
        self.work = Some((Work::start(ctx, "Finishing", move |p| {
            let png = lumen_media::encode_still(&img, "png", 0)?;
            match kind {
                Kind::Background => {
                    let m = lumen_media::encode_still(&image::DynamicImage::ImageLuma8(mask).to_rgba8(), "png", 0)?;
                    let (_, files) = logic.request("cutout", &json!({"hardness": hardness, "shrink": shrink}), &[&png, &m], p)?;
                    Ok(Done::Bytes(files.into_iter().next().ok_or("The plugin gave back nothing.")?))
                }
                Kind::Watermark => Ok(Done::Bytes(png)),
            }
        }), Some(out)));
    }

    fn poll_video(&mut self, ctx: &egui::Context) {
        let Some(v) = &mut self.video else { return };
        let replies: Vec<Reply> = v.reader.rx.try_iter().collect();
        let mut frame = None;
        for r in replies {
            match r {
                Reply::Opened(Ok(info)) => {
                    if info.duration > vw::MAX_SECONDS + 0.5 {
                        let title = match self.kind { Kind::Background => "Background Remover", Kind::Watermark => "Watermark Remover" };
                        self.message = Some((format!("This video is {:.0} seconds long - the {title} takes videos up to {:.0} seconds.", info.duration, vw::MAX_SECONDS), true));
                        self.video = None;
                        return;
                    }
                    v.info = Some(info);
                    self.message = None;
                }
                Reply::Opened(Err(e)) => {
                    self.message = Some((e, true));
                    self.video = None;
                    return;
                }
                Reply::Frame { tag, image: Ok(img), .. } if tag == v.tag => frame = Some(img),
                Reply::Frame { image: Err(e), .. } => self.message = Some((e, true)),
                _ => {}
            }
        }
        if v.info.is_some() && v.shown != Some(v.index) {
            v.tag += 1;
            v.reader.send(Request::Frame { index: v.index, max_side: 0, tag: v.tag });
            v.shown = Some(v.index);
        }
        if let Some(img) = frame {
            let name = self.name.clone();
            let path = self.path.clone();
            self.set_image(ctx, img, name, path);
        }
    }

    /// Clean the whole video into an MP4.
    fn remove_video(&mut self, ctx: &egui::Context, out: PathBuf) {
        let (Some(v), Some(mask)) = (&self.video, self.mask.clone()) else { return };
        if lumen_media::ai::mask_bounds(&mask).is_none() {
            self.message = Some(("Mark the watermark first: press Find Text, or paint over it.".into(), true));
            return;
        }
        let (input, effective, keep_sound) = (v.path.clone(), self.effective, self.keep_sound);
        self.message = None;
        self.work = Some((Work::start(ctx, "Cleaning every frame", move |p| {
            let cancel = AtomicBool::new(false);
            let lama = if effective {
                let prog = |f: f32| p.set(f * 0.2);
                rt::ensure_runtime(&cancel, &prog)?;
                Some(rt::ensure_model("lama", &cancel, &prog)?)
            } else {
                None
            };
            let base = if effective { 0.2 } else { 0.0 };
            let p2 = p.clone();
            let report = vw::remove_from_video(&input, &out, &mask, if effective { Fill::Effective } else { Fill::Fast }, keep_sound,
                &|| p2.is_cancelled(), &|f| p.set(base + f * (1.0 - base)), lama.as_deref())?;
            Ok(Done::Video(report, out))
        }), None));
    }

    /// Background: cut the subject out of every frame and save it.
    fn cut_video(&mut self, ctx: &egui::Context, out: PathBuf) {
        let Some(v) = &self.video else { return };
        let format = match self.cut_format {
            0 => Format::Mov,
            1 => Format::WebP,
            2 => Format::Gif,
            3 => Format::Frames,
            _ => Format::Mp4(self.colour),
        };
        let model = BG_MODELS[self.model];
        let set = vc::Settings { spec: rt::seg_spec(model), hardness: self.hardness, shrink: self.shrink, marks: self.marks.clone(), keep_sound: self.keep_sound };
        let input = v.path.clone();
        self.message = None;
        self.work = Some((Work::start(ctx, "Cutting out every frame", move |p| {
            let cancel = AtomicBool::new(false);
            let prog = |f: f32| p.set(f * 0.1);
            rt::ensure_runtime(&cancel, &prog)?;
            let path = rt::ensure_model(model, &cancel, &prog)?;
            let p2 = p.clone();
            let r = vc::cutout_video(&input, &out, format, &path, &set, &|| p2.is_cancelled(), &|f| p.set(0.1 + f * 0.9))?;
            Ok(Done::Cut(r, out, format))
        }), None));
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<WebAction> {
        self.poll_video(ctx);
        let (w, _) = self.work.as_ref()?;
        let r = w.poll()?;
        let cancelled = w.progress.is_cancelled();
        let (_, out) = self.work.take().unwrap();
        match r.and_then(|x| x) {
            Ok(Done::Mask(m)) => {
                if self.kind == Kind::Background && self.video.is_some() {
                    self.live = true;
                }
                match (self.kind, &mut self.mask) {
                    // text found is added to what's already marked
                    (Kind::Watermark, Some(old)) if old.dimensions() == m.dimensions() => {
                        for (a, b) in old.pixels_mut().zip(m.pixels()) {
                            a[0] = a[0].max(b[0]);
                        }
                    }
                    _ => self.mask = Some(m),
                }
                if self.kind == Kind::Watermark && self.mask.as_ref().and_then(lumen_media::ai::mask_bounds).is_none() {
                    self.message = Some(("No text found - paint over the watermark instead.".into(), false));
                }
                self.refresh(ctx);
            }
            Ok(Done::Video(r, path)) => {
                let sound = match r.sound {
                    Some(true) => " with its sound",
                    Some(false) => " (its sound couldn't be copied: it isn't AAC, Opus or FLAC)",
                    None => "",
                };
                let reuse = if r.borrowed > 0 {
                    format!(" {} frames used the real background from the frames around them.", r.borrowed)
                } else {
                    String::new()
                };
                self.message = Some((format!("Saved {} - {} frames{sound}, {}.{reuse}", path.display(), r.frames, human_size(r.bytes as u64)), false));
            }
            Ok(Done::Cut(r, path, format)) => {
                let sound = match (r.sound, format) {
                    (Some(true), _) => " with its sound".to_string(),
                    (Some(false), Format::Mov) => " (its sound isn't AAC, so it couldn't go in the MOV - MP4 keeps any sound)".to_string(),
                    (Some(false), _) => " (its sound couldn't be copied)".to_string(),
                    _ => String::new(),
                };
                let what = if format == Format::Frames { format!("{} frames as PNGs", r.frames) } else { format!("{} frames", r.frames) };
                let note = r.note.filter(|_| r.sound != Some(false)).map(|n| format!(" ({n})")).unwrap_or_default();
                self.message = Some((format!("Saved {} - {what}{note}{sound}, {}.", path.display(), human_size(r.bytes)), false));
            }
            Ok(Done::Image(img)) => {
                self.image = Some(Arc::new(img));
                if self.video.is_some() {
                    // a video's marks stay: they're used for every frame
                    self.message = Some(("That's how this frame will look. Scrub to check others, then Save MP4.".into(), false));
                } else {
                    if let Some(m) = &mut self.mask {
                        *m = GrayImage::new(m.width(), m.height());
                    }
                    self.message = Some(("Done. Mark anything left over and remove it again, or save.".into(), false));
                }
                self.refresh(ctx);
            }
            Ok(Done::Bytes(png)) => match out {
                Some(Out::Save(p)) => {
                    self.message = Some(match write_file(&p, &png) {
                        Ok(()) => (format!("Saved {}", p.display()), false),
                        Err(e) => (e, true),
                    })
                }
                Some(o) => match lumen_media::decode(&png, 1) {
                    Ok(a) => {
                        let f = &a.frames[0];
                        let item = vec![(self.name.clone(), f.width(), f.height(), f.as_raw().clone())];
                        return Some(if matches!(o, Out::Layer) { WebAction::AddLayers(item) } else { WebAction::Open(item) });
                    }
                    Err(e) => self.message = Some((e, true)),
                },
                None => {}
            },
            Err(_) if cancelled => self.message = Some(("Cancelled.".into(), false)),
            Err(e) => self.message = Some((e, true)),
        }
        None
    }

    pub fn window(&mut self, ctx: &egui::Context, host: &Host) -> (Option<WebAction>, Option<String>, bool) {
        let mut action = self.poll(ctx);
        let theme = host.theme;
        let mut open = self.open;
        let dropped = dropped_on(ctx, self.rect);
        let took = !dropped.is_empty();
        if let Some(p) = dropped.into_iter().next() {
            self.load_path(ctx, p);
        }
        let busy = self.work.is_some();
        let has = self.image.is_some();
        let resp = tool_window(self.title(), &mut open, ctx, [1040.0, 720.0]).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    egui::ScrollArea::vertical().id_salt("ai-left").show(ui, |ui| {
                        heading(ui, theme, "Picture");
                        ui.horizontal(|ui| {
                            let video_ok = true;
                            if primary(ui, theme, !busy, if video_ok { "Open picture or video…" } else { "Open picture…" }).clicked() {
                                let exts: Vec<&str> = if video_ok { IMAGE_EXTS.iter().chain(super::video::VIDEO_EXTS).copied().collect() } else { IMAGE_EXTS.to_vec() };
                                if let Some(p) = pick_files("Choose a picture", "Pictures and videos", &exts, false).into_iter().next() {
                                    self.load_path(ctx, p);
                                }
                            }
                            if ui.add_enabled(!busy, egui::Button::new("Use Lumen Image")).clicked() {
                                match (host.lumen_image)() {
                                    Some((name, img)) => self.set_image(ctx, img, name, None),
                                    None => self.message = Some(("Open or create a picture in Lumen first.".into(), true)),
                                }
                            }
                        });
                        if let Some(v) = &mut self.video {
                            if let Some(info) = &v.info {
                                dim(ui, theme, &format!("{} — {} × {}, {:.1} s, {} frames", self.name, info.width, info.height, info.duration, info.frames));
                                let max = info.frames.saturating_sub(1);
                                ui.add(egui::Slider::new(&mut v.index, 0..=max).text("frame").custom_formatter(|x, _| format!("{}", x as usize + 1)));
                                dim(ui, theme, match self.kind {
                                    Kind::Watermark => "Mark the watermark on any frame - the marks apply to every frame. Scrub through to check it's covered all the way.",
                                    Kind::Background => "Press Remove Background to preview the cut-out; then every frame you scrub to is cut out too. Brush marks apply to every frame.",
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label("Opening the video…");
                                });
                            }
                        } else if let Some(img) = &self.image {
                            dim(ui, theme, &format!("{} — {} × {}", self.name, img.width(), img.height()));
                        }
                        match self.kind {
                            Kind::Background => {
                                heading(ui, theme, "Find the subject");
                                egui::ComboBox::from_id_salt("ai-model").width(260.0).selected_text(rt::model(BG_MODELS[self.model]).map(|m| m.name).unwrap_or_default()).show_ui(ui, |ui| {
                                    for (i, id) in BG_MODELS.iter().enumerate() {
                                        let m = rt::model(id).unwrap();
                                        let note = if rt::have_model(id) { String::new() } else { format!(" ({} MB download)", m.mb) };
                                        ui.selectable_value(&mut self.model, i, format!("{}{note}", m.name));
                                    }
                                });
                                if primary(ui, theme, has && !busy, if self.video.is_some() { "Remove Background (preview)" } else { "Remove Background" }).clicked() {
                                    self.find(ctx);
                                }
                                heading(ui, theme, "Edges");
                                let a = ui.add(egui::Slider::new(&mut self.hardness, 0.0..=100.0).text("Hardness").fixed_decimals(0)).changed();
                                let b = ui.add(egui::Slider::new(&mut self.shrink, -10..=20).text("Shrink").suffix(" px")).on_hover_text("Pull the edge in to drop leftover background").changed();
                                if a || b {
                                    self.dirty = true;
                                }
                            }
                            Kind::Watermark => {
                                heading(ui, theme, "Mark the watermark");
                                if primary(ui, theme, has && !busy, "Find Text").on_hover_text("The AI marks text watermarks for you (5 MB download the first time)").clicked() {
                                    self.find(ctx);
                                }
                                dim(ui, theme, "Logos and shapes: paint over them with the brush.");
                            }
                        }
                        heading(ui, theme, "Brush");
                        ui.horizontal(|ui| {
                            let (keep, drop) = match self.kind {
                                Kind::Background => ("Keep", "Erase"),
                                Kind::Watermark => ("Mark", "Unmark"),
                            };
                            ui.radio_value(&mut self.erase, false, keep);
                            ui.radio_value(&mut self.erase, true, drop);
                        });
                        ui.add(egui::Slider::new(&mut self.brush, 2.0..=300.0).text("Size").suffix(" px").logarithmic(true));
                        if ui.add_enabled(has && !busy, egui::Button::new(if self.kind == Kind::Background { "Reset mask" } else { "Clear marks" })).clicked() {
                            if let Some(m) = &mut self.mask {
                                let v = if self.kind == Kind::Background { 255 } else { 0 };
                                *m = GrayImage::from_pixel(m.width(), m.height(), Luma([v]));
                                self.dirty = true;
                            }
                            if let Some(m) = &mut self.marks {
                                *m = GrayImage::from_pixel(m.width(), m.height(), Luma([vc::MARK_NONE]));
                                self.live = false;
                            }
                        }
                        if self.kind == Kind::Background && self.video.is_some() {
                            heading(ui, theme, "Save the video");
                            egui::ComboBox::from_id_salt("cut-format").width(260.0).selected_text(CUT_FORMATS[self.cut_format].0).show_ui(ui, |ui| {
                                for (i, (name, about)) in CUT_FORMATS.iter().enumerate() {
                                    ui.selectable_value(&mut self.cut_format, i, *name).on_hover_text(*about);
                                }
                            });
                            dim(ui, theme, CUT_FORMATS[self.cut_format].1);
                            if self.cut_format == 4 {
                                ui.horizontal(|ui| {
                                    ui.label("Colour");
                                    ui.color_edit_button_srgb(&mut self.colour);
                                    for (name, c) in [("Green", [0, 255, 0]), ("Blue", [0, 71, 187]), ("Black", [0, 0, 0]), ("White", [255, 255, 255])] {
                                        if ui.small_button(name).clicked() {
                                            self.colour = c;
                                        }
                                    }
                                });
                            }
                            if matches!(self.cut_format, 0 | 4) {
                                ui.checkbox(&mut self.keep_sound, "Keep the sound");
                            }
                            let ready = has && !busy && self.video.as_ref().is_some_and(|v| v.info.is_some());
                            let label = if self.cut_format == 3 { "Save frames…" } else { "Save…" };
                            if primary(ui, theme, ready, label).clicked() {
                                let src = self.path.clone().unwrap_or_default();
                                if self.cut_format == 3 {
                                    if let Some(dir) = pick_folder("Choose where the frames folder goes") {
                                        let folder = vc::frames_folder(&dir.join(src.file_name().unwrap_or_default()));
                                        self.cut_video(ctx, folder);
                                    }
                                } else {
                                    let ext = match self.cut_format { 0 => "mov", 1 => "webp", 2 => "gif", _ => "mp4" };
                                    let base = src.with_file_name(format!("{}-cutout.{ext}", stem(&src)));
                                    if let Some(p) = save_dialog("Save the cut-out video", &unique_path(&base), ext) {
                                        self.cut_video(ctx, p);
                                    }
                                }
                            }
                            dim(ui, theme, "Every frame is cut out from the original with the model and edge settings above.");
                        }
                        if self.kind == Kind::Watermark {
                            if self.video.is_some() {
                                heading(ui, theme, "Remove from the video");
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut self.effective, false, "Smart fill").on_hover_text("Uses the real background from other frames where the camera moves, and rebuilds the rest from the texture around it");
                                    ui.radio_value(&mut self.effective, true, "Effective").on_hover_text("Real background from other frames first, then the LaMa AI rebuilds the rest - slower (208 MB download the first time)");
                                });
                                ui.checkbox(&mut self.keep_sound, "Keep the sound");
                                let ready = has && !busy && self.video.as_ref().is_some_and(|v| v.info.is_some());
                                ui.horizontal(|ui| {
                                    if ui.add_enabled(ready, egui::Button::new("Preview this frame")).clicked() {
                                        let eff = self.effective;
                                        self.remove(ctx, eff);
                                    }
                                    if primary(ui, theme, ready, "Save MP4…").clicked() {
                                        let base = self.path.as_ref().map(|p| p.with_file_name(format!("{}-clean.mp4", stem(p)))).unwrap_or_default();
                                        if let Some(p) = save_dialog("Save the clean video", &unique_path(&base), "mp4") {
                                            self.remove_video(ctx, p);
                                        }
                                    }
                                });
                                dim(ui, theme, "Previewing changes only the frame on show. Save MP4 cleans every frame from the original - and where the camera moves, it uses the real background from the frames around it, so the preview is the worst case.");
                            }
                            if self.video.is_none() {
                            heading(ui, theme, "Remove");
                            ui.horizontal(|ui| {
                                if primary(ui, theme, has && !busy, "Smart fill").on_hover_text("Rebuilds it from the real texture around it - grass, brick, fabric and edges carry on through").clicked() {
                                    self.remove(ctx, false);
                                }
                                if primary(ui, theme, has && !busy, "Effective").on_hover_text("The AI rebuilds the detail behind it (208 MB download the first time)").clicked() {
                                    self.remove(ctx, true);
                                }
                            });
                            if ui.add_enabled(has && !busy && self.original.as_ref().map(Arc::as_ptr) != self.image.as_ref().map(Arc::as_ptr), egui::Button::new("Start over")).clicked() {
                                self.image = self.original.clone();
                                self.dirty = true;
                            }
                            }
                        }
                        if self.video.is_none() {
                        heading(ui, theme, "Result");
                        ui.horizontal(|ui| {
                            if primary(ui, theme, has && !busy, "Save PNG…").clicked() {
                                let suffix = if self.kind == Kind::Background { "cutout" } else { "clean" };
                                let base = self.path.as_ref().map(|p| p.with_file_name(format!("{}-{suffix}.png", stem(p)))).unwrap_or_else(|| pictures_dir().join(format!("{}-{suffix}.png", self.name)));
                                if let Some(p) = save_dialog("Save the result", &unique_path(&base), "png") {
                                    self.export(ctx, Out::Save(p));
                                }
                            }
                            if ui.add_enabled(has && !busy, egui::Button::new("Open in Lumen")).clicked() {
                                self.export(ctx, Out::Open);
                            }
                        });
                        if ui.add_enabled(has && !busy, egui::Button::new("Add as Layer")).clicked() {
                            self.export(ctx, Out::Layer);
                        }
                        }
                        if let Some((w, _)) = &self.work {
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
                // the canvas: paint on it with the brush
                ui.vertical(|ui| {
                    let avail = ui.available_size() - Vec2::new(0.0, 22.0);
                    let (rect, resp) = ui.allocate_exact_size(avail, egui::Sense::drag());
                    let p = ui.painter_at(rect);
                    p.rect_filled(rect, 8.0, theme.c("pasteboard"));
                    let (Some(tex), Some(img)) = (&self.tex, &self.image) else {
                        p.text(rect.center(), egui::Align2::CENTER_CENTER, "Open a picture, or drop one here", egui::FontId::proportional(14.0), theme.c("text_dim"));
                        return;
                    };
                    let (iw, ih) = (img.width() as f32, img.height() as f32);
                    let k = ((rect.width() - 16.0) / iw).min((rect.height() - 16.0) / ih);
                    let r = egui::Rect::from_center_size(rect.center(), Vec2::new(iw, ih) * k);
                    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    if self.kind == Kind::Background {
                        checker(&p, r);
                    }
                    p.image(tex.id(), r, uv, Color32::WHITE);
                    if let Some(ov) = &self.overlay {
                        if self.kind == Kind::Watermark {
                            p.image(ov.id(), r, uv, Color32::WHITE);
                        }
                    }
                    if let Some(pos) = resp.hover_pos() {
                        p.circle_stroke(pos, self.brush * k, egui::Stroke::new(1.5_f32, if self.erase { Color32::from_rgb(255, 90, 90) } else { theme.c("accent") }));
                        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                    }
                    if !busy {
                        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.drag_started()) {
                            let to = ((pos.x - r.left()) / k, (pos.y - r.top()) / k);
                            let from = self.last_pt.map(|q| ((q.x - r.left()) / k, (q.y - r.top()) / k)).unwrap_or(to);
                            self.paint(from, to);
                            self.last_pt = Some(pos);
                        }
                        if resp.drag_stopped() {
                            self.last_pt = None;
                        }
                    }
                    ui.label(RichText::new(match self.kind {
                        Kind::Background if self.video.is_some() => "Keep / Erase marks apply to every frame of the video. See-through parts show a checkerboard.",
                        Kind::Background => "Paint with Keep to bring parts back, Erase to remove more. See-through parts show a checkerboard.",
                        Kind::Watermark => "Paint over anything that should go. Marked parts are red.",
                    }).small().color(theme.c("text_dim")));
                });
            });
        });
        // update the screen copy at most every few frames while painting
        if self.dirty && ctx.input(|i| !i.pointer.any_down()) || self.dirty && ctx.cumulative_pass_nr() % 4 == 0 {
            self.refresh(ctx);
        }
        self.rect = resp.map(|r| r.response.rect);
        if !open {
            if let Some((w, _)) = &self.work {
                w.cancel();
            }
        }
        self.open = open;
        (action.take(), None, took)
    }
}
