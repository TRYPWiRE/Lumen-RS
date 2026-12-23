//! Lumen - a free, fast, Photoshop-style image editor.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

mod actions;
mod app;
mod browser;
mod web_images;
mod window_frame;
mod dialogs;
mod icons;
mod jobs;
mod media;
mod menus;
mod panels;
mod plugins_ui;
mod settings;
mod theme;
mod tools;
mod updater;
mod view;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    // a crash leaves a note in the data folder instead of vanishing silently
    let log = settings::data_dir().join("crash.log");
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(settings::data_dir());
        let msg = format!("Lumen {} crashed: {info}\n{}\n", env!("CARGO_PKG_VERSION"), std::backtrace::Backtrace::force_capture());
        let _ = std::fs::write(&log, msg);
    }));
    let _single = instance::Marker::new();

    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).filter(|p| p.is_file()).collect();
    let icon = image::load_from_memory(include_bytes!("../../../assets/lumen.png")).ok().map(|i| {
        let i = i.into_rgba8();
        egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() }
    });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Lumen")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([900.0, 600.0])
        .with_drag_and_drop(true)
        // Lumen draws its own themed title bar
        .with_decorations(false)
        .with_app_id("lumen");
    if let Some(i) = icon {
        viewport = viewport.with_icon(std::sync::Arc::new(i));
    }
    let options = eframe::NativeOptions { viewport, vsync: true, multisampling: 0, ..Default::default() };
    eframe::run_native("Lumen", options, Box::new(move |cc| Ok(Box::new(app::LumenApp::new(cc, files)))))
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows_mutex {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    pub struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateMutexW and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn create(name: &str) -> Option<Handle> {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call; no security attributes.
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if h.is_null() { None } else { Some(Handle(h)) }
    }
}

/// The installer waits for Lumen to close before updating it; it looks for this named mutex (same name as the
/// Python Lumen used).
mod instance {
    pub struct Marker {
        #[cfg(windows)]
        _handle: Option<super::windows_mutex::Handle>,
    }

    impl Marker {
        pub fn new() -> Marker {
            Marker {
                #[cfg(windows)]
                _handle: super::windows_mutex::create("LumenImageEditorMutex"),
            }
        }
    }
}
