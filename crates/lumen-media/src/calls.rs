//! What each media plugin answers. Requests and answers are envelopes (settings JSON plus files): see
//! `lumen_plugin_sdk::envelope`. The same code runs in the sandbox and in Lumen's tests.

use crate::tools::{self, Ctx, OptSettings};
use crate::{decode, Anim, Spec};
use lumen_plugin_sdk::envelope::{pack, unpack};
use serde_json::{json, Value};

fn u(v: &Value, k: &str, d: u64) -> u64 {
    v.get(k).and_then(|x| x.as_f64()).map(|x| x.max(0.0).round() as u64).unwrap_or(d)
}

fn f(v: &Value, k: &str, d: f64) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite()).unwrap_or(d)
}

fn b(v: &Value, k: &str, d: bool) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(d)
}

fn blob<'a>(blobs: &[&'a [u8]], i: usize, what: &str) -> Result<&'a [u8], String> {
    blobs.get(i).copied().filter(|x| !x.is_empty()).ok_or_else(|| format!("No {what} was sent."))
}

fn opt_settings(j: &Value) -> OptSettings {
    OptSettings {
        level: u(j, "level", 40).clamp(1, 100) as u32,
        square: j.get("square").and_then(|x| x.as_u64()).filter(|s| (16..=4096).contains(s)).map(|s| s as u32),
        spec: Spec::from_json(j.get("spec")),
    }
}

fn optimised(r: tools::Optimised) -> Vec<u8> {
    let info = json!({"ext": r.ext, "level": r.level, "met": r.met, "width": r.width, "height": r.height,
                      "frames": r.frames, "size": r.bytes.len()});
    pack(&info, &[&r.bytes])
}

/// Raw RGBA frames (from Lumen's video reader) as an animation.
fn raw_frames(j: &Value, blobs: &[&[u8]]) -> Result<Anim, String> {
    let (w, h) = (u(j, "w", 0) as u32, u(j, "h", 0) as u32);
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err("Bad frame size.".into());
    }
    let delays: Vec<u32> = j.get("delays").and_then(|d| d.as_array()).map(|a| a.iter().map(|x| x.as_u64().unwrap_or(100).clamp(20, 60_000) as u32).collect()).unwrap_or_default();
    let mut a = Anim { frames: Vec::new(), delays: Vec::new() };
    for (i, raw) in blobs.iter().enumerate() {
        let img = image::RgbaImage::from_raw(w, h, raw.to_vec()).ok_or("A frame was the wrong size.")?;
        a.frames.push(img);
        a.delays.push(delays.get(i).copied().unwrap_or(100));
    }
    if a.frames.is_empty() {
        return Err("No frames were sent.".into());
    }
    Ok(a)
}

/// Answer `cmd` for the plugin `plugin`.
pub fn call(plugin: &str, cmd: &str, input: &[u8], ctx: &Ctx) -> Result<Vec<u8>, String> {
    let (j, blobs) = unpack(input)?;
    match (plugin, cmd) {
        ("image-optimiser", "optimise") => {
            let a = decode(blob(&blobs, 0, "picture")?, 1)?;
            let src = &a.frames[0];
            let alpha = src.pixels().any(|p| p[3] < 255);
            let s = opt_settings(&j);
            let r = match j.get("target").and_then(|t| t.as_u64()) {
                Some(t) => tools::fit_target(t, ctx, |l| tools::optimise_image(src, alpha, OptSettings { level: l, ..s }))?,
                None => tools::optimise_image(src, alpha, s)?,
            };
            Ok(optimised(r))
        }
        ("gif-optimiser", "optimise") => {
            let a = tools::read(blob(&blobs, 0, "GIF")?)?;
            let s = opt_settings(&j);
            let r = match j.get("target").and_then(|t| t.as_u64()) {
                Some(t) => tools::fit_target(t, ctx, |l| tools::optimise_gif(&a, OptSettings { level: l, ..s }, &Ctx::quiet()))?,
                None => tools::optimise_gif(&a, s, ctx)?,
            };
            Ok(optimised(r))
        }
        ("webp-to-gif", "convert") => {
            let a = tools::read(blob(&blobs, 0, "WebP")?)?;
            let width = j.get("width").and_then(|w| w.as_u64()).filter(|w| *w > 0).map(|w| w as u32);
            let g = tools::webp_to_gif(&a, u(&j, "quality", 80) as u32, u(&j, "frames", 100).clamp(1, 100) as u32, width, ctx)?;
            Ok(pack(&json!({"ext": "gif", "size": g.len(), "frames": a.frames.len()}), &[&g]))
        }
        ("batch-converter", "convert") => {
            let a = tools::read(blob(&blobs, 0, "picture")?)?;
            let fmt = j.get("format").and_then(|x| x.as_str()).unwrap_or("png");
            let out = tools::convert(&a, fmt, u(&j, "quality", 92).clamp(1, 100) as u8, Spec::from_json(j.get("spec")), b(&j, "keep_animation", true), ctx)?;
            Ok(pack(&json!({"ext": fmt, "size": out.len()}), &[&out]))
        }
        ("webp-flipbook", "detect") => {
            let a = tools::read(blob(&blobs, 0, "picture")?)?;
            let (cols, rows) = if a.animated() { (1, 1) } else { tools::detect_grid(&a.frames[0]) };
            Ok(pack(&json!({"cols": cols, "rows": rows, "animated": a.animated(), "frames": a.frames.len(),
                             "width": a.width(), "height": a.height()}), &[]))
        }
        ("webp-flipbook", "build") => {
            let a = tools::read(blob(&blobs, 0, "picture")?)?;
            let mut anim = if a.animated() {
                a
            } else {
                let (cols, rows) = (u(&j, "cols", 1) as u32, u(&j, "rows", 1) as u32);
                let frames = tools::slice_sheet(&a.frames[0], cols, rows, b(&j, "by_rows", true))?;
                let fps = f(&j, "fps", 12.0);
                if fps <= 0.0 || fps > 100.0 {
                    return Err("Frames per second must be between 0.1 and 100.".into());
                }
                let d = (1000.0 / fps).round().max(1.0) as u32;
                Anim { delays: vec![d; frames.len()], frames }
            };
            if let Some(r) = j.get("resize") {
                let (w, h) = (u(r, "w", 0) as u32, u(r, "h", 0) as u32);
                if w == 0 || h == 0 || w > 8192 || h > 8192 {
                    return Err("Resize sizes must be between 1 and 8192.".into());
                }
                anim.frames = anim.frames.iter().map(|f| crate::resize(f, w, h)).collect();
            }
            ctx.check_pub()?;
            let keep_clear = b(&j, "transparency", true) && anim.has_alpha();
            let gif = if b(&j, "gif", true) {
                crate::gif_out::encode(&anim, &crate::gif_out::Options { transparent: Some(keep_clear), ..Default::default() })?
            } else {
                Vec::new()
            };
            let mut out: Vec<Vec<u8>> = vec![gif];
            if b(&j, "png_frames", false) {
                for fr in &anim.frames {
                    out.push(crate::encode_still(fr, "png", 0)?);
                }
            }
            let refs: Vec<&[u8]> = out.iter().map(|v| v.as_slice()).collect();
            Ok(pack(&json!({"frames": anim.frames.len(), "width": anim.width(), "height": anim.height(), "transparent": keep_clear}), &refs))
        }
        ("overlay-studio", "compose") => {
            let bg = tools::read(blob(&blobs, 0, "background")?)?;
            let fg = match blobs.get(1).filter(|x| !x.is_empty()) {
                Some(x) => Some(tools::read(x)?),
                None => None,
            };
            let out = tools::compose(&bg, fg.as_ref(), f(&j, "x", 0.0).round() as i64, f(&j, "y", 0.0).round() as i64,
                                     f(&j, "scale", 1.0), f(&j, "opacity", 1.0), b(&j, "animate", true), ctx)?;
            let fmt = j.get("format").and_then(|x| x.as_str()).unwrap_or(if out.animated() { "gif" } else { "png" });
            let bytes = tools::write_anim(&out, fmt)?;
            Ok(pack(&json!({"ext": fmt, "frames": out.frames.len(), "size": bytes.len()}), &[&bytes]))
        }
        ("video-to-gif", "encode") => {
            let a = raw_frames(&j, &blobs)?;
            let fmt = j.get("format").and_then(|x| x.as_str()).unwrap_or("gif");
            let bytes = tools::write_anim(&a, fmt)?;
            Ok(pack(&json!({"ext": fmt, "size": bytes.len()}), &[&bytes]))
        }
        ("video-to-image", "encode") => {
            let a = raw_frames(&j, &blobs)?;
            let fmt = j.get("format").and_then(|x| x.as_str()).unwrap_or("png");
            let bytes = crate::encode_still(&a.frames[0], fmt, u(&j, "quality", 95).clamp(1, 100) as u8)?;
            Ok(pack(&json!({"ext": fmt, "size": bytes.len()}), &[&bytes]))
        }
        // AI tools: the model is run by Lumen; these are the picture steps around it
        ("background-remover", "cutout") => {
            let img = decode(blob(&blobs, 0, "picture")?, 1)?.frames.remove(0);
            let mask = image::load_from_memory(blob(&blobs, 1, "mask")?).map_err(|e| e.to_string())?.to_luma8();
            if mask.dimensions() != img.dimensions() {
                return Err("The mask is the wrong size.".into());
            }
            let out = crate::ai::cutout(&img, &mask, f(&j, "hardness", 50.0) as f32, f(&j, "shrink", 0.0).round() as i32);
            let png = crate::encode_still(&out, "png", 0)?;
            Ok(pack(&json!({"ext": "png"}), &[&png]))
        }
        ("watermark-remover", "fill-fast") => {
            let img = decode(blob(&blobs, 0, "picture")?, 1)?.frames.remove(0);
            let mask = image::load_from_memory(blob(&blobs, 1, "mask")?).map_err(|e| e.to_string())?.to_luma8();
            if mask.dimensions() != img.dimensions() {
                return Err("The mask is the wrong size.".into());
            }
            // grow the marks a touch (soft edges and shadows go too), then rebuild with real texture
            let grow = ((img.width().min(img.height()) as f32 / 300.0).round() as u32).clamp(2, 5);
            let mask = crate::ai::morph(&mask, grow, true);
            let out = crate::inpaint::texture_fill(&img, &mask);
            let png = crate::encode_still(&out, "png", 0)?;
            Ok(pack(&json!({"ext": "png"}), &[&png]))
        }
        _ => Err(format!("{plugin} doesn't know “{cmd}”.")),
    }
}

/// The plugin side: wires `call` to the host's progress and Cancel.
#[macro_export]
macro_rules! media_plugin {
    ($id:literal) => {
        pub fn call(cmd: &str, input: &[u8]) -> Result<Vec<u8>, String> {
            let ctx = $crate::tools::Ctx { progress: &|p| lumen_plugin_sdk::host::progress(p), cancelled: &|| lumen_plugin_sdk::host::cancelled() };
            $crate::calls::call($id, cmd, input, &ctx)
        }
        lumen_plugin_sdk::export_plugin!(call = call);
    };
}
