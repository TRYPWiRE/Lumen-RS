//! WebP Flipbook: turn an animated WebP, or a flipbook / sprite-sheet picture, into an animated GIF (and PNG
//! frames). The plugin finds the grid; you can change it, and see the cells and the animation before saving.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{Color32, RichText, Stroke, Vec2};
use serde_json::{json, Value};

use super::*;

pub struct Flipbook {
    pub open: bool,
    logic: Logic,
    path: Option<PathBuf>,
    bytes: Option<Arc<Vec<u8>>>,
    animated: bool,
    cols: u32,
    rows: u32,
    by_rows: bool,
    fps: f32,
    resize: bool,
    rw: u32,
    rh: u32,
    transparency: bool,
    sheet: AnimView,
    result: AnimView,
    gif: Option<Arc<Vec<u8>>>,
    /// Settings the GIF in `gif` was made with.
    made_with: Option<Value>,
    detect: Option<Work<Answer>>,
    build: Option<(Work<Answer>, Purpose)>,
    message: Option<(String, bool)>,
    pub rect: Option<egui::Rect>,
    generation: u64,
}

#[derive(Clone)]
enum Purpose {
    Preview,
    Save(PathBuf),
    Frames(PathBuf),
}

impl HasOpen for Flipbook {
    fn set_open(&mut self) {
        self.open = true;
    }
}

impl Flipbook {
    pub fn new(logic: Logic) -> Flipbook {
        Flipbook {
            open: true, logic, path: None, bytes: None, animated: false, cols: 1, rows: 1, by_rows: true, fps: 12.0,
            resize: false, rw: 256, rh: 256, transparency: true, sheet: AnimView::new("Open a WebP or sprite sheet, or drop it here"),
            result: AnimView::new("The animation shows here"), gif: None, made_with: None, detect: None, build: None,
            message: None, rect: None, generation: 0,
        }
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        let bytes = match read_for_plugin(&path) {
            Ok(b) if lumen_media::sniff(&b).is_some() => Arc::new(b),
            Ok(_) => return self.message = Some((format!("{} isn't a picture Lumen can read.", file_name(&path)), true)),
            Err(e) => return self.message = Some((e, true)),
        };
        self.generation += 1;
        self.sheet.load(ctx, &format!("flip-sheet-{}", self.generation), bytes.clone());
        self.result.clear();
        self.gif = None;
        self.made_with = None;
        self.message = None;
        let logic = self.logic.clone();
        let b2 = bytes.clone();
        self.detect = Some(Work::start(ctx, "Looking for a grid", move |p| logic.request("detect", &json!({}), &[&b2], p)));
        self.bytes = Some(bytes);
        self.path = Some(path);
    }

    fn settings(&self, gif: bool, png_frames: bool) -> Value {
        let mut j = json!({"cols": self.cols, "rows": self.rows, "by_rows": self.by_rows, "fps": self.fps,
                           "transparency": self.transparency, "gif": gif, "png_frames": png_frames});
        if self.resize {
            j["resize"] = json!({"w": self.rw, "h": self.rh});
        }
        j
    }

    fn start(&mut self, ctx: &egui::Context, purpose: Purpose) {
        let Some(bytes) = self.bytes.clone() else { return };
        let frames = matches!(purpose, Purpose::Frames(_));
        let j = self.settings(!frames, frames);
        let logic = self.logic.clone();
        if !matches!(purpose, Purpose::Preview) {
            self.message = None;
        }
        let label = if frames { "Making PNG frames" } else { "Making the GIF" };
        let j2 = j.clone();
        self.made_with = Some(j);
        self.build = Some((Work::start(ctx, label, move |p| logic.request("build", &j2, &[&bytes], p)), purpose));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(w) = &self.detect {
            if let Some(r) = w.poll() {
                self.detect = None;
                match r.and_then(|a| a) {
                    Ok((j, _)) => {
                        let n = |k: &str| j.get(k).and_then(Value::as_u64).unwrap_or(1) as u32;
                        self.animated = j.get("animated").and_then(Value::as_bool).unwrap_or(false);
                        self.cols = n("cols").max(1);
                        self.rows = n("rows").max(1);
                        let (w, h) = (n("width"), n("height"));
                        self.rw = (w / self.cols).max(1);
                        self.rh = (h / self.rows).max(1);
                        self.message = Some((if self.animated {
                            format!("Animated WebP with {} frames - it will be converted as it is.", n("frames"))
                        } else if self.cols * self.rows > 1 {
                            format!("Found a {} × {} grid ({} frames). Change it below if it's wrong.", self.cols, self.rows, self.cols * self.rows)
                        } else {
                            "No grid found - set the columns and rows below.".into()
                        }, false));
                        self.start(ctx, Purpose::Preview);
                    }
                    Err(e) => self.message = Some((e, true)),
                }
            }
        }
        let Some((w, _)) = &self.build else { return };
        let Some(r) = w.poll() else { return };
        let cancelled = w.progress.is_cancelled();
        let (_, purpose) = self.build.take().unwrap();
        match r.and_then(|a| a) {
            Ok((j, files)) => {
                let frames = j.get("frames").and_then(Value::as_u64).unwrap_or(0);
                match purpose {
                    Purpose::Preview | Purpose::Save(_) if !files.is_empty() && !files[0].is_empty() => {
                        let gif = Arc::new(files.into_iter().next().unwrap());
                        self.generation += 1;
                        self.result.load(ctx, &format!("flip-gif-{}", self.generation), gif.clone());
                        if let Purpose::Save(p) = purpose {
                            self.message = Some(match write_file(&p, &gif) {
                                Ok(()) => (format!("Saved {} ({} frames, {})", p.display(), frames, human_size(gif.len() as u64)), false),
                                Err(e) => (e, true),
                            });
                        }
                        self.gif = Some(gif);
                    }
                    Purpose::Frames(dir) => {
                        let folder = unique_path(&dir.join(format!("{}_frames", self.path.as_ref().map(|p| stem(p)).unwrap_or_default())));
                        let r = std::fs::create_dir_all(&folder).map_err(|e| e.to_string()).and_then(|_| {
                            for (i, f) in files.iter().skip(1).enumerate() {
                                write_file(&folder.join(format!("frame_{:04}.png", i + 1)), f)?;
                            }
                            Ok(())
                        });
                        self.message = Some(match r {
                            Ok(()) => (format!("Saved {} PNG frames in {}", files.len().saturating_sub(1), folder.display()), false),
                            Err(e) => (e, true),
                        });
                    }
                    _ => self.message = Some(("The plugin gave back nothing.".into(), true)),
                }
            }
            Err(_) if cancelled => self.message = Some(("Cancelled.".into(), false)),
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
        if let Some(p) = dropped.into_iter().next() {
            self.load(ctx, p);
        }
        let busy = self.build.is_some() || self.detect.is_some();
        let resp = tool_window("WebP Flipbook", &mut open, ctx, [1000.0, 680.0]).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(320.0);
                    egui::ScrollArea::vertical().id_salt("flip-left").show(ui, |ui| {
                        heading(ui, theme, "Source");
                        if primary(ui, theme, !busy, "Open WebP or sheet…").clicked() {
                            if let Some(p) = pick_files("Choose a WebP or sprite sheet", "Pictures", &["webp", "png", "gif", "jpg", "jpeg", "bmp"], false).into_iter().next() {
                                self.load(ctx, p);
                            }
                        }
                        if let Some(p) = &self.path {
                            ui.label(format!("{} — {} × {}", file_name(p), self.sheet.size.0, self.sheet.size.1));
                        }
                        let before = self.settings(true, false);
                        if !self.animated {
                            heading(ui, theme, "Grid");
                            egui::Grid::new("flip-grid").num_columns(2).show(ui, |ui| {
                                ui.label("Columns");
                                ui.add(egui::DragValue::new(&mut self.cols).range(1..=64));
                                ui.end_row();
                                ui.label("Rows");
                                ui.add(egui::DragValue::new(&mut self.rows).range(1..=64));
                                ui.end_row();
                                ui.label("Order");
                                ui.horizontal(|ui| {
                                    ui.radio_value(&mut self.by_rows, true, "Across");
                                    ui.radio_value(&mut self.by_rows, false, "Down");
                                });
                                ui.end_row();
                                ui.label("Speed");
                                ui.add(egui::Slider::new(&mut self.fps, 1.0..=60.0).suffix(" fps"));
                                ui.end_row();
                            });
                            let (w, h) = self.sheet.size;
                            if w > 0 && (w % self.cols != 0 || h % self.rows != 0) {
                                ui.colored_label(ui.visuals().warn_fg_color, format!("{w} × {h} doesn't divide into {} × {} evenly.", self.cols, self.rows));
                            }
                        }
                        heading(ui, theme, "Output");
                        ui.checkbox(&mut self.resize, "Resize frames");
                        if self.resize {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.rw).range(1..=8192).suffix(" px"));
                                ui.label("×");
                                ui.add(egui::DragValue::new(&mut self.rh).range(1..=8192).suffix(" px"));
                            });
                        }
                        ui.checkbox(&mut self.transparency, "Keep the see-through background");
                        // settings changed: refresh the preview (once nothing is running)
                        if self.bytes.is_some() && self.settings(true, false) != before && !busy {
                            self.start(ctx, Purpose::Preview);
                        }
                        ui.add_space(8.0);
                        let has = self.bytes.is_some() && !busy;
                        ui.horizontal(|ui| {
                            if primary(ui, theme, has, "Save GIF…").clicked() {
                                let base = self.path.as_ref().map(|p| p.with_extension("gif")).unwrap_or_else(|| pictures_dir().join("flipbook.gif"));
                                if let Some(p) = save_dialog("Save the GIF", &unique_path(&base), "gif") {
                                    self.start(ctx, Purpose::Save(p));
                                }
                            }
                            if ui.add_enabled(has, egui::Button::new("Export PNG frames…")).clicked() {
                                if let Some(d) = pick_folder("Save the PNG frames in") {
                                    self.start(ctx, Purpose::Frames(d));
                                }
                            }
                        });
                        if ui.add_enabled(self.gif.is_some() && !busy, egui::Button::new("Open first frame in Lumen")).clicked() {
                            if let Some(g) = &self.gif {
                                match open_action(&self.path.as_ref().map(|p| stem(p)).unwrap_or_default(), g) {
                                    Ok(a) => action = Some(a),
                                    Err(e) => self.message = Some((e, true)),
                                }
                            }
                        }
                        if let Some(w) = &self.detect {
                            progress_row(ui, w);
                        }
                        if let Some((w, _)) = &self.build {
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
                    let h = ((avail.y - 50.0) / 2.0).max(120.0);
                    ui.label(RichText::new("Sheet").color(theme.c("text_dim")));
                    let r = self.sheet.show(ui, theme, Vec2::new(avail.x, h));
                    // the grid over the sheet
                    if let (Some(r), false) = (r, self.animated) {
                        let p = ui.painter();
                        let s = Stroke::new(1.5_f32, Color32::from_rgb(16, 220, 120));
                        for c in 1..self.cols {
                            let x = r.left() + r.width() * c as f32 / self.cols as f32;
                            p.line_segment([egui::pos2(x, r.top()), egui::pos2(x, r.bottom())], s);
                        }
                        for k in 1..self.rows {
                            let y = r.top() + r.height() * k as f32 / self.rows as f32;
                            p.line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], s);
                        }
                        p.rect_stroke(r, 0.0, s, egui::StrokeKind::Inside);
                    }
                    ui.label(RichText::new(self.gif.as_ref().map(|g| format!("GIF — {}", human_size(g.len() as u64))).unwrap_or_else(|| "GIF".into())).color(theme.c("text_dim")));
                    self.result.show(ui, theme, Vec2::new(avail.x, h));
                });
            });
        });
        self.rect = resp.map(|r| r.response.rect);
        self.open = open;
        (action, None, took)
    }
}
