//! Plugins: the catalogue window (browse, install, update, remove, with animated previews) and running plugin
//! commands with a settings dialog and live preview.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Color32, RichText, TextureHandle, Vec2};
use lumen_plugins::catalogue::{self, Catalogue, Entry};
use lumen_plugins::registry::Registry;
use lumen_plugins::runtime::Progress;
use lumen_plugins::{Command, Param, ParamKind};
use serde_json::{Map, Value};

use crate::jobs::Job;
use crate::theme::Theme;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------------------------- animated previews
pub struct Anim {
    frames: Vec<(TextureHandle, f32)>,
    total: f32,
    pub size: Vec2,
}

impl Anim {
    /// Decode a GIF (frames are composited the way browsers do), at most 400 frames and 800×600.
    pub fn from_gif(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<Anim> {
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::RGBA);
        opts.set_memory_limit(gif::MemoryLimit::Bytes(std::num::NonZeroU64::new(64 * 1024 * 1024).unwrap()));
        let mut d = opts.read_info(bytes).ok()?;
        let (w, h) = (d.width() as usize, d.height() as usize);
        if w == 0 || h == 0 || w > 800 || h > 600 {
            return None;
        }
        let mut canvas = vec![0u8; w * h * 4];
        let mut frames = Vec::new();
        let mut total = 0.0;
        while let Ok(Some(f)) = d.read_next_frame() {
            if frames.len() >= 400 {
                break;
            }
            let before = (f.dispose == gif::DisposalMethod::Previous).then(|| canvas.clone());
            let (fx, fy, fw, fh) = (f.left as usize, f.top as usize, f.width as usize, f.height as usize);
            for y in 0..fh {
                for x in 0..fw {
                    let (cx, cy) = (fx + x, fy + y);
                    if cx >= w || cy >= h {
                        continue;
                    }
                    let s = &f.buffer[(y * fw + x) * 4..(y * fw + x) * 4 + 4];
                    if s[3] > 0 {
                        canvas[(cy * w + cx) * 4..(cy * w + cx) * 4 + 4].copy_from_slice(s);
                    }
                }
            }
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &canvas);
            let delay = (f.delay.max(2) as f32) / 100.0;
            frames.push((ctx.load_texture(format!("{name}-{}", frames.len()), img, egui::TextureOptions::LINEAR), delay));
            total += delay;
            match f.dispose {
                gif::DisposalMethod::Background => {
                    for y in fy..(fy + fh).min(h) {
                        for x in fx..(fx + fw).min(w) {
                            canvas[(y * w + x) * 4..(y * w + x) * 4 + 4].fill(0);
                        }
                    }
                }
                gif::DisposalMethod::Previous => {
                    if let Some(b) = before {
                        canvas = b;
                    }
                }
                _ => {}
            }
        }
        (!frames.is_empty()).then(|| Anim { frames, total, size: Vec2::new(w as f32, h as f32) })
    }

    pub fn frame(&self, time: f64) -> &TextureHandle {
        let mut t = (time as f32) % self.total.max(0.01);
        for (tex, d) in &self.frames {
            if t < *d {
                return tex;
            }
            t -= d;
        }
        &self.frames[0].0
    }

    pub fn show(&self, ui: &mut egui::Ui, width: f32) {
        let size = Vec2::new(width, width * self.size.y / self.size.x);
        let t = ui.input(|i| i.time);
        ui.add(egui::Image::new((self.frame(t).id(), size)).corner_radius(6.0));
        if self.frames.len() > 1 {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
    }
}

enum Preview {
    Loading(Job<Result<Vec<u8>, String>>),
    Ready(Anim),
    Failed,
}

/// Newest catalogue publish time seen on this computer (rollback protection).
fn seen_catalogue() -> u64 {
    std::fs::read_to_string(crate::settings::plugins_dir().join(".catalogue-seen")).ok()
        .and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

fn remember_catalogue(t: u64) {
    if t > seen_catalogue() {
        let _ = std::fs::write(crate::settings::plugins_dir().join(".catalogue-seen"), t.to_string());
    }
}

// ---------------------------------------------------------------------------------------------- manager
#[derive(PartialEq, Clone, Copy)]
pub enum Tab {
    Browse,
    Installed,
    Updates,
}

pub struct PluginManager {
    pub registry: Arc<Mutex<Registry>>,
    pub catalogue: Option<Catalogue>,
    cat_job: Option<Job<Result<Catalogue, String>>>,
    pub cat_error: Option<String>,
    previews: HashMap<String, Preview>,
    installs: HashMap<String, Job<Result<String, String>>>,
    pub open: bool,
    pub tab: Tab,
    search: String,
    pub notices: Vec<String>,
    /// Install newer versions without asking once the catalogue arrives.
    pub auto_update: bool,
    auto_update_done: bool,
    /// A plugin that asks for permissions, waiting for the person to allow it.
    pub confirm: Option<Confirm>,
}

pub enum Confirm {
    Download(Entry),
    File { bytes: Vec<u8>, name: String, permissions: Vec<String> },
}

impl PluginManager {
    pub fn new() -> PluginManager {
        let dir = crate::settings::plugins_dir();
        let _ = std::fs::create_dir_all(&dir);
        let mut reg = Registry::new(dir, lumen_plugins::trusted_key());
        reg.load();
        PluginManager {
            registry: Arc::new(Mutex::new(reg)),
            catalogue: None,
            cat_job: None,
            cat_error: None,
            previews: HashMap::new(),
            installs: HashMap::new(),
            open: false,
            tab: Tab::Browse,
            search: String::new(),
            notices: Vec::new(),
            auto_update: false,
            auto_update_done: false,
            confirm: None,
        }
    }

    pub fn reg(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.cat_job.is_some() {
            return;
        }
        self.cat_error = None;
        self.cat_job = Some(Job::spawn("Loading plugins", ctx, |st| {
            Catalogue::fetch(&st.cancel).map_err(|e| e.to_string())
        }));
    }

    /// Plugins with a newer version in the catalogue: (entry, installed version).
    pub fn updates(&self) -> Vec<(Entry, String)> {
        let Some(c) = &self.catalogue else { return vec![] };
        let installed = self.reg().versions();
        c.plugins.iter().filter_map(|e| {
            let v = installed.get(&e.id)?;
            (lumen_plugins::version_cmp(&e.version, v).is_gt() && lumen_plugins::version_cmp(&e.min_app, APP_VERSION).is_le())
                .then(|| (e.clone(), v.clone()))
        }).collect()
    }

    pub fn install(&mut self, ctx: &egui::Context, e: &Entry) {
        if self.installs.contains_key(&e.id) {
            return;
        }
        let entry = e.clone();
        let reg = self.registry.clone();
        self.installs.insert(e.id.clone(), Job::spawn(format!("Installing {}", e.name), ctx, move |st| {
            let bytes = catalogue::download(&entry, &st.cancel, &mut |done, total| {
                if total > 0 {
                    st.set(done as f32 / total as f32 * 0.9);
                }
            }).map_err(|e| e.to_string())?;
            // verify + compile happen here, off the UI thread
            let mut r = reg.lock().unwrap_or_else(|e| e.into_inner());
            r.install(&bytes, APP_VERSION).map_err(|e| e.to_string())
        }));
    }

    /// Install, first asking the person when the plugin wants permissions. An update that asks for nothing
    /// new installs straight away.
    pub fn ask_install(&mut self, ctx: &egui::Context, e: &Entry) {
        let had: Vec<String> = self.reg().get(&e.id).map(|p| p.package.manifest.permissions.clone()).unwrap_or_default();
        if e.permissions.iter().any(|p| !had.contains(p)) {
            self.confirm = Some(Confirm::Download(e.clone()));
        } else {
            self.install(ctx, e);
        }
    }

    /// The "allow this plugin to…?" box. Returns a verified file the person allowed, for the app to install.
    pub fn confirm_window(&mut self, ctx: &egui::Context, theme: &Theme) -> Option<Vec<u8>> {
        let c = self.confirm.as_ref()?;
        let (name, perms) = match c {
            Confirm::Download(e) => (e.name.clone(), e.permissions.clone()),
            Confirm::File { name, permissions, .. } => (name.clone(), permissions.clone()),
        };
        let mut yes = false;
        let mut no = false;
        egui::Modal::new(egui::Id::new("plugin-permissions")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(format!("Allow {name}?"));
            ui.label(format!("{name} asks to:"));
            for p in &perms {
                ui.label(RichText::new(format!("•  {}", lumen_plugins::manifest::permission_text(p))).strong());
            }
            ui.add_space(4.0);
            ui.label(RichText::new("It still can't read or change your files, or run anything else on your PC.").color(theme.c("text_dim")));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                yes = ui.add(egui::Button::new(RichText::new("Allow and Install").color(theme.c("accent_text"))).fill(theme.c("accent"))).clicked();
                no = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        });
        if no {
            self.confirm = None;
        }
        if yes {
            match self.confirm.take() {
                Some(Confirm::Download(e)) => self.install(ctx, &e),
                Some(Confirm::File { bytes, .. }) => return Some(bytes),
                None => {}
            }
        }
        None
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        self.reg().remove(id).map_err(|e| e.to_string())
    }

    /// Call every frame: picks up finished downloads and installs.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(j) = &self.cat_job {
            if let Some(r) = j.poll() {
                self.cat_job = None;
                match r {
                    Some(Ok(c)) if c.published < seen_catalogue() => {
                        self.cat_error = Some("The plugin list from the server is older than one Lumen has already seen, so it was ignored.".into());
                    }
                    Some(Ok(c)) => {
                        remember_catalogue(c.published);
                        self.catalogue = Some(c);
                        if self.auto_update && !self.auto_update_done {
                            self.auto_update_done = true;
                            for (e, _) in self.updates() {
                                self.install(ctx, &e);
                            }
                        }
                    }
                    Some(Err(e)) => self.cat_error = Some(e),
                    None => self.cat_error = Some("Loading the plugin list failed.".into()),
                }
            }
        }
        let done: Vec<(String, Option<Result<String, String>>)> = self.installs.iter()
            .filter_map(|(k, j)| j.poll().map(|r| (k.clone(), r))).collect();
        for (k, r) in done {
            self.installs.remove(&k);
            match r {
                Some(Ok(id)) => {
                    let name = self.reg().get(&id).map(|p| p.package.manifest.name.clone()).unwrap_or(id);
                    self.notices.push(format!("{name} is installed and ready."));
                }
                Some(Err(e)) => self.notices.push(e),
                None => self.notices.push("The install stopped unexpectedly.".into()),
            }
        }
    }

    fn preview_for(&mut self, ctx: &egui::Context, e: &Entry) -> Option<&Anim> {
        if !self.previews.contains_key(&e.id) {
            // an installed plugin carries its own preview
            let local = self.reg().get(&e.id).and_then(|p| p.package.preview().map(|b| b.to_vec()));
            let p = match local.and_then(|b| Anim::from_gif(ctx, &format!("pv-{}", e.id), &b)) {
                Some(a) => Preview::Ready(a),
                None if e.preview_url.is_empty() => Preview::Failed,
                None => {
                    let entry = e.clone();
                    Preview::Loading(Job::spawn("preview", ctx, move |st| catalogue::preview(&entry, &st.cancel).map_err(|e| e.to_string())))
                }
            };
            self.previews.insert(e.id.clone(), p);
        }
        if let Some(Preview::Loading(j)) = self.previews.get(&e.id) {
            if let Some(r) = j.poll() {
                let p = match r.and_then(|r| r.ok()).and_then(|b| Anim::from_gif(ctx, &format!("pv-{}", e.id), &b)) {
                    Some(a) => Preview::Ready(a),
                    None => Preview::Failed,
                };
                self.previews.insert(e.id.clone(), p);
            }
        }
        match self.previews.get(&e.id) {
            Some(Preview::Ready(a)) => Some(a),
            _ => None,
        }
    }

    // ------------------------------------------------------------------ window
    pub fn window(&mut self, ctx: &egui::Context, theme: &Theme) {
        if !self.open {
            return;
        }
        if self.catalogue.is_none() && self.cat_job.is_none() && self.cat_error.is_none() {
            self.refresh(ctx);
        }
        let mut open = self.open;
        // always inside Lumen's window, however big it was made before (the list scrolls inside it)
        crate::media::tool_window("Plugins", &mut open, ctx, [860.0, 640.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let n_up = self.updates().len();
                    ui.selectable_value(&mut self.tab, Tab::Browse, "Browse");
                    let n_installed = self.reg().plugins.len();
                    ui.selectable_value(&mut self.tab, Tab::Installed, format!("Installed ({n_installed})"));
                    ui.selectable_value(&mut self.tab, Tab::Updates, if n_up > 0 { format!("Updates ({n_up})") } else { "Updates".into() });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.cat_job.is_some() {
                            ui.spinner();
                        } else if ui.button("⟳ Refresh").clicked() {
                            self.refresh(ctx);
                        }
                        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search").desired_width(180.0));
                    });
                });
                ui.separator();
                if let Some(e) = &self.cat_error {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("Couldn't load the plugin list: {e}"));
                }
                if lumen_plugins::trusted_key().is_none() {
                    ui.colored_label(ui.visuals().error_fg_color,
                        "This build of Lumen has no plugin key, so it can't install plugins. (Developers: run build.bat, which makes one.)");
                }
                let problems = self.reg().problems.clone();
                for (f, why) in problems {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("{f} wasn't loaded: {why}"));
                }
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.tab {
                    Tab::Browse => self.browse(ui, ctx, theme, false),
                    Tab::Updates => self.browse(ui, ctx, theme, true),
                    Tab::Installed => self.installed(ui, ctx, theme),
                });
            });
        self.open = open;
    }

    fn matches(&self, name: &str, desc: &str, features: &[String]) -> bool {
        let q = self.search.trim().to_lowercase();
        q.is_empty() || name.to_lowercase().contains(&q) || desc.to_lowercase().contains(&q)
            || features.iter().any(|f| f.to_lowercase().contains(&q))
    }

    fn browse(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &Theme, only_updates: bool) {
        let Some(cat) = self.catalogue.clone() else {
            if self.cat_job.is_some() {
                ui.horizontal(|ui| { ui.spinner(); ui.label("Loading the plugin list…"); });
            }
            return;
        };
        let installed = self.reg().versions();
        let mut shown = 0;
        for e in &cat.plugins {
            if !self.matches(&e.name, &e.description, &e.features) {
                continue;
            }
            let have = installed.get(&e.id).cloned();
            let newer = have.as_ref().is_some_and(|v| lumen_plugins::version_cmp(&e.version, v).is_gt());
            if only_updates && !newer {
                continue;
            }
            shown += 1;
            self.card(ui, ctx, theme, e, have, newer);
        }
        if shown == 0 {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new(if only_updates { "Everything is up to date." } else { "No plugins match." }).color(theme.c("text_dim"))));
        }
    }

    fn card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &Theme, e: &Entry, have: Option<String>, newer: bool) {
        egui::Frame::group(ui.style()).fill(theme.c("alt_row")).corner_radius(8.0).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let pw = 300.0_f32.min(ui.available_width() * 0.45);
                match self.preview_for(ctx, e) {
                    Some(a) => a.show(ui, pw),
                    None => {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(pw, pw * 0.625), egui::Sense::hover());
                        ui.painter().rect_filled(r, 6.0, theme.c("input"));
                        if matches!(self.previews.get(&e.id), Some(Preview::Loading(_))) {
                            ui.put(egui::Rect::from_center_size(r.center(), Vec2::splat(24.0)), egui::Spinner::new());
                        } else {
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "No preview", egui::FontId::proportional(13.0), theme.c("text_dim"));
                        }
                    }
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&e.name).size(18.0).strong().color(theme.c("text_strong")));
                        ui.label(RichText::new(format!("v{}", e.version)).color(theme.c("text_dim")));
                    });
                    let mut sub = String::new();
                    if !e.author.is_empty() { sub.push_str(&format!("by {}", e.author)); }
                    if !e.category.is_empty() { sub.push_str(&format!("  ·  {}", e.category)); }
                    sub.push_str(&format!("  ·  {}", human_size(e.size)));
                    ui.label(RichText::new(sub).small().color(theme.c("text_dim")));
                    ui.add_space(4.0);
                    ui.label(&e.description);
                    if !e.features.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                            for f in &e.features {
                                egui::Frame::new().fill(theme.c("button")).corner_radius(10.0).inner_margin(egui::Margin::symmetric(8, 2))
                                    .show(ui, |ui| ui.add(egui::Label::new(RichText::new(f).small()).wrap_mode(egui::TextWrapMode::Extend)));
                            }
                        });
                    }
                    ui.add_space(8.0);
                    let too_new = lumen_plugins::version_cmp(&e.min_app, APP_VERSION).is_gt();
                    ui.horizontal(|ui| {
                        if let Some(j) = self.installs.get(&e.id) {
                            ui.add(egui::ProgressBar::new(j.status.get().unwrap_or(0.0)).desired_width(160.0).show_percentage());
                            if ui.button("Cancel").clicked() { j.cancel(); }
                        } else if too_new {
                            ui.colored_label(ui.visuals().warn_fg_color, format!("Needs Lumen {} or newer - update Lumen first (Help › Check for Updates).", e.min_app));
                        } else if newer {
                            if ui.add(egui::Button::new(RichText::new(format!("Update to {}", e.version)).color(theme.c("accent_text"))).fill(theme.c("accent"))).clicked() {
                                self.ask_install(ctx, e);
                            }
                            ui.label(RichText::new(format!("You have {}", have.unwrap_or_default())).color(theme.c("text_dim")));
                        } else if have.is_some() {
                            ui.label(RichText::new("✔ Installed").color(theme.c("accent")));
                            if ui.button("Remove").clicked() {
                                if let Err(err) = self.remove(&e.id) { self.notices.push(err); }
                            }
                        } else if ui.add(egui::Button::new(RichText::new("Install").color(theme.c("accent_text"))).fill(theme.c("accent")).min_size(Vec2::new(90.0, 26.0))).clicked() {
                            self.ask_install(ctx, e);
                        }
                    });
                    if !e.permissions.is_empty() {
                        ui.add_space(2.0);
                        ui.label(RichText::new("Needs permission to:").small().strong().color(theme.c("text_dim")));
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for p in &e.permissions {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.label(RichText::new("•").small().color(theme.c("text_dim")));
                                ui.add(egui::Label::new(RichText::new(lumen_plugins::manifest::permission_text(p)).small().color(theme.c("text_dim"))).wrap());
                            });
                        }
                    }
                });
            });
        });
        ui.add_space(8.0);
    }

    fn installed(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, theme: &Theme) {
        let list: Vec<_> = self.reg().plugins.clone();
        if list.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No plugins yet.").size(16.0));
                ui.label(RichText::new("Filters and tools come as plugins - pick the ones you want in Browse.").color(theme.c("text_dim")));
                if ui.button("Browse plugins").clicked() { self.tab = Tab::Browse; }
            });
            return;
        }
        for p in list {
            let m = &p.package.manifest;
            if !self.matches(&m.name, &m.description, &[]) {
                continue;
            }
            let catalogue_entry = self.catalogue.as_ref().and_then(|c| c.plugins.iter().find(|e| e.id == m.id).cloned());
            let e = Entry {
                id: m.id.clone(), name: m.name.clone(), version: m.version.clone(), author: m.author.clone(),
                description: m.description.clone(), min_app: m.min_app.clone(),
                size: std::fs::metadata(&p.path).map(|x| x.len()).unwrap_or(0), sha256: String::new(), url: String::new(),
                preview_url: String::new(), preview_sha256: String::new(),
                features: m.commands.iter().map(|c| c.name.trim_end_matches('…').to_string()).collect(),
                category: m.category.clone(),
                permissions: m.permissions.clone(),
            };
            let newer = catalogue_entry.as_ref().is_some_and(|c| lumen_plugins::version_cmp(&c.version, &m.version).is_gt());
            if newer {
                let c = catalogue_entry.unwrap();
                self.card(ui, ctx, theme, &c, Some(m.version.clone()), true);
            } else {
                self.card(ui, ctx, theme, &e, Some(m.version.clone()), false);
            }
        }
    }
}

pub fn human_size(n: u64) -> String {
    if n >= 1_048_576 {
        format!("{:.1} MB", n as f64 / 1_048_576.0)
    } else {
        format!("{} KB", n.div_ceil(1024).max(1))
    }
}

// ---------------------------------------------------------------------------------------------- running commands
pub type Runner = Arc<dyn Fn(&str, &Value, &mut [u8], u32, u32, Arc<Progress>) -> Result<(), String> + Send + Sync>;

/// A command ready to run: from a plugin, or one of Lumen's own adjustments.
#[derive(Clone)]
pub struct Action {
    pub command: Command,
    pub runner: Runner,
}

pub fn plugin_action(mgr: &PluginManager, plugin_id: &str, command_id: &str) -> Result<Action, String> {
    let reg = mgr.reg();
    let p = reg.get(plugin_id).ok_or("That plugin isn't installed any more.")?.clone();
    drop(reg);
    let cmd = p.package.manifest.commands.iter().find(|c| c.id == command_id).ok_or("The plugin no longer has that command.")?.clone();
    let compiled = p.plugin().map_err(|e| e.to_string())?;
    let runner: Runner = Arc::new(move |c, params, px, w, h, prog| compiled.run(c, params, px, w, h, prog).map_err(|e| e.to_string()));
    Ok(Action { command: cmd, runner })
}

fn param(id: &str, label: &str, kind: ParamKind) -> Param {
    Param { id: id.into(), label: label.into(), kind }
}

/// Image › Adjustments that are part of Lumen itself.
pub fn builtin(id: &str) -> Option<Action> {
    let (name, params, f): (&str, Vec<Param>, fn(&Value, &mut [u8])) = match id {
        "invert" => ("Invert", vec![], |_, px| lumen_core::adjust::invert(px)),
        "desaturate" => ("Desaturate", vec![], |_, px| lumen_core::adjust::desaturate(px)),
        "hue-saturation" => ("Hue/Saturation…", vec![
            param("hue", "Hue", ParamKind::Int { min: -180, max: 180, default: 0, unit: "°".into() }),
            param("saturation", "Saturation", ParamKind::Int { min: -100, max: 100, default: 0, unit: String::new() }),
            param("lightness", "Lightness", ParamKind::Int { min: -100, max: 100, default: 0, unit: String::new() }),
        ], |p, px| {
            let g = |k: &str| p.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
            lumen_core::adjust::hue_saturation(px, g("hue"), g("saturation"), g("lightness"))
        }),
        _ => return None,
    };
    let runner: Runner = Arc::new(move |_, params, px, _, _, _| { f(params, px); Ok(()) });
    Some(Action {
        command: Command { id: id.into(), name: name.into(), menu: "Image/Adjustments".into(), description: String::new(), params, preview: true, demo: None, shortcut: String::new(), new_layer: None },
        runner,
    })
}

pub fn defaults(cmd: &Command) -> Map<String, Value> {
    cmd.params.iter().map(|p| (p.id.clone(), p.default_value())).collect()
}

/// A plugin (or built-in) command's settings dialog with live preview.
pub struct FilterSession {
    pub action: Action,
    pub params: Map<String, Value>,
    pub preview: bool,
    job: Option<(Job<Result<Vec<u8>, String>>, Arc<Progress>, Map<String, Value>)>,
    /// Parameters of the result currently shown on the canvas.
    shown: Option<Map<String, Value>>,
    changed_at: Option<Instant>,
    pub input: Arc<Vec<u8>>,
    pub size: (u32, u32),
    pub error: Option<String>,
    /// OK was pressed while the result was still being worked out.
    finishing: bool,
}

pub enum SessionEnd {
    Open,
    /// Apply these pixels as the final result.
    Apply(Vec<u8>, Map<String, Value>),
    Cancel,
}

impl FilterSession {
    pub fn new(action: Action, params: Map<String, Value>, input: Vec<u8>, size: (u32, u32)) -> FilterSession {
        FilterSession {
            preview: action.command.preview,
            action,
            params,
            job: None,
            shown: None,
            changed_at: Some(Instant::now() - Duration::from_secs(1)),
            input: Arc::new(input),
            size,
            error: None,
            finishing: false,
        }
    }

    pub fn start(&mut self, ctx: &egui::Context) {
        if let Some((j, p, _)) = self.job.take() {
            p.cancel();
            j.cancel();
        }
        let action = self.action.clone();
        let params = self.params.clone();
        let input = self.input.clone();
        let (w, h) = self.size;
        let prog = Progress::new();
        let p2 = prog.clone();
        let pv = Value::Object(params.clone());
        let job = Job::spawn(action.command.name.clone(), ctx, move |st| {
            let mut px = (*input).clone();
            let watcher = p2.clone();
            let r = (action.runner)(&action.command.id, &pv, &mut px, w, h, p2);
            st.set(watcher.fraction());
            r.map(|_| px)
        });
        self.job = Some((job, prog, params));
        self.error = None;
    }

    pub fn progress(&self) -> Option<f32> {
        self.job.as_ref().map(|(_, p, _)| p.fraction())
    }

    /// Poll the running job. Returns new preview pixels to show.
    pub fn poll(&mut self) -> Option<Vec<u8>> {
        let (job, _, params) = self.job.as_ref()?;
        let r = job.poll()?;
        let params = params.clone();
        self.job = None;
        match r {
            Some(Ok(px)) => {
                self.shown = Some(params);
                Some(px)
            }
            Some(Err(e)) => {
                self.error = Some(e);
                self.finishing = false;
                None
            }
            None => {
                self.error = Some("The filter crashed.".into());
                self.finishing = false;
                None
            }
        }
    }

    pub fn cancel_job(&mut self) {
        if let Some((j, p, _)) = self.job.take() {
            p.cancel();
            j.cancel();
        }
    }

    /// The dialog. Returns what should happen; `last` = the pixels from the most recent result.
    pub fn ui(&mut self, ctx: &egui::Context, theme: &Theme, last: &Option<Vec<u8>>) -> SessionEnd {
        let mut end = SessionEnd::Open;
        let mut changed = false;
        // see-through backdrop and movable, so the live preview stays visible
        let area = egui::Area::new(egui::Id::new("filter-dialog-area"))
            .kind(egui::UiKind::Modal)
            .order(egui::Order::Foreground)
            .default_pos(ctx.screen_rect().right_top() + egui::vec2(-720.0, 110.0))
            .movable(true);
        egui::Modal::new(egui::Id::new("filter-dialog")).area(area).backdrop_color(Color32::TRANSPARENT).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(self.action.command.name.trim_end_matches('…'));
            if !self.action.command.description.is_empty() {
                ui.label(RichText::new(&self.action.command.description).color(theme.c("text_dim")));
            }
            ui.add_space(6.0);
            for p in self.action.command.params.clone() {
                if let ParamKind::Curve { channels } = &p.kind {
                    let v = self.params.entry(p.id.clone()).or_insert_with(|| p.default_value());
                    changed |= curve_widget(ui, &p.id, channels, v, theme);
                    ui.add_space(4.0);
                }
            }
            egui::Grid::new("params").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                for p in self.action.command.params.clone() {
                    if matches!(p.kind, ParamKind::Curve { .. }) {
                        continue;
                    }
                    ui.label(&p.label);
                    let v = self.params.entry(p.id.clone()).or_insert_with(|| p.default_value());
                    changed |= param_widget(ui, &p, v);
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            if let Some(e) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.horizontal(|ui| {
                if ui.checkbox(&mut self.preview, "Preview").changed() {
                    changed = true;
                }
                if let Some(f) = self.progress() {
                    ui.add(egui::ProgressBar::new(f).desired_width(120.0).animate(true));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = ui.add_enabled(!self.finishing, egui::Button::new(RichText::new("OK").color(theme.c("accent_text"))).fill(theme.c("accent")).min_size(Vec2::new(72.0, 0.0)));
                    if ok.clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.finishing = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        end = SessionEnd::Cancel;
                    }
                    if ui.button("Reset").clicked() {
                        self.params = defaults(&self.action.command);
                        changed = true;
                    }
                });
            });
        });
        if matches!(end, SessionEnd::Cancel) {
            self.cancel_job();
            return end;
        }
        if changed {
            self.changed_at = Some(Instant::now());
        }
        let up_to_date = self.shown.as_ref() == Some(&self.params);
        if self.finishing {
            if up_to_date && last.is_some() && self.job.is_none() {
                return SessionEnd::Apply(last.clone().unwrap(), self.params.clone());
            }
            let running_right = self.job.as_ref().is_some_and(|(_, _, p)| p == &self.params);
            if !running_right {
                self.start(ctx);
            }
        } else if self.preview {
            // wait a moment after the last change, then work out the preview
            if let Some(t) = self.changed_at {
                if t.elapsed() >= Duration::from_millis(120) {
                    self.changed_at = None;
                    if !up_to_date {
                        self.start(ctx);
                    }
                } else {
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        end
    }

    pub fn finishing(&self) -> bool {
        self.finishing
    }
}

/// One control for a manifest parameter. Returns true when the value changed.
fn param_widget(ui: &mut egui::Ui, p: &Param, v: &mut Value) -> bool {
    match &p.kind {
        ParamKind::Float { min, max, step, unit, .. } => {
            let mut x = v.as_f64().unwrap_or(*min).clamp(*min, *max);
            let mut s = egui::Slider::new(&mut x, *min..=*max).suffix(if unit.is_empty() { String::new() } else { format!(" {unit}") });
            if *step > 0.0 {
                s = s.step_by(*step);
            }
            if *max / min.abs().max(0.01) > 200.0 && *min >= 0.0 {
                s = s.logarithmic(true);
            }
            let r = ui.add(s).changed();
            *v = x.into();
            r
        }
        ParamKind::Int { min, max, unit, .. } => {
            let mut x = v.as_f64().map(|f| f.round() as i64).unwrap_or(*min).clamp(*min, *max);
            let mut s = egui::Slider::new(&mut x, *min..=*max).suffix(if unit.is_empty() { String::new() } else { format!(" {unit}") });
            if *max > 300 && *min >= 0 {
                s = s.logarithmic(true);
            }
            let r = ui.add(s).changed();
            *v = x.into();
            r
        }
        ParamKind::Bool { .. } => {
            let mut b = v.as_bool().unwrap_or(false);
            let r = ui.checkbox(&mut b, "").changed();
            *v = b.into();
            r
        }
        ParamKind::Choice { options, .. } => {
            let mut i = v.as_u64().unwrap_or(0) as usize;
            i = i.min(options.len().saturating_sub(1));
            let mut changed = false;
            egui::ComboBox::from_id_salt(&p.id).selected_text(options.get(i).cloned().unwrap_or_default()).show_ui(ui, |ui| {
                for (k, o) in options.iter().enumerate() {
                    changed |= ui.selectable_value(&mut i, k, o).changed();
                }
            });
            *v = i.into();
            changed
        }
        ParamKind::Curve { .. } => false,
        ParamKind::Color { default } => {
            let hex = v.as_str().unwrap_or(default).to_string();
            let c = lumen_core::color::parse_hex(&hex).unwrap_or([0, 0, 0, 255]);
            let mut col = Color32::from_rgb(c[0], c[1], c[2]);
            let r = ui.color_edit_button_srgba(&mut col).changed();
            *v = lumen_core::color::to_hex([col.r(), col.g(), col.b(), 255]).into();
            r
        }
    }
}

/// A Photoshop-style curves editor: click to add a point, drag to move it, drag it off the graph to remove it.
fn curve_widget(ui: &mut egui::Ui, id: &str, channels: &[String], v: &mut Value, theme: &Theme) -> bool {
    let ch_id = egui::Id::new(("curve-channel", id));
    let drag_id = egui::Id::new(("curve-drag", id));
    let mut ch: usize = ui.data(|d| d.get_temp(ch_id)).unwrap_or(0);
    let mut changed = false;
    if !v.is_object() {
        *v = Value::Object(Map::new());
    }
    let read = |v: &Value, ch: usize| -> Vec<(f64, f64)> {
        let pts: Vec<(f64, f64)> = v.get(ch.to_string()).and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|q| Some((q.get(0)?.as_f64()?, q.get(1)?.as_f64()?))).collect()).unwrap_or_default();
        if pts.len() < 2 { vec![(0.0, 0.0), (255.0, 255.0)] } else { pts }
    };
    let mut pts = read(v, ch);
    ui.horizontal(|ui| {
        ui.label("Channel");
        egui::ComboBox::from_id_salt(ch_id).selected_text(channels.get(ch).cloned().unwrap_or_default()).show_ui(ui, |ui| {
            for (k, name) in channels.iter().enumerate() {
                if ui.selectable_value(&mut ch, k, name).changed() {
                    ui.data_mut(|d| d.insert_temp(ch_id, ch));
                }
            }
        });
        if ui.button("Reset").clicked() {
            pts = vec![(0.0, 0.0), (255.0, 255.0)];
            changed = true;
        }
    });
    pts = if changed { pts } else { read(v, ch) };
    let size = 256.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size + 2.0), egui::Sense::click_and_drag());
    let to_px = |x: f64, y: f64| egui::pos2(rect.left() + 1.0 + x as f32, rect.top() + 1.0 + (255.0 - y) as f32);
    let from_px = |p: egui::Pos2| (((p.x - rect.left() - 1.0) as f64).clamp(0.0, 255.0).round(), ((255.0 - (p.y - rect.top() - 1.0)) as f64).clamp(0.0, 255.0).round());
    let mut drag: Option<usize> = ui.data(|d| d.get_temp(drag_id)).flatten();
    if resp.drag_started() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let (x, y) = from_px(pos);
            match pts.iter().position(|(px, py)| (px - x).abs() < 8.0 && (py - y).abs() < 8.0) {
                Some(i) => drag = Some(i),
                None => {
                    pts.push((x, y));
                    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
                    drag = pts.iter().position(|p| *p == (x, y));
                    changed = true;
                }
            }
        }
    }
    if resp.dragged() {
        if let (Some(i), Some(pos)) = (drag, resp.interact_pointer_pos()) {
            if i < pts.len() {
                let outside = !rect.expand(20.0).contains(pos);
                if outside && pts.len() > 2 && i > 0 && i < pts.len() - 1 {
                    pts.remove(i);
                    drag = None;
                } else {
                    let (x, y) = from_px(pos);
                    let lo = if i > 0 { pts[i - 1].0 + 1.0 } else { 0.0 };
                    let hi = if i + 1 < pts.len() { pts[i + 1].0 - 1.0 } else { 255.0 };
                    pts[i] = (x.clamp(lo, hi.max(lo)), y);
                }
                changed = true;
            }
        }
    }
    if resp.drag_stopped() || resp.clicked() {
        drag = None;
    }
    ui.data_mut(|d| d.insert_temp(drag_id, drag));
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 2.0, Color32::from_gray(28));
    let grid = egui::Stroke::new(1.0_f32, Color32::from_gray(70));
    for i in 1..4 {
        let t = i as f32 * 64.0;
        p.line_segment([egui::pos2(rect.left() + 1.0 + t, rect.top()), egui::pos2(rect.left() + 1.0 + t, rect.bottom())], grid);
        p.line_segment([egui::pos2(rect.left(), rect.top() + 1.0 + t), egui::pos2(rect.right(), rect.top() + 1.0 + t)], grid);
    }
    p.line_segment([to_px(0.0, 0.0), to_px(255.0, 255.0)], grid);
    let col = [theme.c("text"), Color32::from_rgb(255, 85, 85), Color32::from_rgb(85, 221, 85), Color32::from_rgb(85, 153, 255)]
        .get(ch).copied().unwrap_or(theme.c("text"));
    let lut = lumen_pixels::monotone_curve(&pts);
    let line: Vec<egui::Pos2> = (0..256).map(|x| to_px(x as f64, lut[x] as f64)).collect();
    p.add(egui::Shape::line(line, egui::Stroke::new(2.0_f32, col)));
    for (x, y) in &pts {
        let c = to_px(*x, *y);
        p.rect(egui::Rect::from_center_size(c, Vec2::splat(7.0)), 0.0, col, egui::Stroke::new(1.0_f32, Color32::from_gray(17)), egui::StrokeKind::Middle);
    }
    resp.on_hover_text("Click to add a point · drag to move · drag a point off the graph to remove it");
    if changed {
        if let Value::Object(m) = v {
            m.insert(ch.to_string(), Value::Array(pts.iter().map(|(x, y)| serde_json::json!([x, y])).collect()));
        }
    }
    changed
}
