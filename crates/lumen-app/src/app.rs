//! The Lumen window: documents, the toolbox, panels, menus and dialogs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Context, Key, RichText, Sense, Vec2};
use lumen_core::io::{self, Format, SaveOptions};
use lumen_core::{DocState, Document, Layer, Rect};
use serde_json::{Map, Value};

use crate::actions::{self, Act};
use crate::dialogs::Dialog;
use crate::jobs::Job;
use crate::plugins_ui::{self, Action, FilterSession, PluginManager, SessionEnd};
use crate::settings::Settings;
use crate::theme::{self, Theme};
use crate::tools::{Outcome, Tool, ToolState};
use crate::view::View;

pub struct Toast {
    pub text: String,
    pub at: Instant,
    pub error: bool,
}

pub enum FileJob {
    Open(PathBuf, Job<Result<(DocState, Format), String>>),
    Save { view_id: u64, path: PathBuf, history_pos: usize, job: Job<Result<(), String>>, then_close: bool },
}

/// A command without settings running in the background.
pub struct DirectJob {
    pub view_id: u64,
    /// What it was started on; the result is only used if these are unchanged.
    pub layer_id: u64,
    pub rect: Rect,
    pub label: String,
    pub job: Job<Result<Vec<u8>, String>>,
    pub progress: Arc<lumen_plugins::runtime::Progress>,
    /// The result goes on a new layer (layer styles), with these settings.
    pub effect: Option<(lumen_plugins::NewLayer, Map<String, Value>)>,
}

pub struct ActiveFilter {
    pub session: FilterSession,
    pub view_id: u64,
    pub last: Option<Vec<u8>>,
    pub plugin: Option<String>,
}

pub struct LumenApp {
    pub views: Vec<View>,
    pub active: usize,
    pub tools: ToolState,
    pub settings: Settings,
    pub theme: Theme,
    pub themes: Vec<Theme>,
    pub plugins: PluginManager,
    pub dialog: Option<Dialog>,
    pub filter: Option<ActiveFilter>,
    pub direct_job: Option<DirectJob>,
    pub media: crate::media::MediaTools,
    pub last_filter: Option<(Option<String>, String, Map<String, Value>)>,
    pub file_jobs: Vec<FileJob>,
    pub toasts: Vec<Toast>,
    pub checker: Option<egui::TextureHandle>,
    pub fonts: Vec<String>,
    fonts_job: Option<Job<Vec<String>>>,
    pub update: crate::updater::Updater,
    pub space_held: bool,
    pub quitting: bool,
    pub allow_close: bool,
    pub tab_top: usize,
    pub tab_mid: usize,
    pub edit_fg: bool,
    pub hex_edit: String,
    pub nav_thumb: crate::panels::NavThumb,
    pub thumbs: crate::panels::Thumbs,
    pub rename: Option<(u64, String)>,
    clipboard: Option<arboard::Clipboard>,
    pub about: Option<crate::dialogs::AboutArt>,
    last_title: String,
    /// the theme colours last given to Windows' own frame, and whether Windows draws the border (Windows 11)
    frame_key: String,
    /// Windows: the V key's state last frame (for Ctrl+V with a picture on the clipboard)
    v_was_down: bool,
    #[cfg(debug_assertions)]
    test_step: usize,
    native_frame: bool,
    pub web: crate::web_images::WebImages,
}

impl LumenApp {
    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<PathBuf>) -> LumenApp {
        let mut settings = Settings::load();
        // the 1.0 redesign: anyone still on the old default theme gets the new Xbox look once
        if !settings.redesign_seen {
            if settings.theme == "lumen-dark" {
                settings.theme = "xbox-dark".into();
            }
            settings.redesign_seen = true;
            settings.save();
        }
        let themes = theme::all_themes();
        let theme = themes.iter().find(|t| t.id == settings.theme).cloned().unwrap_or_else(Theme::default_theme);
        theme::install_fonts(&cc.egui_ctx);
        theme.apply_style(&cc.egui_ctx);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut plugins = PluginManager::new();
        plugins.auto_update = settings.auto_update_plugins;
        if settings.auto_update_plugins && !plugins.reg().plugins.is_empty() && !offline() {
            plugins.refresh(&cc.egui_ctx);
        }
        let mut app = LumenApp {
            views: Vec::new(),
            active: 0,
            tools: ToolState::default(),
            update: crate::updater::Updater::default(),
            settings,
            theme,
            themes,
            plugins,
            dialog: None,
            filter: None,
            direct_job: None,
            media: Default::default(),
            last_filter: None,
            file_jobs: Vec::new(),
            toasts: Vec::new(),
            checker: None,
            fonts: vec![lumen_core::tools::text::BUILTIN_NAME.to_string()],
            fonts_job: Some(Job::spawn("fonts", &cc.egui_ctx, |_| lumen_core::tools::text::families())),
            space_held: false,
            quitting: false,
            allow_close: false,
            tab_top: 0,
            tab_mid: 0,
            edit_fg: true,
            hex_edit: String::new(),
            nav_thumb: Default::default(),
            thumbs: Default::default(),
            rename: None,
            clipboard: None,
            about: None,
            last_title: String::new(),
            frame_key: String::new(),
            v_was_down: false,
            #[cfg(debug_assertions)]
            test_step: 0,
            native_frame: false,
            web: Default::default(),
        };
        #[cfg(feature = "native-web-images")]
        if std::env::var_os("LUMEN_NATIVE_WEB_IMAGES").is_some() {
            app.web.show_for("web-images", crate::web_images::Logic::Native);
        }
        // tests: LUMEN_NATIVE_PLUGINS=1 LUMEN_OPEN_PANEL=optimiser:gif-optimiser opens a tool window at start
        #[cfg(feature = "native-plugins")]
        if let (Some(_), Ok(spec)) = (std::env::var_os("LUMEN_NATIVE_PLUGINS"), std::env::var("LUMEN_OPEN_PANEL")) {
            for one in spec.split(',') {
                if let Some((panel, id)) = one.split_once(':') {
                    app.media.open(panel, id, crate::media::Logic::Native(id.to_string()));
                }
            }
        }
        if app.settings.check_updates && !offline() {
            app.update.check(&cc.egui_ctx, false);
        }
        for f in files {
            app.open_path(&cc.egui_ctx, f);
        }
        app
    }

    // ------------------------------------------------------------------ helpers
    /// Window menu: 0 Color, 1 Swatches, 2 Layers, 3 History, 4 Navigator, 5 Info.
    pub fn show_panel(&mut self, n: usize) {
        self.settings.show_panels = true;
        match n {
            0 | 1 => self.tab_top = n,
            3 => self.tab_mid = 2,
            4 => self.tab_mid = 0,
            5 => self.tab_mid = 1,
            _ => {}
        }
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), at: Instant::now(), error: false });
    }

    pub fn error(&mut self, text: impl Into<String>) {
        let text = text.into();
        #[cfg(debug_assertions)]
        if std::env::var_os("LUMEN_TEST_ACTS").is_some() {
            eprintln!("ERROR {text}");
        }
        self.toasts.push(Toast { text, at: Instant::now(), error: true });
    }

    /// Debug builds only: LUMEN_TEST_ACTS="Invert,Rot90,…" runs one action per frame and logs the result, to
    /// exercise every menu command. Dialogs that open are confirmed with their defaults where that's safe.
    #[cfg(debug_assertions)]
    fn test_acts(&mut self, ctx: &Context) {
        let Some(list) = std::env::var_os("LUMEN_TEST_ACTS") else { return };
        let list = list.to_string_lossy().to_string();
        let names: Vec<&str> = list.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        let n = self.test_step;
        self.test_step += 1;
        ctx.request_repaint();
        if n < 20 {
            return; // let the window settle first
        }
        let i = (n - 20) / 4;
        if (n - 20) % 4 != 0 {
            return;
        }
        let Some(name) = names.get(i) else {
            if i == names.len() {
                eprintln!("DONE");
            }
            return;
        };
        // any dialog the last action opened is closed before the next (each dialog is tested by hand)
        self.dialog = None;
        let Some(act) = crate::actions::ALL.iter().find(|a| format!("{a:?}") == *name) else {
            eprintln!("UNKNOWN {name}");
            return;
        };
        self.act(ctx, *act);
        match self.views.get(self.active) {
            Some(v) => {
                let st = &v.doc.state;
                eprintln!("ACT {name}: {}x{} layers={} active={} sel={} undo={} dialog={}", st.w, st.h, st.layers.len(), st.active,
                          st.selection.is_some(), v.doc.can_undo(), self.dialog.is_some());
            }
            None => eprintln!("ACT {name}: no picture"),
        }
    }

    pub fn set_theme(&mut self, ctx: &Context, t: Theme) {
        t.apply_style(ctx);
        self.settings.theme = t.id.clone();
        self.theme = t;
        self.settings.save();
    }

    pub fn new_document(&mut self, name: String, w: i32, h: i32, bg: Option<[u8; 4]>) {
        if let Err(e) = lumen_core::check_size(w as u32, h as u32) {
            self.error(e.to_string());
            return;
        }
        self.add_view(View::new(Document::blank(name, w, h, bg)));
    }

    fn add_view(&mut self, v: View) {
        self.views.push(v);
        self.active = self.views.len() - 1;
        self.tools.crop = None;
        self.tools.typing = None;
    }

    pub fn untitled_name(&self) -> String {
        for n in 1.. {
            let name = format!("Untitled-{n}");
            if !self.views.iter().any(|v| v.doc.name == name) {
                return name;
            }
        }
        unreachable!()
    }

    // ------------------------------------------------------------------ files
    pub fn open_dialog(&mut self, ctx: &Context) {
        let exts: Vec<&str> = io::OPEN_EXTENSIONS.to_vec();
        let mut d = rfd::FileDialog::new().add_filter("Pictures", &exts).add_filter("All files", &["*"]);
        if let Some(dir) = &self.settings.last_dir {
            d = d.set_directory(dir);
        }
        if let Some(files) = d.pick_files() {
            for f in files {
                self.open_path(ctx, f);
            }
        }
    }

    pub fn open_path(&mut self, ctx: &Context, path: PathBuf) {
        if let Some(i) = self.views.iter().position(|v| v.doc.path.as_deref() == Some(path.as_path())) {
            self.active = i;
            return;
        }
        if self.file_jobs.iter().any(|j| matches!(j, FileJob::Open(p, _) if p == &path)) {
            return;
        }
        let p = path.clone();
        let label = format!("Opening {}", file_name(&path));
        self.file_jobs.push(FileJob::Open(path, Job::spawn(label, ctx, move |_| io::open(&p).map_err(|e| e.to_string()))));
    }

    /// Save; asks for a file name when the picture is new or has layers a flat format would lose.
    pub fn save(&mut self, ctx: &Context, save_as: bool, then_close: bool) {
        let Some(v) = self.views.get(self.active) else { return };
        let layered = v.doc.state.layers.len() > 1 || v.doc.state.layers.iter().any(|l| l.text.is_some());
        let target = v.doc.path.clone().filter(|p| {
            let f = Format::from_path(p);
            !save_as && f.is_some() && (!layered || f == Some(Format::Psd))
        });
        let path = match target {
            Some(p) => p,
            None => {
                let base = Path::new(&v.doc.name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| v.doc.name.clone());
                let mut d = rfd::FileDialog::new()
                    .add_filter("Photoshop (*.psd) - keeps layers", &["psd"])
                    .add_filter("PNG", &["png"])
                    .add_filter("JPEG", &["jpg", "jpeg"])
                    .add_filter("WebP", &["webp"])
                    .set_file_name(format!("{base}.psd"));
                if let Some(dir) = v.doc.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf).or(self.settings.last_dir.clone()) {
                    d = d.set_directory(dir);
                }
                match d.save_file() {
                    Some(p) => p,
                    None => return,
                }
            }
        };
        self.save_to(ctx, path, then_close);
    }

    pub fn save_to(&mut self, ctx: &Context, mut path: PathBuf, then_close: bool) {
        let Some(v) = self.views.get(self.active) else { return };
        let fmt = match Format::from_path(&path) {
            Some(f) => f,
            None => {
                path.set_extension("psd");
                Format::Psd
            }
        };
        let state = v.doc.state.clone();
        let opts = SaveOptions { quality: self.settings.jpeg_quality, ..Default::default() };
        let p = path.clone();
        let job = Job::spawn(format!("Saving {}", file_name(&path)), ctx, move |_| io::save(&state, &p, fmt, opts).map_err(|e| e.to_string()));
        self.file_jobs.push(FileJob::Save { view_id: v.id, path, history_pos: v.doc.history_pos(), job, then_close });
    }

    pub fn export(&mut self, ctx: &Context, path: PathBuf, quality: u8) {
        let Some(v) = self.views.get(self.active) else { return };
        let Some(fmt) = Format::from_path(&path) else { return self.error("Choose a file type to export as.") };
        let state = v.doc.state.clone();
        let p = path.clone();
        self.settings.jpeg_quality = quality;
        let job = Job::spawn(format!("Exporting {}", file_name(&path)), ctx, move |_| {
            io::save(&state, &p, fmt, SaveOptions { quality, ..Default::default() }).map_err(|e| e.to_string())
        });
        // an export doesn't change where the document is saved
        self.file_jobs.push(FileJob::Save { view_id: u64::MAX, path, history_pos: 0, job, then_close: false });
    }

    fn poll_files(&mut self, ctx: &Context) {
        for j in std::mem::take(&mut self.file_jobs) {
            match j {
                FileJob::Open(path, job) => match job.poll() {
                    None => self.file_jobs.push(FileJob::Open(path, job)),
                    Some(Some(Ok((state, _fmt)))) => {
                        let mut d = Document::new(file_name(&path), state);
                        d.path = Some(path.clone());
                        self.add_view(View::new(d));
                        self.settings.last_dir = path.parent().map(Path::to_path_buf);
                        self.settings.add_recent(path);
                        self.settings.save();
                    }
                    Some(Some(Err(e))) => {
                        self.error(format!("Couldn't open {}: {e}", file_name(&path)));
                        self.settings.recent.retain(|r| r != &path);
                    }
                    Some(None) => self.error(format!("Opening {} failed unexpectedly.", file_name(&path))),
                },
                FileJob::Save { view_id, path, history_pos, job, then_close } => match job.poll() {
                    None => self.file_jobs.push(FileJob::Save { view_id, path, history_pos, job, then_close }),
                    Some(Some(Ok(()))) => {
                        if view_id == u64::MAX {
                            self.toast(format!("Exported {}", file_name(&path)));
                            continue;
                        }
                        if let Some(i) = self.views.iter().position(|v| v.id == view_id) {
                            let v = &mut self.views[i];
                            if v.doc.history_pos() == history_pos {
                                v.doc.mark_saved();
                            }
                            v.doc.path = Some(path.clone());
                            v.doc.name = file_name(&path);
                            self.toast(format!("Saved {}", file_name(&path)));
                            if then_close {
                                self.close_view(i, true);
                                if self.quitting && self.close_all(true) {
                                    self.allow_close = true;
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            }
                        }
                        self.settings.last_dir = path.parent().map(Path::to_path_buf);
                        self.settings.add_recent(path);
                        self.settings.save();
                    }
                    Some(Some(Err(e))) => {
                        self.quitting = false;
                        self.error(format!("Couldn't save {}: {e}", file_name(&path)));
                    }
                    Some(None) => {
                        self.quitting = false;
                        self.error("Saving failed unexpectedly.");
                    }
                },
            }
        }
    }

    // ------------------------------------------------------------------ closing
    pub fn close_view(&mut self, i: usize, force: bool) {
        if i >= self.views.len() {
            return;
        }
        if !force && self.views[i].doc.is_dirty() {
            self.active = i;
            self.dialog = Some(Dialog::Unsaved { view_id: self.views[i].id, quit: false });
            return;
        }
        if self.filter.as_ref().is_some_and(|f| f.view_id == self.views[i].id) {
            self.filter = None;
        }
        self.tools.typing = None;
        self.tools.cancel(None);
        let mut v = self.views.remove(i);
        v.release();
        if self.active >= self.views.len() {
            self.active = self.views.len().saturating_sub(1);
        }
    }

    /// Close everything; stops at the first picture with unsaved changes. Returns true when all are closed.
    pub fn close_all(&mut self, quit: bool) -> bool {
        while let Some(i) = self.views.iter().position(|v| !v.doc.is_dirty()) {
            self.close_view(i, true);
        }
        if let Some(i) = self.views.iter().position(|v| v.doc.is_dirty()) {
            self.active = i;
            self.dialog = Some(Dialog::Unsaved { view_id: self.views[i].id, quit });
            return false;
        }
        true
    }

    // ------------------------------------------------------------------ clipboard
    fn clip(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()
    }

    pub fn copy(&mut self, merged: bool, cut: bool) {
        let Some(v) = self.views.get_mut(self.active) else { return };
        let st = &v.doc.state;
        let r = st.selection_bounds();
        if r.is_empty() {
            return self.error("Nothing is selected.");
        }
        let mut px = if merged {
            io::flat_region(st, r)
        } else {
            match st.active_layer() {
                Some(l) => l.read_doc(r),
                None => return,
            }
        };
        if let Some(m) = &st.selection {
            lumen_core::document::apply_mask(&mut px, r, m);
        }
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            return self.error("The selected area is empty.");
        }
        let img = arboard::ImageData { width: r.w as usize, height: r.h as usize, bytes: px.into() };
        let ok = self.clip().map(|c| c.set_image(img).is_ok()).unwrap_or(false);
        if !ok {
            return self.error("Couldn't use the clipboard.");
        }
        if cut {
            let bg = self.settings.bg;
            self.doc_edit_pub(|d| d.clear(bg));
        }
    }

    pub fn paste(&mut self, ctx: &Context, in_place: bool) {
        let img = self.clip().and_then(|c| c.get_image().ok());
        let Some(img) = img else {
            // pasting a file path copied in Explorer opens it
            if let Some(t) = self.clip().and_then(|c| c.get_text().ok()) {
                let p = PathBuf::from(t.trim().trim_matches('"'));
                if p.is_file() && Format::from_path(&p).is_some() {
                    self.open_path(ctx, p);
                    return;
                }
            }
            return self.error("There's no picture on the clipboard.");
        };
        let (w, h) = (img.width as i32, img.height as i32);
        if lumen_core::check_size(w as u32, h as u32).is_err() || img.bytes.len() != (w * h * 4) as usize {
            return self.error("The picture on the clipboard is too big or damaged.");
        }
        if self.views.is_empty() {
            let mut d = Document::blank(self.untitled_name(), w, h, None);
            d.state.layers[0].write_doc(Rect::new(0, 0, w, h), &img.bytes);
            d.commit("Paste");
            self.add_view(View::new(d));
            return;
        }
        let v = &mut self.views[self.active];
        let view_centre = v.to_doc(v.viewport.center());
        let st = &mut v.doc.state;
        // centre on the selection, or on the middle of the view
        let (cx, cy) = match (&st.selection, in_place) {
            (Some(m), _) => m.bounds().map(|b| (b.x + b.w / 2, b.y + b.h / 2)).unwrap_or((st.w / 2, st.h / 2)),
            (None, true) => (w / 2, h / 2),
            (None, false) => ((view_centre.0 as i32).clamp(0, st.w), (view_centre.1 as i32).clamp(0, st.h)),
        };
        let st = &mut v.doc.state;
        let mut l = Layer::new(st.unique_name("Layer"));
        l.write_doc(Rect::new(cx - w / 2, cy - h / 2, w, h), &img.bytes);
        let at = (st.active + 1).min(st.layers.len());
        st.layers.insert(at, l);
        st.active = at;
        st.selection = None;
        v.doc.commit("Paste");
        self.tools.set_tool(Tool::Move);
    }

    // ------------------------------------------------------------------ filters
    pub fn run_action(&mut self, ctx: &Context, mut action: Action, plugin: Option<String>, params: Option<Map<String, Value>>) {
        // plugins get the foreground/background colours as "_fg"/"_bg", and "fg"/"bg" as a colour's value means them
        let (fg, bg) = (lumen_pixels::hex(self.settings.fg), lumen_pixels::hex(self.settings.bg));
        let resolve = move |m: &mut Map<String, Value>| {
            for v in m.values_mut() {
                match v.as_str() {
                    Some("fg") => *v = Value::from(fg.clone()),
                    Some("bg") => *v = Value::from(bg.clone()),
                    _ => {}
                }
            }
            m.insert("_fg".into(), Value::from(fg.clone()));
            m.insert("_bg".into(), Value::from(bg.clone()));
        };
        let inner = action.runner.clone();
        let r2 = resolve.clone();
        action.runner = Arc::new(move |c, params, px, w, h, prog| {
            let mut p = params.clone();
            if let Value::Object(m) = &mut p {
                r2(m);
            }
            inner(c, &p, px, w, h, prog)
        });
        let params = params.map(|mut m| {
            resolve(&mut m);
            m
        });
        let Some(v) = self.views.get_mut(self.active) else { return };
        self.tools.finish_typing(v);
        let st = &v.doc.state;
        let Some(l) = st.active_layer() else { return };
        let effect = action.command.new_layer.is_some();
        if effect && l.background {
            return self.error("Layer styles can't be applied to the Background. Choose Layer › New › Layer from Background first.");
        }
        if l.text.is_some() && !effect {
            return self.error("This is a type layer - choose Layer › Rasterize › Type first.");
        }
        if !l.can_paint() && !effect {
            return self.error("This layer is locked.");
        }
        // layer styles work from the whole layer; everything else from the selection
        let r = if effect { st.rect() } else { st.selection_bounds() };
        if r.is_empty() {
            return self.error("Nothing is selected.");
        }
        let input = l.read_doc(r);
        let layer_id = l.id;
        let size = (r.w as u32, r.h as u32);
        let id = v.id;
        let needs_dialog = params.is_none() && !action.command.params.is_empty();
        if needs_dialog {
            let start = self.last_filter.as_ref()
                .filter(|(p, c, _)| p == &plugin && c == &action.command.id)
                .map(|(_, _, m)| m.clone())
                .unwrap_or_else(|| plugins_ui::defaults(&action.command));
            let mut start = start;
            resolve(&mut start);
            self.filter = Some(ActiveFilter { session: FilterSession::new(action, start, input, size), view_id: id, last: None, plugin });
        } else {
            let mut params = params.unwrap_or_else(|| plugins_ui::defaults(&action.command));
            resolve(&mut params);
            self.last_filter = Some((plugin, action.command.id.clone(), params.clone()));
            let effect = action.command.new_layer.clone().map(|n| (n, params.clone()));
            let prog = lumen_plugins::runtime::Progress::new();
            let p2 = prog.clone();
            let label = action.command.name.trim_end_matches('…').to_string();
            let job = Job::spawn(label.clone(), ctx, move |_| {
                let mut px = input;
                (action.runner)(&action.command.id, &Value::Object(params), &mut px, size.0, size.1, p2).map(|_| px)
            });
            self.direct_job = Some(DirectJob { view_id: id, layer_id, rect: r, label, job, progress: prog, effect });
        }
    }

    pub fn run_plugin(&mut self, ctx: &Context, plugin_id: &str, cmd: &str, params: Option<Map<String, Value>>) {
        // plugins with their own window (e.g. Web Images) open it instead of running on the picture
        let panel = self.plugins.reg().get(plugin_id).map(|p| p.package.manifest.panel.clone()).unwrap_or_default();
        if !panel.is_empty() {
            self.open_panel(plugin_id, &panel);
            return;
        }
        match plugins_ui::plugin_action(&self.plugins, plugin_id, cmd) {
            Ok(a) => self.run_action(ctx, a, Some(plugin_id.to_string()), params),
            Err(e) => self.error(e),
        }
    }

    /// The installed plugin (if any) that has a command with this id.
    pub fn plugin_with_command(&self, cmd: &str) -> Option<String> {
        self.plugins.reg().plugins.iter()
            .find(|p| p.package.manifest.commands.iter().any(|c| c.id == cmd))
            .map(|p| p.package.manifest.id.clone())
    }

    pub fn open_panel(&mut self, plugin_id: &str, panel: &str) {
        if panel != "web-images" {
            #[cfg(feature = "native-plugins")]
            if std::env::var_os("LUMEN_NATIVE_PLUGINS").is_some() {
                if !self.media.open(panel, plugin_id, crate::media::Logic::Native(plugin_id.to_string())) {
                    self.error("This plugin needs a newer Lumen.");
                }
                return;
            }
            let compiled = self.plugins.reg().get(plugin_id).map(|p| p.plugin());
            match compiled {
                Some(Ok(p)) => {
                    if !self.media.open(panel, plugin_id, crate::media::Logic::Wasm(p)) {
                        self.error("This plugin needs a newer Lumen.");
                    }
                }
                Some(Err(e)) => self.error(e.to_string()),
                None => self.error("That plugin isn't installed any more."),
            }
            return;
        }
        #[cfg(feature = "native-web-images")]
        if std::env::var_os("LUMEN_NATIVE_WEB_IMAGES").is_some() {
            self.web.show_for(plugin_id, crate::web_images::Logic::Native);
            return;
        }
        let compiled = self.plugins.reg().get(plugin_id).map(|p| p.plugin());
        match compiled {
            Some(Ok(p)) => self.web.show_for(plugin_id, crate::web_images::Logic::Wasm(p)),
            Some(Err(e)) => self.error(e.to_string()),
            None => self.error("That plugin isn't installed any more."),
        }
    }

    fn web_action(&mut self, a: crate::web_images::WebAction) {
        use crate::web_images::WebAction;
        let (images, as_layers) = match a {
            WebAction::AddLayers(v) => (v, true),
            WebAction::Open(v) => (v, false),
        };
        if images.is_empty() {
            return self.error("Those images couldn't be read.");
        }
        let mut it = images.into_iter();
        if !as_layers {
            for (name, w, h, px) in it {
                self.open_image_doc(name, w, h, &px);
            }
            return;
        }
        // nothing open to add layers to: the first image becomes the picture
        if self.views.is_empty() {
            if let Some((name, w, h, px)) = it.next() {
                self.open_image_doc(name, w, h, &px);
            }
        }
        let Some(v) = self.views.get_mut(self.active) else { return };
        let st = &mut v.doc.state;
        let mut n = 0;
        for (name, w, h, px) in it {
            let (cx, cy) = (st.w / 2, st.h / 2);
            let base = if name.trim().is_empty() { "Layer" } else { name.trim() };
            let taken = st.layers.iter().any(|l| l.name == base);
            let mut l = Layer::new(if taken { st.unique_name(base) } else { base.to_string() });
            l.write_doc(Rect::new(cx - w as i32 / 2, cy - h as i32 / 2, w as i32, h as i32), &px);
            let at = (st.active + 1).min(st.layers.len());
            st.layers.insert(at, l);
            st.active = at;
            n += 1;
        }
        if n > 0 {
            v.doc.commit(if n == 1 { "Add Web Image" } else { "Add Web Images" });
            self.toast(format!("Added {n} layer{}", if n == 1 { "" } else { "s" }));
        }
    }

    fn open_image_doc(&mut self, name: String, w: u32, h: u32, px: &[u8]) {
        if lumen_core::check_size(w, h).is_err() || px.len() != (w * h * 4) as usize {
            return self.error(format!("{name} is too big to open."));
        }
        let mut d = Document::blank(name.clone(), w as i32, h as i32, None);
        d.state.layers[0].name = name;
        d.state.layers[0].write_doc(Rect::new(0, 0, w as i32, h as i32), px);
        d.commit("Open");
        self.add_view(View::new(d));
    }

    pub fn run_builtin(&mut self, ctx: &Context, id: &str) {
        if let Some(a) = plugins_ui::builtin(id) {
            self.run_action(ctx, a, None, None);
        }
    }

    pub fn repeat_last_filter(&mut self, ctx: &Context) {
        let Some((plugin, cmd, params)) = self.last_filter.clone() else { return };
        match plugin {
            Some(p) => self.run_plugin(ctx, &p, &cmd, Some(params)),
            None => {
                if let Some(a) = plugins_ui::builtin(&cmd) {
                    self.run_action(ctx, a, None, Some(params));
                }
            }
        }
    }

    fn poll_filters(&mut self, ctx: &Context) {
        if let Some(dj) = &self.direct_job {
            if let Some(r) = dj.job.poll() {
                let dj = self.direct_job.take().unwrap();
                let label = dj.label.clone();
                match r {
                    Some(Ok(px)) => {
                        if let Some(v) = self.views.iter_mut().find(|v| v.id == dj.view_id) {
                            let same = v.doc.state.active_layer().is_some_and(|l| l.id == dj.layer_id)
                                && (dj.effect.is_some() || v.doc.state.selection_bounds() == dj.rect);
                            if !same {
                                self.error(format!("The picture changed while {label} was running, so it wasn't applied."));
                            } else if let Some((nl, params)) = &dj.effect {
                                match place_effect(&mut v.doc, nl, params, &px) {
                                    Ok(()) => v.doc.commit(&label),
                                    Err(e) => {
                                        v.doc.revert();
                                        self.error(e);
                                    }
                                }
                            } else if let Err(e) = v.doc.apply_filter(&label, |buf, _, _| copy_same(buf, &px)) {
                                v.doc.revert();
                                self.error(e.to_string());
                            }
                        }
                    }
                    Some(Err(e)) => self.error(format!("{label}: {e}")),
                    None => self.error(format!("{label} crashed.")),
                }
            }
        }
        let Some(mut f) = self.filter.take() else { return };
        let Some(vi) = self.views.iter().position(|v| v.id == f.view_id) else { return };
        if let Some(px) = f.session.poll() {
            let v = &mut self.views[vi];
            v.doc.revert();
            if f.session.preview || f.session.finishing() {
                match &f.session.action.command.new_layer {
                    Some(nl) => {
                        let _ = place_effect(&mut v.doc, nl, &f.session.params, &px);
                    }
                    None => {
                        let _ = v.doc.apply_filter_preview(|buf, _, _| copy_same(buf, &px));
                    }
                }
            }
            f.last = Some(px);
        }
        match f.session.ui(ctx, &self.theme, &f.last) {
            SessionEnd::Open => {
                if !f.session.preview && f.last.is_some() && !f.session.finishing() {
                    // preview switched off: show the original again
                    self.views[vi].doc.revert();
                    f.last = None;
                }
                self.filter = Some(f);
            }
            SessionEnd::Cancel => self.views[vi].doc.revert(),
            SessionEnd::Apply(px, params) => {
                let v = &mut self.views[vi];
                v.doc.revert();
                let label = f.session.action.command.name.trim_end_matches('…').to_string();
                if let Some(nl) = f.session.action.command.new_layer.clone() {
                    match place_effect(&mut v.doc, &nl, &params, &px) {
                        Ok(()) => v.doc.commit(&label),
                        Err(e) => {
                            v.doc.revert();
                            self.error(e);
                        }
                    }
                } else if let Err(e) = v.doc.apply_filter(&label, |buf, _, _| copy_same(buf, &px)) {
                    v.doc.revert();
                    self.error(e.to_string());
                }
                self.last_filter = Some((f.plugin.clone(), f.session.action.command.id.clone(), params));
            }
        }
    }
}

/// Put a layer style's result on its own layer next to the active one.
fn place_effect(doc: &mut Document, nl: &lumen_plugins::NewLayer, params: &Map<String, Value>, px: &[u8]) -> Result<(), String> {
    let source = doc.state.active_layer().map(|l| l.name.clone()).unwrap_or_default();
    let name = nl.name.replace("{layer}", &source);
    let blend_name = match nl.blend.strip_prefix("param:") {
        Some(pid) => {
            let i = params.get(pid).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            nl.blends.get(i).cloned().unwrap_or_default()
        }
        None => nl.blend.clone(),
    };
    let blend = lumen_core::BlendMode::from_label(&blend_name).unwrap_or_default();
    doc.add_effect_layer(&name, blend, nl.above, px).map_err(|e| e.to_string())
}

fn copy_same(buf: &mut [u8], px: &[u8]) {
    if buf.len() == px.len() {
        buf.copy_from_slice(px);
    }
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

pub fn offline() -> bool {
    std::env::var("LUMEN_OFFLINE").is_ok_and(|v| v == "1")
}

impl eframe::App for LumenApp {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        // the system's frame around the window follows the theme too (and again whenever the theme changes)
        let (border, header, text) = (self.theme.c("border"), self.theme.c("header"), self.theme.c("text"));
        let key = format!("{}{border:?}{header:?}{text:?}", self.theme.dark());
        if key != self.frame_key {
            self.native_frame = crate::window_frame::apply(frame, self.theme.dark(), border, header, text);
            self.frame_key = key;
        }
        if self.checker.is_none() {
            self.checker = Some(crate::view::checker_texture(ctx));
        }
        if let Some(j) = &self.fonts_job {
            if let Some(r) = j.poll() {
                self.fonts_job = None;
                if let Some(f) = r {
                    self.fonts = f;
                }
            }
        }
        #[cfg(debug_assertions)]
        self.test_acts(ctx);
        self.poll_files(ctx);
        self.plugins.poll(ctx);
        for n in std::mem::take(&mut self.plugins.notices) {
            self.toast(n);
        }
        self.update.poll(ctx);
        self.handle_close(ctx);
        self.handle_drops(ctx);
        let modal = self.dialog.is_some() || self.filter.is_some();
        if !modal {
            self.shortcuts(ctx);
        }
        // composite before the panels draw, so the Navigator and Info see the current picture
        if let Some(v) = self.views.get_mut(self.active) {
            v.sync(ctx);
        }
        crate::menus::menu_bar(self, ctx);
        crate::menus::options_bar(self, ctx);
        crate::panels::status_bar(self, ctx);
        crate::panels::toolbox(self, ctx);
        if self.settings.show_panels {
            crate::panels::side_panels(self, ctx);
        }
        self.central(ctx);
        self.poll_filters(ctx);
        crate::dialogs::show(self, ctx);
        self.plugins.window(ctx, &self.theme.clone());
        if let Some(bytes) = self.plugins.confirm_window(ctx, &self.theme.clone()) {
            let r = self.plugins.reg().install(&bytes, plugins_ui::APP_VERSION).map_err(|e| e.to_string());
            match r {
                Ok(id) => self.toast(format!("Installed {id}.")),
                Err(e) => self.error(e),
            }
        }
        self.web.poll(ctx);
        if let Some(a) = self.web.window(ctx, &self.theme.clone()) {
            self.web_action(a);
        }
        {
            let theme = self.theme.clone();
            let lumen_image = || -> Option<(String, image::RgbaImage)> {
                let v = self.views.get(self.active)?;
                let st = &v.doc.state;
                let px = lumen_core::composite::flatten(st);
                let title = v.title();
                let title = title.trim_matches(|c: char| c == '*' || c == '•' || c.is_whitespace());
                let name = match title.rsplit_once('.') {
                    Some((a, ext)) if ext.len() <= 4 && !ext.contains(' ') => a.to_string(),
                    _ => title.to_string(),
                };
                image::RgbaImage::from_raw(st.w as u32, st.h as u32, px).map(|img| (name, img))
            };
            let host = crate::media::Host { theme: &theme, lumen_image: &lumen_image };
            let (acts, msgs, _) = self.media.windows(ctx, &host);
            for a in acts {
                self.web_action(a);
            }
            for m in msgs {
                self.toast(m);
            }
        }
        self.update.window(ctx, &self.theme.clone(), &mut self.settings);
        if self.update.quit_for_install {
            self.update.quit_for_install = false;
            if self.close_all(true) {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        self.toasts.retain(|t| t.at.elapsed() < Duration::from_secs(if t.error { 7 } else { 4 }));
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        let title = match self.views.get(self.active) {
            Some(v) => format!("{} @ {:.0}% - Lumen", v.title(), v.zoom * 100.0),
            None => "Lumen".to_string(),
        };
        crate::menus::resize_edges(ctx, self.theme.c("border"), !self.native_frame);
        // only when it changes: every viewport command causes another frame (the taskbar shows this title)
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.settings.save();
        self.update.launch_pending_installer();
    }
}

impl LumenApp {
    fn handle_close(&mut self, ctx: &Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if self.views.iter().any(|v| v.doc.is_dirty()) || self.file_jobs.iter().any(|j| matches!(j, FileJob::Save { .. })) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.file_jobs.iter().any(|j| matches!(j, FileJob::Save { .. })) {
                    self.toast("Still saving - Lumen will be ready to close in a moment.");
                } else if self.close_all(true) {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn handle_drops(&mut self, ctx: &Context) {
        // files dropped on a tool window (Optimiser, Converter…) are for it
        if self.media.pointer_over(ctx) {
            return;
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        for p in dropped {
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(theme::FILE_EXT)) {
                match theme::import(&p) {
                    Ok(t) => {
                        self.themes = theme::all_themes();
                        self.set_theme(ctx, t);
                    }
                    Err(e) => self.error(e),
                }
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(lumen_plugins::package::EXT)) {
                self.install_plugin_file(&p);
            } else {
                self.open_path(ctx, p);
            }
        }
    }

    /// A .lumenplugin file dropped on the window or opened from disk. It still has to be signed by the Lumen key.
    pub fn install_plugin_file(&mut self, p: &Path) {
        // a plugin that wants permissions is shown to the person first
        if let Ok(bytes) = std::fs::read(p) {
            if bytes.len() as u64 <= lumen_plugins::package::MAX_PACKAGE {
                if let Ok(pkg) = lumen_plugins::Package::from_bytes(&bytes, lumen_plugins::trusted_key().as_ref()) {
                    if !pkg.manifest.permissions.is_empty() {
                        self.plugins.confirm = Some(plugins_ui::Confirm::File {
                            name: pkg.manifest.name.clone(), permissions: pkg.manifest.permissions.clone(), bytes });
                        return;
                    }
                }
            }
        }
        let r = std::fs::metadata(p).map_err(|e| e.to_string()).and_then(|m| {
            if m.len() > lumen_plugins::package::MAX_PACKAGE { Err("That file is too big to be a plugin.".to_string()) } else { Ok(()) }
        }).and_then(|_| std::fs::read(p).map_err(|e| e.to_string()))
          .and_then(|b| self.plugins.reg().install(&b, plugins_ui::APP_VERSION).map_err(|e| e.to_string()));
        match r {
            Ok(id) => self.toast(format!("Installed {id}.")),
            Err(e) => self.error(e),
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        let typing = ctx.wants_keyboard_input();
        #[cfg(debug_assertions)]
        if std::env::var("LUMEN_DEBUG_KEYS").is_ok() { ctx.input(|i| for e in &i.events { if let egui::Event::Key { key, pressed: true, modifiers, .. } = e { eprintln!("key {key:?} {modifiers:?} typing={typing}"); } }); }
        self.space_held = !typing && ctx.input(|i| i.key_down(Key::Space));
        // egui turns any Ctrl+C / Ctrl+X / Ctrl+V (even with Alt or Shift held) into clipboard events instead of
        // key presses, so Copy, Copy Merged, Cut, Paste, Paste in Place, Canvas Size (Ctrl+Alt+C) and Plugins
        // (Ctrl+Alt+X) never saw their keys. Outside text boxes, hand them back as the key presses they were.
        if !typing {
            ctx.input_mut(|i| {
                let m = i.modifiers;
                if !m.command {
                    return;
                }
                let keys: Vec<Key> = i.events.iter().filter_map(|e| match e {
                    egui::Event::Copy => Some(Key::C),
                    egui::Event::Cut => Some(Key::X),
                    egui::Event::Paste(_) => Some(Key::V),
                    _ => None,
                }).collect();
                for key in keys {
                    i.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: m });
                }
            });
        }
        // and with a picture on the clipboard egui drops Ctrl+V altogether: ask the keyboard (Windows)
        let v_down = crate::window_frame::v_key_down();
        if v_down && !self.v_was_down && !typing {
            ctx.input_mut(|i| {
                let m = i.modifiers;
                let focused = i.viewport().focused.unwrap_or(true);
                let seen = i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::V, pressed: true, .. } | egui::Event::Paste(_)));
                if m.command && focused && !seen {
                    i.events.push(egui::Event::Key { key: Key::V, physical_key: Some(Key::V), pressed: true, repeat: false, modifiers: m });
                }
            });
        }
        self.v_was_down = v_down;
        let mut fired = Vec::new();
        // Lumen's shortcuts and plugins' together, most specific first: egui lets a shortcut match even with
        // extra Alt/Shift held, so Ctrl+C would otherwise swallow Ctrl+Alt+C (Canvas Size), Ctrl+X Ctrl+Alt+X…
        // Plugins never take one of Lumen's own (except Ctrl+U, for a fuller Hue/Saturation).
        enum Hit {
            Core(Act),
            Plugin(String, String),
        }
        let core = actions::shortcuts();
        let mut list: Vec<(Hit, egui::KeyboardShortcut)> = Vec::new();
        if !typing && !self.views.is_empty() {
            for p in &self.plugins.reg().plugins {
                for c in &p.package.manifest.commands {
                    if let Some(sc) = actions::parse_shortcut(&c.shortcut) {
                        if core.iter().any(|(a, k)| *k == sc && *a != Act::HueSat) {
                            continue;
                        }
                        list.push((Hit::Plugin(p.package.manifest.id.clone(), c.id.clone()), sc));
                    }
                }
            }
        }
        let plugin_keys: Vec<egui::KeyboardShortcut> = list.iter().map(|(_, k)| *k).collect();
        for (act, sc) in core {
            // a plugin that took over this one (Ctrl+U) wins
            if plugin_keys.contains(&sc) {
                continue;
            }
            list.push((Hit::Core(act), sc));
        }
        let weight = |s: &egui::KeyboardShortcut| s.modifiers.alt as u8 + s.modifiers.shift as u8 + (s.modifiers.command || s.modifiers.ctrl) as u8;
        list.sort_by_key(|(_, s)| std::cmp::Reverse(weight(s)));
        let mut plugin_fired = None;
        ctx.input_mut(|i| {
            for (hit, sc) in list {
                match hit {
                    Hit::Core(act) => {
                        if actions::is_plain(&sc) && (typing || !i.modifiers.is_none()) {
                            continue;
                        }
                        if typing && matches!(act, Act::Copy | Act::Cut | Act::Paste | Act::SelAll | Act::Undo | Act::Redo) {
                            continue;
                        }
                        if i.consume_shortcut(&sc) {
                            fired.push(act);
                        }
                    }
                    Hit::Plugin(pid, cid) => {
                        if plugin_fired.is_none() && i.consume_shortcut(&sc) {
                            plugin_fired = Some((pid, cid));
                        }
                    }
                }
            }
        });
        if let Some((pid, cid)) = plugin_fired {
            self.run_plugin(ctx, &pid, &cid, None);
        }
        for a in fired {
            self.act(ctx, a);
        }
        if typing {
            return;
        }
        // tools: the letter picks the group; Shift+letter cycles through it
        let key_tool = ctx.input(|i| {
            if i.modifiers.command || i.modifiers.alt {
                return None;
            }
            crate::tools::GROUPS.iter().enumerate().find(|(_, g)| i.key_pressed(g[0].key())).map(|(gi, _)| (gi, i.modifiers.shift))
        });
        if let Some((gi, cycle)) = key_tool {
            let g = crate::tools::GROUPS[gi];
            let cur = self.tools.group_choice[gi];
            let t = if cycle && g.len() > 1 { g[(g.iter().position(|&x| x == cur).unwrap_or(0) + 1) % g.len()] } else { cur };
            self.select_tool(t);
        }
        // arrows nudge with the Move tool
        if self.tools.tool == Tool::Move {
            let (dx, dy, big) = ctx.input(|i| {
                let mut d = (0, 0);
                if i.key_pressed(Key::ArrowLeft) { d.0 -= 1; }
                if i.key_pressed(Key::ArrowRight) { d.0 += 1; }
                if i.key_pressed(Key::ArrowUp) { d.1 -= 1; }
                if i.key_pressed(Key::ArrowDown) { d.1 += 1; }
                (d.0, d.1, i.modifiers.shift)
            });
            if dx != 0 || dy != 0 {
                let k = if big { 10 } else { 1 };
                if let Some(v) = self.views.get_mut(self.active) {
                    self.tools.nudge(v, dx * k, dy * k);
                }
            }
        }
        if ctx.input(|i| i.key_pressed(Key::Enter)) && self.tools.crop.is_some() {
            if let Some(v) = self.views.get_mut(self.active) {
                self.tools.commit_crop(v);
            }
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            let v = self.views.get_mut(self.active);
            self.tools.cancel(v);
        }
    }

    pub fn select_tool(&mut self, t: Tool) {
        if let Some(v) = self.views.get_mut(self.active) {
            if t != Tool::Type {
                self.tools.finish_typing(v);
            }
        }
        self.tools.set_tool(t);
    }

    // ------------------------------------------------------------------ the canvas
    fn central(&mut self, ctx: &Context) {
        let frame = egui::Frame::new().fill(self.theme.c("pasteboard"));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if self.views.is_empty() {
                self.welcome(ui, ctx);
                return;
            }
            self.tabs(ui);
            if self.views.is_empty() {
                return;
            }
            let area = ui.available_rect_before_wrap();
            let resp = ui.allocate_rect(area, Sense::click_and_drag());
            let space = self.space_held;
            let busy = self.filter.is_some() || self.dialog.is_some() || self.direct_job.is_some();
            let vi = self.active.min(self.views.len() - 1);
            self.active = vi;
            let v = &mut self.views[vi];
            v.viewport = area;
            if v.fit_pending && area.width() > 50.0 {
                v.fit(false);
                v.fit_pending = false;
            }
            // wheel scrolls, Ctrl+wheel (or a pinch) zooms around the mouse
            if resp.hovered() {
                let (zoom, scroll, pos) = ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.pointer.hover_pos()));
                if zoom != 1.0 {
                    if let Some(p) = pos {
                        v.zoom_to(v.zoom * zoom, p);
                    }
                } else if scroll != Vec2::ZERO {
                    v.pan += scroll;
                    v.clamp_pan();
                }
            }
            let mut outcome = Outcome::Nothing;
            if !busy {
                outcome = self.tools.handle(v, &resp, ui, &self.settings, space);
            }
            v.sync(ctx);
            let painter = ui.painter_at(area);
            let time = ctx.input(|i| i.time);
            v.paint(&painter, self.checker.as_ref().unwrap(), time);
            let hover = resp.hover_pos();
            self.tools.paint_overlay(v, &painter, &self.settings, self.theme.c("accent"), hover);
            if v.doc.state.selection.is_some() {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
            if resp.hovered() {
                ctx.set_cursor_icon(self.tools.cursor_icon(space));
            }
            if let Outcome::Picked(c, bg) = outcome {
                if bg { self.settings.bg = c } else { self.settings.fg = c }
            }
            if let Some(m) = self.tools.message.take() {
                self.error(m);
            }
            // the floating text box while typing
            if self.tools.typing.is_some() {
                self.type_box(ctx);
            }
        });
    }

    fn type_box(&mut self, ctx: &Context) {
        let Some(v) = self.views.get_mut(self.active) else { return };
        let zoom = v.zoom;
        let Some(l) = self.tools.typing_layer(v) else { self.tools.typing = None; return };
        let Some(t) = l.text.clone() else { return };
        let pos = {
            let v = &self.views[self.active];
            let b = self.views[self.active].doc.state.layers.iter().find(|x| x.text.is_some() && x.id == self.tools.typing.as_ref().unwrap().layer_id)
                .and_then(|x| x.bounds());
            match b {
                Some(b) => v.to_screen(b.x as f32, b.bottom() as f32 + 6.0 / zoom),
                None => v.to_screen(t.x, t.y + t.size * 1.3),
            }
        };
        let mut text = t.text.clone();
        let mut done = false;
        let mut cancel = false;
        egui::Area::new(egui::Id::new("type-box")).fixed_pos(pos).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("Type, then Ctrl+Enter or ✔ to finish").small().color(self.theme.c("text_dim")));
                let r = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(3).desired_width(280.0).hint_text("Your text"));
                if let Some(e) = self.tools.typing.as_mut() {
                    if !e.focused {
                        r.request_focus();
                        e.focused = true;
                    }
                }
                ui.horizontal(|ui| {
                    if ui.button("✔ Done").clicked() { done = true; }
                    if ui.button("✖ Cancel").clicked() { cancel = true; }
                });
                if ui.input(|i| i.key_pressed(Key::Enter) && i.modifiers.command) { done = true; }
                if ui.input(|i| i.key_pressed(Key::Escape)) { cancel = true; }
            });
        });
        let v = &mut self.views[self.active];
        if text != t.text {
            if let Some(l) = self.tools.typing_layer(v) {
                if let Some(tt) = &mut l.text {
                    tt.text = text;
                }
                lumen_core::tools::text::render(l);
            }
        }
        if cancel {
            self.tools.cancel_typing(v);
        } else if done {
            self.tools.finish_typing(v);
        }
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        egui::Frame::new().fill(self.theme.c("header")).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, v) in self.views.iter().enumerate() {
                        let on = i == self.active;
                        let fill = if on { self.theme.c("window") } else { self.theme.c("header") };
                        egui::Frame::new().fill(fill).corner_radius(egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 })
                            .inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                                let txt = RichText::new(v.title()).color(if on { self.theme.c("text_strong") } else { self.theme.c("text_dim") });
                                if ui.add(egui::Label::new(txt).sense(Sense::click())).clicked() {
                                    self.active = i;
                                }
                                if ui.add(egui::Button::new(RichText::new("×").size(15.0)).frame(false)).on_hover_text("Close").clicked() {
                                    close = Some(i);
                                }
                            });
                    }
                });
            });
        });
        if let Some(i) = close {
            self.close_view(i, false);
        }
    }

    fn welcome(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.22);
            ui.label(RichText::new("Lumen").size(44.0).color(self.theme.c("text_strong")));
            ui.label(RichText::new("Free, fast image editing").size(15.0).color(self.theme.c("text_dim")));
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 300.0).max(0.0) / 2.0);
                if ui.add(egui::Button::new(RichText::new("  New…  ").size(15.0).color(self.theme.c("accent_text"))).fill(self.theme.c("accent"))).clicked() {
                    self.act(ctx, Act::New);
                }
                if ui.add(egui::Button::new(RichText::new("  Open…  ").size(15.0))).clicked() {
                    self.act(ctx, Act::Open);
                }
                if ui.add(egui::Button::new(RichText::new("  Plugins…  ").size(15.0))).clicked() {
                    self.act(ctx, Act::Plugins);
                }
            });
            if !self.settings.recent.is_empty() {
                ui.add_space(22.0);
                ui.label(RichText::new("Recent").color(self.theme.c("text_dim")));
                let recent = self.settings.recent.clone();
                for p in recent.iter().take(8) {
                    if ui.link(file_name(p)).on_hover_text(p.display().to_string()).clicked() {
                        self.open_path(ctx, p.clone());
                    }
                }
            }
            ui.add_space(16.0);
            ui.label(RichText::new("Tip: drop pictures, themes or plugins onto this window.").small().color(self.theme.c("text_dim")));
        });
    }
}
