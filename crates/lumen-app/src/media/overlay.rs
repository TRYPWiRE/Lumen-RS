//! Overlay Studio: put one picture over another. Animated GIFs and WebPs keep moving (both of them, if both
//! move). Drag the forefront or snap it to nine places, scale it, fade it, then save a GIF, WebP or PNG.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{Color32, RichText, Vec2};
use serde_json::{json, Value};

use super::*;

const SNAPS: [&str; 9] = ["Top left", "Top centre", "Top right", "Middle left", "Centre", "Middle right", "Bottom left", "Bottom centre", "Bottom right"];
const FORMATS: [(&str, &str); 3] = [("gif", "GIF"), ("webp", "WebP (lossless)"), ("png", "PNG (still)")];

struct Pic {
    path: PathBuf,
    bytes: Arc<Vec<u8>>,
    view: AnimView,
}

pub struct Overlay {
    pub open: bool,
    logic: Logic,
    bg: Option<Pic>,
    fg: Option<Pic>,
    x: f64,
    y: f64,
    scale: f64,
    opacity: f64,
    animate: bool,
    format: usize,
    snapped: Option<usize>,
    work: Option<(Work<Answer>, Option<PathBuf>)>,
    message: Option<(String, bool)>,
    pub rect: Option<egui::Rect>,
    generation: u64,
}

impl HasOpen for Overlay {
    fn set_open(&mut self) {
        self.open = true;
    }
}

impl Overlay {
    pub fn new(logic: Logic) -> Overlay {
        Overlay { open: true, logic, bg: None, fg: None, x: 0.0, y: 0.0, scale: 1.0, opacity: 1.0, animate: true, format: 0,
                  snapped: Some(8), work: None, message: None, rect: None, generation: 0 }
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf, background: bool) {
        let bytes = match read_for_plugin(&path) {
            Ok(b) if lumen_media::sniff(&b).is_some() => Arc::new(b),
            Ok(_) => return self.message = Some((format!("{} isn't a picture Lumen can read.", file_name(&path)), true)),
            Err(e) => return self.message = Some((e, true)),
        };
        self.generation += 1;
        let mut view = AnimView::new("");
        view.load(ctx, &format!("ov-{}-{}", if background { "bg" } else { "fg" }, self.generation), bytes.clone());
        let pic = Pic { path, bytes, view };
        if background {
            self.bg = Some(pic);
        } else {
            self.fg = Some(pic);
            self.scale = 1.0;
        }
        self.message = None;
    }

    /// Snap once both sizes are known.
    fn apply_snap(&mut self) {
        let (Some(i), Some(bg), Some(fg)) = (self.snapped, &self.bg, &self.fg) else { return };
        if bg.view.size.0 == 0 || fg.view.size.0 == 0 {
            return;
        }
        let fs = ((fg.view.size.0 as f64 * self.scale).round() as u32, (fg.view.size.1 as f64 * self.scale).round() as u32);
        let (x, y) = lumen_media::tools::snap(i, bg.view.size, fs);
        self.x = x as f64;
        self.y = y as f64;
    }

    fn compose(&mut self, ctx: &egui::Context, fmt: &str, to: Option<PathBuf>) {
        let Some(bg) = &self.bg else { return };
        let files: Vec<Arc<Vec<u8>>> = std::iter::once(bg.bytes.clone()).chain(self.fg.as_ref().map(|f| f.bytes.clone())).collect();
        let j = json!({"x": self.x, "y": self.y, "scale": self.scale, "opacity": self.opacity, "animate": self.animate, "format": fmt});
        let logic = self.logic.clone();
        self.message = None;
        self.work = Some((Work::start(ctx, "Putting it together", move |p| {
            let refs: Vec<&[u8]> = files.iter().map(|f| f.as_slice()).collect();
            logic.request("compose", &j, &refs, p)
        }), to));
    }

    fn poll(&mut self) -> Option<WebAction> {
        let (w, _) = self.work.as_ref()?;
        let r = w.poll()?;
        let cancelled = w.progress.is_cancelled();
        let (_, to) = self.work.take().unwrap();
        match r.and_then(|a| a) {
            Ok((j, files)) if !files.is_empty() => {
                let frames = j.get("frames").and_then(Value::as_u64).unwrap_or(1);
                match to {
                    Some(p) => self.message = Some(match write_file(&p, &files[0]) {
                        Ok(()) => (format!("Saved {} ({} frame{}, {})", p.display(), frames, if frames == 1 { "" } else { "s" }, human_size(files[0].len() as u64)), false),
                        Err(e) => (e, true),
                    }),
                    None => {
                        let name = self.bg.as_ref().map(|b| format!("{} overlay", stem(&b.path))).unwrap_or_default();
                        match open_action(&name, &files[0]) {
                            Ok(a) => return Some(a),
                            Err(e) => self.message = Some((e, true)),
                        }
                    }
                }
            }
            Ok(_) => self.message = Some(("The plugin gave back nothing.".into(), true)),
            Err(_) if cancelled => self.message = Some(("Cancelled.".into(), false)),
            Err(e) => self.message = Some((e, true)),
        }
        None
    }

    pub fn window(&mut self, ctx: &egui::Context, host: &Host) -> (Option<WebAction>, Option<String>, bool) {
        let mut action = self.poll();
        let theme = host.theme;
        let mut open = self.open;
        let dropped = dropped_on(ctx, self.rect);
        let took = !dropped.is_empty();
        for p in dropped.into_iter().take(2) {
            // the first picture dropped is the background, then the forefront
            let bg = self.bg.is_none();
            self.load(ctx, p, bg);
        }
        if self.snapped.is_some() {
            self.apply_snap();
        }
        let busy = self.work.is_some();
        let resp = tool_window("Overlay Studio", &mut open, ctx, [1000.0, 680.0]).show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    egui::ScrollArea::vertical().id_salt("ov-left").show(ui, |ui| {
                        for (background, title) in [(true, "Background"), (false, "Forefront")] {
                            heading(ui, theme, title);
                            ui.horizontal(|ui| {
                                if ui.add_enabled(!busy, egui::Button::new(format!("Open {}…", title.to_lowercase()))).clicked() {
                                    if let Some(p) = pick_files(&format!("Choose the {}", title.to_lowercase()), "Pictures", IMAGE_EXTS, false).into_iter().next() {
                                        self.load(ctx, p, background);
                                    }
                                }
                                if !background && self.fg.is_some() && ui.add_enabled(!busy, egui::Button::new("Remove")).clicked() {
                                    self.fg = None;
                                }
                            });
                            let pic = if background { &self.bg } else { &self.fg };
                            if let Some(p) = pic {
                                let mut t = format!("{} — {} × {}", file_name(&p.path), p.view.size.0, p.view.size.1);
                                if p.view.frame_count > 1 {
                                    t.push_str(&format!(", {} frames", p.view.frame_count));
                                }
                                dim(ui, theme, &t);
                            }
                        }
                        heading(ui, theme, "Position");
                        egui::Grid::new("ov-snaps").spacing([4.0, 4.0]).show(ui, |ui| {
                            for i in 0..9 {
                                let on = self.snapped == Some(i);
                                let (r, resp) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::click());
                                let p = ui.painter();
                                let bg = if on { theme.c("accent") } else if resp.hovered() { theme.c("button_hover") } else { theme.c("button") };
                                p.rect_filled(r, 6.0, bg);
                                // a small square showing where the forefront goes
                                let inner = r.shrink(7.0);
                                let (cx, cy) = ((i % 3) as f32 / 2.0, (i / 3) as f32 / 2.0);
                                let c = egui::pos2(inner.left() + inner.width() * cx, inner.top() + inner.height() * cy);
                                let fg = if on { theme.c("accent_text") } else { theme.c("text") };
                                p.rect_stroke(inner, 2.0, egui::Stroke::new(1.0_f32, fg.gamma_multiply(0.5)), egui::StrokeKind::Middle);
                                p.rect_filled(egui::Rect::from_center_size(c, Vec2::splat(7.0)), 1.5, fg);
                                if resp.on_hover_text(SNAPS[i]).clicked() {
                                    self.snapped = Some(i);
                                }
                                if i % 3 == 2 {
                                    ui.end_row();
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            let a = ui.add(egui::DragValue::new(&mut self.x).prefix("x ").suffix(" px")).changed();
                            let b = ui.add(egui::DragValue::new(&mut self.y).prefix("y ").suffix(" px")).changed();
                            if a || b {
                                self.snapped = None;
                            }
                        });
                        dim(ui, theme, "Or drag the forefront in the preview.");
                        ui.add(egui::Slider::new(&mut self.scale, 0.05..=4.0).text("Scale").custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                            .custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
                        ui.add(egui::Slider::new(&mut self.opacity, 0.0..=1.0).text("Opacity").custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                            .custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)));
                        heading(ui, theme, "Output");
                        ui.checkbox(&mut self.animate, "Keep animations moving");
                        egui::ComboBox::from_id_salt("ov-fmt").selected_text(FORMATS[self.format].1).show_ui(ui, |ui| {
                            for (i, f) in FORMATS.iter().enumerate() {
                                ui.selectable_value(&mut self.format, i, f.1);
                            }
                        });
                        ui.add_space(8.0);
                        let has = self.bg.is_some() && !busy;
                        ui.horizontal(|ui| {
                            if primary(ui, theme, has, "Save…").clicked() {
                                let ext = FORMATS[self.format].0;
                                let base = self.bg.as_ref().map(|b| b.path.with_file_name(format!("{}-overlay.{ext}", stem(&b.path)))).unwrap_or_default();
                                if let Some(p) = save_dialog("Save the result", &unique_path(&base), ext) {
                                    self.compose(ctx, ext, Some(p));
                                }
                            }
                            if ui.add_enabled(has, egui::Button::new("Open in Lumen")).clicked() {
                                self.compose(ctx, "png", None);
                            }
                        });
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
                // the live preview, drawn here (the real result is made by the plugin when you save)
                ui.vertical(|ui| {
                    let avail = ui.available_size() - Vec2::new(0.0, 22.0);
                    let Some(bg) = self.bg.as_mut() else {
                        let (r, _) = ui.allocate_exact_size(avail, egui::Sense::hover());
                        ui.painter().rect_filled(r, 8.0, theme.c("pasteboard"));
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "Open a background, or drop pictures here", egui::FontId::proportional(14.0), theme.c("text_dim"));
                        return;
                    };
                    let Some(img_rect) = bg.view.show(ui, theme, avail) else { return };
                    let k = img_rect.width() / bg.view.size.0.max(1) as f32;
                    if let Some(fg) = self.fg.as_mut() {
                        if let Some(tex) = fg.view.frame_now(ctx) {
                            let size = Vec2::new(fg.view.size.0 as f32, fg.view.size.1 as f32) * self.scale as f32 * k;
                            let r = egui::Rect::from_min_size(img_rect.min + Vec2::new(self.x as f32, self.y as f32) * k, size);
                            let p = ui.painter_at(img_rect);
                            p.image(tex, r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::from_white_alpha((self.opacity * 255.0) as u8));
                            p.rect_stroke(r, 0.0, egui::Stroke::new(1.0_f32, theme.c("accent")), egui::StrokeKind::Outside);
                            let drag = ui.interact(r.intersect(img_rect), egui::Id::new("ov-drag"), egui::Sense::drag());
                            if drag.dragged() {
                                let d = drag.drag_delta() / k;
                                self.x += d.x as f64;
                                self.y += d.y as f64;
                                self.snapped = None;
                            }
                            if drag.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::Grab);
                            }
                        }
                    }
                    ui.label(RichText::new("Drag the forefront to move it · click the background to pause or play").small().color(theme.c("text_dim")));
                });
            });
        });
        self.rect = resp.map(|r| r.response.rect);
        self.open = open;
        (action.take(), None, took)
    }
}
