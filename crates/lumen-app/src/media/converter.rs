//! Batch Converter and WebP to GIF: a queue of files converted one after another, each saved next to its
//! original (or in a folder you choose) without ever overwriting anything.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{RichText, Vec2};
use serde_json::{json, Value};

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Batch,
    WebpToGif,
}

const MAX_QUEUE: usize = 50;

enum State {
    Waiting,
    Working,
    Done { out: PathBuf, size: u64 },
    Failed(String),
}

struct Row {
    path: PathBuf,
    size: u64,
    state: State,
}

pub struct Converter {
    pub open: bool,
    kind: Kind,
    logic: Logic,
    rows: Vec<Row>,
    /// Index into lumen_media::tools::OUTPUT_FORMATS.
    format: usize,
    quality: u8,
    lossless: bool,
    keep_animation: bool,
    size: SizeBox,
    // WebP to GIF
    gif_quality: u32,
    frames_pct: u32,
    keep_width: bool,
    width: u32,
    /// None = next to each original.
    folder: Option<PathBuf>,
    running: Option<(usize, Work<Answer>)>,
    stop: bool,
    preview: AnimView,
    previewing: Option<usize>,
    message: Option<(String, bool)>,
    pub rect: Option<egui::Rect>,
    generation: u64,
}

impl HasOpen for Converter {
    fn set_open(&mut self) {
        self.open = true;
    }
}

impl Converter {
    pub fn new(kind: Kind, logic: Logic) -> Converter {
        Converter {
            open: true, kind, logic, rows: Vec::new(), format: 0, quality: 90, lossless: false, keep_animation: true, size: SizeBox::default(),
            gif_quality: 80, frames_pct: 100, keep_width: true, width: 400, folder: None, running: None, stop: false,
            preview: AnimView::new("Pick a file to preview it"), previewing: None, message: None, rect: None, generation: 0,
        }
    }

    fn title(&self) -> &'static str {
        match self.kind {
            Kind::Batch => "Batch Converter",
            Kind::WebpToGif => "WebP to GIF",
        }
    }

    fn accepts(&self, p: &std::path::Path) -> bool {
        match self.kind {
            Kind::Batch => is_image(p),
            Kind::WebpToGif => p.extension().is_some_and(|e| e.eq_ignore_ascii_case("webp")),
        }
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        let mut skipped = 0;
        let mut full = false;
        for p in paths {
            let p = if p.is_dir() {
                // a dropped folder: its pictures (not sub-folders)
                let mut inner: Vec<PathBuf> = std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()).filter(|q| q.is_file() && self.accepts(q)).collect();
                inner.sort();
                for q in inner {
                    if self.rows.len() >= MAX_QUEUE {
                        full = true;
                        break;
                    }
                    if !self.rows.iter().any(|r| r.path == q) {
                        let size = std::fs::metadata(&q).map(|m| m.len()).unwrap_or(0);
                        self.rows.push(Row { path: q, size, state: State::Waiting });
                    }
                }
                continue;
            } else {
                p
            };
            if !self.accepts(&p) {
                skipped += 1;
                continue;
            }
            if self.rows.len() >= MAX_QUEUE {
                full = true;
                break;
            }
            if !self.rows.iter().any(|r| r.path == p) {
                let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                self.rows.push(Row { path: p, size, state: State::Waiting });
            }
        }
        self.message = match (full, skipped) {
            (true, _) => Some((format!("The queue holds {MAX_QUEUE} files at a time."), true)),
            (_, n) if n > 0 => Some((format!("{n} file{} skipped - not {}.", if n == 1 { "" } else { "s" },
                                             if self.kind == Kind::WebpToGif { "a WebP" } else { "a picture" }), true)),
            _ => None,
        };
    }

    fn out_ext(&self) -> &'static str {
        match self.kind {
            Kind::Batch => lumen_media::tools::OUTPUT_FORMATS[self.format].0,
            Kind::WebpToGif => "gif",
        }
    }

    fn request(&self) -> (&'static str, Value) {
        match self.kind {
            Kind::Batch => {
                // quality 100 tells the plugin to write lossless WebP
                let q = if self.out_ext() == "webp" && self.lossless { 100 } else { self.quality.min(if self.out_ext() == "webp" { 99 } else { 100 }) };
                let mut j = json!({"format": self.out_ext(), "quality": q, "keep_animation": self.keep_animation});
                if let Some(s) = self.size.spec() {
                    j["spec"] = s;
                }
                ("convert", j)
            }
            Kind::WebpToGif => {
                let mut j = json!({"quality": self.gif_quality, "frames": self.frames_pct});
                if !self.keep_width {
                    j["width"] = self.width.into();
                }
                ("convert", j)
            }
        }
    }

    /// Start the next waiting file, if any.
    fn next(&mut self, ctx: &egui::Context) {
        if self.running.is_some() || self.stop {
            self.stop = false;
            return;
        }
        let Some(i) = self.rows.iter().position(|r| matches!(r.state, State::Waiting)) else { return };
        let path = self.rows[i].path.clone();
        let (cmd, j) = self.request();
        let logic = self.logic.clone();
        self.rows[i].state = State::Working;
        let label = format!("Converting {}", file_name(&path));
        self.running = Some((i, Work::start(ctx, label, move |p| {
            let bytes = read_for_plugin(&path)?;
            logic.request(cmd, &j, &[&bytes], p)
        })));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some((i, w)) = &self.running else { return };
        let Some(r) = w.poll() else { return };
        let (i, cancelled) = (*i, w.progress.is_cancelled());
        self.running = None;
        let ext = self.out_ext();
        let state = match r.and_then(|a| a) {
            Ok((_, files)) if !files.is_empty() => {
                let src = &self.rows[i].path;
                let dir = self.folder.clone().or_else(|| src.parent().map(|d| d.to_path_buf())).unwrap_or_else(pictures_dir);
                let target = unique_path(&dir.join(format!("{}.{ext}", stem(src))));
                match write_file(&target, &files[0]) {
                    Ok(()) => State::Done { out: target, size: files[0].len() as u64 },
                    Err(e) => State::Failed(e),
                }
            }
            Ok(_) => State::Failed("The plugin gave back nothing.".into()),
            Err(_) if cancelled => State::Waiting,
            Err(e) => State::Failed(e),
        };
        self.rows[i].state = state;
        if cancelled {
            self.stop = true;
        }
        self.next(ctx);
        if self.running.is_none() {
            let done = self.rows.iter().filter(|r| matches!(r.state, State::Done { .. })).count();
            let failed = self.rows.iter().filter(|r| matches!(r.state, State::Failed(_))).count();
            if done + failed > 0 && !cancelled {
                self.message = Some((format!("Finished: {done} converted{}.", if failed > 0 { format!(", {failed} failed") } else { String::new() }), failed > 0));
            }
        }
    }

    fn show_preview(&mut self, ctx: &egui::Context, i: usize) {
        let path = match &self.rows[i].state {
            State::Done { out, .. } => out.clone(),
            _ => self.rows[i].path.clone(),
        };
        match read_for_plugin(&path) {
            Ok(b) => {
                self.generation += 1;
                self.preview.load(ctx, &format!("conv-{}", self.generation), Arc::new(b));
                self.previewing = Some(i);
            }
            Err(e) => self.message = Some((e, true)),
        }
    }

    pub fn window(&mut self, ctx: &egui::Context, host: &Host) -> (Option<WebAction>, Option<String>, bool) {
        self.poll(ctx);
        let theme = host.theme;
        let mut action = None;
        let mut open = self.open;
        let dropped = dropped_on(ctx, self.rect);
        let took = !dropped.is_empty();
        if took {
            self.add(dropped);
        }
        let busy = self.running.is_some();
        let resp = tool_window(self.title(), &mut open, ctx, [980.0, 680.0]).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(330.0);
                    egui::ScrollArea::vertical().id_salt("conv-left").show(ui, |ui| {
                        heading(ui, theme, "Files");
                        ui.horizontal(|ui| {
                            let (label, exts): (&str, &[&str]) = match self.kind {
                                Kind::Batch => ("Add pictures…", IMAGE_EXTS),
                                Kind::WebpToGif => ("Add WebPs…", &["webp"]),
                            };
                            if primary(ui, theme, !busy, label).clicked() {
                                let picked = pick_files("Choose files to convert", "Pictures", exts, true);
                                self.add(picked);
                            }
                            if ui.add_enabled(!busy && !self.rows.is_empty(), egui::Button::new("Clear")).clicked() {
                                self.rows.clear();
                                self.preview.clear();
                                self.previewing = None;
                            }
                        });
                        dim(ui, theme, &format!("Or drop files or a folder here (up to {MAX_QUEUE})."));
                        match self.kind {
                            Kind::Batch => {
                                heading(ui, theme, "Convert to");
                                egui::ComboBox::from_id_salt("conv-format").width(200.0)
                                    .selected_text(lumen_media::tools::OUTPUT_FORMATS[self.format].1).show_ui(ui, |ui| {
                                        for (i, (_, name)) in lumen_media::tools::OUTPUT_FORMATS.iter().enumerate() {
                                            ui.selectable_value(&mut self.format, i, *name);
                                        }
                                    });
                                match self.out_ext() {
                                    "jpg" => {
                                        ui.add(egui::Slider::new(&mut self.quality, 1..=100).text("Quality"));
                                        dim(ui, theme, "JPEG has no see-through parts: they become white.");
                                    }
                                    "webp" => {
                                        ui.checkbox(&mut self.lossless, "Lossless (exact, but bigger files)");
                                        if !self.lossless {
                                            ui.add(egui::Slider::new(&mut self.quality, 1..=99).text("Quality"));
                                        }
                                    }
                                    "bmp" => dim(ui, theme, "BMP has no see-through parts: they become white."),
                                    "ico" => dim(ui, theme, "Icons get every size up to 256 × 256."),
                                    _ => {}
                                }
                                if matches!(self.out_ext(), "gif" | "webp") {
                                    ui.checkbox(&mut self.keep_animation, "Keep animations moving");
                                } else {
                                    dim(ui, theme, "Animations become their first frame.");
                                }
                                heading(ui, theme, "Size");
                                self.size.ui(ui, "conv");
                            }
                            Kind::WebpToGif => {
                                heading(ui, theme, "GIF settings");
                                ui.add(egui::Slider::new(&mut self.gif_quality, 1..=100).text("Quality").suffix("%"))
                                    .on_hover_text("More colours and smoother shading at higher quality");
                                ui.add(egui::Slider::new(&mut self.frames_pct, 10..=100).text("Frames").suffix("%"))
                                    .on_hover_text("Fewer frames = smaller file; the speed stays the same");
                                ui.checkbox(&mut self.keep_width, "Keep the width");
                                if !self.keep_width {
                                    ui.add(egui::Slider::new(&mut self.width, 32..=1600).text("Width").suffix(" px"));
                                }
                            }
                        }
                        heading(ui, theme, "Save to");
                        ui.horizontal(|ui| {
                            let mut same = self.folder.is_none();
                            if ui.radio_value(&mut same, true, "Next to the originals").clicked() {
                                self.folder = None;
                            }
                            if ui.radio_value(&mut same, false, "A folder…").clicked() {
                                if let Some(f) = pick_folder("Save converted files in") {
                                    self.folder = Some(f);
                                }
                            }
                        });
                        if let Some(f) = &self.folder {
                            dim(ui, theme, &f.display().to_string());
                        }
                        dim(ui, theme, "Nothing is overwritten: names get (2), (3)… if taken.");
                        ui.add_space(8.0);
                        let waiting = self.rows.iter().any(|r| matches!(r.state, State::Waiting));
                        let again = self.rows.iter().any(|r| !matches!(r.state, State::Waiting));
                        ui.horizontal(|ui| {
                            if primary(ui, theme, !busy && waiting, "Convert All").clicked() {
                                self.message = None;
                                self.next(ctx);
                            }
                            if ui.add_enabled(!busy && again, egui::Button::new("Convert Again")).on_hover_text("With the current settings, as new files").clicked() {
                                for r in &mut self.rows {
                                    r.state = State::Waiting;
                                }
                                self.message = None;
                                self.next(ctx);
                            }
                        });
                        if let Some((_, w)) = &self.running {
                            if progress_row(ui, w) {
                                w.cancel();
                            }
                        }
                        if let Some((m, err)) = &self.message {
                            if *err {
                                ui.colored_label(ui.visuals().error_fg_color, m);
                            } else {
                                ui.colored_label(theme.c("accent"), m);
                            }
                        }
                    });
                });
                ui.separator();
                ui.vertical(|ui| {
                    let avail = ui.available_size();
                    let list_h = (avail.y * 0.5).max(140.0);
                    egui::ScrollArea::vertical().id_salt("conv-rows").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                        if self.rows.is_empty() {
                            dim(ui, theme, "No files yet.");
                        }
                        let mut remove = None;
                        let mut preview = None;
                        for (i, r) in self.rows.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let sel = self.previewing == Some(i);
                                if ui.selectable_label(sel, file_name(&r.path)).on_hover_text(r.path.display().to_string()).clicked() {
                                    preview = Some(i);
                                }
                                ui.label(RichText::new(human_size(r.size)).color(theme.c("text_dim")).small());
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    match &r.state {
                                        State::Waiting => {
                                            if ui.add_enabled(!busy, egui::Button::new("🗙").small()).on_hover_text("Remove").clicked() {
                                                remove = Some(i);
                                            }
                                            ui.label(RichText::new("Waiting").color(theme.c("text_dim")));
                                        }
                                        State::Working => {
                                            ui.spinner();
                                        }
                                        State::Done { out, size } => {
                                            if ui.small_button("Open in Lumen").clicked() {
                                                match std::fs::read(out).map_err(|e| e.to_string()).and_then(|b| open_action(&stem(out), &b)) {
                                                    Ok(a) => action = Some(a),
                                                    Err(e) => self.message = Some((e, true)),
                                                }
                                            }
                                            ui.colored_label(theme.c("accent"), format!("✔ {}", size_change(*size, r.size)))
                                                .on_hover_text(format!("Saved as {}", out.display()));
                                        }
                                        State::Failed(e) => {
                                            ui.colored_label(ui.visuals().error_fg_color, "Failed").on_hover_text(e);
                                        }
                                    }
                                });
                            });
                            if let State::Failed(e) = &r.state {
                                ui.label(RichText::new(e).small().color(ui.visuals().error_fg_color));
                            }
                        }
                        if let Some(i) = remove {
                            self.rows.remove(i);
                            if self.previewing == Some(i) {
                                self.preview.clear();
                                self.previewing = None;
                            }
                        }
                        if let Some(i) = preview {
                            self.show_preview(ctx, i);
                        }
                    });
                    ui.add_space(6.0);
                    let rest = ui.available_size();
                    self.preview.show(ui, theme, Vec2::new(rest.x, (rest.y - 8.0).max(120.0)));
                });
            });
        });
        self.rect = resp.map(|r| r.response.rect);
        if !open {
            if let Some((_, w)) = &self.running {
                w.cancel();
            }
        }
        self.open = open;
        (action, None, took)
    }
}
