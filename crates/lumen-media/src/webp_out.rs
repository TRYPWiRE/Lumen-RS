//! WebP writing: lossless frames (pure Rust), wrapped in WebP's animation container when there are several.

use crate::Anim;

/// The VP8L chunk (header + data + padding) of a lossless still.
fn vp8l(img: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut file = Vec::new();
    image_webp::WebPEncoder::new(&mut file)
        .encode(img.as_raw(), img.width(), img.height(), image_webp::ColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    let mut i = 12;
    while i + 8 <= file.len() {
        let size = u32::from_le_bytes([file[i + 4], file[i + 5], file[i + 6], file[i + 7]]) as usize;
        let end = (i + 8 + size + (size & 1)).min(file.len());
        if &file[i..i + 4] == b"VP8L" {
            return Ok(file[i..end].to_vec());
        }
        i = end;
    }
    Err("The WebP encoder gave no picture.".into())
}

fn u24(v: u32) -> [u8; 3] {
    [v as u8, (v >> 8) as u8, (v >> 16) as u8]
}

fn chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(name);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

/// Encode as WebP (animated if there are several frames). `loops` 0 = forever.
pub fn encode(a: &Anim, loops: u16) -> Result<Vec<u8>, String> {
    let first = a.frames.first().ok_or("There are no frames to save.")?;
    if a.frames.len() == 1 {
        let mut out = Vec::new();
        image_webp::WebPEncoder::new(&mut out)
            .encode(first.as_raw(), first.width(), first.height(), image_webp::ColorType::Rgba8)
            .map_err(|e| e.to_string())?;
        return Ok(out);
    }
    let (w, h) = (a.width(), a.height());
    if w > 16384 || h > 16384 {
        return Err("Too big for a WebP.".into());
    }
    let mut body = Vec::new();
    let mut vp8x = vec![0x10 | 0x02, 0, 0, 0];
    vp8x.extend_from_slice(&u24(w - 1));
    vp8x.extend_from_slice(&u24(h - 1));
    chunk(&mut body, b"VP8X", &vp8x);
    let mut anim = vec![0, 0, 0, 0];
    anim.extend_from_slice(&loops.to_le_bytes());
    chunk(&mut body, b"ANIM", &anim);
    for (k, f) in a.frames.iter().enumerate() {
        if f.dimensions() != (w, h) {
            return Err("All frames must be the same size.".into());
        }
        let mut d = Vec::new();
        d.extend_from_slice(&u24(0));
        d.extend_from_slice(&u24(0));
        d.extend_from_slice(&u24(w - 1));
        d.extend_from_slice(&u24(h - 1));
        d.extend_from_slice(&u24(a.delays.get(k).copied().unwrap_or(100).min(0xFF_FFFF)));
        d.push(0b10); // don't blend with the previous frame; no disposal
        d.extend_from_slice(&vp8l(f)?);
        chunk(&mut body, b"ANMF", &d);
    }
    let mut out = Vec::with_capacity(body.len() + 12);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&body);
    Ok(out)
}

/// Encode as lossy WebP (quality 1-100; animated if there are several frames), pure Rust. See-through parts
/// keep their alpha. `loops` 0 = forever.
pub fn encode_lossy(a: &Anim, quality: f32, loops: u16) -> Result<Vec<u8>, String> {
    let first = a.frames.first().ok_or("There are no frames to save.")?;
    let mut cfg = webp_lossy::Config::new(quality.clamp(1.0, 100.0));
    cfg.method = 4;
    let e = |e: webp_lossy::EncodeError| format!("WebP: {e}");
    if a.frames.len() == 1 {
        return webp_lossy::Encoder::new(cfg).encode_rgba(first.width(), first.height(), first.as_raw()).map_err(e);
    }
    let (w, h) = (a.width(), a.height());
    let mut anim = webp_lossy::AnimationConfig::default();
    anim.loop_count = loops;
    let mut enc = webp_lossy::AnimationEncoder::new(w, h, cfg, anim).map_err(e)?;
    let mut t = 0u32;
    for (k, f) in a.frames.iter().enumerate() {
        if f.dimensions() != (w, h) {
            return Err("All frames must be the same size.".into());
        }
        enc.add_frame(f.as_raw(), t).map_err(e)?;
        t = t.saturating_add(a.delays.get(k).copied().unwrap_or(100).max(1));
    }
    enc.finish_at(t).map_err(e)
}
