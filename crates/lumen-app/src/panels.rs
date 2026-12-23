//! The toolbox on the left, the panels on the right (Color, Swatches, Layers, History, Navigator, Info) and the
//! status bar.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use egui::{Color32, Context, Pos2, Rect as ERect, RichText, Sense, Stroke, Ui, Vec2};
use lumen_core::{BlendMode, Layer, TILE};

use crate::app::LumenApp;
use crate::tools::GROUPS;
use crate::view::View;

fn c32(c: [u8; 4]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

// ------------------------------------------------------------------------------------------------ toolbox
pub fn toolbox(app: &mut LumenApp, ctx: &Context) {
    let frame = egui::Frame::new().fill(app.theme.c("window")).inner_margin(egui::Margin::symmetric(4, 6))
        .stroke(Stroke::new(1.0_f32, app.theme.c("border")));
    egui::SidePanel::left("toolbox").resizable(false).exact_width(44.0).frame(frame).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
        for (gi, g) in GROUPS.iter().enumerate() {
            let t = app.tools.group_choice[gi];
            let on = g.contains(&app.tools.tool);
            let (r, resp) = ui.allocate_exact_size(Vec2::new(36.0, 32.0), Sense::click());
            let p = ui.painter();
            if on {
                p.rect_filled(r, 4.0, app.theme.c("pressed"));
                p.rect_stroke(r, 4.0, Stroke::new(1.0_f32, app.theme.c("accent")), egui::StrokeKind::Inside);
            } else if resp.hovered() {
                p.rect_filled(r, 4.0, app.theme.c("hover"));
            }
            crate::icons::tool(p, r.shrink(6.0), t, if on { app.theme.c("text_strong") } else { app.theme.c("icon") });
            if g.len() > 1 {
                // small corner triangle = more tools here (right-click)
                let c = r.right_bottom() - Vec2::new(3.0, 3.0);
                p.add(egui::Shape::convex_polygon(vec![c, c - Vec2::new(5.0, 0.0), c - Vec2::new(0.0, 5.0)], app.theme.c("text_dim"), Stroke::NONE));
            }
            let key = format!("{:?}", t.key());
            let resp = resp.on_hover_text(format!("{} ({key}){}", t.name(), if g.len() > 1 { " - right-click for more" } else { "" }));
            if resp.clicked() {
                app.select_tool(t);
            }
            if g.len() > 1 {
                resp.context_menu(|ui| {
                    for &x in g.iter() {
                        if ui.selectable_label(app.tools.tool == x, format!("{}   {:?}", x.name(), x.key())).clicked() {
                            app.select_tool(x);
                            ui.close_menu();
                        }
                    }
                });
            }
            if gi == 4 || gi == 8 || gi == 9 {
                ui.add_space(4.0);
                let y = ui.cursor().top();
                ui.painter().hline(r.x_range(), y, Stroke::new(1.0_f32, app.theme.c("separator")));
                ui.add_space(4.0);
            }
        }
        ui.add_space(10.0);
        // foreground / background colour chips
        let (r, _) = ui.allocate_exact_size(Vec2::new(36.0, 42.0), Sense::hover());
        let bg = ERect::from_min_size(r.min + Vec2::new(13.0, 15.0), Vec2::splat(20.0));
        let fg = ERect::from_min_size(r.min + Vec2::new(3.0, 5.0), Vec2::splat(20.0));
        let p = ui.painter();
        let bresp = ui.interact(bg, ui.id().with("bgchip"), Sense::click());
        let fresp = ui.interact(fg, ui.id().with("fgchip"), Sense::click());
        p.rect(bg, 2.0, c32(app.settings.bg), Stroke::new(1.0_f32, app.theme.c("border")), egui::StrokeKind::Outside);
        p.rect(fg, 2.0, c32(app.settings.fg), Stroke::new(1.0_f32, app.theme.c("border")), egui::StrokeKind::Outside);
        if fresp.on_hover_text("Foreground colour").clicked() {
            app.edit_fg = true;
            app.show_panel(0);
        }
        if bresp.on_hover_text("Background colour").clicked() {
            app.edit_fg = false;
            app.show_panel(0);
        }
        // swap and reset buttons, drawn (the font has no glyphs for them)
        let (row, _) = ui.allocate_exact_size(Vec2::new(36.0, 16.0), Sense::hover());
        let swap_r = ERect::from_min_size(row.min + Vec2::new(2.0, 0.0), Vec2::splat(16.0));
        let def_r = ERect::from_min_size(row.min + Vec2::new(19.0, 0.0), Vec2::splat(16.0));
        let swap = ui.interact(swap_r, ui.id().with("swap"), Sense::click()).on_hover_text("Swap colours (X)");
        let def = ui.interact(def_r, ui.id().with("defcol"), Sense::click()).on_hover_text("Default colours (D)");
        let ic = |hov: bool| if hov { app.theme.c("text_strong") } else { app.theme.c("icon") };
        let p = ui.painter();
        let st = Stroke::new(1.3_f32, ic(swap.hovered()));
        let c = swap_r.center();
        p.line_segment([c + Vec2::new(-5.0, -2.0), c + Vec2::new(5.0, -2.0)], st);
        p.line_segment([c + Vec2::new(5.0, -2.0), c + Vec2::new(2.0, -5.0)], st);
        p.line_segment([c + Vec2::new(5.0, 3.0), c + Vec2::new(-5.0, 3.0)], st);
        p.line_segment([c + Vec2::new(-5.0, 3.0), c + Vec2::new(-2.0, 6.0)], st);
        let d0 = ERect::from_min_size(def_r.min + Vec2::new(2.0, 2.0), Vec2::splat(8.0));
        let d1 = ERect::from_min_size(def_r.min + Vec2::new(6.0, 6.0), Vec2::splat(8.0));
        p.rect(d1, 0.0, Color32::WHITE, Stroke::new(1.0_f32, ic(def.hovered())), egui::StrokeKind::Inside);
        p.rect(d0, 0.0, Color32::BLACK, Stroke::new(1.0_f32, ic(def.hovered())), egui::StrokeKind::Inside);
        if swap.clicked() {
            std::mem::swap(&mut app.settings.fg, &mut app.settings.bg);
        }
        if def.clicked() {
            app.settings.fg = [0, 0, 0, 255];
            app.settings.bg = [255, 255, 255, 255];
        }
    });
}

// ------------------------------------------------------------------------------------------------ status bar
pub fn status_bar(app: &mut LumenApp, ctx: &Context) {
    let frame = egui::Frame::new().fill(app.theme.c("header")).inner_margin(egui::Margin::symmetric(8, 3));
    egui::TopBottomPanel::bottom("status").frame(frame).show(ctx, |ui| {
        ui.horizontal(|ui| {
            if let Some(v) = app.views.get_mut(app.active) {
                let mut pct = v.zoom * 100.0;
                let r = ui.add(egui::DragValue::new(&mut pct).range(1.6..=6400.0).speed(1.0).suffix("%").max_decimals(1));
                if r.changed() {
                    let c = v.viewport.center();
                    v.zoom_to(pct / 100.0, c);
                }
                ui.separator();
                let s = &v.doc.state;
                ui.label(format!("{} × {} px", s.w, s.h));
                if let Some(b) = s.selection.as_ref().and_then(|m| m.bounds()) {
                    ui.separator();
                    ui.label(format!("Selection {} × {}", b.w, b.h));
                }
                if let Some((x, y)) = app.tools.cursor_doc {
                    if (0.0..s.w as f32).contains(&x) && (0.0..s.h as f32).contains(&y) {
                        ui.separator();
                        ui.label(format!("X {}  Y {}", x.floor(), y.floor()));
                    }
                }
            } else {
                ui.label(RichText::new(format!("Lumen {}", crate::plugins_ui::APP_VERSION)).color(app.theme.c("text_dim")));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // background work
                if let Some(dj) = &app.direct_job {
                    if ui.small_button("Cancel").clicked() {
                        dj.progress.cancel();
                    }
                    ui.add(egui::ProgressBar::new(dj.progress.fraction()).desired_width(120.0).animate(true));
                    ui.label(&dj.label);
                }
                for j in &app.file_jobs {
                    let label = match j {
                        crate::app::FileJob::Open(_, j) => &j.label,
                        crate::app::FileJob::Save { job, .. } => &job.label,
                    };
                    ui.spinner();
                    ui.label(label);
                }
                if let Some(t) = app.toasts.last() {
                    let col = if t.error { ui.visuals().error_fg_color } else { app.theme.c("accent") };
                    ui.label(RichText::new(&t.text).color(col));
                }
            });
        });
    });
}

// ------------------------------------------------------------------------------------------------ side panels
pub fn side_panels(app: &mut LumenApp, ctx: &Context) {
    let frame = egui::Frame::new().fill(app.theme.c("window")).inner_margin(egui::Margin::same(8))
        .stroke(Stroke::new(1.0_f32, app.theme.c("border")));
    // each group of panels sits on its own rounded card
    let card = |app: &LumenApp| egui::Frame::new().fill(app.theme.c("alt_row")).corner_radius(10.0).inner_margin(egui::Margin::same(8))
        .stroke(Stroke::new(1.0_f32, app.theme.c("separator")));
    egui::SidePanel::right("panels").resizable(true).default_width(318.0).width_range(280.0..=520.0).frame(frame).show(ctx, |ui| {
        // Layers always gets a usable share of the height: the Navigator and then the colour square give way
        // first, and on very small windows the whole dock scrolls instead of anything falling off the bottom
        let h = ui.available_height();
        const LAYERS_MIN: f32 = 240.0;
        const COLOUR_CHROME: f32 = 221.0; // the colour card without its square
        const MID_CHROME: f32 = 61.0; // the Navigator card without its content
        let budget = h - LAYERS_MIN - 12.0;
        let full = COLOUR_CHROME + 200.0 + MID_CHROME + 118.0;
        let (square, mid_h) = if budget >= full {
            (200.0, 118.0)
        } else {
            let mid = (118.0 - (full - budget)).max(80.0);
            let sq = (budget - COLOUR_CHROME - MID_CHROME - mid).clamp(110.0, 200.0);
            (sq, mid)
        };
        let fits = budget >= COLOUR_CHROME + 110.0 + MID_CHROME + 80.0;
        let body = |app: &mut LumenApp, ui: &mut Ui| {
            card(app).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut top = app.tab_top;
                tab_strip(app, ui, &["Color", "Swatches"], &mut top);
                app.tab_top = top;
                egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 6)).show(ui, |ui| {
                    if app.tab_top == 1 { swatches(app, ui) } else { color_panel(app, ui, square) }
                });
            });
            ui.add_space(6.0);
            card(app).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut mid = app.tab_mid;
                tab_strip(app, ui, &["Navigator", "Info", "History"], &mut mid);
                app.tab_mid = mid;
                egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 6)).show(ui, |ui| {
                    ui.set_height(mid_h);
                    match app.tab_mid {
                        2 => history(app, ui),
                        // the same height as the other tabs (the Layers panel doesn't jump), scrolling if needed
                        1 => {
                            egui::ScrollArea::vertical().id_salt("info-scroll").max_height(mid_h).auto_shrink([false, false]).show(ui, |ui| info(app, ui));
                        }
                        _ => navigator(app, ui),
                    }
                });
            });
            ui.add_space(6.0);
            card(app).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !fits {
                    // inside the scrolling dock: a fixed, comfortable height for the layer list
                    ui.set_min_height(LAYERS_MIN - 20.0);
                    ui.set_max_height(LAYERS_MIN - 20.0);
                }
                ui.label(RichText::new("Layers").strong().color(app.theme.c("text_strong")));
                layers(app, ui);
            });
        };
        if fits {
            body(app, ui);
        } else {
            egui::ScrollArea::vertical().id_salt("dock-scroll").auto_shrink([false, false]).show(ui, |ui| body(app, ui));
        }
    });
}

fn tab_strip(app: &LumenApp, ui: &mut Ui, names: &[&str], current: &mut usize) {
    ui.horizontal(|ui| {
        for (i, n) in names.iter().enumerate() {
            let on = *current == i;
            let txt = RichText::new(*n).color(if on { app.theme.c("accent_text") } else { app.theme.c("text_dim") });
            if ui.selectable_label(on, txt).clicked() {
                *current = i;
            }
        }
    });
}

fn color_panel(app: &mut LumenApp, ui: &mut Ui, square: f32) {
    ui.horizontal(|ui| {
        for (fg, name) in [(true, "Foreground"), (false, "Background")] {
            let c = if fg { app.settings.fg } else { app.settings.bg };
            let on = app.edit_fg == fg;
            let (r, resp) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::click());
            ui.painter().rect(r, 3.0, c32(c), Stroke::new(if on { 2.0_f32 } else { 1.0_f32 }, if on { app.theme.c("accent") } else { app.theme.c("border") }), egui::StrokeKind::Outside);
            if resp.on_hover_text(name).clicked() {
                app.edit_fg = fg;
            }
        }
        ui.label(if app.edit_fg { "Foreground" } else { "Background" });
    });
    let target = if app.edit_fg { &mut app.settings.fg } else { &mut app.settings.bg };
    let mut c = c32(*target);
    ui.spacing_mut().slider_width = square;
    if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::Opaque) {
        *target = [c.r(), c.g(), c.b(), 255];
    }
    ui.horizontal(|ui| {
        ui.label("Hex");
        let id = ui.id().with("hex");
        let has_focus = ui.memory(|m| m.has_focus(id));
        if !has_focus {
            app.hex_edit = lumen_core::color::to_hex(*target);
        }
        let r = ui.add(egui::TextEdit::singleline(&mut app.hex_edit).id(id).desired_width(80.0).font(egui::TextStyle::Monospace));
        if r.changed() {
            if let Some(c) = lumen_core::color::parse_hex(&app.hex_edit) {
                *target = [c[0], c[1], c[2], 255];
            }
        }
    });
}

fn swatches(app: &mut LumenApp, ui: &mut Ui) {
    ui.label(RichText::new("Click: foreground · Alt+click: background · right-click: remove").small().color(app.theme.c("text_dim")));
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(3.0);
        for (i, c) in app.settings.swatches.clone().iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
            ui.painter().rect(r, 2.0, c32(*c), Stroke::new(1.0_f32, app.theme.c("border")), egui::StrokeKind::Inside);
            let resp = resp.on_hover_text(lumen_core::color::to_hex(*c));
            if resp.clicked() {
                if ui.input(|i| i.modifiers.alt) { app.settings.bg = *c } else { app.settings.fg = *c }
            }
            if resp.secondary_clicked() {
                remove = Some(i);
            }
        }
        if ui.add_sized([20.0, 20.0], egui::Button::new("+")).on_hover_text("Add the foreground colour").clicked() {
            let fg = app.settings.fg;
            if !app.settings.swatches.contains(&fg) {
                app.settings.swatches.push(fg);
            }
        }
    });
    if let Some(i) = remove {
        app.settings.swatches.remove(i);
    }
}

fn history(app: &mut LumenApp, ui: &mut Ui) {
    let Some(v) = app.views.get_mut(app.active) else { return };
    let pos = v.doc.history_pos();
    let labels: Vec<String> = v.doc.history_labels().map(str::to_string).collect();
    let mut jump = None;
    egui::ScrollArea::vertical().id_salt("history").stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
        for (i, l) in labels.iter().enumerate() {
            let future = i > pos;
            let txt = RichText::new(l).color(if future { app.theme.c("text_disabled") } else { app.theme.c("text") });
            if ui.selectable_label(i == pos, txt).clicked() {
                jump = Some(i);
            }
        }
    });
    if let Some(i) = jump {
        app.tools.cancel(None);
        app.tools.typing = None;
        v.doc.jump_to(i);
    }
}

fn info(app: &mut LumenApp, ui: &mut Ui) {
    let Some(v) = app.views.get(app.active) else { return };
    let s = &v.doc.state;
    egui::Grid::new("info").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        ui.label("Size");
        ui.label(format!("{} × {} px", s.w, s.h));
        ui.end_row();
        ui.label("Layers");
        ui.label(s.layers.len().to_string());
        ui.end_row();
        if let Some((x, y)) = app.tools.cursor_doc {
            let (xi, yi) = (x.floor() as i32, y.floor() as i32);
            if s.rect().contains(xi, yi) {
                ui.label("Position");
                ui.label(format!("{xi}, {yi}"));
                ui.end_row();
                if let Some(t) = v.doc.cache.tile(xi / TILE, yi / TILE) {
                    let p = lumen_core::color::unpremultiply(t.px(xi % TILE, yi % TILE));
                    ui.label("Colour");
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                        ui.painter().rect_filled(r, 2.0, c32(p));
                        ui.label(format!("R {} G {} B {} A {}", p[0], p[1], p[2], p[3]));
                    });
                    ui.end_row();
                }
            }
        }
        if let Some(b) = s.selection.as_ref().and_then(|m| m.bounds()) {
            ui.label("Selection");
            ui.label(format!("{} × {} at {}, {}", b.w, b.h, b.x, b.y));
            ui.end_row();
        }
    });
}

// ------------------------------------------------------------------------------------------------ navigator
#[derive(Default)]
pub struct NavThumb {
    tex: Option<egui::TextureHandle>,
    key: u64,
    at: Option<Instant>,
}

fn doc_key(v: &View) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.id.hash(&mut h);
    v.doc.history_pos().hash(&mut h);
    v.doc.state.w.hash(&mut h);
    v.doc.state.h.hash(&mut h);
    for l in &v.doc.state.layers {
        l.id.hash(&mut h);
        l.visible.hash(&mut h);
        l.x.hash(&mut h);
        l.y.hash(&mut h);
        l.opacity.to_bits().hash(&mut h);
        l.raster.tile_count().hash(&mut h);
        for (k, t) in l.raster.tiles() {
            k.hash(&mut h);
            t.stamp().hash(&mut h);
        }
    }
    h.finish()
}

/// Small picture of the whole document, built from the composite cache (no extra compositing).
fn thumbnail(v: &View, max: usize) -> egui::ColorImage {
    let s = &v.doc.state;
    let scale = (max as f32 / s.w.max(s.h) as f32).min(1.0);
    let (tw, th) = (((s.w as f32 * scale).round() as usize).max(1), ((s.h as f32 * scale).round() as usize).max(1));
    let mut img = egui::ColorImage::new([tw, th], Color32::TRANSPARENT);
    for y in 0..th {
        for x in 0..tw {
            let dx = ((x as f32 + 0.5) / scale) as i32;
            let dy = ((y as f32 + 0.5) / scale) as i32;
            let (dx, dy) = (dx.min(s.w - 1), dy.min(s.h - 1));
            if let Some(t) = v.doc.cache.tile(dx / TILE, dy / TILE) {
                let p = t.px(dx % TILE, dy % TILE);
                // checkerboard under see-through pixels
                let ck = if (x / 6 + y / 6) % 2 == 0 { 255u32 } else { 204 };
                let a = p[3] as u32;
                let mix = |c: u8| (c as u32 + ck * (255 - a) / 255).min(255) as u8;
                img.pixels[y * tw + x] = Color32::from_rgb(mix(p[0]), mix(p[1]), mix(p[2]));
            }
        }
    }
    img
}

fn navigator(app: &mut LumenApp, ui: &mut Ui) {
    let Some(v) = app.views.get_mut(app.active) else {
        ui.label(RichText::new("No picture open").color(app.theme.c("text_dim")));
        return;
    };
    let key = doc_key(v);
    let nav = &mut app.nav_thumb;
    let stale = nav.key != key || nav.tex.is_none();
    if stale && nav.at.is_none_or(|t| t.elapsed() > Duration::from_millis(300)) {
        // all tiles must be composited first (the canvas only does the visible ones)
        let img = thumbnail(v, 260);
        match &mut nav.tex {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => nav.tex = Some(ui.ctx().load_texture("navigator", img, egui::TextureOptions::LINEAR)),
        }
        nav.key = key;
        nav.at = Some(Instant::now());
    } else if stale {
        ui.ctx().request_repaint_after(Duration::from_millis(320));
    }
    let Some(tex) = &nav.tex else { return };
    let avail = ui.available_size() - Vec2::new(0.0, 4.0);
    let ts = tex.size_vec2();
    let k = (avail.x / ts.x).min(avail.y / ts.y);
    let size = ts * k;
    let (r, resp) = ui.allocate_exact_size(avail, Sense::click_and_drag());
    let img_r = ERect::from_center_size(r.center(), size);
    ui.painter().image(tex.id(), img_r, ERect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    // the part shown on the canvas
    let s = &v.doc.state;
    let (x0, y0) = v.to_doc(v.viewport.min);
    let (x1, y1) = v.to_doc(v.viewport.max);
    let f = size.x / s.w as f32;
    let vr = ERect::from_min_max(img_r.min + Vec2::new(x0 * f, y0 * f), img_r.min + Vec2::new(x1 * f, y1 * f)).intersect(img_r.expand(1.0));
    ui.painter().rect_stroke(vr, 0.0, Stroke::new(2.0_f32, app.theme.c("accent")), egui::StrokeKind::Middle);
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let dx = (p.x - img_r.min.x) / f;
            let dy = (p.y - img_r.min.y) / f;
            // centre the canvas view on that point
            let now = v.to_screen(dx, dy);
            v.pan += v.viewport.center() - now;
            v.clamp_pan();
        }
    }
}

// ------------------------------------------------------------------------------------------------ layers
#[derive(Default)]
pub struct Thumbs {
    map: HashMap<u64, (u64, egui::TextureHandle)>,
}

fn layer_key(l: &Layer) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    l.x.hash(&mut h);
    l.y.hash(&mut h);
    for (k, t) in l.raster.tiles() {
        k.hash(&mut h);
        t.stamp().hash(&mut h);
    }
    h.finish()
}

fn layer_thumb(l: &Layer, w: i32, h: i32) -> egui::ColorImage {
    let n = 36usize;
    let scale = n as f32 / w.max(h) as f32;
    let (tw, th) = (((w as f32 * scale) as usize).max(1), ((h as f32 * scale) as usize).max(1));
    let mut img = egui::ColorImage::new([tw, th], Color32::WHITE);
    for y in 0..th {
        for x in 0..tw {
            let dx = ((x as f32 + 0.5) / scale) as i32;
            let dy = ((y as f32 + 0.5) / scale) as i32;
            let p = l.pixel(dx, dy);
            let ck = if (x / 4 + y / 4) % 2 == 0 { 255u32 } else { 210 };
            let a = p[3] as u32;
            let mix = |c: u8| (c as u32 + ck * (255 - a) / 255).min(255) as u8;
            img.pixels[y * tw + x] = Color32::from_rgb(mix(p[0]), mix(p[1]), mix(p[2]));
        }
    }
    img
}

fn layers(app: &mut LumenApp, ui: &mut Ui) {
    let Some(v) = app.views.get_mut(app.active) else {
        ui.label(RichText::new("No picture open").color(app.theme.c("text_dim")));
        return;
    };
    let theme = app.theme.clone();
    let active = v.doc.state.active;
    // blend mode, opacity, fill for the active layer
    let mut commit: Option<&'static str> = None;
    if let Some(l) = v.doc.state.layers.get_mut(active) {
        let locked_props = l.background;
        ui.add_enabled_ui(!locked_props, |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("blend").width(130.0).selected_text(l.blend.label()).show_ui(ui, |ui| {
                    for m in lumen_core::blend::MENU {
                        match m {
                            Some(m) => {
                                if ui.selectable_label(l.blend == *m, m.label()).clicked() && l.blend != *m {
                                    l.blend = *m;
                                    commit = Some("Blending Change");
                                }
                            }
                            None => { ui.separator(); }
                        }
                    }
                });
                ui.label("Opacity");
                let mut o = (l.opacity * 100.0).round();
                let r = ui.add(egui::DragValue::new(&mut o).range(0.0..=100.0).suffix("%").speed(0.5));
                if r.changed() {
                    l.opacity = o / 100.0;
                }
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    commit = Some("Opacity Change");
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().button_padding.x = 6.0;
                ui.label("Lock");
                let mut changed = false;
                changed |= ui.toggle_value(&mut l.lock_alpha, "Alpha").on_hover_text("Lock transparent pixels").changed();
                changed |= ui.toggle_value(&mut l.lock_pixels, "Pixels").on_hover_text("Lock image pixels").changed();
                changed |= ui.toggle_value(&mut l.lock_position, "Move").on_hover_text("Lock position").changed();
                if changed {
                    commit = Some("Lock Change");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut f = (l.fill * 100.0).round();
                    let r = ui.add(egui::DragValue::new(&mut f).range(0.0..=100.0).suffix("%").speed(0.5));
                    if r.changed() {
                        l.fill = f / 100.0;
                    }
                    if r.drag_stopped() || (r.changed() && !r.dragged()) {
                        commit = Some("Fill Change");
                    }
                    ui.label("Fill");
                });
            });
        });
    }
    if let Some(c) = commit {
        v.doc.commit(c);
    }
    ui.add_space(2.0);
    // the list, top layer first
    let row_h = 44.0;
    let n = v.doc.state.layers.len();
    let (w, h) = (v.doc.state.w, v.doc.state.h);
    let mut select = None;
    let mut toggle_vis = None;
    let mut moved: Option<(usize, usize)> = None;
    let mut start_rename = None;
    let list_h = (ui.available_height() - 34.0).max(80.0);
    egui::ScrollArea::vertical().id_salt("layers").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
        for i in (0..n).rev() {
            let l = &v.doc.state.layers[i];
            let key = layer_key(l);
            let tex = match app.thumbs.map.get(&l.id) {
                Some((k, t)) if *k == key => t.clone(),
                _ => {
                    let img = layer_thumb(l, w, h);
                    let t = ui.ctx().load_texture(format!("lt{}", l.id), img, egui::TextureOptions::LINEAR);
                    app.thumbs.map.insert(l.id, (key, t.clone()));
                    t
                }
            };
            let row_id = ui.id().with(("layer", l.id));
            let on = i == active;
            let resp = ui.dnd_drag_source(row_id, i, |ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
                let p = ui.painter();
                p.rect_filled(r, 3.0, if on { theme.c("selection") } else if i % 2 == 0 { theme.c("alt_row") } else { theme.c("window") });
                let eye = ERect::from_min_size(r.min + Vec2::new(4.0, 12.0), Vec2::splat(20.0));
                crate::icons::eye(p, eye, l.visible, theme.c("icon"));
                let tr = ERect::from_min_size(r.min + Vec2::new(30.0, 4.0), tex.size_vec2().min(Vec2::splat(36.0)));
                p.image(tex.id(), tr, ERect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                p.rect_stroke(tr, 0.0, Stroke::new(1.0_f32, theme.c("border")), egui::StrokeKind::Outside);
                if l.text.is_some() {
                    p.text(tr.right_bottom() + Vec2::new(-2.0, -2.0), egui::Align2::RIGHT_BOTTOM, "T", egui::FontId::proportional(13.0), theme.c("accent"));
                }
                let name_pos = Pos2::new(r.min.x + 74.0, r.center().y);
                let col = if on { theme.c("text_strong") } else { theme.c("text") };
                let name = if l.background { RichText::new(&l.name).italics() } else { RichText::new(&l.name) };
                let galley = egui::WidgetText::from(name.color(col)).into_galley(ui, Some(egui::TextWrapMode::Truncate), r.width() - 100.0, egui::TextStyle::Body);
                p.galley(name_pos - Vec2::new(0.0, galley.size().y / 2.0), galley, col);
                if l.lock_pixels || l.lock_position || l.lock_alpha || l.background {
                    crate::icons::lock(p, ERect::from_min_size(Pos2::new(r.max.x - 20.0, r.center().y - 7.0), Vec2::splat(14.0)), theme.c("text_dim"));
                }
                if l.blend != BlendMode::Normal || l.opacity < 1.0 {
                    p.text(Pos2::new(r.max.x - 24.0, r.max.y - 3.0), egui::Align2::RIGHT_BOTTOM,
                           format!("{} {:.0}%", if l.blend != BlendMode::Normal { l.blend.label() } else { "" }, l.opacity * 100.0),
                           egui::FontId::proportional(10.0), theme.c("text_dim"));
                }
                (r, eye)
            });
            let (r, eye) = resp.inner;
            let click = ui.interact(r, row_id.with("click"), Sense::click());
            if click.clicked() {
                if click.interact_pointer_pos().is_some_and(|p| eye.contains(p)) {
                    toggle_vis = Some(i);
                } else {
                    select = Some(i);
                }
            }
            if click.double_clicked() && !click.interact_pointer_pos().is_some_and(|p| eye.contains(p)) {
                start_rename = Some(i);
            }
            // drop above or below this row
            if let (Some(pointer), Some(from)) = (ui.input(|i| i.pointer.interact_pos()), resp.response.dnd_hover_payload::<usize>()) {
                let above = pointer.y < r.center().y;
                let y = if above { r.top() } else { r.bottom() };
                ui.painter().hline(r.x_range(), y, Stroke::new(2.0_f32, theme.c("accent")));
                if let Some(from) = resp.response.dnd_release_payload::<usize>() {
                    let mut to = if above { i + 1 } else { i };
                    if to > *from { to -= 1; }
                    moved = Some((*from, to.min(n - 1)));
                }
                let _ = from;
            }
        }
    });
    if let Some(i) = toggle_vis {
        let l = &mut v.doc.state.layers[i];
        l.visible = !l.visible;
        let shown = l.visible;
        v.doc.commit(if shown { "Show Layer" } else { "Hide Layer" });
    }
    if let Some(i) = select {
        app.tools.finish_typing(v);
        v.doc.set_active(i);
    }
    if let Some((from, to)) = moved {
        v.doc.move_layer(from, to);
    }
    if let Some(i) = start_rename {
        app.rename = Some((v.doc.state.layers[i].id, v.doc.state.layers[i].name.clone()));
    }
    // rename box
    if let Some((id, name)) = &mut app.rename {
        let mut done = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.label("Name");
            let r = ui.add(egui::TextEdit::singleline(name).desired_width(150.0));
            r.request_focus();
            if ui.button("✔").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) { done = true; }
            if ui.button("✖").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) { cancel = true; }
        });
        if done {
            if let Some(i) = v.doc.state.layers.iter().position(|l| l.id == *id) {
                let n = name.trim().chars().take(100).collect::<String>();
                if !n.is_empty() {
                    v.doc.rename_layer(i, &n);
                }
            }
        }
        if done || cancel {
            app.rename = None;
        }
    }
    // buttons
    ui.horizontal(|ui| {
        let ctx = ui.ctx().clone();
        let can_delete = n > 1;
        let mut act = None;
        if ui.button("➕").on_hover_text("New layer").clicked() { act = Some(crate::actions::Act::NewLayerQuick); }
        if ui.button("📄").on_hover_text("Duplicate layer").clicked() { act = Some(crate::actions::Act::DupLayer); }
        if ui.add_enabled(active > 0, egui::Button::new("⬇")).on_hover_text("Merge down").clicked() { act = Some(crate::actions::Act::MergeDown); }
        if ui.button("⚙").on_hover_text("Layer properties").clicked() { act = Some(crate::actions::Act::LayerProps); }
        if ui.add_enabled(can_delete, egui::Button::new("🗑")).on_hover_text("Delete layer").clicked() { act = Some(crate::actions::Act::DelLayer); }
        if let Some(a) = act {
            app.act(&ctx, a);
        }
    });
    // forget thumbnails of layers that are gone
    if let Some(v) = app.views.get(app.active) {
        if app.thumbs.map.len() > v.doc.state.layers.len() + 64 {
            let ids: std::collections::HashSet<u64> = app.views.iter().flat_map(|v| v.doc.state.layers.iter().map(|l| l.id)).collect();
            app.thumbs.map.retain(|k, _| ids.contains(k));
        }
    }
}
