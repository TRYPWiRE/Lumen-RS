//! The picture work around Lumen's AI models (Background Remover and Watermark Remover): getting pictures
//! ready for a model and turning its answer back into masks and pictures, plus the instant "Fast" fill.
//! The models themselves are run by Lumen; this is plain Rust and also runs in the plugin sandbox.

use image::{GrayImage, Luma, RgbaImage};

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];
pub const U2NET: u32 = 320;
pub const LAMA: u32 = 512;

fn rgb_resized(img: &RgbaImage, w: u32, h: u32) -> image::RgbImage {
    let flat = crate::flatten(img, [255, 255, 255]);
    image::imageops::resize(&flat, w, h, image::imageops::FilterType::Triangle)
}

/// NCHW, normalised like ImageNet, `w`×`h`.
fn normalised(img: &image::RgbImage) -> Vec<f32> {
    let (w, h) = img.dimensions();
    let n = (w * h) as usize;
    let mut x = vec![0f32; 3 * n];
    for (i, p) in img.pixels().enumerate() {
        for c in 0..3 {
            x[c * n + i] = (p[c] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    x
}

// ------------------------------------------------------------------------------------------- Background Remover
/// U²-Net's input: 1×3×320×320.
pub fn u2net_input(img: &RgbaImage) -> Vec<f32> {
    normalised(&rgb_resized(img, U2NET, U2NET))
}

/// U²-Net's answer (320×320, any range) as a mask at the picture's size: 255 = subject.
pub fn u2net_mask(pred: &[f32], w: u32, h: u32) -> GrayImage {
    let n = (U2NET * U2NET) as usize;
    let p = &pred[..n.min(pred.len())];
    let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    let spread = if hi - lo > 1e-6 { hi - lo } else { 1.0 };
    let small = GrayImage::from_fn(U2NET, U2NET, |x, y| {
        let v = p.get((y * U2NET + x) as usize).copied().unwrap_or(0.0);
        Luma([(((v - lo) / spread) * 255.0).clamp(0.0, 255.0) as u8])
    });
    image::imageops::resize(&small, w, h, image::imageops::FilterType::Triangle)
}

/// How a cut-out model wants its picture: square side, and the per-channel mean and spread to normalise by.
#[derive(Clone, Copy)]
pub struct SegSpec {
    pub size: u32,
    pub mean: [f32; 3],
    pub std: [f32; 3],
}

/// U²-Net family (u2netp, u2net, human seg, silueta).
pub const SEG_U2NET: SegSpec = SegSpec { size: U2NET, mean: MEAN, std: STD };
/// IS-Net (DIS): 1024², finer edges.
pub const SEG_ISNET: SegSpec = SegSpec { size: 1024, mean: [0.5; 3], std: [1.0; 3] };

/// A cut-out model's input: 1×3×size×size.
pub fn seg_input(img: &RgbaImage, s: SegSpec) -> Vec<f32> {
    let small = rgb_resized(img, s.size, s.size);
    let n = (s.size * s.size) as usize;
    let mut x = vec![0f32; 3 * n];
    for (i, p) in small.pixels().enumerate() {
        for c in 0..3 {
            x[c * n + i] = (p[c] as f32 / 255.0 - s.mean[c]) / s.std[c];
        }
    }
    x
}

/// The model's answer as 0..1 at its own size. For video the values are used as they are (not stretched per
/// frame, which makes edges pump in and out).
pub fn seg_prob(pred: &[f32], s: SegSpec, stretch: bool) -> Vec<f32> {
    let n = (s.size * s.size) as usize;
    let p = &pred[..n.min(pred.len())];
    if stretch {
        let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        let spread = if hi - lo > 1e-6 { hi - lo } else { 1.0 };
        return p.iter().map(|v| ((v - lo) / spread).clamp(0.0, 1.0)).collect();
    }
    p.iter().map(|v| v.clamp(0.0, 1.0)).collect()
}

/// Box mean of radius r (running sums; edges use what's inside the picture).
fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let mut acc = 0f32;
        for v in row.iter().take(r.min(w)) {
            acc += v;
        }
        for x in 0..w {
            if x + r < w {
                acc += row[x + r];
            }
            if x > r {
                acc -= row[x - r - 1];
            }
            let n = (x + r).min(w - 1) - x.saturating_sub(r) + 1;
            tmp[y * w + x] = acc / n as f32;
        }
    }
    let mut out = vec![0f32; w * h];
    for x in 0..w {
        let mut acc = 0f32;
        for y in 0..r.min(h) {
            acc += tmp[y * w + x];
        }
        for y in 0..h {
            if y + r < h {
                acc += tmp[(y + r) * w + x];
            }
            if y > r {
                acc -= tmp[(y - r - 1) * w + x];
            }
            let n = (y + r).min(h - 1) - y.saturating_sub(r) + 1;
            out[y * w + x] = acc / n as f32;
        }
    }
    out
}

/// The cut-out mask at full size from the model's small answer, with its edge snapped to the picture's real
/// edges (a guided filter: hair, fingers and outlines follow the photo instead of a blurry upscale).
pub fn seg_refine(img: &RgbaImage, prob: &[f32], s: SegSpec) -> GrayImage {
    let (w, h) = img.dimensions();
    let (wu, hu) = (w as usize, h as usize);
    let n = s.size as usize;
    // bilinear upscale of the answer
    let mut p = vec![0f32; wu * hu];
    for y in 0..hu {
        let fy = ((y as f32 + 0.5) * n as f32 / hu as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let (y0, ay) = (fy as usize, fy.fract());
        let y1 = (y0 + 1).min(n - 1);
        for x in 0..wu {
            let fx = ((x as f32 + 0.5) * n as f32 / wu as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let (x0, ax) = (fx as usize, fx.fract());
            let x1 = (x0 + 1).min(n - 1);
            let g = |xx: usize, yy: usize| prob[yy * n + xx];
            p[y * wu + x] = (g(x0, y0) * (1.0 - ax) + g(x1, y0) * ax) * (1.0 - ay) + (g(x0, y1) * (1.0 - ax) + g(x1, y1) * ax) * ay;
        }
    }
    // how much the answer changes nearby (at the model's size, then scaled up like the answer)
    let mut range = vec![0f32; n * n];
    let rr = 2usize;
    for y in 0..n {
        for x in 0..n {
            let (mut lo, mut hi) = (1f32, 0f32);
            for yy in y.saturating_sub(rr)..=(y + rr).min(n - 1) {
                for xx in x.saturating_sub(rr)..=(x + rr).min(n - 1) {
                    let v = prob[yy * n + xx];
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            range[y * n + x] = hi - lo;
        }
    }
    let mut band = vec![0f32; wu * hu];
    for y in 0..hu {
        let fy = ((y as f32 + 0.5) * n as f32 / hu as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let (y0, ay) = (fy as usize, fy.fract());
        let y1 = (y0 + 1).min(n - 1);
        for x in 0..wu {
            let fx = ((x as f32 + 0.5) * n as f32 / wu as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let (x0, ax) = (fx as usize, fx.fract());
            let x1 = (x0 + 1).min(n - 1);
            let g = |xx: usize, yy: usize| range[yy * n + xx];
            band[y * wu + x] = (g(x0, y0) * (1.0 - ax) + g(x1, y0) * ax) * (1.0 - ay) + (g(x0, y1) * (1.0 - ax) + g(x1, y1) * ax) * ay;
        }
    }
    let i: Vec<f32> = img.pixels().map(|q| (q[0] as f32 * 0.299 + q[1] as f32 * 0.587 + q[2] as f32 * 0.114) / 255.0).collect();
    // the radius follows how coarse the model's answer is next to the picture
    let r = ((w.max(h) as f32 / n as f32) * 1.5).round().clamp(2.0, 16.0) as usize;
    // a gentle filter: only real edges of the photo pull the outline, not texture inside the subject
    let eps = 0.01f32;
    let ip: Vec<f32> = i.iter().zip(&p).map(|(a, b)| a * b).collect();
    let ii: Vec<f32> = i.iter().map(|a| a * a).collect();
    let (mi, mp, mip, mii) = (box_mean(&i, wu, hu, r), box_mean(&p, wu, hu, r), box_mean(&ip, wu, hu, r), box_mean(&ii, wu, hu, r));
    let mut a = vec![0f32; wu * hu];
    let mut b = vec![0f32; wu * hu];
    for k in 0..wu * hu {
        let var = mii[k] - mi[k] * mi[k];
        let cov = mip[k] - mi[k] * mp[k];
        a[k] = cov / (var + eps);
        b[k] = mp[k] - a[k] * mi[k];
    }
    let (ma, mb) = (box_mean(&a, wu, hu, r), box_mean(&b, wu, hu, r));
    GrayImage::from_fn(w, h, |x, y| {
        let k = y as usize * wu + x as usize;
        let q = (ma[k] * i[k] + mb[k]).clamp(0.0, 1.0);
        // only a strip along the outline (where the answer flips between subject and background) is refined:
        // texture inside the subject never leaks into the mask
        let sure = 1.0 - ((band[k] - 0.35) / 0.3).clamp(0.0, 1.0);
        Luma([((q * (1.0 - sure) + p[k] * sure).clamp(0.0, 1.0) * 255.0).round() as u8])
    })
}

/// The cut-out: the picture with the mask as its alpha. `hardness` 0..100 makes soft edges crisper (50 = as
/// the model gave it); `shrink` (pixels, may be negative) pulls the edge in to drop background halos.
pub fn cutout(img: &RgbaImage, mask: &GrayImage, hardness: f32, shrink: i32) -> RgbaImage {
    let mut m = mask.clone();
    if shrink != 0 {
        m = morph(&m, shrink.unsigned_abs(), shrink < 0);
    }
    let k = ((hardness.clamp(0.0, 100.0) - 50.0) / 50.0 * 4.0).exp2(); // 1/16..16
    let mut out = img.clone();
    for (p, a) in out.pixels_mut().zip(m.pixels()) {
        let t = a[0] as f32 / 255.0;
        let t = ((t - 0.5) * k + 0.5).clamp(0.0, 1.0);
        p[3] = (p[3] as f32 * t).round() as u8;
    }
    out
}

/// Grow (`grow` = true) or shrink a mask by r pixels (square).
pub fn morph(m: &GrayImage, r: u32, grow: bool) -> GrayImage {
    if r == 0 {
        return m.clone();
    }
    let (w, h) = m.dimensions();
    let pick = |a: u8, b: u8| if grow { a.max(b) } else { a.min(b) };
    let mut tmp = m.clone();
    for y in 0..h {
        for x in 0..w {
            let mut v = m.get_pixel(x, y)[0];
            for xx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                v = pick(v, m.get_pixel(xx, y)[0]);
            }
            tmp.put_pixel(x, y, Luma([v]));
        }
    }
    let mut out = tmp.clone();
    for y in 0..h {
        for x in 0..w {
            let mut v = tmp.get_pixel(x, y)[0];
            for yy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                v = pick(v, tmp.get_pixel(x, yy)[0]);
            }
            out.put_pixel(x, y, Luma([v]));
        }
    }
    out
}

// -------------------------------------------------------------------------------------------- Watermark Remover
/// The text detector's input (PaddleOCR): longest side ≤ `side`, both multiples of 32, BGR, normalised.
/// Returns the tensor and its width and height.
pub fn det_input(img: &RgbaImage, side: u32) -> (Vec<f32>, u32, u32) {
    let (w, h) = img.dimensions();
    let big = w.max(h) as f64;
    let scale = if big > side as f64 { side as f64 / big } else { (640.0 / big).max(1.0) };
    let nw = ((((w as f64 * scale) / 32.0).round() as u32) * 32).max(32);
    let nh = ((((h as f64 * scale) / 32.0).round() as u32) * 32).max(32);
    let small = rgb_resized(img, nw, nh);
    let n = (nw * nh) as usize;
    let mut x = vec![0f32; 3 * n];
    // PaddleOCR reads B, G, R
    for (i, p) in small.pixels().enumerate() {
        for c in 0..3 {
            let src = 2 - c;
            x[c * n + i] = (p[src] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    (x, nw, nh)
}

/// The detector's probability map → a watermark mask at the picture's size (255 = remove). Text is grown by
/// `grow` pixels (and a little more for thick text) to catch soft edges and shadows.
pub fn det_mask(prob: &[f32], pw: u32, ph: u32, w: u32, h: u32, threshold: f32, grow: u32) -> GrayImage {
    let small = GrayImage::from_fn(pw, ph, |x, y| {
        let v = prob.get((y * pw + x) as usize).copied().unwrap_or(0.0);
        Luma([if v > threshold { 255 } else { 0 }])
    });
    let big = image::imageops::resize(&small, w, h, image::imageops::FilterType::Triangle);
    let mut hard = GrayImage::from_fn(w, h, |x, y| Luma([if big.get_pixel(x, y)[0] > 100 { 255 } else { 0 }]));
    // the detector marks a shrunken core of each word: grow by about a third of the text's height too
    let core_h = text_height(&hard);
    hard = morph(&hard, grow + (core_h as f32 * 0.35).round() as u32, true);
    hard
}

/// A rough typical text height in a mask (the median run length down columns).
fn text_height(m: &GrayImage) -> u32 {
    let (w, h) = m.dimensions();
    let mut runs = Vec::new();
    for x in (0..w).step_by(3) {
        let mut run = 0;
        for y in 0..h {
            if m.get_pixel(x, y)[0] > 0 {
                run += 1;
            } else if run > 0 {
                runs.push(run);
                run = 0;
            }
        }
    }
    if runs.is_empty() {
        return 0;
    }
    runs.sort_unstable();
    runs[runs.len() / 2]
}

/// The bounding box of the marked pixels (x0, y0, x1, y1).
pub fn mask_bounds(m: &GrayImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = m.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in m.enumerate_pixels() {
        if p[0] > 127 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x1 > x0).then_some((x0, y0, x1, y1))
}

/// Fast fill: colours pulled in smoothly from all around the hole (push-pull pyramid), lightly smoothed, with
/// matching grain, blended in over a soft edge. Instant, good on skies, walls, gradients and blur.
pub fn fill_fast(img: &RgbaImage, mask: &GrayImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let Some((bx0, by0, bx1, by1)) = mask_bounds(mask) else { return img.clone() };
    let m = 12.max(((bx1 - bx0).max(by1 - by0) as f32 * 0.35) as u32);
    let (x0, y0, x1, y1) = (bx0.saturating_sub(m), by0.saturating_sub(m), (bx1 + m).min(w), (by1 + m).min(h));
    let (cw, ch) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let hole: Vec<bool> = (0..cw * ch).map(|i| mask.get_pixel(x0 + (i % cw) as u32, y0 + (i / cw) as u32)[0] > 127).collect();
    let src: Vec<[f32; 3]> = (0..cw * ch).map(|i| {
        let p = img.get_pixel(x0 + (i % cw) as u32, y0 + (i / cw) as u32);
        [p[0] as f32, p[1] as f32, p[2] as f32]
    }).collect();
    // pyramid of colour sums and weights
    let mut levels: Vec<(Vec<[f32; 3]>, Vec<f32>, usize, usize)> = Vec::new();
    let known: Vec<f32> = hole.iter().map(|&b| if b { 0.0 } else { 1.0 }).collect();
    let c0: Vec<[f32; 3]> = src.iter().zip(&known).map(|(c, k)| [c[0] * k, c[1] * k, c[2] * k]).collect();
    levels.push((c0, known, cw, ch));
    while {
        let (_, wt, lw, lh) = levels.last().unwrap();
        lw.min(lh) > &1 && wt.iter().any(|v| *v <= 0.0)
    } {
        let (c, wt, lw, lh) = levels.last().unwrap();
        let (nw, nh) = (lw.div_ceil(2), lh.div_ceil(2));
        let mut nc = vec![[0f32; 3]; nw * nh];
        let mut nwt = vec![0f32; nw * nh];
        for y in 0..*lh {
            for x in 0..*lw {
                let (i, j) = (y * lw + x, (y / 2) * nw + x / 2);
                for k in 0..3 {
                    nc[j][k] += c[i][k];
                }
                nwt[j] += wt[i];
            }
        }
        levels.push((nc, nwt, nw, nh));
    }
    let (c, wt, mut lw, mut lh) = levels.last().cloned().unwrap();
    let mean = {
        let (mut s, mut n) = ([0f32; 3], 0f32);
        for (p, &hh) in src.iter().zip(&hole) {
            if !hh {
                for k in 0..3 {
                    s[k] += p[k];
                }
                n += 1.0;
            }
        }
        if n > 0.0 { s.map(|v| v / n) } else { [127.0; 3] }
    };
    let mut est: Vec<[f32; 3]> = c.iter().zip(&wt).map(|(c, w)| if *w > 0.0 { c.map(|v| v / w) } else { mean }).collect();
    for (c, wt, nw, nh) in levels.iter().rev().skip(1) {
        // upsample (nearest, then a light blur) and blend with this level's known colours
        let mut up = vec![[0f32; 3]; nw * nh];
        for y in 0..*nh {
            for x in 0..*nw {
                up[y * nw + x] = est[((y / 2).min(lh - 1)) * lw + (x / 2).min(lw - 1)];
            }
        }
        let blurred: Vec<[f32; 3]> = (0..nw * nh).map(|i| {
            let (x, y) = (i % nw, i / nw);
            let mut s = [0f32; 3];
            let mut n = 0.0;
            for yy in y.saturating_sub(1)..=(y + 1).min(nh - 1) {
                for xx in x.saturating_sub(1)..=(x + 1).min(nw - 1) {
                    for k in 0..3 {
                        s[k] += up[yy * nw + xx][k];
                    }
                    n += 1.0;
                }
            }
            s.map(|v| v / n)
        }).collect();
        est = (0..nw * nh).map(|i| {
            let a = wt[i].clamp(0.0, 1.0);
            let own = if wt[i] > 0.0 { c[i].map(|v| v / wt[i]) } else { blurred[i] };
            [0, 1, 2].map(|k| a * own[k] + (1.0 - a) * blurred[i][k])
        }).collect();
        lw = *nw;
        lh = *nh;
    }
    let mut res: Vec<[f32; 3]> = (0..cw * ch).map(|i| if hole[i] { est[i] } else { src[i] }).collect();
    for _ in 0..12 {
        let prev = res.clone();
        for y in 0..ch {
            for x in 0..cw {
                let i = y * cw + x;
                if !hole[i] {
                    continue;
                }
                let g = |xx: usize, yy: usize| prev[yy * cw + xx];
                let (l, r, u, d) = (g(x.saturating_sub(1), y), g((x + 1).min(cw - 1), y), g(x, y.saturating_sub(1)), g(x, (y + 1).min(ch - 1)));
                res[i] = [0, 1, 2].map(|k| (l[k] + r[k] + u[k] + d[k]) / 4.0);
            }
        }
    }
    // grain like the surroundings
    let mut rng = 0x9E37_79B9u32;
    let mut noise = || {
        let mut s = 0.0;
        for _ in 0..4 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            s += (rng as f32 / u32::MAX as f32) - 0.5;
        }
        s * 1.7
    };
    let sigma = {
        let mut d = Vec::new();
        for y in 1..ch.saturating_sub(1) {
            for x in 1..cw.saturating_sub(1) {
                let i = y * cw + x;
                if hole[i] {
                    continue;
                }
                let near = hole[i - 1] || hole[i + 1] || hole[i - cw] || hole[i + cw];
                let ring = !near && (1..=6).any(|r| x >= r && hole[i - r]) || (1..=6).any(|r| x + r < cw && hole[i + r]);
                if ring {
                    let avg = [0, 1, 2].map(|k| (src[i - 1][k] + src[i + 1][k] + src[i - cw][k] + src[i + cw][k]) / 4.0);
                    d.push((0..3).map(|k| src[i][k] - avg[k]).sum::<f32>() / 3.0);
                }
            }
        }
        if d.len() > 20 {
            let m = d.iter().sum::<f32>() / d.len() as f32;
            (d.iter().map(|v| (v - m).powi(2)).sum::<f32>() / d.len() as f32).sqrt().min(12.0)
        } else {
            0.0
        }
    };
    let mut out = img.clone();
    for y in 0..ch {
        for x in 0..cw {
            let i = y * cw + x;
            // soft edge: full inside the hole, fading over one pixel outside it
            let near = (y.saturating_sub(1)..=(y + 1).min(ch - 1)).any(|yy| (x.saturating_sub(1)..=(x + 1).min(cw - 1)).any(|xx| hole[yy * cw + xx]));
            let wgt = if hole[i] { 1.0 } else if near { 0.5 } else { continue };
            let g = if hole[i] && sigma > 0.5 { noise() * sigma } else { 0.0 };
            let p = out.get_pixel_mut(x0 + x as u32, y0 + y as u32);
            for k in 0..3 {
                p[k] = ((res[i][k] + g) * wgt + src[i][k] * (1.0 - wgt) + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Square work boxes (x0, y0, x1, y1) around the holes for the AI fill, with clean surroundings for context.
pub fn lama_boxes(mask: &GrayImage) -> Vec<(u32, u32, u32, u32)> {
    let (w, h) = mask.dimensions();
    let Some((bx0, by0, bx1, by1)) = mask_bounds(mask) else { return Vec::new() };
    // one box around everything, split into ≤768 tiles if it's big
    let m = 24.max(((bx1 - bx0).max(by1 - by0) as f32 * 0.6) as u32);
    let (x0, y0, x1, y1) = (bx0.saturating_sub(m), by0.saturating_sub(m), (bx1 + m).min(w), (by1 + m).min(h));
    let side = (x1 - x0).max(y1 - y0).clamp(192, 768).min(w.max(h));
    let widen = |a0: u32, a1: u32, limit: u32| -> (u32, u32) {
        if a1 - a0 >= side {
            return (a0, a1);
        }
        let s = side.min(limit);
        let c = (a0 + a1) / 2;
        let a0 = c.saturating_sub(s / 2).min(limit - s);
        (a0, a0 + s)
    };
    let (x0, x1) = widen(x0, x1, w);
    let (y0, y1) = widen(y0, y1, h);
    let mut out = Vec::new();
    let step = side - side / 6;
    let mut ty = y0;
    loop {
        let mut tx = x0;
        loop {
            let t = (tx, ty, (tx + side).min(x1), (ty + side).min(y1));
            if mask_bounds(&image::imageops::crop_imm(mask, t.0, t.1, t.2 - t.0, t.3 - t.1).to_image()).is_some() {
                out.push(t);
            }
            if tx + side >= x1 {
                break;
            }
            tx += step;
        }
        if ty + side >= y1 {
            break;
        }
        ty += step;
    }
    out
}

/// LaMa's inputs for one box: the picture (1×3×512×512, 0..1, hole blanked) and the mask (1×1×512×512).
pub fn lama_input(img: &RgbaImage, mask: &GrayImage, b: (u32, u32, u32, u32)) -> (Vec<f32>, Vec<f32>) {
    let crop = image::imageops::crop_imm(img, b.0, b.1, b.2 - b.0, b.3 - b.1).to_image();
    let mcrop = morph(&image::imageops::crop_imm(mask, b.0, b.1, b.2 - b.0, b.3 - b.1).to_image(), 2, true);
    let rgb = rgb_resized(&crop, LAMA, LAMA);
    let m = image::imageops::resize(&mcrop, LAMA, LAMA, image::imageops::FilterType::Nearest);
    let n = (LAMA * LAMA) as usize;
    let mut x = vec![0f32; 3 * n];
    let mut mk = vec![0f32; n];
    for (i, (p, q)) in rgb.pixels().zip(m.pixels()).enumerate() {
        let hole = q[0] > 127;
        mk[i] = hole as u8 as f32;
        for c in 0..3 {
            x[c * n + i] = if hole { 0.0 } else { p[c] as f32 / 255.0 };
        }
    }
    (x, mk)
}

/// Put LaMa's answer (1×3×512×512, 0..255 or 0..1) for one box back into the picture, blended over a soft edge.
pub fn lama_apply(out: &mut RgbaImage, mask: &GrayImage, b: (u32, u32, u32, u32), res: &[f32]) {
    let n = (LAMA * LAMA) as usize;
    if res.len() < 3 * n {
        return;
    }
    let k = if res.iter().take(n).fold(0f32, |a, v| a.max(*v)) <= 1.5 { 255.0 } else { 1.0 };
    let small = image::RgbImage::from_fn(LAMA, LAMA, |x, y| {
        let i = (y * LAMA + x) as usize;
        image::Rgb([0, 1, 2].map(|c| (res[c * n + i] * k + 0.5).clamp(0.0, 255.0) as u8))
    });
    let (cw, ch) = (b.2 - b.0, b.3 - b.1);
    let back = image::imageops::resize(&small, cw, ch, image::imageops::FilterType::Triangle);
    let hole = morph(&image::imageops::crop_imm(mask, b.0, b.1, cw, ch).to_image(), 2, true);
    let soft = morph(&hole, 2, true);
    for y in 0..ch {
        for x in 0..cw {
            let wgt = if hole.get_pixel(x, y)[0] > 127 { 1.0 } else if soft.get_pixel(x, y)[0] > 127 { 0.5 } else { continue };
            let p = out.get_pixel_mut(b.0 + x, b.1 + y);
            let q = back.get_pixel(x, y);
            for c in 0..3 {
                p[c] = (q[c] as f32 * wgt + p[c] as f32 * (1.0 - wgt) + 0.5) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_fill_hides_a_mark_on_a_gradient() {
        let img = RgbaImage::from_fn(200, 120, |x, y| image::Rgba([(x + 20) as u8, (y * 2) as u8, 120, 255]));
        let mut marked = img.clone();
        let mut mask = GrayImage::new(200, 120);
        for y in 50..70 {
            for x in 80..130 {
                marked.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
                mask.put_pixel(x, y, Luma([255]));
            }
        }
        let out = fill_fast(&marked, &mask);
        for (x, y) in [(85, 55), (105, 60), (125, 66)] {
            let (a, b) = (out.get_pixel(x, y), img.get_pixel(x, y));
            assert!((0..3).all(|c| (a[c] as i32 - b[c] as i32).abs() < 25), "{a:?} vs {b:?} at {x},{y}");
        }
        assert_eq!(out.get_pixel(10, 10), img.get_pixel(10, 10), "outside the mark is untouched");
    }

    #[test]
    fn masks_cutouts_and_boxes() {
        let mut pred = vec![0f32; (U2NET * U2NET) as usize];
        for y in 100..220 {
            for x in 100..220 {
                pred[(y * U2NET + x) as usize] = 0.9;
            }
        }
        let m = u2net_mask(&pred, 640, 640);
        assert!(m.get_pixel(320, 320)[0] > 250 && m.get_pixel(20, 20)[0] < 5);
        let img = RgbaImage::from_pixel(640, 640, image::Rgba([10, 200, 30, 255]));
        let c = cutout(&img, &m, 50.0, 0);
        assert_eq!((c.get_pixel(320, 320)[3], c.get_pixel(20, 20)[3]), (255, 0));
        assert_eq!(u2net_input(&img).len(), 3 * 320 * 320);
        let boxes = lama_boxes(&m);
        assert!(!boxes.is_empty() && boxes.iter().all(|b| b.2 - b.0 <= 768 && b.3 - b.1 <= 768));
        let (x, mk) = lama_input(&img, &m, boxes[0]);
        assert_eq!((x.len(), mk.len()), (3 * 512 * 512, 512 * 512));
        let (d, w, h) = det_input(&img, 960);
        assert_eq!((d.len() as u32, w % 32, h % 32), (3 * w * h, 0, 0));
    }
}
