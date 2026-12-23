//! The menu bar, the tool options bar, and what every command does.

use egui::{Context, RichText, Ui};
use lumen_core::transform::{self, Turn};
use lumen_core::SelectOp;

use crate::actions::{label, shortcut_text, Act};
use crate::app::{file_name, LumenApp};
use crate::dialogs::Dialog;
use crate::tools::Tool;

fn item(app: &mut LumenApp, ui: &mut Ui, a: Act, enabled: bool) {
    let sc = shortcut_text(ui.ctx(), a);
    let b = egui::Button::new(label(a)).shortcut_text(sc);
    if ui.add_enabled(enabled, b).clicked() {
        ui.close_menu();
        let ctx = ui.ctx().clone();
        app.act(&ctx, a);
    }
}

/// Plugin commands whose menu path starts with `prefix`; deeper paths become submenus, except names in `skip`
/// (built-in submenus that call this themselves).
fn plugin_items(app: &mut LumenApp, ui: &mut Ui, prefix: &[&str], skip: &[&str]) {
    let mut direct = Vec::new();
    let mut subs: Vec<String> = Vec::new();
    {
        let reg = app.plugins.reg();
        for p in &reg.plugins {
            for c in &p.package.manifest.commands {
                let path = c.menu_path();
                if path.len() < prefix.len() || path.iter().zip(prefix).any(|(a, b)| a != b) {
                    continue;
                }
                if path.len() == prefix.len() {
                    direct.push((p.package.manifest.id.clone(), c.id.clone(), c.name.clone(), c.description.clone(),
                                 !p.package.manifest.panel.is_empty()));
                } else {
                    let sub = path[prefix.len()].clone();
                    if !skip.contains(&sub.as_str()) && !subs.contains(&sub) {
                        subs.push(sub);
                    }
                }
            }
        }
    }
    for sub in subs {
        ui.menu_button(&sub, |ui| {
            let mut deeper: Vec<&str> = prefix.to_vec();
            deeper.push(&sub);
            plugin_items(app, ui, &deeper, &[]);
        });
    }
    let has_doc = !app.views.is_empty();
    for (pid, cid, name, desc, own_window) in direct {
        // a plugin with its own window doesn't need a picture open
        let mut r = ui.add_enabled(has_doc || own_window, egui::Button::new(&name));
        if !desc.is_empty() {
            r = r.on_hover_text(desc);
        }
        if r.clicked() {
            ui.close_menu();
            let ctx = ui.ctx().clone();
            app.run_plugin(&ctx, &pid, &cid, None);
        }
    }
}

/// Lumen draws its own title bar (themed like the rest of the app): the logo, the menus, the picture's name,
/// and minimise / maximise / close. Drag it to move the window; double-click it to maximise.
pub fn menu_bar(app: &mut LumenApp, ctx: &Context) {
    let frame = egui::Frame::new().fill(app.theme.c("header")).inner_margin(egui::Margin { left: 10, right: 0, top: 0, bottom: 0 });
    egui::TopBottomPanel::top("menu").frame(frame).exact_height(TITLE_H).show_separator_line(false).show(ctx, |ui| {
        let bar = ui.max_rect();
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        // the empty parts of the bar move the window (added first, so the menus and buttons sit on top of it)
        let drag = ui.interact(bar, egui::Id::new("title-drag"), egui::Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }
        let mut menus_end = bar.left();
        ui.horizontal_centered(|ui| {
            logo(ui, focused);
            ui.add_space(6.0);
            menus_end = menus(app, ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                window_buttons(app, ui, focused);
            });
        });
        // a crisp line under the bar in the theme's border colour
        let y = bar.bottom() - 0.5;
        ui.painter().line_segment([egui::pos2(bar.left() - 10.0, y), egui::pos2(bar.right(), y)], egui::Stroke::new(1.0_f32, app.theme.c("border")));
        // the picture's name: centred in the window if there's room, otherwise in the free space, shortened
        let title = match app.views.get(app.active) {
            Some(v) => format!("{}{}  ·  {:.0}%", v.doc.name, if v.doc.is_dirty() { " (unsaved)" } else { "" }, v.zoom * 100.0),
            None => "Lumen".to_string(),
        };
        let colour = if focused { app.theme.c("text_dim") } else { app.theme.c("text_disabled") };
        let font = egui::FontId::proportional(13.0);
        let (lo, hi) = (menus_end + 16.0, bar.right() - 3.0 * BUTTON_W - 16.0);
        if hi - lo > 60.0 {
            let galley = |t: String| ui.painter().layout_no_wrap(t, font.clone(), colour);
            let mut g = galley(title.clone());
            let mut chars: Vec<char> = title.chars().collect();
            while g.size().x > hi - lo && chars.len() > 4 {
                chars.pop();
                g = galley(format!("{}…", chars.iter().collect::<String>().trim_end()));
            }
            let w = g.size().x;
            let x = (bar.center().x - w / 2.0).clamp(lo, (hi - w).max(lo));
            ui.painter().galley(egui::pos2(x, bar.center().y - g.size().y / 2.0), g, colour);
        }
    });
}

pub const TITLE_H: f32 = 36.0;
const BUTTON_W: f32 = 46.0;

fn logo(ui: &mut egui::Ui, focused: bool) {
    let id = egui::Id::new("lumen-title-logo");
    let tex: Option<egui::TextureHandle> = ui.data(|d| d.get_temp(id));
    let tex = tex.or_else(|| {
        let img = image::load_from_memory(include_bytes!("../../../assets/lumen.png")).ok()?.to_rgba8();
        let img = image::imageops::resize(&img, 48, 48, image::imageops::FilterType::Lanczos3);
        let t = ui.ctx().load_texture("lumen-title-logo", egui::ColorImage::from_rgba_unmultiplied([48, 48], img.as_raw()), egui::TextureOptions::LINEAR);
        ui.data_mut(|d| d.insert_temp(id, t.clone()));
        Some(t)
    });
    if let Some(t) = tex {
        let tint = if focused { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(150) };
        ui.add(egui::Image::new(&t).fit_to_exact_size(egui::vec2(18.0, 18.0)).tint(tint))
            .on_hover_text(format!("Lumen {}", env!("CARGO_PKG_VERSION")));
    }
}

/// Minimise, maximise / restore and close, drawn in the theme's colours (close turns Windows red).
fn window_buttons(app: &mut LumenApp, ui: &mut egui::Ui, focused: bool) {
    let ctx = ui.ctx().clone();
    let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let size = egui::vec2(BUTTON_W, TITLE_H);
    let fg = if focused { app.theme.c("icon") } else { app.theme.c("text_disabled") };
    // hover and press: the bar's colour tinted towards the text colour, as Windows does - right in every theme
    let (bar, text) = (app.theme.c("header"), app.theme.c("text"));
    let tint = |t: f32| {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        egui::Color32::from_rgb(m(bar.r(), text.r()), m(bar.g(), text.g()), m(bar.b(), text.b()))
    };
    let (hover_bg, press_bg) = (tint(0.10), tint(0.17));
    for kind in 0..3 {
        // right to left: close, maximise, minimise
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
        let p = ui.painter();
        let close = kind == 0;
        let down = resp.is_pointer_button_down_on();
        if resp.hovered() || down {
            let bg = match (close, down) {
                (true, false) => egui::Color32::from_rgb(196, 43, 28),
                (true, true) => egui::Color32::from_rgb(166, 36, 24),
                (false, false) => hover_bg,
                (false, true) => press_bg,
            };
            p.rect_filled(rect, 0.0, bg);
        }
        let col = if close && (resp.hovered() || down) { egui::Color32::WHITE } else { fg };
        let s = egui::Stroke::new(1.0_f32, col);
        // whole pixels plus a half, so the 1px lines are crisp
        let ppp = ui.ctx().pixels_per_point();
        let snap = |v: f32| ((v * ppp).round() + 0.5) / ppp;
        let c = egui::pos2(snap(rect.center().x), snap(rect.center().y));
        let r = 5.0;
        match kind {
            0 => {
                p.line_segment([c + egui::vec2(-r, -r), c + egui::vec2(r, r)], s);
                p.line_segment([c + egui::vec2(-r, r), c + egui::vec2(r, -r)], s);
            }
            1 if maxed => {
                p.rect_stroke(egui::Rect::from_min_size(c + egui::vec2(-5.0, -3.0), egui::vec2(8.0, 8.0)), 1.0, s, egui::StrokeKind::Middle);
                p.line_segment([c + egui::vec2(-3.0, -5.0), c + egui::vec2(4.0, -5.0)], s);
                p.line_segment([c + egui::vec2(5.0, -4.0), c + egui::vec2(5.0, 3.0)], s);
            }
            1 => {
                p.rect_stroke(egui::Rect::from_min_size(c + egui::vec2(-5.0, -5.0), egui::vec2(10.0, 10.0)), 1.0, s, egui::StrokeKind::Middle);
            }
            _ => {
                p.line_segment([c + egui::vec2(-r, 0.0), c + egui::vec2(r, 0.0)], s);
            }
        }
        let tip = ["Close", if maxed { "Restore" } else { "Maximise" }, "Minimise"][kind];
        if resp.on_hover_text(tip).clicked() {
            match kind {
                0 => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                1 => ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed)),
                _ => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            }
        }
    }
}

/// Resizing from the window's edges (the system frame is gone), and a 1px outline in the theme's colour where
/// Windows doesn't draw a border itself. Call last each frame.
pub fn resize_edges(ctx: &Context, border: egui::Color32, outline: bool) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let screen = ctx.screen_rect();
    if outline {
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("window-outline")))
            .rect_stroke(screen.shrink(0.5), 0.0, egui::Stroke::new(1.0_f32, border), egui::StrokeKind::Middle);
    }
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let m = 5.0;
    let (l, r, t, b) = (pos.x <= screen.left() + m, pos.x >= screen.right() - m, pos.y <= screen.top() + m, pos.y >= screen.bottom() - m);
    use egui::viewport::ResizeDirection as D;
    let dir = match (l, r, t, b) {
        (true, _, true, _) => D::NorthWest,
        (_, true, true, _) => D::NorthEast,
        (true, _, _, true) => D::SouthWest,
        (_, true, _, true) => D::SouthEast,
        (true, ..) => D::West,
        (_, true, ..) => D::East,
        (_, _, true, _) => D::North,
        (.., true) => D::South,
        _ => return,
    };
    ctx.set_cursor_icon(match dir {
        D::NorthWest | D::SouthEast => egui::CursorIcon::ResizeNwSe,
        D::NorthEast | D::SouthWest => egui::CursorIcon::ResizeNeSw,
        D::West | D::East => egui::CursorIcon::ResizeHorizontal,
        _ => egui::CursorIcon::ResizeVertical,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
}

/// The menus; returns where the last one ends.
fn menus(app: &mut LumenApp, ui: &mut egui::Ui) -> f32 {
        egui::menu::bar(ui, |ui| {
            let doc = !app.views.is_empty();
            let v = app.views.get(app.active);
            let can_undo = v.is_some_and(|v| v.doc.can_undo());
            let can_redo = v.is_some_and(|v| v.doc.can_redo());
            let has_sel = v.is_some_and(|v| v.doc.state.selection.is_some());
            let is_text = v.and_then(|v| v.doc.state.active_layer()).is_some_and(|l| l.text.is_some());
            let is_bg = v.and_then(|v| v.doc.state.active_layer()).is_some_and(|l| l.background);
            let has_bg = v.is_some_and(|v| v.doc.state.layers.first().is_some_and(|l| l.background));
            let many = v.is_some_and(|v| v.doc.state.layers.len() > 1);
            let undo_label = v.and_then(|v| v.doc.undo_label().map(str::to_string));
            let redo_label = v.and_then(|v| v.doc.redo_label().map(str::to_string));

            ui.menu_button("File", |ui| {
                item(app, ui, Act::New, true);
                item(app, ui, Act::Open, true);
                ui.menu_button("Open Recent", |ui| {
                    let recent = app.settings.recent.clone();
                    if recent.is_empty() {
                        ui.add_enabled(false, egui::Button::new("No recent files"));
                    }
                    for p in recent {
                        if ui.button(file_name(&p)).on_hover_text(p.display().to_string()).clicked() {
                            ui.close_menu();
                            app.open_path(ui.ctx(), p);
                        }
                    }
                    if !app.settings.recent.is_empty() {
                        ui.separator();
                        if ui.button("Clear Recent").clicked() {
                            app.settings.recent.clear();
                            app.settings.save();
                            ui.close_menu();
                        }
                    }
                });
                ui.separator();
                item(app, ui, Act::Close, doc);
                item(app, ui, Act::CloseAll, doc);
                ui.separator();
                item(app, ui, Act::Save, doc);
                item(app, ui, Act::SaveAs, doc);
                item(app, ui, Act::Export, doc);
                ui.separator();
                item(app, ui, Act::Quit, true);
            });
            ui.menu_button("Edit", |ui| {
                let sc = shortcut_text(ui.ctx(), Act::Undo);
                if ui.add_enabled(can_undo, egui::Button::new(match &undo_label { Some(l) => format!("Undo {l}"), None => "Undo".into() }).shortcut_text(sc)).clicked() {
                    ui.close_menu();
                    app.act(ui.ctx(), Act::Undo);
                }
                let sc = shortcut_text(ui.ctx(), Act::Redo);
                if ui.add_enabled(can_redo, egui::Button::new(match &redo_label { Some(l) => format!("Redo {l}"), None => "Redo".into() }).shortcut_text(sc)).clicked() {
                    ui.close_menu();
                    app.act(ui.ctx(), Act::Redo);
                }
                ui.separator();
                item(app, ui, Act::Cut, doc);
                item(app, ui, Act::Copy, doc);
                item(app, ui, Act::CopyMerged, doc);
                item(app, ui, Act::Paste, true);
                item(app, ui, Act::PasteInPlace, doc);
                item(app, ui, Act::Clear, doc);
                ui.separator();
                item(app, ui, Act::FillFg, doc);
                item(app, ui, Act::FillBg, doc);
            });
            ui.menu_button("Image", |ui| {
                ui.menu_button("Adjustments", |ui| {
                    item(app, ui, Act::Invert, doc);
                    item(app, ui, Act::Desaturate, doc);
                    if app.plugin_with_command("hue-saturation").is_none() {
                        item(app, ui, Act::HueSat, doc);
                    }
                    plugin_items(app, ui, &["Image", "Adjustments"], &[]);
                });
                ui.separator();
                item(app, ui, Act::ImageSize, doc);
                item(app, ui, Act::CanvasSize, doc);
                ui.menu_button("Image Rotation", |ui| {
                    for a in [Act::Rot180, Act::Rot90, Act::Rot270] {
                        item(app, ui, a, doc);
                    }
                    ui.separator();
                    item(app, ui, Act::FlipH, doc);
                    item(app, ui, Act::FlipV, doc);
                });
                item(app, ui, Act::CropSel, has_sel);
                item(app, ui, Act::Trim, doc);
                plugin_items(app, ui, &["Image"], &["Adjustments"]);
            });
            ui.menu_button("Layer", |ui| {
                ui.menu_button("New", |ui| {
                    item(app, ui, Act::NewLayer, doc);
                    item(app, ui, Act::LayerFromBg, is_bg);
                    item(app, ui, Act::BgFromLayer, doc && !has_bg);
                    ui.separator();
                    item(app, ui, Act::ViaCopy, doc);
                    item(app, ui, Act::ViaCut, doc);
                });
                item(app, ui, Act::DupLayer, doc);
                item(app, ui, Act::DelLayer, doc && many);
                item(app, ui, Act::RenameLayer, doc);
                item(app, ui, Act::LayerProps, doc);
                ui.separator();
                ui.menu_button("Rasterize", |ui| item(app, ui, Act::Rasterize, is_text));
                item(app, ui, Act::SelectPixels, doc);
                ui.separator();
                ui.menu_button("Arrange", |ui| {
                    for a in [Act::Front, Act::Forward, Act::Backward, Act::Back] {
                        item(app, ui, a, doc && !is_bg);
                    }
                });
                ui.separator();
                item(app, ui, Act::MergeDown, doc && many);
                item(app, ui, Act::MergeVisible, doc && many);
                item(app, ui, Act::Flatten, doc);
                plugin_items(app, ui, &["Layer"], &[]);
            });
            ui.menu_button("Select", |ui| {
                item(app, ui, Act::SelAll, doc);
                item(app, ui, Act::Deselect, has_sel);
                item(app, ui, Act::Reselect, doc);
                item(app, ui, Act::SelInverse, has_sel);
                ui.separator();
                ui.menu_button("Modify", |ui| {
                    item(app, ui, Act::Feather, has_sel);
                    item(app, ui, Act::Grow, has_sel);
                    item(app, ui, Act::Shrink, has_sel);
                });
                plugin_items(app, ui, &["Select"], &[]);
            });
            ui.menu_button("Filter", |ui| {
                let last = app.last_filter.as_ref().map(|(_, c, _)| c.clone());
                let sc = shortcut_text(ui.ctx(), Act::LastFilter);
                let text = match &last {
                    Some(c) => format!("Last Filter ({c})"),
                    None => "Last Filter".into(),
                };
                if ui.add_enabled(doc && last.is_some(), egui::Button::new(text).shortcut_text(sc)).clicked() {
                    ui.close_menu();
                    app.act(ui.ctx(), Act::LastFilter);
                }
                ui.separator();
                let empty = app.plugins.reg().plugins.iter().all(|p| p.package.manifest.commands.iter().all(|c| c.menu_path()[0] != "Filter"));
                if empty {
                    ui.add_enabled(false, egui::Button::new("No filters installed yet"));
                }
                plugin_items(app, ui, &["Filter"], &[]);
                ui.separator();
                if ui.button("Get More Filters…").clicked() {
                    ui.close_menu();
                    app.act(ui.ctx(), Act::Plugins);
                }
            });
            ui.menu_button("View", |ui| {
                for a in [Act::ZoomIn, Act::ZoomOut, Act::Fit, Act::Actual] {
                    item(app, ui, a, doc);
                }
            });
            ui.menu_button("Window", |ui| {
                for (name, tab) in [("Color", 0), ("Swatches", 1), ("Layers", 2), ("History", 3), ("Navigator", 4), ("Info", 5)] {
                    if ui.button(name).clicked() {
                        app.show_panel(tab);
                        ui.close_menu();
                    }
                }
                ui.separator();
                let sc = shortcut_text(ui.ctx(), Act::TogglePanels);
                let mut on = app.settings.show_panels;
                if ui.add(egui::Checkbox::new(&mut on, "Show Panels")).on_hover_text(sc).changed() {
                    app.settings.show_panels = on;
                    app.settings.save();
                }
            });
            ui.menu_button("Plugins", |ui| {
                item(app, ui, Act::Plugins, true);
                let n = app.plugins.updates().len();
                if n > 0 && ui.button(format!("Updates available ({n})")).clicked() {
                    app.plugins.open = true;
                    app.plugins.tab = crate::plugins_ui::Tab::Updates;
                    ui.close_menu();
                }
                if ui.button("Install from File…").clicked() {
                    ui.close_menu();
                    if let Some(p) = rfd::FileDialog::new().add_filter("Lumen plugin", &[lumen_plugins::package::EXT]).pick_file() {
                        app.install_plugin_file(&p);
                    }
                }
                ui.separator();
                let mut auto = app.settings.auto_update_plugins;
                if ui.checkbox(&mut auto, "Update Plugins Automatically").changed() {
                    app.settings.auto_update_plugins = auto;
                    app.plugins.auto_update = auto;
                    app.settings.save();
                }
                plugin_items(app, ui, &["Plugins"], &[]);
            });
            ui.menu_button("Themes", |ui| {
                let themes = app.themes.clone();
                // the list scrolls when the window is too short for it (the menu never runs off the window)
                let room = (ui.ctx().screen_rect().height() - TITLE_H - 190.0).max(160.0);
                egui::ScrollArea::vertical().id_salt("themes-list").max_height(room).show(ui, |ui| {
                    ui.label(RichText::new("Built in").small().color(app.theme.c("text_dim")));
                    for t in themes.iter().filter(|t| t.is_preset()) {
                        theme_item(app, ui, t);
                    }
                    if themes.iter().any(|t| !t.is_preset()) {
                        ui.separator();
                        ui.label(RichText::new("My Themes").small().color(app.theme.c("text_dim")));
                        for t in themes.iter().filter(|t| !t.is_preset()) {
                            theme_item(app, ui, t);
                        }
                    }
                });
                ui.separator();
                for a in [Act::NewTheme, Act::ImportTheme, Act::ExportTheme] {
                    item(app, ui, a, true);
                }
                item(app, ui, Act::DeleteTheme, !app.theme.is_preset());
            });
            ui.menu_button("Help", |ui| {
                item(app, ui, Act::CheckUpdates, true);
                let mut on = app.settings.check_updates;
                if ui.checkbox(&mut on, "Check for Updates on Startup").changed() {
                    app.settings.check_updates = on;
                    app.settings.save();
                }
                ui.separator();
                item(app, ui, Act::Shortcuts, true);
                item(app, ui, Act::About, true);
            });
            ui.cursor().left()
        }).inner
}

fn theme_item(app: &mut LumenApp, ui: &mut Ui, t: &crate::theme::Theme) {
    let on = app.theme.id == t.id;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(28.0, 14.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 3.0, t.c("window"));
        p.rect_filled(egui::Rect::from_min_size(r.min + egui::vec2(16.0, 3.0), egui::vec2(9.0, 8.0)), 2.0, t.c("accent"));
        p.rect_filled(egui::Rect::from_min_size(r.min + egui::vec2(3.0, 5.0), egui::vec2(10.0, 3.0)), 1.0, t.c("text"));
        if ui.selectable_label(on, &t.name).on_hover_text(&t.description).clicked() {
            ui.close_menu();
            app.set_theme(ui.ctx(), t.clone());
        }
    });
}

impl LumenApp {
    pub fn act(&mut self, ctx: &Context, a: Act) {
        // finish typing before anything that changes the document
        let harmless = matches!(a, Act::ZoomIn | Act::ZoomOut | Act::Fit | Act::Actual | Act::TogglePanels | Act::Shortcuts
            | Act::About | Act::SwapColors | Act::DefaultColors | Act::BrushSmaller | Act::BrushBigger | Act::Plugins | Act::CheckUpdates
            | Act::NewTheme | Act::ImportTheme | Act::ExportTheme | Act::DeleteTheme | Act::New | Act::Open);
        if !harmless {
            if let Some(v) = self.views.get_mut(self.active) {
                // a drag in progress isn't a step yet: drop it before changing the document
                if self.tools.dragging() {
                    self.tools.cancel(Some(v));
                }
                self.tools.finish_typing(v);
            }
        }
        let has = !self.views.is_empty();
        let anchor = self.views.get(self.active).map(|v| v.viewport.center()).unwrap_or_default();
        match a {
            Act::New => {
                let s = &self.settings;
                self.dialog = Some(Dialog::New { name: self.untitled_name(), w: s.new_width, h: s.new_height, bg: s.new_background });
            }
            Act::Open => self.open_dialog(ctx),
            Act::Close if has => self.close_view(self.active, false),
            Act::CloseAll => { self.close_all(false); }
            Act::Save if has => self.save(ctx, false, false),
            Act::SaveAs if has => self.save(ctx, true, false),
            Act::Export if has => self.dialog = Some(Dialog::Export { quality: self.settings.jpeg_quality, format: 0 }),
            Act::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Act::Undo | Act::Redo => {
                // a stroke or drag in progress is dropped first (it isn't a step yet)
                let v = self.views.get_mut(self.active);
                self.tools.cancel(v);
                if let Some(v) = self.views.get_mut(self.active) {
                    if a == Act::Undo { v.doc.undo(); } else { v.doc.redo(); }
                }
            }
            Act::Cut if has => self.copy(false, true),
            Act::Copy if has => self.copy(false, false),
            Act::CopyMerged if has => self.copy(true, false),
            Act::Paste => self.paste(ctx, false),
            Act::PasteInPlace => self.paste(ctx, true),
            Act::Clear if has => {
                let bg = self.settings.bg;
                self.doc_edit_pub(|d| d.clear(bg));
            }
            Act::FillFg if has => {
                let c = self.settings.fg;
                self.doc_edit_pub(|d| d.fill(c, "Fill"));
            }
            Act::FillBg if has => {
                let c = self.settings.bg;
                self.doc_edit_pub(|d| d.fill(c, "Fill"));
            }
            Act::Invert if has => self.run_builtin(ctx, "invert"),
            Act::Desaturate if has => self.run_builtin(ctx, "desaturate"),
            Act::HueSat if has => match self.plugin_with_command("hue-saturation") {
                Some(pid) => self.run_plugin(ctx, &pid, "hue-saturation", None),
                None => self.run_builtin(ctx, "hue-saturation"),
            },
            Act::ImageSize if has => {
                let s = &self.views[self.active].doc.state;
                self.dialog = Some(Dialog::ImageSize { w: s.w, h: s.h, keep: true, resample: 3, ratio: s.w as f32 / s.h as f32 });
            }
            Act::CanvasSize if has => {
                let s = &self.views[self.active].doc.state;
                self.dialog = Some(Dialog::CanvasSize { w: s.w, h: s.h, anchor: 4 });
            }
            Act::Rot180 | Act::Rot90 | Act::Rot270 | Act::FlipH | Act::FlipV if has => {
                let (t, l) = match a {
                    Act::Rot180 => (Turn::R180, "Rotate Canvas"),
                    Act::Rot90 => (Turn::Cw90, "Rotate Canvas"),
                    Act::Rot270 => (Turn::Ccw90, "Rotate Canvas"),
                    Act::FlipH => (Turn::FlipH, "Flip Canvas Horizontal"),
                    _ => (Turn::FlipV, "Flip Canvas Vertical"),
                };
                let v = &mut self.views[self.active];
                transform::turn(&mut v.doc.state, t);
                v.doc.commit(l);
                if matches!(t, Turn::Cw90 | Turn::Ccw90) {
                    v.fit_pending = true;
                }
            }
            Act::CropSel if has => {
                let v = &mut self.views[self.active];
                if let Some(r) = v.doc.state.selection.as_ref().and_then(|m| m.bounds()) {
                    transform::crop(&mut v.doc.state, r);
                    v.doc.commit("Crop");
                    v.fit_pending = true;
                }
            }
            Act::Trim if has => {
                let v = &mut self.views[self.active];
                let flat = lumen_core::composite::flatten_premul(&v.doc.state);
                let w = v.doc.state.w;
                let mut m = lumen_core::Mask::new(w, v.doc.state.h);
                for (i, p) in flat.chunks_exact(4).enumerate() {
                    m.data[i] = p[3];
                }
                match m.bounds() {
                    Some(r) if r != v.doc.state.rect() => {
                        transform::crop(&mut v.doc.state, r);
                        v.doc.commit("Trim");
                        v.fit_pending = true;
                    }
                    Some(_) => self.toast("There are no see-through edges to trim."),
                    None => self.error("The picture is completely see-through."),
                }
            }
            Act::NewLayer if has => {
                let s = &self.views[self.active].doc.state;
                self.dialog = Some(Dialog::NewLayer { name: s.unique_name("Layer"), opacity: 100.0, blend: lumen_core::BlendMode::Normal });
            }
            Act::NewLayerQuick if has => self.views[self.active].doc.add_layer(None),
            Act::LayerFromBg if has => self.views[self.active].doc.background_to_layer(),
            Act::BgFromLayer if has => self.views[self.active].doc.layer_to_background(),
            Act::ViaCopy if has => self.doc_edit_pub(|d| d.layer_via_copy(false)),
            Act::ViaCut if has => self.doc_edit_pub(|d| d.layer_via_copy(true)),
            Act::DupLayer if has => self.views[self.active].doc.duplicate_layer(),
            Act::DelLayer if has => self.doc_edit_pub(|d| d.delete_layer()),
            Act::RenameLayer if has => {
                let v = &self.views[self.active];
                if let Some(l) = v.doc.state.active_layer() {
                    self.rename = Some((l.id, l.name.clone()));
                    self.show_panel(2);
                }
            }
            Act::LayerProps if has => {
                let v = &self.views[self.active];
                if let Some(l) = v.doc.state.active_layer() {
                    self.dialog = Some(Dialog::LayerProps { name: l.name.clone(), opacity: l.opacity * 100.0, fill: l.fill * 100.0, blend: l.blend });
                }
            }
            Act::Rasterize if has => {
                let v = &mut self.views[self.active];
                if let Some(l) = v.doc.state.active_layer_mut() {
                    if l.text.take().is_some() {
                        v.doc.commit("Rasterize Type");
                    }
                }
            }
            Act::SelectPixels if has => {
                let v = &mut self.views[self.active];
                let i = v.doc.state.active;
                v.doc.select_layer_pixels(i);
            }
            Act::Front | Act::Forward | Act::Backward | Act::Back if has => {
                let how = match a { Act::Front => "front", Act::Forward => "forward", Act::Backward => "backward", _ => "back" };
                self.views[self.active].doc.arrange(how);
            }
            Act::SelAbove | Act::SelBelow if has => {
                let v = &mut self.views[self.active];
                let n = v.doc.state.layers.len();
                let i = v.doc.state.active;
                let j = if a == Act::SelAbove { (i + 1).min(n - 1) } else { i.saturating_sub(1) };
                v.doc.set_active(j);
            }
            Act::MergeDown if has => self.doc_edit_pub(|d| d.merge_down()),
            Act::MergeVisible if has => self.views[self.active].doc.merge_visible(),
            Act::Flatten if has => self.views[self.active].doc.flatten_image(),
            Act::SelAll if has => self.views[self.active].doc.select_all(),
            Act::Deselect if has => self.views[self.active].doc.deselect(),
            Act::Reselect if has => self.views[self.active].doc.reselect(),
            // (as in the menu: only with a selection - with none, the shortcut did a Select All)
            Act::SelInverse if has && self.views[self.active].doc.state.selection.is_some() => self.views[self.active].doc.invert_selection(),
            Act::Feather | Act::Grow | Act::Shrink if has => {
                if self.views[self.active].doc.state.selection.is_some() {
                    self.dialog = Some(Dialog::ModifySel { act: a, amount: if a == Act::Feather { 5 } else { 2 } });
                }
            }
            Act::LastFilter if has => self.repeat_last_filter(ctx),
            Act::Plugins => self.plugins.open = true,
            Act::ZoomIn if has => self.views[self.active].zoom_step(1, anchor),
            Act::ZoomOut if has => self.views[self.active].zoom_step(-1, anchor),
            Act::Fit if has => self.views[self.active].fit(true),
            Act::Actual if has => {
                let v = &mut self.views[self.active];
                v.zoom_to(1.0, anchor);
            }
            Act::TogglePanels => {
                self.settings.show_panels = !self.settings.show_panels;
                self.settings.save();
            }
            Act::NewTheme => {
                let c = &self.theme.colors;
                self.dialog = Some(Dialog::ThemeEditor {
                    name: format!("{} Custom", self.theme.name),
                    base: c["window"].clone(), text: c["text"].clone(), accent: c["accent"].clone(),
                });
            }
            Act::ImportTheme => {
                if let Some(p) = rfd::FileDialog::new().add_filter("Lumen theme", &[crate::theme::FILE_EXT, "json"]).pick_file() {
                    match crate::theme::import(&p) {
                        Ok(t) => {
                            self.themes = crate::theme::all_themes();
                            self.set_theme(ctx, t);
                        }
                        Err(e) => self.error(e),
                    }
                }
            }
            Act::ExportTheme => {
                let t = self.theme.clone();
                if let Some(p) = rfd::FileDialog::new().add_filter("Lumen theme", &[crate::theme::FILE_EXT])
                    .set_file_name(format!("{}.{}", t.id, crate::theme::FILE_EXT)).save_file() {
                    let mut out = t.clone();
                    out.source = "user".into();
                    match out.save(&p) {
                        Ok(()) => self.toast(format!("Saved {}", file_name(&p))),
                        Err(e) => self.error(e),
                    }
                }
            }
            Act::DeleteTheme => {
                if !self.theme.is_preset() {
                    let id = self.theme.id.clone();
                    if let Err(e) = crate::theme::delete(&id) {
                        self.error(e);
                    }
                    self.themes = crate::theme::all_themes();
                    self.set_theme(ctx, crate::theme::Theme::default_theme());
                }
            }
            Act::CheckUpdates => self.update.check(ctx, true),
            Act::Shortcuts => self.dialog = Some(Dialog::Shortcuts),
            Act::About => self.dialog = Some(Dialog::About),
            Act::SwapColors => std::mem::swap(&mut self.settings.fg, &mut self.settings.bg),
            Act::DefaultColors => {
                self.settings.fg = [0, 0, 0, 255];
                self.settings.bg = [255, 255, 255, 255];
            }
            Act::BrushSmaller | Act::BrushBigger => {
                let s = &mut self.settings.brush_size;
                let step = if *s < 10.0 { 1.0 } else if *s < 50.0 { 5.0 } else if *s < 100.0 { 10.0 } else { 25.0 };
                *s = if a == Act::BrushBigger { *s + step } else { *s - step }.clamp(1.0, 5000.0);
            }
            _ => {}
        }
    }

    pub fn doc_edit_pub(&mut self, f: impl FnOnce(&mut lumen_core::Document) -> Result<(), lumen_core::document::EditError>) {
        let Some(v) = self.views.get_mut(self.active) else { return };
        if let Err(e) = f(&mut v.doc) {
            v.doc.revert();
            self.error(e.to_string());
        }
    }
}

// ------------------------------------------------------------------------------------------------ options bar
pub fn options_bar(app: &mut LumenApp, ctx: &Context) {
    let frame = egui::Frame::new().fill(app.theme.c("window")).inner_margin(egui::Margin::symmetric(8, 5))
        .stroke(egui::Stroke::new(1.0_f32, app.theme.c("border")));
    egui::TopBottomPanel::top("options").frame(frame).show(ctx, |ui| {
        ui.horizontal(|ui| {
            let t = app.tools.tool;
            let (r, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
            crate::icons::tool(ui.painter(), r, t, app.theme.c("icon"));
            ui.label(RichText::new(t.name()).strong());
            ui.separator();
            let s = &mut app.settings;
            match t {
                Tool::Brush | Tool::Pencil | Tool::Eraser => {
                    ui.label("Size");
                    ui.add(egui::DragValue::new(&mut s.brush_size).range(1.0..=5000.0).speed(0.5).suffix(" px"));
                    if t != Tool::Pencil {
                        ui.label("Hardness");
                        let mut h = s.brush_hardness * 100.0;
                        if ui.add(egui::Slider::new(&mut h, 0.0..=100.0).suffix("%").integer()).changed() { s.brush_hardness = h / 100.0; }
                    }
                    ui.label("Opacity");
                    let mut o = s.brush_opacity * 100.0;
                    if ui.add(egui::Slider::new(&mut o, 1.0..=100.0).suffix("%").integer()).changed() { s.brush_opacity = o / 100.0; }
                }
                Tool::RectSelect | Tool::EllipseSelect | Tool::Lasso => {
                    for (op, name, tip) in [(SelectOp::Replace, "New", "New selection"), (SelectOp::Add, "Add", "Add to selection (Shift)"),
                                            (SelectOp::Subtract, "Subtract", "Subtract from selection (Alt)"), (SelectOp::Intersect, "Intersect", "Intersect with selection (Shift+Alt)")] {
                        if ui.selectable_label(app.tools.select_op == op, name).on_hover_text(tip).clicked() {
                            app.tools.select_op = op;
                        }
                    }
                    ui.separator();
                    ui.label("Feather");
                    ui.add(egui::DragValue::new(&mut app.tools.feather).range(0..=250).suffix(" px"));
                }
                Tool::Bucket => {
                    ui.label("Tolerance");
                    ui.add(egui::DragValue::new(&mut s.tolerance).range(0..=255));
                    ui.checkbox(&mut s.contiguous, "Contiguous");
                    ui.checkbox(&mut s.sample_all, "All Layers");
                    ui.label("Opacity");
                    let mut o = s.brush_opacity * 100.0;
                    if ui.add(egui::Slider::new(&mut o, 1.0..=100.0).suffix("%").integer()).changed() { s.brush_opacity = o / 100.0; }
                }
                Tool::Gradient => {
                    if ui.selectable_label(!app.tools.gradient_radial, "Linear").clicked() { app.tools.gradient_radial = false; }
                    if ui.selectable_label(app.tools.gradient_radial, "Radial").clicked() { app.tools.gradient_radial = true; }
                    ui.checkbox(&mut app.tools.gradient_reverse, "Reverse");
                    ui.label("Opacity");
                    let mut o = s.brush_opacity * 100.0;
                    if ui.add(egui::Slider::new(&mut o, 1.0..=100.0).suffix("%").integer()).changed() { s.brush_opacity = o / 100.0; }
                    ui.label(RichText::new("Foreground › background colour").color(app.theme.c("text_dim")));
                }
                Tool::RectShape | Tool::EllipseShape => {
                    ui.checkbox(&mut s.shape_fill, "Fill (foreground)");
                    ui.checkbox(&mut s.shape_stroke, "Stroke (background)");
                    ui.label("Width");
                    ui.add(egui::DragValue::new(&mut s.shape_width).range(0.5..=500.0).speed(0.2).suffix(" px"));
                }
                Tool::Line => {
                    ui.label("Weight");
                    ui.add(egui::DragValue::new(&mut s.shape_width).range(0.5..=500.0).speed(0.2).suffix(" px"));
                    ui.label(RichText::new("Hold Shift for 45° angles").color(app.theme.c("text_dim")));
                }
                Tool::Crop => {
                    if let Some(r) = app.tools.crop {
                        ui.label(format!("{} × {} px", r.w, r.h));
                        if ui.button("✔ Crop").on_hover_text("Enter").clicked() {
                            if let Some(v) = app.views.get_mut(app.active) { app.tools.commit_crop(v); }
                        }
                        if ui.button("✖ Cancel").on_hover_text("Esc").clicked() { app.tools.crop = None; }
                    } else {
                        ui.label(RichText::new("Drag over the part to keep, then press Enter").color(app.theme.c("text_dim")));
                    }
                }
                Tool::Type => type_options(app, ui),
                Tool::Zoom | Tool::Hand => {
                    let has = !app.views.is_empty();
                    let ctx = ui.ctx().clone();
                    if ui.add_enabled(has, egui::Button::new("100%")).clicked() { app.act(&ctx, Act::Actual); }
                    if ui.add_enabled(has, egui::Button::new("Fit Screen")).clicked() { app.act(&ctx, Act::Fit); }
                    ui.label(RichText::new(if t == Tool::Zoom { "Click to zoom in, Alt+click to zoom out" } else { "Drag to scroll (or hold Space with any tool)" }).color(app.theme.c("text_dim")));
                }
                Tool::Move => {
                    ui.label(RichText::new("Drag to move the layer · arrow keys nudge (Shift = 10 px)").color(app.theme.c("text_dim")));
                }
                Tool::Eyedropper => {
                    ui.label(RichText::new("Click to pick the foreground colour · Alt+click for the background").color(app.theme.c("text_dim")));
                }
            }
        });
    });
}

fn type_options(app: &mut LumenApp, ui: &mut Ui) {
    let fonts = app.fonts.clone();
    // edit the type layer being typed, or the defaults for the next one
    let editing = app.tools.typing.is_some();
    let mut td = if editing {
        let tools = &app.tools;
        app.views.get_mut(app.active).and_then(|v| tools.typing_layer(v)).and_then(|l| l.text.clone())
    } else {
        None
    };
    let (mut font, mut size, mut bold, mut italic, mut align, mut color) = match &td {
        Some(t) => (t.font.clone(), t.size, t.bold, t.italic, t.align, t.color),
        None => (app.settings.font.clone(), app.settings.font_size, false, false, 0u8, app.settings.fg),
    };
    let mut changed = false;
    egui::ComboBox::from_id_salt("font").width(180.0).selected_text(&font).show_ui(ui, |ui| {
        egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
            for f in &fonts {
                changed |= ui.selectable_value(&mut font, f.clone(), f).changed();
            }
        });
    });
    changed |= ui.add(egui::DragValue::new(&mut size).range(1.0..=2000.0).speed(0.5).suffix(" pt")).changed();
    changed |= ui.toggle_value(&mut bold, RichText::new("B").strong()).on_hover_text("Bold").changed();
    changed |= ui.toggle_value(&mut italic, RichText::new("I").italics()).on_hover_text("Italic").changed();
    for (i, s) in ["Left", "Center", "Right"].iter().enumerate() {
        if ui.selectable_label(align == i as u8, *s).clicked() {
            align = i as u8;
            changed = true;
        }
    }
    let mut c = egui::Color32::from_rgb(color[0], color[1], color[2]);
    if ui.color_edit_button_srgba(&mut c).changed() {
        color = [c.r(), c.g(), c.b(), 255];
        changed = true;
    }
    if !changed {
        if !editing {
            ui.label(RichText::new("Click on the picture to add text").color(app.theme.c("text_dim")));
        }
        return;
    }
    app.settings.font = font.clone();
    app.settings.font_size = size;
    if let Some(t) = &mut td {
        t.font = font;
        t.size = size;
        t.bold = bold;
        t.italic = italic;
        t.align = align;
        t.color = color;
        let tools = &app.tools;
        if let Some(l) = app.views.get_mut(app.active).and_then(|v| tools.typing_layer(v)) {
            l.text = Some(t.clone());
            lumen_core::tools::text::render(l);
        }
    } else {
        app.settings.fg = color;
    }
}
