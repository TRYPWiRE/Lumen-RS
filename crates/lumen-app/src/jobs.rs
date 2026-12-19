//! Work that runs off the UI thread (opening, saving, plugins, downloads), with progress and cancel.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

#[derive(Default)]
pub struct Status {
    pub cancel: AtomicBool,
    /// 0..=10000, or u32::MAX when unknown
    progress: AtomicU32,
}

impl Status {
    pub fn set(&self, f: f32) {
        self.progress.store((f.clamp(0.0, 1.0) * 10000.0) as u32, Ordering::Relaxed);
    }
    pub fn get(&self) -> Option<f32> {
        match self.progress.load(Ordering::Relaxed) {
            u32::MAX => None,
            v => Some(v as f32 / 10000.0),
        }
    }
}

pub struct Job<T> {
    rx: Receiver<T>,
    pub status: Arc<Status>,
    pub label: String,
}

impl<T: Send + 'static> Job<T> {
    pub fn spawn(label: impl Into<String>, ctx: &egui::Context, f: impl FnOnce(&Status) -> T + Send + 'static) -> Job<T> {
        let (tx, rx) = channel();
        let status = Arc::new(Status { cancel: AtomicBool::new(false), progress: AtomicU32::new(u32::MAX) });
        let st = status.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("lumen-job".into())
            .spawn(move || {
                // a panic in the work is reported instead of taking Lumen down
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&st)));
                if let Ok(v) = r {
                    let _ = tx.send(v);
                }
                ctx.request_repaint();
            })
            .expect("thread");
        Job { rx, status, label: label.into() }
    }

    /// Some(result) once it's done; Some(None) if the work crashed.
    pub fn poll(&self) -> Option<Option<T>> {
        match self.rx.try_recv() {
            Ok(v) => Some(Some(v)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(None),
        }
    }

    pub fn cancel(&self) {
        self.status.cancel.store(true, Ordering::Relaxed);
    }
}
