//! Dialog boxes: New, Image Size, Canvas Size, Export, layer settings, selection changes, theme maker,
//! shortcuts, About, and "save changes?".

use egui::{Context, RichText, Vec2};
use lumen_core::io::Format;
use lumen_core::transform::{self, Resample};
use lumen_core::BlendMode;

use crate::actions::{label, long_label, shortcut_text, shortcuts, Act};
use crate::app::LumenApp;
use crate::plugins_ui::Anim;

pub enum Dialog {
    New { name: String, w: i32, h: i32, bg: usize },
    Export { quality: u8, format: usize },
    ImageSize { w: i32, h: i32, keep: bool, resample: usize, ratio: f32 },
    CanvasSize { w: i32, h: i32, anchor: u8 },
    NewLayer { name: String, opacity: f32, blend: BlendMode },
    LayerProps { name: String, opacity: f32, fill: f32, blend: BlendMode },
    ModifySel { act: Act, amount: i32 },
    ThemeEditor { name: String, base: String, text: String, accent: String },
    Shortcuts,
    About,
    Unsaved { view_id: u64, quit: bool },
}

const BACKGROUNDS: &[&str] = &["White", "Background Color", "Transparent", "Black"];
const RESAMPLE: &[(&str, Resample)] = &[("Nearest Neighbor (hard edges)", Resample::Nearest), ("Bilinear", Resample::Bilinear),
                                         ("Bicubic (smooth)", Resample::Bicubic), ("Lanczos (sharpest)", Resample::Lanczos)];
const EXPORTS: &[Format] = &[Format::Png, Format::Jpeg, Format::Webp, Format::Gif, Format::Bmp, Format::Tiff, Format::Ico];
const PRESETS: &[(&str, i32, i32)] = &[("1920 × 1080 (Full HD)", 1920, 1080), ("3840 × 2160 (4K)", 3840, 2160), ("1080 × 1080 (Square post)", 1080, 1080),
                                       ("1080 × 1920 (Story)", 1080, 1920), ("1280 × 720 (HD)", 1280, 720), ("2480 × 3508 (A4 @ 300 dpi)", 2480, 3508),
                                       ("800 × 600", 800, 600), ("512 × 512 (Icon)", 512, 512)];

pub struct AboutArt {
    logo: Option<Anim>,
    tko: Option<Anim>,
    pfp: Option<Anim>,
    lumen: Option<egui::TextureHandle>,
}

fn png_anim(ctx: &Context, name: &str, bytes: &[u8]) -> Option<Anim> {
    // a still PNG shown through the same widget as the GIFs
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (w, h) = (img.width() as u16, img.height() as u16);
    let mut out = Vec::new();
    {
        let mut e = gif::Encoder::new(&mut out, w, h, &[]).ok()?;
        let mut px = img.into_raw();
        let f = gif::Frame::from_rgba_speed(w, h, &mut px, 10);
        e.write_frame(&f).ok()?;
    }
    Anim::from_gif(ctx, name, &out)
}

fn ok_button(app: &LumenApp, ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(text).color(app.theme.c("accent_text"))).fill(app.theme.c("accent")).min_size(Vec2::new(80.0, 0.0))).clicked()
        || ui.input(|i| i.key_pressed(egui::Key::Enter))
}

fn buttons(app: &LumenApp, ui: &mut egui::Ui, ok_text: &str) -> (bool, bool) {
    let mut ok = false;
    let mut cancel = false;
    ui.add_space(8.0);
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 26.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ok = ok_button(app, ui, ok_text);
        cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
    });
    (ok, cancel)
}

fn size_field(ui: &mut egui::Ui, v: &mut i32) -> bool {
    ui.add(egui::DragValue::new(v).range(1..=lumen_core::MAX_SIDE as i32).speed(1.0).suffix(" px")).changed()
}

pub fn show(app: &mut LumenApp, ctx: &Context) {
    let Some(mut d) = app.dialog.take() else { return };
    let mut close = false;
    let id = egui::Id::new("dialog");
    match &mut d {
        Dialog::New { name, w, h, bg } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.heading("New");
                egui::Grid::new("new").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(name);
                    ui.end_row();
                    ui.label("Preset");
                    egui::ComboBox::from_id_salt("preset").selected_text("Choose…").show_ui(ui, |ui| {
                        for (n, pw, ph) in PRESETS {
                            if ui.selectable_label(false, *n).clicked() {
                                *w = *pw;
                                *h = *ph;
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Width");
                    size_field(ui, w);
                    ui.end_row();
                    ui.label("Height");
                    size_field(ui, h);
                    ui.end_row();
                    ui.label("Background");
                    egui::ComboBox::from_id_salt("bg").selected_text(BACKGROUNDS[*bg]).show_ui(ui, |ui| {
                        for (i, b) in BACKGROUNDS.iter().enumerate() {
                            ui.selectable_value(bg, i, *b);
                        }
                    });
                    ui.end_row();
                });
                let mp = (*w as f64 * *h as f64) / 1e6;
                ui.label(RichText::new(format!("{mp:.1} megapixels")).small().color(app.theme.c("text_dim")));
                let (ok, cancel) = buttons(app, ui, "Create");
                if ok {
                    let color = match *bg {
                        0 => Some([255, 255, 255, 255]),
                        1 => Some(app.settings.bg),
                        3 => Some([0, 0, 0, 255]),
                        _ => None,
                    };
                    app.settings.new_width = *w;
                    app.settings.new_height = *h;
                    app.settings.new_background = *bg;
                    let n = if name.trim().is_empty() { app.untitled_name() } else { name.trim().to_string() };
                    app.new_document(n, *w, *h, color);
                    close = true;
                }
                close |= cancel;
            });
        }
        Dialog::Export { quality, format } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("Export As");
                ui.label(RichText::new("Saves a flattened copy. Your document and its layers stay as they are.").color(app.theme.c("text_dim")));
                ui.add_space(6.0);
                egui::Grid::new("exp").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Format");
                    egui::ComboBox::from_id_salt("fmt").selected_text(EXPORTS[*format].label()).show_ui(ui, |ui| {
                        for (i, f) in EXPORTS.iter().enumerate() {
                            ui.selectable_value(format, i, f.label());
                        }
                    });
                    ui.end_row();
                    if matches!(EXPORTS[*format], Format::Jpeg) {
                        ui.label("Quality");
                        ui.add(egui::Slider::new(quality, 1..=100));
                        ui.end_row();
                    }
                });
                if !EXPORTS[*format].has_alpha() {
                    ui.label(RichText::new("This format has no transparency - see-through areas become white.").small().color(app.theme.c("text_dim")));
                }
                let (ok, cancel) = buttons(app, ui, "Export…");
                if ok {
                    let f = EXPORTS[*format];
                    let v = &app.views[app.active];
                    let stem = std::path::Path::new(&v.doc.name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    let mut dlg = rfd::FileDialog::new().add_filter(f.label(), &[f.ext()]).set_file_name(format!("{stem}.{}", f.ext()));
                    if let Some(dir) = v.doc.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf()).or(app.settings.last_dir.clone()) {
                        dlg = dlg.set_directory(dir);
                    }
                    if let Some(mut p) = dlg.save_file() {
                        if Format::from_path(&p) != Some(f) {
                            p.set_extension(f.ext());
                        }
                        app.export(ui.ctx(), p, *quality);
                        close = true;
                    }
                }
                close |= cancel;
            });
        }
        Dialog::ImageSize { w, h, keep, resample, ratio } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("Image Size");
                egui::Grid::new("is").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Width");
                    if size_field(ui, w) && *keep {
                        *h = ((*w as f32 / *ratio).round() as i32).max(1);
                    }
                    ui.end_row();
                    ui.label("Height");
                    if size_field(ui, h) && *keep {
                        *w = ((*h as f32 * *ratio).round() as i32).max(1);
                    }
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(keep, "Keep proportions");
                    ui.end_row();
                    ui.label("Resample");
                    egui::ComboBox::from_id_salt("rs").selected_text(RESAMPLE[*resample].0).show_ui(ui, |ui| {
                        for (i, (n, _)) in RESAMPLE.iter().enumerate() {
                            ui.selectable_value(resample, i, *n);
                        }
                    });
                    ui.end_row();
                });
                let (ok, cancel) = buttons(app, ui, "OK");
                if ok {
                    match lumen_core::check_size(*w as u32, *h as u32) {
                        Ok(()) => {
                            let v = &mut app.views[app.active];
                            transform::image_size(&mut v.doc.state, *w, *h, RESAMPLE[*resample].1);
                            v.doc.commit("Image Size");
                            v.fit_pending = true;
                            close = true;
                        }
                        Err(e) => app.error(e.to_string()),
                    }
                }
                close |= cancel;
            });
        }
        Dialog::CanvasSize { w, h, anchor } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("Canvas Size");
                egui::Grid::new("cs").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Width");
                    size_field(ui, w);
                    ui.end_row();
                    ui.label("Height");
                    size_field(ui, h);
                    ui.end_row();
                    ui.label("Anchor");
                    egui::Grid::new("anchor").spacing([2.0, 2.0]).show(ui, |ui| {
                        let (accent, dim, hover) = (app.theme.c("accent"), app.theme.c("text_dim"), app.theme.c("button_hover"));
                        for i in 0..9u8 {
                            // drawn, not typed: a filled dot for the anchor, rings for the rest
                            let (r, resp) = ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 4.0, hover);
                            }
                            if i == *anchor {
                                ui.painter().circle_filled(r.center(), 5.0, accent);
                            } else {
                                ui.painter().circle_stroke(r.center(), 4.0, egui::Stroke::new(1.2_f32, dim));
                            }
                            if resp.clicked() {
                                *anchor = i;
                            }
                            if i % 3 == 2 {
                                ui.end_row();
                            }
                        }
                    });
                    ui.end_row();
                });
                ui.label(RichText::new("New areas are filled with the background colour on the Background layer.").small().color(app.theme.c("text_dim")));
                let (ok, cancel) = buttons(app, ui, "OK");
                if ok {
                    match lumen_core::check_size(*w as u32, *h as u32) {
                        Ok(()) => {
                            let bg = app.settings.bg;
                            let v = &mut app.views[app.active];
                            transform::canvas_size(&mut v.doc.state, *w, *h, *anchor, bg);
                            v.doc.commit("Canvas Size");
                            v.fit_pending = true;
                            close = true;
                        }
                        Err(e) => app.error(e.to_string()),
                    }
                }
                close |= cancel;
            });
        }
        Dialog::NewLayer { name, opacity, blend } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading("New Layer");
                layer_fields(ui, name, opacity, None, blend);
                let (ok, cancel) = buttons(app, ui, "OK");
                if ok {
                    let v = &mut app.views[app.active];
                    let st = &mut v.doc.state;
                    let mut l = lumen_core::Layer::new(if name.trim().is_empty() { st.unique_name("Layer") } else { name.trim().to_string() });
                    l.opacity = *opacity / 100.0;
                    l.blend = *blend;
                    let at = (st.active + 1).min(st.layers.len());
                    st.layers.insert(at, l);
                    st.active = at;
                    v.doc.commit("New Layer");
                    close = true;
                }
                close |= cancel;
            });
        }
        Dialog::LayerProps { name, opacity, fill, blend } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading("Layer Properties");
                layer_fields(ui, name, opacity, Some(fill), blend);
                let (ok, cancel) = buttons(app, ui, "OK");
                if ok {
                    let v = &mut app.views[app.active];
                    if let Some(l) = v.doc.state.active_layer_mut() {
                        if !name.trim().is_empty() {
                            l.name = name.trim().chars().take(100).collect();
                        }
                        if !l.background {
                            l.opacity = *opacity / 100.0;
                            l.fill = *fill / 100.0;
                            l.blend = *blend;
                        }
                    }
                    v.doc.commit("Layer Properties");
                    close = true;
                }
                close |= cancel;
            });
        }
        Dialog::ModifySel { act, amount } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(280.0);
                ui.heading(label(*act).trim_end_matches('…'));
                ui.horizontal(|ui| {
                    ui.label(if *act == Act::Feather { "Feather Radius" } else if *act == Act::Grow { "Expand By" } else { "Contract By" });
                    ui.add(egui::DragValue::new(amount).range(1..=500).suffix(" px"));
                });
                let (ok, cancel) = buttons(app, ui, "OK");
                if ok {
                    let n = *amount;
                    let v = &mut app.views[app.active];
                    match act {
                        Act::Feather => v.doc.modify_selection("Feather", |m| m.feathered(n)),
                        Act::Grow => v.doc.modify_selection("Expand", |m| m.grown(n)),
                        _ => v.doc.modify_selection("Contract", |m| m.grown(-n)),
                    }
                    close = true;
                }
                close |= cancel;
            });
        }
        Dialog::ThemeEditor { name, base, text, accent } => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("New Theme");
                ui.label(RichText::new("Pick three colours - Lumen works out the rest.").color(app.theme.c("text_dim")));
                ui.add_space(6.0);
                let mut changed = false;
                egui::Grid::new("te").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(name);
                    ui.end_row();
                    for (l, v) in [("Background", &mut *base), ("Text", &mut *text), ("Accent", &mut *accent)] {
                        ui.label(l);
                        let c = lumen_core::color::parse_hex(v).unwrap_or([0, 0, 0, 255]);
                        let mut col = egui::Color32::from_rgb(c[0], c[1], c[2]);
                        if ui.color_edit_button_srgba(&mut col).changed() {
                            *v = lumen_core::color::to_hex([col.r(), col.g(), col.b(), 255]);
                            changed = true;
                        }
                        ui.end_row();
                    }
                });
                // live preview of the whole app
                let preview = crate::theme::Theme {
                    format: crate::theme::FORMAT.into(), id: "preview".into(), name: name.clone(), author: String::new(),
                    source: "user".into(), description: String::new(),
                    colors: crate::theme::complete(&crate::theme::generate(base, text, accent)),
                };
                if changed {
                    preview.apply_style(ui.ctx());
                }
                let (ok, cancel) = buttons(app, ui, "Save Theme");
                if ok {
                    match crate::theme::save_custom(name, base, text, accent) {
                        Ok(t) => {
                            app.themes = crate::theme::all_themes();
                            app.set_theme(ui.ctx(), t);
                            close = true;
                        }
                        Err(e) => app.error(e),
                    }
                }
                if cancel {
                    app.theme.apply_style(ui.ctx());
                    close = true;
                }
            });
        }
        Dialog::Shortcuts => {
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(520.0);
                ui.heading("Keyboard Shortcuts");
                egui::ScrollArea::vertical().max_height(460.0).show(ui, |ui| {
                    egui::Grid::new("sc").num_columns(4).striped(true).spacing([18.0, 4.0]).show(ui, |ui| {
                        let mut seen = std::collections::HashSet::new();
                        let mut list: Vec<(Act, String)> = shortcuts().into_iter().filter(|(a, _)| seen.insert(*a))
                            .map(|(a, _)| (a, shortcut_text(ui.ctx(), a))).collect();
                        list.sort_by_key(|(a, _)| long_label(*a));
                        let mut col = 0;
                        for (a, s) in list {
                            ui.label(long_label(a).trim_end_matches('…'));
                            ui.label(RichText::new(s).monospace().color(app.theme.c("accent")));
                            col += 1;
                            if col % 2 == 0 {
                                ui.end_row();
                            }
                        }
                        ui.end_row();
                    });
                    ui.add_space(8.0);
                    ui.label(RichText::new("Tools").strong());
                    ui.horizontal_wrapped(|ui| {
                        for g in crate::tools::GROUPS {
                            ui.label(format!("{} {:?}   ", g[0].name().trim_end_matches(" Tool"), g[0].key()));
                        }
                    });
                    ui.label(RichText::new("Shift + a tool's letter switches between the tools in its group. Hold Space to scroll the picture, Ctrl + wheel to zoom.").color(app.theme.c("text_dim")));
                });
                ui.add_space(6.0);
                if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        }
        Dialog::About => {
            if app.about.is_none() {
                app.about = Some(AboutArt {
                    logo: png_anim(ctx, "about-logo", include_bytes!("../../../assets/about/logo.png")),
                    tko: Anim::from_gif(ctx, "about-tko", include_bytes!("../../../assets/about/tko_logo.gif")),
                    pfp: Anim::from_gif(ctx, "about-pfp", include_bytes!("../../../assets/about/pfp.gif")),
                    lumen: image::load_from_memory(include_bytes!("../../../assets/lumen.png")).ok().map(|i| {
                        let i = i.into_rgba8();
                        ctx.load_texture("about-lumen", egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i), egui::TextureOptions::LINEAR)
                    }),
                });
            }
            let art = app.about.take();
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(560.0);
                ui.horizontal(|ui| {
                    if let Some(t) = art.as_ref().and_then(|a| a.lumen.as_ref()) {
                        ui.add(egui::Image::new((t.id(), Vec2::splat(56.0))));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Lumen").size(26.0).strong().color(app.theme.c("text_strong")));
                        ui.label(RichText::new(format!("Version {} · free and open, for everybody", crate::plugins_ui::APP_VERSION)).color(app.theme.c("text_dim")));
                    });
                });
                ui.add_space(8.0);
                ui.label("Lumen is free, and always will be. If it has earned a place in your toolkit, the best way to support it is to join the community. Come and say hi in our Discord servers, share what you've made, suggest what we should build next, or follow along on GitHub. We'd love to meet you.");
                ui.add_space(10.0);
                let cards: [(&str, &str, &str, &str, &str, Option<&Anim>); 3] = [
                    ("TopTracking.App", "Discord · Coming soon", "Our upcoming Call of Duty stat tracker. Join early for sneak peeks, beta access and launch news.", "Join the Discord", "https://discord.gg/wSGNAa5aCk", art.as_ref().and_then(|a| a.logo.as_ref())),
                    ("TKO Gaming & Services", "Discord", "Our gaming community and home of TKO's services. Friendly people, giveaways and support.", "Join the Discord", "https://www.discord.gg/TKO1", art.as_ref().and_then(|a| a.tko.as_ref())),
                    ("TRYPWiRE on GitHub", "GitHub", "Lumen and our other projects. Follow along, star a repo, or report a bug.", "Visit GitHub", "https://github.com/TRYPWiRE", art.as_ref().and_then(|a| a.pfp.as_ref())),
                ];
                ui.columns(3, |cols| {
                    for (ui, (name, kind, blurb, button, url, img)) in cols.iter_mut().zip(cards) {
                        egui::Frame::group(ui.style()).fill(app.theme.c("alt_row")).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                            ui.set_min_height(190.0);
                            ui.vertical_centered(|ui| {
                                if let Some(a) = img {
                                    a.show(ui, 72.0_f32.min(ui.available_width()));
                                }
                                ui.label(RichText::new(name).strong());
                                ui.label(RichText::new(kind).small().color(app.theme.c("accent")));
                                ui.label(RichText::new(blurb).small());
                                ui.add_space(4.0);
                                if ui.button(button).clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                                }
                            });
                        });
                    }
                });
                ui.add_space(8.0);
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 26.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                });
            });
            app.about = art;
        }
        Dialog::Unsaved { view_id, quit } => {
            let Some(i) = app.views.iter().position(|v| v.id == *view_id) else { return };
            let name = app.views[i].doc.name.clone();
            egui::Modal::new(id).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Save changes?");
                ui.label(format!("Do you want to save the changes to “{name}” before closing?"));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Save").color(app.theme.c("accent_text"))).fill(app.theme.c("accent"))).clicked() {
                        app.active = i;
                        app.quitting = *quit;
                        let before = app.file_jobs.len();
                        app.save(ui.ctx(), false, true);
                        if app.file_jobs.len() == before {
                            // the file dialog was cancelled: stay open
                            app.quitting = false;
                        } else {
                            close = true;
                        }
                    }
                    if ui.button("Don't Save").clicked() {
                        app.close_view(i, true);
                        if *quit {
                            app.quitting = true;
                            if app.close_all(true) {
                                app.allow_close = true;
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                            } else {
                                // close_all opened the next "save changes?" box
                                return;
                            }
                        }
                        close = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        app.quitting = false;
                        close = true;
                    }
                });
            });
            if app.dialog.is_some() {
                return;
            }
        }
    }
    if !close {
        app.dialog = Some(d);
    }
}

fn layer_fields(ui: &mut egui::Ui, name: &mut String, opacity: &mut f32, fill: Option<&mut f32>, blend: &mut BlendMode) {
    egui::Grid::new("lp").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Name");
        ui.text_edit_singleline(name);
        ui.end_row();
        ui.label("Mode");
        egui::ComboBox::from_id_salt("lpblend").selected_text(blend.label()).show_ui(ui, |ui| {
            for m in lumen_core::blend::MENU {
                match m {
                    Some(m) => { ui.selectable_value(blend, *m, m.label()); }
                    None => { ui.separator(); }
                }
            }
        });
        ui.end_row();
        ui.label("Opacity");
        ui.add(egui::Slider::new(opacity, 0.0..=100.0).suffix("%").integer());
        ui.end_row();
        if let Some(f) = fill {
            ui.label("Fill");
            ui.add(egui::Slider::new(f, 0.0..=100.0).suffix("%").integer());
            ui.end_row();
        }
    });
}
