//! Makes the short animations shown in the plugin catalogue: a sample picture, then a wipe from "before" to
//! "after" for each thing the plugin does, with its name underneath. The plugin's own code makes the "after"
//! frames, so the preview always shows exactly what the plugin does.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};

pub const W: usize = 320;
pub const H: usize = 200;
const BAR: usize = 26;
const PIC_H: usize = H - BAR;

/// Runs one command on straight RGBA pixels (the real wasm through Lumen's sandbox, or native code).
pub type RunFn<'a> = &'a dyn Fn(&str, &serde_json::Map<String, serde_json::Value>, &mut [u8], u32, u32) -> Result<(), String>;

static FONT: &[u8] = include_bytes!("../../../assets/fonts/Ubuntu-Light.ttf");

/// A small landscape with sharp edges, smooth gradients, colours and text, so every kind of filter shows.
pub fn sample() -> Vec<u8> {
    let mut px = vec![0u8; W * PIC_H * 4];
    let horizon = PIC_H as f32 * 0.62;
    for y in 0..PIC_H {
        for x in 0..W {
            let (fx, fy) = (x as f32, y as f32);
            let mut c = if fy < horizon {
                let t = fy / horizon;
                lerp3([40.0, 70.0, 160.0], [250.0, 150.0, 90.0], t.powf(1.4))
            } else {
                let t = (fy - horizon) / (PIC_H as f32 - horizon);
                lerp3([60.0, 90.0, 150.0], [20.0, 35.0, 70.0], t)
            };
            // sun and its reflection
            let d = ((fx - 225.0).powi(2) + (fy - 42.0).powi(2)).sqrt();
            let sun = (22.0 - d).clamp(0.0, 1.0);
            c = mix(c, [255.0, 230.0, 140.0], sun);
            c = mix(c, [255.0, 200.0, 120.0], (1.0 - (d - 22.0) / 40.0).clamp(0.0, 1.0) * 0.35 * (fy < horizon) as u8 as f32);
            if fy >= horizon && (fx - 225.0).abs() < 24.0 - (fy - horizon) * 0.2 && ((fy as i32) % 5) < 2 {
                c = mix(c, [255.0, 210.0, 130.0], 0.7);
            }
            // two mountain ranges
            let m1 = horizon - 30.0 - 16.0 * (fx * 0.035).sin() - 10.0 * (fx * 0.11 + 1.0).sin();
            let m2 = horizon - 14.0 - 9.0 * (fx * 0.06 + 2.0).sin() - 4.0 * (fx * 0.23).sin();
            if fy < horizon {
                c = mix(c, [70.0, 60.0, 110.0], (fy - m1 + 0.5).clamp(0.0, 1.0));
                c = mix(c, [35.0, 45.0, 70.0], (fy - m2 + 0.5).clamp(0.0, 1.0));
            }
            // a few bright flowers in the foreground
            for (i, col) in [[230.0, 60.0, 90.0], [250.0, 210.0, 60.0], [90.0, 200.0, 120.0], [120.0, 170.0, 255.0]].iter().enumerate() {
                let (cx, cy) = (30.0 + i as f32 * 26.0, PIC_H as f32 - 22.0 + (i % 2) as f32 * 8.0);
                let dd = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
                c = mix(c, *col, (7.5 - dd).clamp(0.0, 1.0));
            }
            px[(y * W + x) * 4..(y * W + x) * 4 + 4].copy_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, 255]);
        }
    }
    text(&mut px, W, "Lumen", 34.0, 14.0, 44.0, [255, 255, 255]);
    px
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    mix(a, b, t)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Draws text (baseline at `y`) onto an RGBA buffer `w` pixels wide.
pub fn text(px: &mut [u8], w: usize, s: &str, size: f32, x: f32, y: f32, color: [u8; 3]) -> f32 {
    let font = FontRef::try_from_slice(FONT).expect("built-in font");
    let sf = font.as_scaled(PxScale::from(size));
    let h = px.len() / 4 / w;
    let mut pen = x;
    let mut prev = None;
    for ch in s.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            pen += sf.kern(p, id);
        }
        let g = id.with_scale_and_position(PxScale::from(size), ab_glyph::point(pen, y));
        if let Some(o) = font.outline_glyph(g) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cov| {
                let (xx, yy) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h {
                    let i = (yy as usize * w + xx as usize) * 4;
                    for c in 0..3 {
                        px[i + c] = (px[i + c] as f32 + (color[c] as f32 - px[i + c] as f32) * cov.min(1.0)) as u8;
                    }
                }
            });
        }
        pen += sf.h_advance(id);
        prev = Some(id);
    }
    pen - x
}

fn text_width(s: &str, size: f32) -> f32 {
    let mut scratch = vec![0u8; 4];
    // measuring = drawing into a 1-pixel buffer
    text(&mut scratch, 1, s, size, 0.0, 0.0, [0, 0, 0])
}

/// One full frame: the picture with the wipe at `split` (pixels from the left show `after`) plus the caption bar.
fn frame(before: &[u8], after: &[u8], split: usize, caption: &str, step: &str) -> Vec<u8> {
    let mut f = vec![0u8; W * H * 4];
    for y in 0..PIC_H {
        let row = y * W * 4;
        f[row..row + split * 4].copy_from_slice(&after[row..row + split * 4]);
        f[row + split * 4..row + W * 4].copy_from_slice(&before[row + split * 4..row + W * 4]);
        if split > 0 && split < W {
            let i = row + split * 4;
            f[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            if split > 1 {
                f[i - 4..i].copy_from_slice(&[30, 30, 30, 255]);
            }
        }
    }
    for p in f[W * PIC_H * 4..].chunks_exact_mut(4) {
        p.copy_from_slice(&[24, 26, 32, 255]);
    }
    text(&mut f, W, caption, 15.0, 8.0, H as f32 - 8.0, [240, 240, 245]);
    let sw = text_width(step, 12.0);
    text(&mut f, W, step, 12.0, W as f32 - 8.0 - sw, H as f32 - 9.0, [150, 160, 200]);
    f
}

/// The whole animation for a plugin, as GIF bytes.
/// One command to show: its settings, and for layer styles where its new layer goes (above?, blend mode).
pub struct Demo {
    pub id: String,
    pub name: String,
    pub params: serde_json::Map<String, serde_json::Value>,
    pub layer: Option<(bool, String)>,
}

pub fn make(run: RunFn, commands: &[Demo]) -> Result<Vec<u8>, String> {
    let plain = sample();
    let badge = badge();
    let mut frames = Vec::new();
    for (n, d) in commands.iter().enumerate() {
        let (before, after) = match &d.layer {
            None => {
                let mut after = plain.clone();
                run(&d.id, &d.params, &mut after, W as u32, PIC_H as u32).map_err(|e| format!("{}: {e}", d.name))?;
                (plain.clone(), after)
            }
            Some((above, blend)) => {
                // a layer style: a badge layer over the landscape, then the style's own layer added to it
                let mut effect = badge.clone();
                run(&d.id, &d.params, &mut effect, W as u32, PIC_H as u32).map_err(|e| format!("{}: {e}", d.name))?;
                let mode = lumen_core::BlendMode::from_label(blend).unwrap_or_default();
                let normal = lumen_core::BlendMode::Normal;
                let before = stack(&plain, &[(&badge, normal)]);
                let after = if *above { stack(&plain, &[(&badge, normal), (&effect, mode)]) } else { stack(&plain, &[(&effect, mode), (&badge, normal)]) };
                (before, after)
            }
        };
        frames_for(&mut frames, &before, &after, &d.name, n, commands.len());
    }
    encode(&frames)
}

fn frames_for(frames: &mut Vec<(Vec<u8>, u16)>, before: &[u8], after: &[u8], name: &str, n: usize, total: usize) {
    let step = format!("{} / {}", n + 1, total);
    let caption = name.trim_end_matches('…');
    frames.push((frame(before, after, 0, caption, &step), 70));
    for k in 1..=10 {
        let split = W * k / 10;
        frames.push((frame(before, after, split, caption, &step), if k == 10 { 120 } else { 5 }));
    }
}

/// A transparent layer with a rounded badge and a word on it, for layer-style previews.
fn badge() -> Vec<u8> {
    let mut px = vec![0u8; W * PIC_H * 4];
    let (x0, y0, x1, y1, r) = (70.0f32, 50.0f32, 250.0f32, 124.0f32, 18.0f32);
    for y in 0..PIC_H {
        for x in 0..W {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = (x0 + r - fx).max(fx - (x1 - r)).max(0.0);
            let dy = (y0 + r - fy).max(fy - (y1 - r)).max(0.0);
            let a = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            if a > 0.0 {
                let t = (fy - y0) / (y1 - y0);
                px[(y * W + x) * 4..(y * W + x) * 4 + 4].copy_from_slice(&[(250.0 - 40.0 * t) as u8, (190.0 - 60.0 * t) as u8, (60.0 + 30.0 * t) as u8, (a * 255.0) as u8]);
            }
        }
    }
    text(&mut px, W, "Lumen", 40.0, 108.0, 102.0, [255, 255, 255]);
    px
}

/// Straight RGBA layers composited (premultiplied, with blend modes) over an opaque base.
fn stack(base: &[u8], layers: &[(&Vec<u8>, lumen_core::BlendMode)]) -> Vec<u8> {
    let pre = |px: &[u8]| -> Vec<u8> {
        px.chunks_exact(4).flat_map(|q| {
            let a = q[3] as u32;
            [(q[0] as u32 * a / 255) as u8, (q[1] as u32 * a / 255) as u8, (q[2] as u32 * a / 255) as u8, q[3]]
        }).collect()
    };
    let mut out = pre(base);
    for (l, mode) in layers {
        let src = pre(l);
        for y in 0..PIC_H {
            let r = y * W * 4..(y + 1) * W * 4;
            lumen_core::blend::blend_span(*mode, &mut out[r.clone()], &src[r], 255, 0, y as i32, 1);
        }
    }
    for q in out.chunks_exact_mut(4) {
        let a = q[3] as u32;
        if a > 0 && a < 255 {
            for c in 0..3 {
                q[c] = (q[c] as u32 * 255 / a).min(255) as u8;
            }
        }
    }
    out
}

/// GIF with one shared palette, and each frame stores only the rectangle that changed.
pub fn encode(frames: &[(Vec<u8>, u16)]) -> Result<Vec<u8>, String> {
    // palette from a sample of every frame
    let mut sample = Vec::new();
    for (f, _) in frames {
        for p in f.chunks_exact(4).step_by(7) {
            sample.extend_from_slice(p);
        }
    }
    let nq = color_quant::NeuQuant::new(10, 256, &sample);
    let palette = nq.color_map_rgb();
    let mut cache = std::collections::HashMap::new();
    let mut index = |p: &[u8]| -> u8 {
        let key = u32::from_le_bytes([p[0], p[1], p[2], 0]);
        *cache.entry(key).or_insert_with(|| nq.index_of(&[p[0], p[1], p[2], 255]) as u8)
    };
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, W as u16, H as u16, &palette).map_err(|e| e.to_string())?;
        enc.set_repeat(gif::Repeat::Infinite).map_err(|e| e.to_string())?;
        let indexed: Vec<Vec<u8>> = frames.iter().map(|(f, _)| f.chunks_exact(4).map(&mut index).collect()).collect();
        let mut i = 0;
        while i < indexed.len() {
            // frames identical to this one just lengthen it
            let mut delay = frames[i].1 as u32;
            let mut j = i + 1;
            while j < indexed.len() && indexed[j] == indexed[i] {
                delay += frames[j].1 as u32;
                j += 1;
            }
            let (x0, y0, x1, y1) = if i == 0 { (0, 0, W, H) } else { changed(&indexed[i - 1], &indexed[i]) };
            let mut buf = Vec::with_capacity((x1 - x0) * (y1 - y0));
            for y in y0..y1 {
                buf.extend_from_slice(&indexed[i][y * W + x0..y * W + x1]);
            }
            let mut fr = gif::Frame::default();
            fr.left = x0 as u16;
            fr.top = y0 as u16;
            fr.width = (x1 - x0) as u16;
            fr.height = (y1 - y0) as u16;
            fr.buffer = std::borrow::Cow::Owned(buf);
            fr.delay = delay.min(u16::MAX as u32) as u16;
            enc.write_frame(&fr).map_err(|e| e.to_string())?;
            // frames i..j are identical, so indexed[j - 1] is what's on screen for the next diff
            i = j;
        }
    }
    Ok(out)
}

fn changed(a: &[u8], b: &[u8]) -> (usize, usize, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (W, H, 0, 0);
    for y in 0..H {
        for x in 0..W {
            if a[y * W + x] != b[y * W + x] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x1 == 0 {
        (0, 0, 1, 1)
    } else {
        (x0, y0, x1, y1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_decodes_and_is_small() {
        let cmds: Vec<_> = ["gaussian-blur", "mosaic"].iter()
            .map(|c| Demo { id: c.to_string(), name: c.to_string(), params: serde_json::Map::new(), layer: None }).collect();
        let gif_bytes = make(&crate::native_runner(basic_filters::run), &cmds).unwrap();
        assert!(gif_bytes.len() < 400_000, "{} bytes", gif_bytes.len());
        let mut opts = gif::DecodeOptions::new();
        opts.set_color_output(gif::ColorOutput::RGBA);
        let mut d = opts.read_info(&gif_bytes[..]).unwrap();
        let mut n = 0;
        while d.read_next_frame().unwrap().is_some() {
            n += 1;
        }
        assert!(n >= 10);
    }
}
