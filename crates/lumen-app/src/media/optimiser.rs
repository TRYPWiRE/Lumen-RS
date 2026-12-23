//! Image Optimiser and GIF Optimiser: open a file (or use the picture open in Lumen), shrink it with the
//! Compression slider or a target size, compare before and after, then save it or open it in Lumen.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{RichText, Vec2};
use serde_json::{json, Value};

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Image,
    Gif,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Image => "Image Optimiser",
            Kind::Gif => "GIF Optimiser",
        }
    }
    fn noun(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Gif => "GIF",
        }
    }
    /// "an image", "a GIF"
    fn a_noun(self) -> &'static str {
        match self {
            Kind::Image => "an image",
            Kind::Gif => "a GIF",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Kind::Image => "Pictures with see-through areas stay PNG (with fewer colours as compression rises); solid photos become JPEG, where compression also lowers the quality.",
            Kind::Gif => "Higher compression uses fewer colours and smaller frames, and above 60% drops every 2nd, 3rd or 4th frame (the timing is kept).",
        }
    }
    fn exts(self) -> &'static [&'static str] {
        match self {
            Kind::Image => IMAGE_EXTS,
            Kind::Gif => &["gif", "webp", "png"],
        }
    }
}

struct Source {
    path: Option<PathBuf>,
    name: String,
    bytes: Arc<Vec<u8>>,
}

struct Output {
    bytes: Arc<Vec<u8>>,
    ext: String,
    level: u32,
    met: bool,
    width: u64,
    height: u64,
    frames: u64,
}

pub struct Optimiser {
    pub open: bool,
    kind: Kind,
    logic: Logic,
    source: Option<Source>,
    size: SizeBox,
    level: u32,
    result: Option<Output>,
    before: AnimView,
    after: AnimView,
    work: Option<Work<Answer>>,
    /// The last thing that went wrong, or a note.
    message: Option<(String, bool)>,
    pub rect: Option<egui::Rect>,
    generation: u64,
}

impl HasOpen for Optimiser {
    fn set_open(&mut self) {
        self.open = true;
    }
}

const TARGETS_MIB: [u64; 8] = [1, 8, 10, 20, 25, 50, 100, 500];

impl Optimiser {
    pub fn new(kind: Kind, logic: Logic) -> Optimiser {
        Optimiser {
            open: true, kind, logic, source: None, size: SizeBox::default(), level: 40, result: None,
            before: AnimView::new(&format!("Open {} or drop it here", kind.a_noun())),
            after: AnimView::new("Press Optimise or a target size to see the result"),
            work: None, message: None, rect: None, generation: 0,
        }
    }

    fn load_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        match read_for_plugin(&path) {
            Ok(bytes) => {
                let name = file_name(&path);
                self.set_source(ctx, Source { path: Some(path), name, bytes: Arc::new(bytes) });
            }
            Err(e) => self.message = Some((e, true)),
        }
    }

    fn set_source(&mut self, ctx: &egui::Context, s: Source) {
        let kind = lumen_media::sniff(&s.bytes);
        if kind.is_none() {
            self.message = Some((format!("{} isn't a picture Lumen can read.", s.name), true));
            return;
        }
        if let Some(w) = self.work.take() {
            w.cancel();
        }
        self.generation += 1;
        self.before.load(ctx, &format!("opt-before-{}", self.generation), s.bytes.clone());
        self.after.clear();
        self.result = None;
        self.message = None;
        self.source = Some(s);
    }

    fn start(&mut self, ctx: &egui::Context, target: Option<u64>, square: Option<u32>) {
        let Some(src) = &self.source else { return };
        if let Some(w) = self.work.take() {
            w.cancel();
        }
        let mut j = json!({"level": self.level});
        if let Some(t) = target {
            j["target"] = t.into();
        }
        if let Some(sq) = square {
            j["square"] = sq.into();
        } else if let Some(s) = self.size.spec() {
            j["spec"] = s;
        }
        let logic = self.logic.clone();
        let bytes = src.bytes.clone();
        let label = if target.is_some() { "Finding the best quality that fits" } else { "Optimising" };
        self.message = None;
        self.work = Some(Work::start(ctx, label, move |p| logic.request("optimise", &j, &[&bytes], p)));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(w) = &self.work else { return };
        let Some(r) = w.poll() else { return };
        let cancelled = w.progress.is_cancelled();
        self.work = None;
        match r.and_then(|a| a) {
            Ok((j, mut files)) if !files.is_empty() => {
                let bytes = Arc::new(files.swap_remove(0));
                let n = |k: &str| j.get(k).and_then(Value::as_u64).unwrap_or(0);
                let out = Output {
                    ext: j.get("ext").and_then(Value::as_str).unwrap_or("png").to_string(),
                    level: n("level") as u32,
                    met: j.get("met").and_then(Value::as_bool).unwrap_or(true),
                    width: n("width"),
                    height: n("height"),
                    frames: n("frames"),
                    bytes: bytes.clone(),
                };
                if out.level > 0 {
                    self.level = out.level;
                }
                if !out.met {
                    self.message = Some((format!("Even at the strongest compression the result is {}, which is still over the target. This {} may have too many frames or too much detail - try trimming or shrinking it first.",
                                                 human_size(bytes.len() as u64), self.kind.noun()), true));
                }
                self.generation += 1;
                self.after.load(ctx, &format!("opt-after-{}", self.generation), bytes);
                self.result = Some(out);
            }
            Ok(_) => self.message = Some(("The plugin gave back nothing.".into(), true)),
            Err(_) if cancelled => self.message = Some(("Cancelled.".into(), false)),
            Err(e) => self.message = Some((e, true)),
        }
    }

    fn default_out(&self) -> PathBuf {
        let (Some(s), Some(r)) = (&self.source, &self.result) else { return pictures_dir().join("image-optimized.png") };
        let dir = s.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(pictures_dir);
        let stem = s.path.as_ref().map(|p| stem(p)).unwrap_or_else(|| s.name.clone());
        dir.join(format!("{stem}-optimized.{}", r.ext))
    }

    fn save(&mut self, to: Option<PathBuf>) {
        let Some(r) = &self.result else { return };
        let path = match to {
            Some(p) => p,
            None => unique_path(&self.default_out()),
        };
        self.message = Some(match write_file(&path, &r.bytes) {
            Ok(()) => (format!("Saved {}", path.display()), false),
            Err(e) => (e, true),
        });
    }

    pub fn window(&mut self, ctx: &egui::Context, host: &Host) -> (Option<WebAction>, Option<String>, bool) {
        self.poll(ctx);
        let theme = host.theme;
        let mut action = None;
        let mut toast = None;
        let mut open = self.open;
        let dropped = dropped_on(ctx, self.rect);
        let took = !dropped.is_empty();
        if let Some(p) = dropped.into_iter().next() {
            self.load_path(ctx, p);
        }
        let busy = self.work.is_some();
        let resp = tool_window(self.kind.title(), &mut open, ctx, [980.0, 700.0]).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                // ---------------------------------------------------------------- settings
                ui.vertical(|ui| {
                    ui.set_width(340.0);
                    egui::ScrollArea::vertical().id_salt("opt-left").show(ui, |ui| {
                        heading(ui, theme, "Source");
                        ui.horizontal(|ui| {
                            if primary(ui, theme, !busy, &format!("Open {}…", self.kind.noun())).clicked() {
                                if let Some(p) = pick_files(&format!("Choose {}", self.kind.a_noun()), "Pictures", self.kind.exts(), false).into_iter().next() {
                                    self.load_path(ctx, p);
                                }
                            }
                            if self.kind == Kind::Image && ui.add_enabled(!busy, egui::Button::new("Use Lumen Image")).on_hover_text("Optimise the picture that's open in Lumen now").clicked() {
                                match (host.lumen_image)() {
                                    Some((name, img)) => match lumen_media::encode_still(&img, "png", 0) {
                                        Ok(b) => self.set_source(ctx, Source { path: None, name, bytes: Arc::new(b) }),
                                        Err(e) => self.message = Some((e, true)),
                                    },
                                    None => self.message = Some(("Open or create a picture in Lumen first.".into(), true)),
                                }
                            }
                        });
                        match &self.source {
                            Some(s) => {
                                let mut info = format!("{} — {}", s.name, human_size(s.bytes.len() as u64));
                                if self.before.size.0 > 0 {
                                    info.push_str(&format!(", {} × {}", self.before.size.0, self.before.size.1));
                                }
                                if self.before.frame_count > 1 {
                                    info.push_str(&format!(", {} frames", self.before.frame_count));
                                }
                                ui.label(info);
                                if self.kind == Kind::Image && self.before.frame_count > 1 {
                                    dim(ui, theme, "This is animated: the Image Optimiser keeps the first frame. Use the GIF Optimiser to keep it moving.");
                                }
                            }
                            None => dim(ui, theme, &format!("No {} yet - open one or drop it on this window.", self.kind.noun())),
                        }

                        heading(ui, theme, "Output size");
                        self.size.ui(ui, &format!("opt-{}", self.kind.noun()));
                        dim(ui, theme, "With a size chosen, compression changes quality rather than dimensions.");

                        heading(ui, theme, "Compression");
                        ui.add(egui::Slider::new(&mut self.level, 1..=100).suffix("%"));
                        if primary(ui, theme, self.source.is_some() && !busy, "Optimise").clicked() {
                            self.start(ctx, None, None);
                        }
                        dim(ui, theme, self.kind.hint());

                        heading(ui, theme, "Target size");
                        dim(ui, theme, "Finds the best quality that fits.");
                        let can = self.source.is_some() && !busy;
                        ui.horizontal_wrapped(|ui| {
                            let (el, es) = lumen_media::tools::DISCORD_EMOJI;
                            let (sl, ss) = lumen_media::tools::DISCORD_STICKER;
                            if ui.add_enabled(can, egui::Button::new("Discord Emoji")).on_hover_text("Under 256 KB, 128 × 128").clicked() {
                                self.start(ctx, Some(el), Some(es));
                            }
                            if ui.add_enabled(can, egui::Button::new("Discord Sticker")).on_hover_text("Under 512 KB, 320 × 320").clicked() {
                                self.start(ctx, Some(sl), Some(ss));
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for m in TARGETS_MIB {
                                if ui.add_enabled(can, egui::Button::new(format!("{m} MB"))).on_hover_text(format!("Under {m} MiB")).clicked() {
                                    self.start(ctx, Some(m * lumen_media::MIB), None);
                                }
                            }
                        });

                        if let Some(w) = &self.work {
                            ui.add_space(6.0);
                            if progress_row(ui, w) {
                                w.cancel();
                            }
                        }

                        heading(ui, theme, "Result");
                        match (&self.result, &self.source) {
                            (Some(r), Some(s)) => {
                                ui.label(RichText::new(format!("{} {}", r.ext.to_uppercase(), size_change(r.bytes.len() as u64, s.bytes.len() as u64))).strong());
                                let mut d = format!("{} × {} at {}% compression", r.width, r.height, r.level);
                                if r.frames > 1 {
                                    d.push_str(&format!(", {} frames", r.frames));
                                }
                                dim(ui, theme, &d);
                                if !r.met {
                                    ui.colored_label(ui.visuals().warn_fg_color, "Over the target size");
                                }
                            }
                            _ => dim(ui, theme, "Nothing yet."),
                        }
                        ui.horizontal(|ui| {
                            let has = self.result.is_some() && !busy;
                            if primary(ui, theme, has, "Save").on_hover_text("Next to the original, with “-optimized” added to the name").clicked() {
                                self.save(None);
                            }
                            if ui.add_enabled(has, egui::Button::new("Save As…")).clicked() {
                                let ext = self.result.as_ref().map(|r| r.ext.clone()).unwrap_or_default();
                                if let Some(p) = save_dialog("Save the optimised file", &self.default_out(), &ext) {
                                    self.save(Some(p));
                                }
                            }
                            if ui.add_enabled(has, egui::Button::new("Open in Lumen")).clicked() {
                                if let (Some(r), Some(s)) = (&self.result, &self.source) {
                                    match open_action(&format!("{} (optimised)", s.path.as_ref().map(|p| stem(p)).unwrap_or_else(|| s.name.clone())), &r.bytes) {
                                        Ok(a) => action = Some(a),
                                        Err(e) => self.message = Some((e, true)),
                                    }
                                }
                            }
                        });
                        if let Some((m, err)) = &self.message {
                            ui.add_space(4.0);
                            if *err {
                                ui.colored_label(ui.visuals().error_fg_color, m);
                            } else {
                                ui.colored_label(theme.c("accent"), m);
                                if m.starts_with("Saved") {
                                    toast = Some(m.clone());
                                }
                            }
                        }
                    });
                });
                ui.separator();
                // ---------------------------------------------------------------- previews
                ui.vertical(|ui| {
                    let avail = ui.available_size();
                    let h = ((avail.y - 50.0) / 2.0).max(120.0);
                    let src_size = self.source.as_ref().map(|s| s.bytes.len() as u64).unwrap_or(0);
                    ui.label(RichText::new(if src_size > 0 { format!("Original — {}", human_size(src_size)) } else { "Original".into() }).color(theme.c("text_dim")));
                    self.before.show(ui, theme, Vec2::new(avail.x, h));
                    let after = self.result.as_ref().map(|r| format!("Optimised — {}", human_size(r.bytes.len() as u64))).unwrap_or_else(|| "Optimised".into());
                    ui.label(RichText::new(after).color(theme.c("text_dim")));
                    self.after.show(ui, theme, Vec2::new(avail.x, h));
                });
            });
        });
        self.rect = resp.map(|r| r.response.rect);
        if !open {
            if let Some(w) = self.work.take() {
                w.cancel();
            }
        }
        self.open = open;
        // a saved note is shown once as a toast too
        if toast.is_some() {
            if let Some((m, false)) = &mut self.message {
                if m.starts_with("Saved") {
                    *m = m.replacen("Saved", "✔ Saved", 1);
                }
            }
        }
        (action, toast.filter(|t| !t.starts_with("✔")), took)
    }
}
