//! Lumen's own updates: check the signed release info, download the installer (checked against its SHA-256),
//! and run it when Lumen closes. The installer replaces the old Python Lumen too (same install id).

use std::path::PathBuf;
use std::time::Duration;

use egui::{Context, RichText};
use lumen_plugins::update::AppUpdate;

use crate::jobs::Job;
use crate::settings::Settings;
use crate::theme::Theme;

#[derive(Default)]
pub struct Updater {
    check: Option<(Job<Result<Option<AppUpdate>, String>>, bool)>,
    pub available: Option<AppUpdate>,
    download: Option<Job<Result<PathBuf, String>>>,
    ready: Option<PathBuf>,
    message: Option<String>,
    pub show: bool,
    pub quit_for_install: bool,
    install_on_exit: Option<PathBuf>,
}

/// Expected SHA-256 of the downloaded installer, checked again right before it runs.
static EXPECTED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

impl Updater {
    pub fn check(&mut self, ctx: &Context, manual: bool) {
        if self.check.is_some() {
            return;
        }
        if manual {
            self.show = true;
            self.message = None;
        }
        let job = Job::spawn("Checking for updates", ctx, |st| {
            AppUpdate::check(crate::plugins_ui::APP_VERSION, &st.cancel).map_err(|e| e.to_string())
        });
        self.check = Some((job, manual));
    }

    pub fn poll(&mut self, _ctx: &Context) {
        if let Some((j, manual)) = &self.check {
            if let Some(r) = j.poll() {
                let manual = *manual;
                self.check = None;
                match r {
                    Some(Ok(Some(u))) => {
                        self.available = Some(u);
                        self.show = true;
                        self.message = None;
                    }
                    Some(Ok(None)) => {
                        if manual {
                            self.message = Some(format!("You have the latest Lumen ({}).", crate::plugins_ui::APP_VERSION));
                        }
                    }
                    Some(Err(e)) => {
                        if manual {
                            self.message = Some(format!("Couldn't check for updates: {e}"));
                        }
                    }
                    None => {}
                }
            }
        }
        if let Some(j) = &self.download {
            if let Some(r) = j.poll() {
                self.download = None;
                match r {
                    Some(Ok(p)) => self.ready = Some(p),
                    Some(Err(e)) => self.message = Some(e),
                    None => self.message = Some("The download stopped unexpectedly.".into()),
                }
            }
        }
    }

    fn start_download(&mut self, ctx: &Context) {
        let Some(u) = self.available.clone() else { return };
        let _ = EXPECTED.set(u.sha256.to_ascii_lowercase());
        self.message = None;
        self.download = Some(Job::spawn("Downloading update", ctx, move |st| {
            let bytes = u.download(&st.cancel, &mut |d, t| if t > 0 { st.set(d as f32 / t as f32) }).map_err(|e| e.to_string())?;
            let dir = std::env::temp_dir().join("lumen-update");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(format!("LumenSetup-{}.exe", sanitize(&u.version)));
            lumen_core::io::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
            Ok(path)
        }));
    }

    pub fn window(&mut self, ctx: &Context, theme: &Theme, settings: &mut Settings) {
        if !self.show {
            return;
        }
        // a skipped version doesn't pop up by itself again
        if let Some(u) = &self.available {
            if settings.skipped_update == u.version && self.check.is_none() && self.message.is_none() && self.download.is_none() && self.ready.is_none() {
                self.show = false;
                return;
            }
        }
        let mut open = true;
        egui::Window::new("Lumen Update").collapsible(false).resizable(false).open(&mut open).default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                if self.check.is_some() {
                    ui.horizontal(|ui| { ui.spinner(); ui.label("Checking for updates…"); });
                }
                if let Some(m) = &self.message {
                    ui.label(m);
                }
                if let Some(u) = self.available.clone() {
                    ui.label(RichText::new(format!("Lumen {} is available", u.version)).size(17.0).strong());
                    ui.label(RichText::new(format!("You have {}.", crate::plugins_ui::APP_VERSION)).color(theme.c("text_dim")));
                    if !u.notes.is_empty() {
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| ui.label(&u.notes));
                    }
                    ui.add_space(8.0);
                    if let Some(j) = &self.download {
                        ui.add(egui::ProgressBar::new(j.status.get().unwrap_or(0.0)).show_percentage().animate(true));
                        if ui.button("Cancel").clicked() {
                            j.cancel();
                        }
                        ctx.request_repaint_after(Duration::from_millis(100));
                    } else if let Some(p) = self.ready.clone() {
                        ui.label("The update is downloaded and checked.");
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new(RichText::new("Restart and Install").color(theme.c("accent_text"))).fill(theme.c("accent"))).clicked() {
                                self.install_on_exit = Some(p.clone());
                                self.quit_for_install = true;
                                self.show = false;
                            }
                            if ui.button("Install When I Close Lumen").clicked() {
                                self.install_on_exit = Some(p);
                                self.show = false;
                            }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new(RichText::new("Download Update").color(theme.c("accent_text"))).fill(theme.c("accent"))).clicked() {
                                self.start_download(ctx);
                            }
                            if ui.button("Later").clicked() {
                                self.show = false;
                            }
                            if ui.button("Skip This Version").clicked() {
                                settings.skipped_update = u.version.clone();
                                settings.save();
                                self.show = false;
                            }
                        });
                    }
                } else if self.check.is_none() && ui.button("Close").clicked() {
                    self.show = false;
                }
            });
        if !open {
            self.show = false;
        }
    }

    /// Runs when Lumen exits: starts the downloaded installer (silent; it reopens Lumen when done).
    pub fn launch_pending_installer(&mut self) {
        let Some(p) = self.install_on_exit.take() else { return };
        // the file sat in a temp folder: make sure it's still exactly what was downloaded
        let ok = std::fs::read(&p).ok().map(|b| lumen_plugins::package::sha256_hex(&b)) == EXPECTED.get().cloned();
        if !ok {
            return;
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            let _ = std::process::Command::new(&p)
                .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"])
                .creation_flags(DETACHED_PROCESS)
                .spawn();
        }
        #[cfg(not(windows))]
        {
            let _ = p;
        }
    }
}

fn sanitize(v: &str) -> String {
    v.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-').take(32).collect()
}
