//! Running AI models for the AI plugins (Background Remover, Watermark Remover). Lumen uses ONNX Runtime,
//! downloaded once from Microsoft's GitHub release, and each model downloaded once from its publisher; every
//! download is checked against a SHA-256 fingerprint before it is used, so nothing else ever runs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, OnceLock};

use sha2::{Digest, Sha256};

pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    pub file: &'static str,
    pub urls: &'static [&'static str],
    pub sha256: &'static str,
    pub mb: u32,
}

pub const MODELS: &[Model] = &[
    Model { id: "silueta", name: "Balanced — general subjects", file: "silueta.onnx", mb: 43,
            urls: &["https://github.com/danielgatis/rembg/releases/download/v0.0.0/silueta.onnx"],
            sha256: "75da6c8d2f8096ec743d071951be73b4a8bc7b3e51d9a6625d63644f90ffeedb" },
    Model { id: "isnet-general-use", name: "Finest edges — slower", file: "isnet-general-use.onnx", mb: 171,
            urls: &["https://github.com/danielgatis/rembg/releases/download/v0.0.0/isnet-general-use.onnx"],
            sha256: "60920e99c45464f2ba57bee2ad08c919a52bbf852739e96947fbb4358c0d964a" },
    Model { id: "u2netp", name: "Quick draft — small and fast", file: "u2netp.onnx", mb: 5,
            urls: &["https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx"],
            sha256: "309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8" },
    Model { id: "u2net", name: "Large — general subjects", file: "u2net.onnx", mb: 168,
            urls: &["https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2net.onnx"],
            sha256: "8d10d2f3bb75ae3b6d527c77944fc5e7dcd94b29809d47a739a7a728a912b491" },
    Model { id: "u2net_human_seg", name: "People and characters", file: "u2net_human_seg.onnx", mb: 168,
            urls: &["https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2net_human_seg.onnx"],
            sha256: "01eb6a29a5c4d8edb30b56adad9bb3a2a0535338e480724a213e0acfd2d1c73c" },
    Model { id: "text-det", name: "Text finder (PaddleOCR v4)", file: "ch_PP-OCRv4_det_infer.onnx", mb: 5,
            urls: &["https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx"],
            sha256: "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9" },
    Model { id: "lama", name: "LaMa inpainting", file: "lama_fp32.onnx", mb: 208,
            urls: &["https://huggingface.co/Carve/LaMa-ONNX/resolve/main/lama_fp32.onnx",
                    "https://huggingface.co/sapienkit/LaMa-ONNX/resolve/main/lama_fp32.onnx"],
            sha256: "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6" },
];

/// ONNX Runtime for Windows (x64), from Microsoft's release.
const ORT_VERSION: &str = "1.24.1";
const ORT_ZIP: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.24.1/onnxruntime-win-x64-1.24.1.zip";
const ORT_ZIP_SHA: &str = "c72736c16442cad417ee4f45e3e2fbd10778e70a0fc1cb0e86f028d766e525af";

/// How a cut-out model wants its picture.
pub fn seg_spec(id: &str) -> lumen_media::ai::SegSpec {
    if id.starts_with("isnet") { lumen_media::ai::SEG_ISNET } else { lumen_media::ai::SEG_U2NET }
}

pub fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

fn ai_dir() -> PathBuf {
    crate::settings::data_dir().join("ai")
}

pub fn have_model(id: &str) -> bool {
    model(id).is_some_and(|m| ai_dir().join("models").join(m.file).exists())
}

fn sha_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// Download `urls` (trying each) and check the fingerprint. `progress(fraction)`.
fn fetch(urls: &[&str], sha: &str, max: u64, cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for url in urls {
        let mut p = |done: u64, total: u64| progress(if total > 0 { done as f32 / total as f32 } else { 0.0 });
        match lumen_plugins::net::get(url, max, cancel, &mut p) {
            Ok(b) if sha_hex(&b) == sha => return Ok(b),
            Ok(_) => last = "The download didn't match its fingerprint, so it wasn't used.".into(),
            Err(e) => last = e.to_string(),
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
    }
    Err(last)
}

/// The model file, downloading it first if needed.
pub fn ensure_model(id: &str, cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    let m = model(id).ok_or("Unknown model.")?;
    let dir = ai_dir().join("models");
    let path = dir.join(m.file);
    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let bytes = fetch(m.urls, m.sha256, 400 * 1024 * 1024, cancel, progress).map_err(|e| format!("Couldn't download the {} model: {e}", m.name))?;
    lumen_core::io::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

static ENV: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();

/// The ONNX Runtime library: LUMEN_ORT_LIB if set (tests, other systems), else the Windows build, downloaded once.
fn runtime_lib(cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("LUMEN_ORT_LIB") {
        return Ok(PathBuf::from(p));
    }
    if !cfg!(windows) {
        return Err("The AI tools need Windows (or LUMEN_ORT_LIB pointing at an ONNX Runtime library).".into());
    }
    let dir = ai_dir().join(format!("onnxruntime-{ORT_VERSION}"));
    let dll = dir.join("onnxruntime.dll");
    if dll.exists() {
        return Ok(dll);
    }
    let zip = fetch(&[ORT_ZIP], ORT_ZIP_SHA, 200 * 1024 * 1024, cancel, progress).map_err(|e| format!("Couldn't download the AI engine: {e}"))?;
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for want in ["onnxruntime.dll", "onnxruntime_providers_shared.dll"] {
        let name = ar.file_names().find(|n| n.ends_with(&format!("/lib/{want}"))).map(str::to_string).ok_or("The AI engine download was incomplete.")?;
        let mut f = ar.by_name(&name).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut buf).map_err(|e| e.to_string())?;
        lumen_core::io::write_atomic(&dir.join(want), &buf).map_err(|e| e.to_string())?;
    }
    Ok(dll)
}

/// Start ONNX Runtime (once).
pub fn ensure_runtime(cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<(), String> {
    if let Some(r) = ENV.get() {
        return r.as_ref().map(|_| ()).map_err(Clone::clone);
    }
    let lib = runtime_lib(cancel, progress)?;
    let r = (|| -> Result<ort::environment::Environment, String> {
        let b = ort::init_from(&lib).map_err(|e| format!("Couldn't start the AI engine: {e}"))?;
        b.with_name("lumen").build().map_err(|e| format!("Couldn't start the AI engine: {e}"))
    })();
    let r = ENV.get_or_init(|| r);
    r.as_ref().map(|_| ()).map_err(Clone::clone)
}

static SESSIONS: OnceLock<Mutex<HashMap<PathBuf, ort::session::Session>>> = OnceLock::new();

/// Run a model on float inputs (shape, data); returns the first output's shape and data.
pub fn run(model_path: &Path, inputs: Vec<(Vec<i64>, Vec<f32>)>) -> Result<(Vec<i64>, Vec<f32>), String> {
    let env = ENV.get().and_then(|r| r.as_ref().ok()).ok_or("The AI engine isn't running.")?;
    let sessions = SESSIONS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = sessions.lock().map_err(|_| "The AI engine is busy.")?;
    if !map.contains_key(model_path) {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
        let s = ort::session::Session::builder(env).map_err(|e| e.to_string())?
            .with_intra_threads(threads).map_err(|e| e.to_string())?
            .commit_from_file(model_path).map_err(|e| format!("The AI model couldn't be loaded: {e}"))?;
        map.insert(model_path.to_path_buf(), s);
    }
    let s = map.get_mut(model_path).unwrap();
    // inputs by name: a 3-channel input is the picture, a 1-channel one the mask (LaMa)
    let names: Vec<String> = s.inputs().iter().map(|i| i.name().to_string()).collect();
    let mut values: Vec<(std::borrow::Cow<str>, ort::session::SessionInputValue)> = Vec::new();
    let mut order: Vec<usize> = (0..inputs.len()).collect();
    if inputs.len() == 2 && names.len() == 2 && names[0].to_ascii_lowercase().contains("mask") {
        order.swap(0, 1);
    }
    for (k, (shape, data)) in inputs.into_iter().enumerate() {
        let name = names.get(order[k]).cloned().ok_or("The model has fewer inputs than expected.")?;
        let t = ort::value::Tensor::from_array((shape, data)).map_err(|e| e.to_string())?;
        values.push((name.into(), t.into()));
    }
    let out = s.run(values).map_err(|e| format!("The AI model failed: {e}"))?;
    let (shape, data) = out[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
    Ok((shape.iter().copied().collect(), data.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs U²-Net-p if LUMEN_ORT_LIB and LUMEN_TEST_U2NETP (a model path) are set.
    #[test]
    fn u2netp_runs() {
        let (Some(_), Some(model)) = (std::env::var_os("LUMEN_ORT_LIB"), std::env::var_os("LUMEN_TEST_U2NETP")) else {
            eprintln!("skipped");
            return;
        };
        ensure_runtime(&AtomicBool::new(false), &|_| {}).unwrap();
        let img = image::RgbaImage::from_fn(200, 150, |x, y| {
            let d = ((x as f32 - 100.0).powi(2) + (y as f32 - 75.0).powi(2)).sqrt();
            if d < 40.0 { image::Rgba([220, 40, 40, 255]) } else { image::Rgba([240, 240, 240, 255]) }
        });
        let x = lumen_media::ai::u2net_input(&img);
        let (shape, out) = run(Path::new(&model), vec![(vec![1, 3, 320, 320], x)]).unwrap();
        assert_eq!(&shape[..2], &[1, 1]);
        let m = lumen_media::ai::u2net_mask(&out, 200, 150);
        assert!(m.get_pixel(100, 75)[0] > 200, "centre {}", m.get_pixel(100, 75)[0]);
        assert!(m.get_pixel(5, 5)[0] < 60, "corner {}", m.get_pixel(5, 5)[0]);
    }
}
