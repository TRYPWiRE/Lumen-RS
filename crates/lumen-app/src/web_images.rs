//! The Web Images window (needs the Web Images plugin): browse in a real browser, collect the page's images,
//! then save them with smart names, add them as layers or open them.
//!
//! Lumen provides the browser and this window; the plugin decides what to collect and what to call each image.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Color32, RichText, Vec2};
use serde_json::{json, Value};

use crate::browser::Browser;
use crate::jobs::Job;
use crate::theme::Theme;

const THUMB: u32 = 200;
const LOADERS: usize = 6;

/// How the plugin's logic is reached.
#[derive(Clone)]
pub enum Logic {
    Wasm(lumen_plugins::runtime::Plugin),
    #[cfg(feature = "native-web-images")]
    Native,
}

impl Logic {
    pub fn call(&self, cmd: &str, input: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(input).map_err(|e| e.to_string())?;
        let out = match self {
            Logic::Wasm(p) => p.call(cmd, &bytes, lumen_plugins::runtime::Progress::new()).map_err(|e| e.to_string())?,
            #[cfg(feature = "native-web-images")]
            Logic::Native => web_images::call(cmd, &bytes)?,
        };
        serde_json::from_slice(&out).map_err(|e| format!("The plugin gave a bad answer: {e}"))
    }
}

struct Loaded {
    w: u32,
    h: u32,
    thumb: egui::ColorImage,
    /// Preview frames of a moving image (GIF, WebP, APNG) with how long each shows, in seconds.
    anim: Vec<(egui::ColorImage, f32)>,
    /// Frames in the original (the preview may use fewer).
    frame_count: usize,
    bytes: Arc<Vec<u8>>,
    ext: &'static str,
}

/// Most preview frames kept for one moving image (spread across the whole animation).
const MAX_PREVIEW_FRAMES: usize = 60;
/// Most frames read from one file, and most pixels decoded across them.
const MAX_FRAMES: usize = 1000;
const MAX_ANIM_PIXELS: u64 = 600_000_000;

enum Load {
    Waiting,
    Ready { tex: egui::TextureHandle, w: u32, h: u32, bytes: Arc<Vec<u8>>, ext: &'static str,
            /// Moving images: the preview frames and their timing (total length in seconds).
            frames: Vec<(egui::TextureHandle, f32)>, total: f32, frame_count: usize },
    Failed(String),
}

struct Card {
    url: String,
    hints: Value,
    names: Vec<(String, String)>,
    name: String,
    load: Load,
    selected: bool,
}

struct Collected {
    items: Vec<Value>,
    shared: Value,
    names: Vec<Vec<(String, String)>>,
    page: String,
    url: String,
}

/// What the window asks the app to do with images.
pub enum WebAction {
    AddLayers(Vec<(String, u32, u32, Vec<u8>)>),
    Open(Vec<(String, u32, u32, Vec<u8>)>),
}

type LoadMsg = (u64, usize, Result<Loaded, String>);

pub struct WebImages {
    pub open: bool,
    pub plugin_id: String,
    logic: Option<Logic>,
    url: String,
    browser: Option<Arc<Browser>>,
    launching: Option<Job<Result<Browser, String>>>,
    collecting: Option<Job<Result<Collected, String>>>,
    status: String,
    error: Option<String>,
    cards: Vec<Card>,
    shared: Value,
    page_title: String,
    page_url: String,
    style: String,
    scroll_first: bool,
    min_size: u32,
    /// 0 all images, 1 still only, 2 moving only
    show: u8,
    gen: u64,
    queue: Arc<Mutex<VecDeque<(u64, usize, String, Vec<String>)>>>,
    tx: Sender<LoadMsg>,
    rx: Receiver<LoadMsg>,
    loaders_for: u64,
    pub folder: Option<PathBuf>,
}

impl Default for WebImages {
    fn default() -> Self {
        let (tx, rx) = channel();
        WebImages {
            open: false,
            plugin_id: String::new(),
            logic: None,
            url: "https://".into(),
            browser: None,
            launching: None,
            collecting: None,
            status: String::new(),
            error: None,
            cards: Vec::new(),
            shared: json!([]),
            page_title: String::new(),
            page_url: String::new(),
            style: "spaced".into(),
            scroll_first: true,
            min_size: 32,
            show: 0,
            gen: 0,
            queue: Arc::new(Mutex::new(VecDeque::new())),
            tx,
            rx,
            loaders_for: 0,
            folder: None,
        }
    }
}

fn normalise_url(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t == "https://" {
        return "about:blank".into();
    }
    if t.contains("://") || t.starts_with("about:") || t.starts_with("data:") {
        return t.to_string();
    }
    if t.contains('.') && !t.contains(' ') {
        format!("https://{t}")
    } else {
        // not an address: search for it
        let q: String = t.bytes().map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        }).collect();
        format!("https://www.bing.com/images/search?q={q}")
    }
}

/// Decode, check and shrink an image for the gallery.
fn shrink(img: &image::RgbaImage) -> egui::ColorImage {
    let (w, h) = img.dimensions();
    let scale = (THUMB as f32 / w.max(h) as f32).min(1.0);
    let (tw, th) = (((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1));
    let small = if scale < 1.0 { image::imageops::thumbnail(img, tw, th) } else { img.clone() };
    egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw())
}

/// All frames of an animated GIF, WebP or APNG (composited, as browsers show them) with their delays in
/// seconds. None for a still image.
pub fn animation_frames(bytes: &[u8]) -> Option<Vec<(image::RgbaImage, f32)>> {
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
    use image::AnimationDecoder;
    let cur = || std::io::Cursor::new(bytes);
    let frames = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Gif => GifDecoder::new(cur()).ok()?.into_frames(),
        image::ImageFormat::WebP => {
            let d = WebPDecoder::new(cur()).ok()?;
            if !d.has_animation() {
                return None;
            }
            d.into_frames()
        }
        image::ImageFormat::Png => {
            let d = PngDecoder::new(cur()).ok()?;
            if !d.is_apng().ok()? {
                return None;
            }
            d.apng().ok()?.into_frames()
        }
        _ => return None,
    };
    let mut out = Vec::new();
    let mut pixels = 0u64;
    for f in frames.take(MAX_FRAMES) {
        let Ok(f) = f else { break }; // a damaged frame ends the animation; what came before still plays
        let (n, d) = f.delay().numer_denom_ms();
        let ms = if d == 0 { 100.0 } else { n as f32 / d as f32 };
        // like browsers: "as fast as possible" (0-10 ms) means 100 ms
        let secs = if ms <= 10.0 { 0.1 } else { ms / 1000.0 };
        let img = f.into_buffer();
        pixels += img.width() as u64 * img.height() as u64;
        if pixels > MAX_ANIM_PIXELS {
            break;
        }
        out.push((img, secs));
    }
    (out.len() > 1).then_some(out)
}

/// Spread up to `max` preview frames across the animation, each lasting as long as the frames it stands for.
fn pick_frames(frames: Vec<(image::RgbaImage, f32)>, max: usize) -> Vec<(egui::ColorImage, f32)> {
    let n = frames.len();
    let step = n.div_ceil(max).max(1);
    let mut out = Vec::new();
    let mut it = frames.into_iter().peekable();
    while it.peek().is_some() {
        let mut group: Vec<(image::RgbaImage, f32)> = Vec::with_capacity(step);
        for _ in 0..step {
            match it.next() {
                Some(f) => group.push(f),
                None => break,
            }
        }
        let time: f32 = group.iter().map(|g| g.1).sum();
        out.push((shrink(&group[0].0), time));
    }
    out
}

/// Decode, check and shrink an image for the gallery (every frame, for moving images).
fn prepare(bytes: Vec<u8>) -> Result<Loaded, String> {
    let (w, h, px, fmt) = lumen_core::io::decode(&bytes, None).map_err(|e| e.to_string())?;
    let img = image::RgbaImage::from_raw(w, h, px).ok_or("bad image")?;
    let thumb = shrink(&img);
    let (anim, frame_count) = match animation_frames(&bytes) {
        Some(f) => {
            let n = f.len();
            (pick_frames(f, MAX_PREVIEW_FRAMES), n)
        }
        None => (Vec::new(), 1),
    };
    Ok(Loaded { w, h, thumb, anim, frame_count, bytes: Arc::new(bytes), ext: fmt.ext() })
}

impl WebImages {
    /// Open the window for this plugin.
    pub fn show_for(&mut self, plugin_id: &str, logic: Logic) {
        self.plugin_id = plugin_id.to_string();
        self.logic = Some(logic);
        self.open = true;
    }

    fn browser(&self) -> Option<Arc<Browser>> {
        self.browser.clone().filter(|b| b.alive())
    }

    fn go(&mut self, ctx: &egui::Context) {
        let url = normalise_url(&self.url);
        self.url = url.clone();
        self.error = None;
        if let Some(b) = self.browser.as_ref() {
            // also reopens the tab if it was closed
            b.navigate(&url);
            b.bring_to_front();
            return;
        }
        if self.launching.is_some() {
            return;
        }
        self.status = "Opening the browser…".into();
        self.launching = Some(Job::spawn("Opening the browser", ctx, move |_| Browser::launch(&url)));
    }

    fn collect(&mut self, ctx: &egui::Context) {
        let (Some(b), Some(logic)) = (self.browser(), self.logic.clone()) else {
            self.error = Some("Open a page first.".into());
            return;
        };
        if self.collecting.is_some() {
            return;
        }
        self.error = None;
        self.status = "Collecting images…".into();
        let scroll = self.scroll_first;
        let style = self.style.clone();
        self.collecting = Some(Job::spawn("Collecting images", ctx, move |_| {
            let scripts = logic.call("scripts", &json!({}))?;
            if scroll {
                let _ = b.eval(scripts["scroll"].as_str().unwrap_or(""), true, Duration::from_secs(90));
            }
            let raw = b.eval(scripts["collect"].as_str().unwrap_or(""), false, Duration::from_secs(60))?;
            let raw: Value = match raw {
                Value::String(s) => serde_json::from_str(&s).map_err(|e| e.to_string())?,
                other => other,
            };
            let page = b.page();
            let prepared = logic.call("prepare", &json!({"items": raw["items"]}))?;
            let items = prepared["items"].as_array().cloned().unwrap_or_default();
            let title = raw["page"].as_str().map(str::to_string).unwrap_or(page.title.clone());
            let names = logic.call("names", &json!({"items": items, "page": title, "url": page.url, "style": style,
                                                    "shared": prepared["shared"]}))?;
            let names = parse_names(&names);
            Ok(Collected { items, shared: prepared["shared"].clone(), names, page: title, url: page.url })
        }));
    }

    fn rename_all(&mut self) {
        let Some(logic) = self.logic.clone() else { return };
        let items: Vec<Value> = self.cards.iter().map(|c| json!({"u": c.url, "h": c.hints})).collect();
        let r = logic.call("names", &json!({"items": items, "page": self.page_title, "url": self.page_url,
                                             "style": self.style, "shared": self.shared}));
        match r {
            Ok(v) => {
                for (c, n) in self.cards.iter_mut().zip(parse_names(&v)) {
                    c.name = n.first().map(|x| x.0.clone()).unwrap_or_default();
                    c.names = n;
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn start_loaders(&mut self, ctx: &egui::Context) {
        let Some(b) = self.browser() else { return };
        if self.loaders_for == self.gen {
            return;
        }
        self.loaders_for = self.gen;
        for _ in 0..LOADERS {
            let (q, tx, b, ctx) = (self.queue.clone(), self.tx.clone(), b.clone(), ctx.clone());
            let gen = self.gen;
            let referer = self.page_url.clone();
            std::thread::spawn(move || loop {
                let next = q.lock().ok().and_then(|mut q| q.pop_front());
                let Some((g, i, url, alts)) = next else { break };
                if g != gen {
                    continue;
                }
                let r = load_one(&b, &url, &alts, &referer);
                if tx.send((g, i, r)).is_err() {
                    break;
                }
                ctx.request_repaint();
            });
        }
    }

    /// Call every frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(j) = &self.launching {
            if let Some(r) = j.poll() {
                self.launching = None;
                match r {
                    Some(Ok(b)) => {
                        self.status = format!("Browsing in {}", b.page().browser_name);
                        self.browser = Some(Arc::new(b));
                    }
                    Some(Err(e)) => {
                        self.status.clear();
                        self.error = Some(e);
                    }
                    None => self.error = Some("Opening the browser failed.".into()),
                }
            }
        }
        if let Some(j) = &self.collecting {
            if let Some(r) = j.poll() {
                self.collecting = None;
                match r {
                    Some(Ok(c)) => self.show(ctx, c),
                    Some(Err(e)) => {
                        self.status.clear();
                        self.error = Some(e);
                    }
                    None => self.error = Some("Collecting failed.".into()),
                }
            }
        }
        while let Ok((g, i, r)) = self.rx.try_recv() {
            if g != self.gen || i >= self.cards.len() {
                continue;
            }
            self.cards[i].load = match r {
                Ok(l) => {
                    let tex = ctx.load_texture(format!("web{g}-{i}"), l.thumb, egui::TextureOptions::LINEAR);
                    let frames: Vec<(egui::TextureHandle, f32)> = l.anim.into_iter().enumerate()
                        .map(|(k, (img, d))| (ctx.load_texture(format!("web{g}-{i}-f{k}"), img, egui::TextureOptions::LINEAR), d))
                        .collect();
                    let total = frames.iter().map(|f| f.1).sum();
                    Load::Ready { tex, w: l.w, h: l.h, bytes: l.bytes, ext: l.ext, frames, total, frame_count: l.frame_count }
                }
                Err(e) => Load::Failed(e),
            };
        }
        // the whole browser was closed: start a new one next time
        if self.browser.as_ref().is_some_and(|b| !b.connected()) && self.collecting.is_none() {
            self.browser = None;
            self.status = "The browser was closed - press Go to open it again.".into();
        }
    }

    fn show(&mut self, ctx: &egui::Context, c: Collected) {
        self.gen += 1;
        self.cards.clear();
        if let Ok(mut q) = self.queue.lock() {
            q.clear();
        }
        self.shared = c.shared;
        self.page_title = c.page;
        self.page_url = c.url;
        for (i, it) in c.items.iter().enumerate() {
            let url = it["u"].as_str().unwrap_or("").to_string();
            let alts: Vec<String> = it["alts"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let names = c.names.get(i).cloned().unwrap_or_default();
            if let Ok(mut q) = self.queue.lock() {
                q.push_back((self.gen, i, url.clone(), alts.clone()));
            }
            self.cards.push(Card {
                name: names.first().map(|n| n.0.clone()).unwrap_or_else(|| format!("image {}", i + 1)),
                url, hints: it["h"].clone(), names, load: Load::Waiting, selected: false,
            });
        }
        self.status = format!("Found {} images", self.cards.len());
        self.start_loaders(ctx);
    }

    fn visible(&self, c: &Card) -> bool {
        match &c.load {
            Load::Ready { w, h, frame_count, .. } => (*w).max(*h) >= self.min_size
                && match self.show {
                    1 => *frame_count <= 1,
                    2 => *frame_count > 1,
                    _ => true,
                },
            _ => self.show == 0,
        }
    }

    // ------------------------------------------------------------------ saving
    fn save_one(&mut self, i: usize) {
        let c = &self.cards[i];
        let Load::Ready { bytes, ext, .. } = &c.load else { return };
        let mut d = rfd::FileDialog::new().set_file_name(format!("{}.{ext}", c.name.trim())).add_filter(ext.to_uppercase(), &[*ext]);
        if let Some(f) = &self.folder {
            d = d.set_directory(f);
        }
        if let Some(mut p) = d.save_file() {
            if p.extension().is_none() {
                p.set_extension(ext);
            }
            match lumen_core::io::write_atomic(&p, bytes) {
                Ok(()) => {
                    self.status = format!("Saved {}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
                    self.folder = p.parent().map(Path::to_path_buf);
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    fn save_selected(&mut self) {
        let mut d = rfd::FileDialog::new();
        if let Some(f) = &self.folder {
            d = d.set_directory(f);
        }
        let Some(folder) = d.pick_folder() else { return };
        let mut saved = 0;
        let mut problems = 0;
        for c in self.cards.iter().filter(|c| c.selected) {
            let Load::Ready { bytes, ext, .. } = &c.load else { continue };
            let base = safe(&c.name);
            let mut p = folder.join(format!("{base}.{ext}"));
            let mut n = 2;
            while p.exists() {
                p = folder.join(format!("{base}-{n}.{ext}"));
                n += 1;
            }
            match lumen_core::io::write_atomic(&p, bytes) {
                Ok(()) => saved += 1,
                Err(_) => problems += 1,
            }
        }
        self.folder = Some(folder);
        self.status = if problems > 0 { format!("Saved {saved}, {problems} couldn't be saved") } else { format!("Saved {saved} images") };
    }

    fn decoded(&self, which: impl Fn(usize, &Card) -> bool) -> Vec<(String, u32, u32, Vec<u8>)> {
        self.cards.iter().enumerate().filter(|(i, c)| which(*i, c)).filter_map(|(_, c)| {
            let Load::Ready { bytes, .. } = &c.load else { return None };
            let (w, h, px, _) = lumen_core::io::decode(bytes, None).ok()?;
            Some((c.name.clone(), w, h, px))
        }).collect()
    }

    // ------------------------------------------------------------------ window
    pub fn window(&mut self, ctx: &egui::Context, theme: &Theme) -> Option<WebAction> {
        if !self.open {
            return None;
        }
        let mut action = None;
        let mut open = self.open;
        // never bigger than Lumen's window; the gallery scrolls inside it
        let screen = ctx.screen_rect().size();
        let max = Vec2::new((screen.x - 40.0).max(400.0), (screen.y - 60.0).max(300.0));
        egui::Window::new("Web Images").open(&mut open)
            .default_size([960.0_f32.min(max.x), 680.0_f32.min(max.y)])
            .min_width(520.0_f32.min(max.x)).min_height(300.0_f32.min(max.y))
            .max_width(max.x).max_height(max.y)
            .resizable(true).constrain(true).collapsible(false).show(ctx, |ui| {
            // address bar
            ui.horizontal(|ui| {
                let has = self.browser().is_some();
                if ui.add_enabled(has, egui::Button::new("◀")).on_hover_text("Back").clicked() {
                    if let Some(b) = self.browser() { b.back(); }
                }
                if ui.add_enabled(has, egui::Button::new("▶")).on_hover_text("Forward").clicked() {
                    if let Some(b) = self.browser() { b.forward(); }
                }
                if ui.add_enabled(has, egui::Button::new("⟳")).on_hover_text("Reload").clicked() {
                    if let Some(b) = self.browser() { b.reload(); }
                }
                let r = ui.add(egui::TextEdit::singleline(&mut self.url).desired_width(ui.available_width() - 200.0)
                    .hint_text("Web address, or words to search for"));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Go").clicked() || enter {
                    self.go(ctx);
                }
                if ui.add_enabled(has, egui::Button::new("Show Browser")).clicked() {
                    if let Some(b) = self.browser() { b.bring_to_front(); }
                }
            });
            // keep the address bar in step with the browser
            if let Some(b) = self.browser() {
                let p = b.page();
                if !p.url.is_empty() && !ui.memory(|m| m.focused().is_some()) && p.url != "about:blank" {
                    self.url = p.url.clone();
                }
                ui.label(RichText::new(if p.title.is_empty() { p.url.clone() } else { p.title.clone() }).small().color(theme.c("text_dim")));
                if p.loading {
                    ctx.request_repaint_after(Duration::from_millis(300));
                }
            }
            ui.horizontal(|ui| {
                let can = self.browser().is_some() && self.collecting.is_none();
                if ui.add_enabled(can, egui::Button::new(RichText::new("Collect Images").color(theme.c("accent_text"))).fill(theme.c("accent")))
                    .on_hover_text("Find every image on the page that's open in the browser").clicked() {
                    self.collect(ctx);
                }
                ui.checkbox(&mut self.scroll_first, "Scroll through the page first").on_hover_text("Loads images that only appear as you scroll");
                ui.separator();
                ui.label("Names");
                let before = self.style.clone();
                egui::ComboBox::from_id_salt("webstyle").selected_text(style_label(&self.style)).show_ui(ui, |ui| {
                    for (id, label) in STYLES {
                        ui.selectable_value(&mut self.style, id.to_string(), *label);
                    }
                });
                if self.style != before {
                    self.rename_all();
                }
                ui.separator();
                ui.label("Hide smaller than");
                ui.add(egui::DragValue::new(&mut self.min_size).range(0..=2000).suffix(" px"));
                ui.separator();
                ui.label("Show");
                for (k, label) in [(0u8, "All"), (1, "Still"), (2, "Moving")] {
                    ui.selectable_value(&mut self.show, k, label);
                }
            });
            if self.collecting.is_some() || self.launching.is_some() {
                ui.horizontal(|ui| { ui.spinner(); ui.label(&self.status); });
            } else if !self.status.is_empty() {
                let waiting = self.cards.iter().filter(|c| matches!(c.load, Load::Waiting)).count();
                ui.label(if waiting > 0 { format!("{} - loading {waiting}…", self.status) } else { self.status.clone() });
            }
            if let Some(e) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.separator();
            if self.cards.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Open a page, then press Collect Images.").size(15.0));
                    ui.label(RichText::new("The page opens in a real browser window (Edge or Chrome) with its own Lumen profile, \
                        so sites treat it like a normal visit and your logins stay signed in.").color(theme.c("text_dim")));
                });
                return;
            }
            // bottom bar first, so the gallery gets the rest
            egui::TopBottomPanel::bottom("webbar").show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let n = self.cards.iter().filter(|c| c.selected).count();
                    if ui.button("Select All").clicked() {
                        let vis: Vec<bool> = self.cards.iter().map(|c| self.visible(c) && matches!(c.load, Load::Ready { .. })).collect();
                        for (c, v) in self.cards.iter_mut().zip(vis) { c.selected = v; }
                    }
                    if ui.button("Select None").clicked() {
                        for c in &mut self.cards { c.selected = false; }
                    }
                    ui.label(format!("{n} selected"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(n > 0, egui::Button::new("Open as Pictures")).clicked() {
                            action = Some(WebAction::Open(self.decoded(|_, c| c.selected)));
                        }
                        if ui.add_enabled(n > 0, egui::Button::new("Add as Layers")).clicked() {
                            action = Some(WebAction::AddLayers(self.decoded(|_, c| c.selected)));
                        }
                        if ui.add_enabled(n > 0, egui::Button::new(RichText::new("Save Selected…").color(theme.c("accent_text"))).fill(theme.c("accent"))).clicked() {
                            self.save_selected();
                        }
                    });
                });
            });
            let mut save = None;
            let mut single: Option<(usize, bool)> = None;
            let time = ctx.input(|i| i.time);
            if self.cards.iter().any(|c| matches!(&c.load, Load::Ready { frames, .. } if frames.len() > 1)) {
                ctx.request_repaint_after(Duration::from_millis(30));
            }
            // a grid that fits the window: as many columns as fit, scrolling down for the rest
            let visible: Vec<usize> = (0..self.cards.len()).filter(|&i| self.visible(&self.cards[i])).collect();
            let gap = 10.0;
            let card_w = THUMB as f32 + 10.0 + 2.0 * 8.0 + 2.0;
            let avail = ui.available_width() - 16.0; // room for the scroll bar
            let cols = (((avail + gap) / (card_w + gap)).floor() as usize).max(1);
            egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height()).show(ui, |ui| {
                ui.set_max_width(avail);
                for row in visible.chunks(cols) {
                  ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                    for &i in row {
                        let fill = if self.cards[i].selected { theme.c("selection") } else { theme.c("alt_row") };
                        egui::Frame::group(ui.style()).fill(fill).corner_radius(8.0).inner_margin(8.0).show(ui, |ui| {
                            ui.set_width(THUMB as f32 + 10.0);
                            ui.vertical(|ui| {
                                let c = &mut self.cards[i];
                                let (r, resp) = ui.allocate_exact_size(Vec2::splat(THUMB as f32), egui::Sense::click());
                                ui.painter().rect_filled(r, 4.0, theme.c("input"));
                                match &c.load {
                                    Load::Waiting => {
                                        ui.put(egui::Rect::from_center_size(r.center(), Vec2::splat(22.0)), egui::Spinner::new());
                                    }
                                    Load::Ready { tex, frames, total, .. } => {
                                        // moving images play in the preview
                                        let tex = if frames.len() > 1 && *total > 0.0 {
                                            let mut t = (time % *total as f64) as f32;
                                            let mut pick = &frames[0].0;
                                            for (f, d) in frames {
                                                pick = f;
                                                if t < *d { break; }
                                                t -= d;
                                            }
                                            pick
                                        } else {
                                            tex
                                        };
                                        let s = tex.size_vec2();
                                        let k = (THUMB as f32 / s.x.max(s.y)).min(1.0);
                                        let ir = egui::Rect::from_center_size(r.center(), s * k);
                                        ui.painter().image(tex.id(), ir, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
                                    }
                                    Load::Failed(e) => {
                                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "Couldn't load", egui::FontId::proportional(13.0), theme.c("text_dim"));
                                        let _ = e;
                                    }
                                }
                                let resp = match &c.load {
                                    Load::Failed(e) => resp.on_hover_text(format!("{e}\n{}", c.url)),
                                    _ => resp.on_hover_text(&c.url),
                                };
                                if resp.clicked() && matches!(c.load, Load::Ready { .. }) {
                                    c.selected = !c.selected;
                                }
                                ui.horizontal(|ui| {
                                    let ready = matches!(c.load, Load::Ready { .. });
                                    ui.add_enabled(ready, egui::Checkbox::without_text(&mut c.selected));
                                    if let Load::Ready { w, h, ext, frame_count, .. } = &c.load {
                                        ui.label(RichText::new(format!("{w}×{h} {}", ext.to_uppercase())).small().color(theme.c("text_dim")));
                                        if *frame_count > 1 {
                                            egui::Frame::new().fill(theme.c("accent")).corner_radius(6.0).inner_margin(egui::Margin::symmetric(5, 0)).show(ui, |ui| {
                                                ui.label(RichText::new(format!("▶ {frame_count} frames")).small().color(theme.c("accent_text")));
                                            });
                                        }
                                    }
                                });
                                // the name: type your own or pick a suggestion
                                ui.horizontal(|ui| {
                                    ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(THUMB as f32 - 30.0));
                                    let names = c.names.clone();
                                    egui::ComboBox::from_id_salt(("names", i)).width(18.0).selected_text("").show_ui(ui, |ui| {
                                        ui.set_min_width(260.0);
                                        for (n, why) in names {
                                            if ui.selectable_label(c.name == n, format!("{n}   ·  {why}")).clicked() {
                                                c.name = n;
                                            }
                                        }
                                    });
                                });
                                ui.horizontal(|ui| {
                                    let ready = matches!(c.load, Load::Ready { .. });
                                    if ui.add_enabled(ready, egui::Button::new("Save…")).clicked() { save = Some(i); }
                                    if ui.add_enabled(ready, egui::Button::new("Layer")).on_hover_text("Add to the open picture as a layer").clicked() { single = Some((i, true)); }
                                    if ui.add_enabled(ready, egui::Button::new("Open")).on_hover_text("Open as a new picture").clicked() { single = Some((i, false)); }
                                });
                            });
                        });
                    }
                  });
                  ui.add_space(gap);
                }
            });
            if let Some(i) = save {
                self.save_one(i);
            }
            if let Some((i, layer)) = single {
                let v = self.decoded(|k, _| k == i);
                action = Some(if layer { WebAction::AddLayers(v) } else { WebAction::Open(v) });
            }
        });
        self.open = open;
        if self.cards.iter().any(|c| matches!(c.load, Load::Waiting)) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        action
    }
}

const STYLES: &[(&str, &str)] = &[("spaced", "Words With Spaces"), ("kebab", "my-image-name"), ("snake", "my_image_name"),
                                  ("title", "My Image Name"), ("camel", "myImageName")];

fn style_label(id: &str) -> &'static str {
    STYLES.iter().find(|(k, _)| *k == id).map(|(_, l)| *l).unwrap_or("Words With Spaces")
}

fn parse_names(v: &Value) -> Vec<Vec<(String, String)>> {
    v["names"].as_array().map(|all| all.iter().map(|n| n.as_array().map(|list| list.iter().filter_map(|p| {
        Some((p[0].as_str()?.to_string(), p[1].as_str().unwrap_or("").to_string()))
    }).collect()).unwrap_or_default()).collect()).unwrap_or_default()
}

fn safe(name: &str) -> String {
    let n: String = name.chars().filter(|c| !"<>:\"/\\|?*".contains(*c) && (*c as u32) >= 32).collect();
    let n = n.trim().trim_matches('.').to_string();
    if n.is_empty() { "image".into() } else { n.chars().take(120).collect() }
}

/// Download (trying the full-size address, then the page's own copies) and decode one image.
fn load_one(b: &Browser, url: &str, alts: &[String], referer: &str) -> Result<Loaded, String> {
    let mut first_err = None;
    for u in std::iter::once(url).chain(alts.iter().map(String::as_str)) {
        match b.fetch(u, referer, false) {
            Ok(bytes) => match prepare(bytes) {
                Ok(l) => return Ok(l),
                // a format Lumen can't read (AVIF, SVG…): have the browser redraw it as PNG
                Err(_) => match b.fetch(u, referer, true).and_then(prepare) {
                    Ok(l) => return Ok(l),
                    Err(e) => { first_err.get_or_insert(e); }
                },
            },
            Err(e) => { first_err.get_or_insert(e); }
        }
    }
    Err(first_err.unwrap_or_else(|| "Couldn't load it.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(n: usize, delay_cs: u16) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = gif::Encoder::new(&mut out, 8, 8, &[0, 0, 0, 255, 255, 255]).unwrap();
            for k in 0..n {
                let mut f = gif::Frame::from_indexed_pixels(8, 8, vec![(k % 2) as u8; 64], None);
                f.delay = delay_cs;
                e.write_frame(&f).unwrap();
            }
        }
        out
    }

    #[test]
    fn moving_images_are_read_frame_by_frame() {
        let f = animation_frames(&gif(5, 8)).expect("animated");
        assert_eq!(f.len(), 5);
        assert!((f[0].1 - 0.08).abs() < 1e-4);
        assert!(animation_frames(&gif(1, 8)).is_none(), "one frame is a still image");
        let fast = animation_frames(&gif(3, 0)).unwrap();
        assert!((fast[0].1 - 0.1).abs() < 1e-4, "0 ms plays at 100 ms, like browsers");
        let l = prepare(gif(150, 4)).unwrap();
        assert_eq!(l.frame_count, 150);
        assert!(l.anim.len() <= MAX_PREVIEW_FRAMES);
        let total: f32 = l.anim.iter().map(|a| a.1).sum();
        assert!((total - 6.0).abs() < 0.01, "the preview keeps the animation's length: {total}");
    }
}
