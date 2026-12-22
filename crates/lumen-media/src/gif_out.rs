//! GIF writing with one shared palette (so transparency stays on one index in every frame), optional
//! Floyd–Steinberg dithering, and frames that store only what changed when nothing is see-through.

use crate::Anim;
use color_quant::NeuQuant;

pub struct Options {
    /// Palette size, 2..=256 (one is kept for transparency when needed).
    pub colors: usize,
    pub dither: bool,
    /// None = work it out from the frames.
    pub transparent: Option<bool>,
    /// 0 = loop forever.
    pub loops: u16,
    /// Opaque animations: a pixel that changed by at most this much (per channel) from what's already on screen
    /// isn't stored again. 0 = only exact repeats. Small values make much smaller files from video or lossy
    /// sources, whose noise otherwise changes every pixel of every frame.
    pub lossy: u8,
}

impl Default for Options {
    fn default() -> Self {
        Options { colors: 256, dither: true, transparent: None, loops: 0, lossy: 6 }
    }
}

/// A shared palette and a fast nearest-colour lookup.
pub struct Palette {
    pub rgb: Vec<[u8; 3]>,
    /// Index for see-through pixels, if any.
    pub clear: Option<u8>,
    cache: Vec<u16>,
}

impl Palette {
    /// Learn `colors` colours from (a sample of) the visible pixels of every frame.
    pub fn learn(frames: &[image::RgbaImage], colors: usize, transparent: bool) -> Palette {
        let colors = colors.clamp(2, 256);
        let want = if transparent { colors - 1 } else { colors }.max(1);
        let total: usize = frames.iter().map(|f| f.len() / 4).sum();
        let step = (total / 250_000).max(1);
        let mut sample = Vec::with_capacity(total / step * 4 + 8);
        let mut i = 0usize;
        for f in frames {
            for p in f.pixels() {
                if i % step == 0 && p[3] >= 128 {
                    sample.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
                i += 1;
            }
        }
        if sample.is_empty() {
            sample.extend_from_slice(&[0, 0, 0, 255]);
        }
        let mut rgb: Vec<[u8; 3]> = if sample.len() / 4 <= want {
            let mut v: Vec<[u8; 3]> = sample.chunks_exact(4).map(|c| [c[0], c[1], c[2]]).collect();
            v.sort();
            v.dedup();
            v
        } else {
            let nq = NeuQuant::new(10, want.max(4), &sample);
            nq.color_map_rgb().chunks_exact(3).map(|c| [c[0], c[1], c[2]]).take(want).collect()
        };
        let clear = if transparent {
            rgb.push([255, 0, 255]);
            Some((rgb.len() - 1) as u8)
        } else {
            None
        };
        Palette { rgb, clear, cache: vec![u16::MAX; 1 << 18] }
    }

    fn nearest(&mut self, r: i32, g: i32, b: i32) -> u8 {
        let (r, g, b) = (r.clamp(0, 255), g.clamp(0, 255), b.clamp(0, 255));
        let key = ((r as usize >> 2) << 12) | ((g as usize >> 2) << 6) | (b as usize >> 2);
        let c = self.cache[key];
        if c != u16::MAX {
            return c as u8;
        }
        let mut best = (u32::MAX, 0u8);
        for (i, p) in self.rgb.iter().enumerate() {
            if Some(i as u8) == self.clear {
                continue;
            }
            let d = ((p[0] as i32 - r).pow(2) * 3 + (p[1] as i32 - g).pow(2) * 4 + (p[2] as i32 - b).pow(2) * 2) as u32;
            if d < best.0 {
                best = (d, i as u8);
            }
        }
        self.cache[key] = best.1 as u16;
        best.1
    }

    /// Palette indices for one frame.
    pub fn map(&mut self, f: &image::RgbaImage, dither: bool) -> Vec<u8> {
        let (w, h) = (f.width() as usize, f.height() as usize);
        let mut out = vec![0u8; w * h];
        let mut err = if dither { vec![[0f32; 3]; (w + 2) * 2] } else { Vec::new() };
        let px = f.as_raw();
        for y in 0..h {
            if dither {
                // two rows of error: this one and the next
                let (cur, next) = err.split_at_mut(w + 2);
                cur.copy_from_slice(next);
                next.iter_mut().for_each(|e| *e = [0.0; 3]);
            }
            for x in 0..w {
                let i = (y * w + x) * 4;
                if px[i + 3] < 128 {
                    if let Some(c) = self.clear {
                        out[y * w + x] = c;
                        continue;
                    }
                }
                let mut c = [px[i] as f32, px[i + 1] as f32, px[i + 2] as f32];
                if dither {
                    for k in 0..3 {
                        c[k] += err[x + 1][k];
                    }
                }
                let idx = self.nearest(c[0].round() as i32, c[1].round() as i32, c[2].round() as i32);
                out[y * w + x] = idx;
                if dither {
                    let p = self.rgb[idx as usize];
                    let e = [0, 1, 2].map(|k| (c[k] - p[k] as f32).clamp(-64.0, 64.0));
                    let (cur, next) = err.split_at_mut(w + 2);
                    for k in 0..3 {
                        cur[x + 2][k] += e[k] * 7.0 / 16.0;
                        next[x][k] += e[k] * 3.0 / 16.0;
                        next[x + 1][k] += e[k] * 5.0 / 16.0;
                        next[x + 2][k] += e[k] / 16.0;
                    }
                }
            }
        }
        out
    }
}

/// Encode frames (all the same size) as a GIF.
pub fn encode(a: &Anim, o: &Options) -> Result<Vec<u8>, String> {
    if a.frames.is_empty() {
        return Err("There are no frames to save.".into());
    }
    let (w, h) = (a.width(), a.height());
    if w > 65535 || h > 65535 {
        return Err("Too big for a GIF.".into());
    }
    let transparent = o.transparent.unwrap_or_else(|| a.has_alpha());
    let moving = a.frames.len() > 1;
    // opaque animations also get a clear index: it marks "unchanged" pixels in later frames
    let mut pal = Palette::learn(&a.frames, o.colors, transparent || moving);
    let flat: Vec<u8> = pal.rgb.iter().flatten().copied().collect();
    let (wu, hu) = (w as usize, h as usize);
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, w as u16, h as u16, &flat).map_err(|e| e.to_string())?;
        if moving {
            enc.set_repeat(if o.loops == 0 { gif::Repeat::Infinite } else { gif::Repeat::Finite(o.loops) }).map_err(|e| e.to_string())?;
        }
        // what's on screen after each opaque frame (palette colours)
        let mut shown: Vec<[u8; 3]> = Vec::new();
        for (k, f) in a.frames.iter().enumerate() {
            if f.dimensions() != (w, h) {
                return Err("All frames must be the same size.".into());
            }
            let mut idx = pal.map(f, o.dither);
            let delay = ((a.delays.get(k).copied().unwrap_or(100).max(20) + 5) / 10) as u16;
            let mut frame = gif::Frame { width: w as u16, height: h as u16, delay, ..Default::default() };
            if transparent {
                // see-through: whole frames, cleared between
                frame.dispose = gif::DisposalMethod::Background;
                frame.transparent = pal.clear;
                frame.buffer = idx.into();
            } else if k == 0 || shown.is_empty() {
                shown = idx.iter().map(|&i| pal.rgb[i as usize]).collect();
                frame.dispose = gif::DisposalMethod::Keep;
                frame.transparent = pal.clear;
                frame.buffer = idx.into();
            } else {
                // only what visibly changed, drawn over the last frame
                let clear = pal.clear.unwrap_or(0);
                let src = f.as_raw();
                let tol = o.lossy as i32;
                let (mut x0, mut y0, mut x1, mut y1) = (wu, hu, 0usize, 0usize);
                for y in 0..hu {
                    for x in 0..wu {
                        let i = y * wu + x;
                        let s = &src[i * 4..i * 4 + 3];
                        let sh = shown[i];
                        let same = (0..3).all(|c| (s[c] as i32 - sh[c] as i32).abs() <= tol) || pal.rgb[idx[i] as usize] == sh;
                        if same {
                            idx[i] = clear;
                        } else {
                            shown[i] = pal.rgb[idx[i] as usize];
                            x0 = x0.min(x);
                            y0 = y0.min(y);
                            x1 = x1.max(x);
                            y1 = y1.max(y);
                        }
                    }
                }
                if x1 < x0 {
                    (x0, y0, x1, y1) = (0, 0, 0, 0);
                }
                let (rw, rh) = (x1 - x0 + 1, y1 - y0 + 1);
                let mut buf = Vec::with_capacity(rw * rh);
                for y in y0..=y1 {
                    buf.extend_from_slice(&idx[y * wu + x0..y * wu + x1 + 1]);
                }
                frame.left = x0 as u16;
                frame.top = y0 as u16;
                frame.width = rw as u16;
                frame.height = rh as u16;
                frame.dispose = gif::DisposalMethod::Keep;
                frame.transparent = Some(clear);
                frame.buffer = buf.into();
            }
            enc.write_frame(&frame).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}
