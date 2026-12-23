//! Creative Filters for Lumen: Photoshop's Blur, Distort, Noise, Pixelate, Render, Stylize and Other filters.
//! Runs in Lumen's WebAssembly sandbox.

use lumen_pixels::{blur, min_max, Buf, Edge, Rng};
use lumen_plugin_sdk::{host, Image, Params};
use std::f32::consts::PI;

pub fn run(command: &str, p: &Params, img: &mut Image) -> Result<(), String> {
    let (w, h) = (img.width as usize, img.height as usize);
    if w == 0 || h == 0 {
        return Ok(());
    }
    let px = &mut *img.pixels;
    let f = |k: &str, d: f32| p.f32(k, d);
    match command {
        "motion-blur" => premul(px, w, h, |a| motion_blur(a, f("angle", 0.0), f("distance", 10.0).clamp(1.0, 500.0))),
        "radial-blur" => premul(px, w, h, |a| radial_blur(a, f("amount", 10.0).clamp(1.0, 100.0), p.choice("method", 0))),
        "pinch" => premul(px, w, h, |a| pinch(a, f("amount", 50.0).clamp(-100.0, 100.0))),
        "polar-coordinates" => premul(px, w, h, |a| polar(a, p.choice("mode", 0))),
        "ripple" => premul(px, w, h, |a| ripple(a, f("amount", 100.0), p.choice("size", 1).min(2))),
        "spherize" => premul(px, w, h, |a| spherize(a, f("amount", 100.0).clamp(-100.0, 100.0), p.choice("mode", 0))),
        "twirl" => premul(px, w, h, |a| twirl(a, f("angle", 50.0))),
        "wave" => premul(px, w, h, |a| {
            wave(a, f("wavelength", 120.0).max(1.0), f("amplitude", 12.0), p.choice("kind", 0), f("horizontal", 100.0), f("vertical", 100.0))
        }),
        "dust-scratches" => premul(px, w, h, |a| dust(a, p.int("radius", 2).clamp(1, 10) as usize, f("threshold", 10.0))),
        "median" => premul(px, w, h, |a| median(a, p.int("radius", 2).clamp(1, 10) as usize)),
        "diffuse" => premul(px, w, h, |a| diffuse(a, f("amount", 2.0).clamp(1.0, 20.0))),
        "crystallize" => premul(px, w, h, |a| crystallize(a, p.int("cell", 10).clamp(3, 300) as usize)),
        "minimum" => premul(px, w, h, |a| min_max(a, p.int("radius", 1).clamp(1, 20) as usize, false)),
        "maximum" => premul(px, w, h, |a| min_max(a, p.int("radius", 1).clamp(1, 20) as usize, true)),
        "offset" => premul(px, w, h, |a| offset(a, p.int("horizontal", 50), p.int("vertical", 50), p.bool("wrap", true))),
        "color-halftone" => straight(px, w, h, |s| {
            halftone(s, p.int("radius", 8).clamp(4, 127) as f32, [f("c_angle", 108.0), f("m_angle", 162.0), f("y_angle", 90.0)])
        }),
        "clouds" => straight(px, w, h, |s| clouds(s, p.int("seed", 1) as u64, p.color("_fg", [0, 0, 0, 255]), p.color("_bg", [255; 4]))),
        "difference-clouds" => straight(px, w, h, |s| {
            let c = clouds(s, p.int("seed", 2) as u64, p.color("_fg", [0, 0, 0, 255]), p.color("_bg", [255; 4]));
            let mut out = s.clone();
            for (o, k) in out.d.chunks_exact_mut(4).zip(c.d.chunks_exact(4)) {
                for i in 0..3 {
                    o[i] = (o[i] - k[i]).abs();
                }
            }
            out
        }),
        "vignette" => straight(px, w, h, |s| vignette(s, f("amount", -50.0).clamp(-100.0, 100.0), f("midpoint", 50.0).clamp(0.0, 100.0))),
        "emboss" => straight(px, w, h, |s| emboss(s, f("angle", 135.0), f("height", 3.0).clamp(1.0, 10.0), f("amount", 100.0))),
        "find-edges" => straight(px, w, h, find_edges),
        "oil-paint" => straight(px, w, h, |s| oil_paint(s, p.int("radius", 4).clamp(1, 10) as usize)),
        "solarize" => straight(px, w, h, |s| {
            let mut o = s.clone();
            for q in o.d.chunks_exact_mut(4) {
                for v in &mut q[..3] {
                    *v = v.min(255.0 - *v) * 2.0;
                }
            }
            o
        }),
        "high-pass" => straight(px, w, h, |s| {
            let mut b = s.clone();
            blur(&mut b, f("radius", 10.0).clamp(1.0, 250.0) / 3.0, Edge::Clamp);
            let mut o = s.clone();
            for (q, k) in o.d.chunks_exact_mut(4).zip(b.d.chunks_exact(4)) {
                for i in 0..3 {
                    q[i] = (q[i] - k[i] + 128.0).clamp(0.0, 255.0);
                }
            }
            o
        }),
        other => return Err(format!("Creative Filters doesn't have “{other}”.")),
    }
    if host::cancelled() {
        return Err("Cancelled".into());
    }
    host::progress(1.0);
    Ok(())
}

lumen_plugin_sdk::export_plugin!(run);

/// Work on premultiplied floats (for anything that moves or mixes pixels).
fn premul(px: &mut [u8], w: usize, h: usize, f: impl FnOnce(&Buf) -> Buf) {
    let a = Buf::premul(px, w, h);
    f(&a).write_premul(px);
}

/// Work on straight colours (for anything that changes colours where they are).
fn straight(px: &mut [u8], w: usize, h: usize, f: impl FnOnce(&Buf) -> Buf) {
    let a = Buf::straight(px, w, h);
    f(&a).write_straight(px);
}

fn centre(a: &Buf) -> (f32, f32) {
    ((a.w - 1) as f32 / 2.0, (a.h - 1) as f32 / 2.0)
}

/// Average of `n` remaps (motion and radial blur).
fn average(a: &Buf, n: usize, warp: impl Fn(usize, f32, f32) -> (f32, f32)) -> Buf {
    let mut acc = Buf::new(a.w, a.h, 4);
    let mut s = [0.0f32; 4];
    for k in 0..n {
        for y in 0..a.h {
            for x in 0..a.w {
                let (sx, sy) = warp(k, x as f32, y as f32);
                a.sample(sx, sy, &mut s);
                let o = acc.at_mut(x, y);
                for i in 0..4 {
                    o[i] += s[i];
                }
            }
        }
        host::progress(k as f32 / n as f32);
        if host::cancelled() {
            break;
        }
    }
    for v in &mut acc.d {
        *v /= n as f32;
    }
    acc
}

fn motion_blur(a: &Buf, angle: f32, distance: f32) -> Buf {
    let r = angle.to_radians();
    let (dx, dy) = (r.cos(), -r.sin());
    let n = (distance.round() as usize).clamp(2, 64);
    average(a, n, |k, x, y| {
        let t = (k as f32 / (n - 1) as f32 - 0.5) * distance;
        (x + dx * t, y + dy * t)
    })
}

fn radial_blur(a: &Buf, amount: f32, method: usize) -> Buf {
    let (cx, cy) = centre(a);
    let n = 24;
    average(a, n, |k, x, y| {
        let t = k as f32 / (n - 1) as f32 - 0.5;
        if method == 0 {
            let ang = amount.to_radians() * t;
            let (s, c) = ang.sin_cos();
            (cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c)
        } else {
            let f = 1.0 + amount / 100.0 * t * 0.5;
            (cx + (x - cx) * f, cy + (y - cy) * f)
        }
    })
}

fn twirl(a: &Buf, angle: f32) -> Buf {
    let (cx, cy) = centre(a);
    let rr = cx.min(cy).max(1.0);
    a.remap(|x, y| {
        let (dx, dy) = (x - cx, y - cy);
        let d = (1.0 - dx.hypot(dy) / rr).clamp(0.0, 1.0);
        let (s, c) = (angle.to_radians() * d * d).sin_cos();
        (cx + dx * c - dy * s, cy + dx * s + dy * c)
    })
}

fn pinch(a: &Buf, amount: f32) -> Buf {
    let (cx, cy) = centre(a);
    let rr = cx.min(cy).max(1.0);
    a.remap(|x, y| {
        let (dx, dy) = (x - cx, y - cy);
        let r = dx.hypot(dy);
        if r >= rr {
            return (x, y);
        }
        let d = (r / rr).clamp(1e-6, 1.0);
        let s = (PI / 2.0 * d).sin().powf(-amount / 100.0);
        (cx + dx * s, cy + dy * s)
    })
}

fn spherize(a: &Buf, amount: f32, mode: usize) -> Buf {
    let (cx, cy) = centre(a);
    let k = amount / 100.0;
    a.remap(|x, y| {
        let (mut dx, mut dy) = (x - cx, y - cy);
        let (rr, r) = match mode {
            1 => {
                dy = 0.0;
                (cx.max(1.0), dx.abs())
            }
            2 => {
                dx = 0.0;
                (cy.max(1.0), dy.abs())
            }
            _ => (cx.min(cy).max(1.0), dx.hypot(dy)),
        };
        if r >= rr {
            return (x, y);
        }
        let d = (r / rr).clamp(0.0, 1.0);
        let f = if d <= 0.0 {
            1.0
        } else if k >= 0.0 {
            1.0 + ((2.0 / PI) * d.asin() / d.max(1e-6) - 1.0) * k
        } else {
            1.0 + ((PI / 2.0 * d).sin() / d.max(1e-6) - 1.0) * -k
        };
        let sx = if mode != 2 { cx + dx * f } else { x };
        let sy = if mode != 1 { cy + dy * f } else { y };
        (sx, sy)
    })
}

fn ripple(a: &Buf, amount: f32, size: usize) -> Buf {
    let wl = [10.0, 20.0, 40.0][size];
    let amp = amount / 100.0 * [1.0, 1.6, 2.5][size];
    a.remap(|x, y| (x + amp * (2.0 * PI * y / wl).sin(), y + amp * (2.0 * PI * x / wl).sin()))
}

fn wave(a: &Buf, wavelength: f32, amplitude: f32, kind: usize, hs: f32, vs: f32) -> Buf {
    let f = |t: f32| {
        let p = (t / wavelength).rem_euclid(1.0);
        match kind {
            1 => 1.0 - 4.0 * (p - 0.5).abs(),
            2 => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            _ => (2.0 * PI * p).sin(),
        }
    };
    a.remap(|x, y| (x + amplitude * hs / 100.0 * f(y), y + amplitude * vs / 100.0 * f(x)))
}

fn polar(a: &Buf, mode: usize) -> Buf {
    let (w, h) = (a.w as f32, a.h as f32);
    let (cx, cy) = (w / 2.0, h / 2.0);
    a.remap(|x, y| {
        if mode == 0 {
            let (dx, dy) = (x - cx, y - cy);
            let ang = (dx.atan2(-dy) / (2.0 * PI)).rem_euclid(1.0);
            let r = (dx / cx).hypot(dy / cy);
            (ang * (w - 1.0), r * (h - 1.0))
        } else {
            let ang = x / (w - 1.0).max(1.0) * 2.0 * PI;
            let r = y / (h - 1.0).max(1.0);
            (cx + ang.sin() * r * cx, cy - ang.cos() * r * cy)
        }
    })
}

fn median(a: &Buf, r: usize) -> Buf {
    let mut out = a.clone();
    let mut win: Vec<f32> = Vec::with_capacity((2 * r + 1) * (2 * r + 1));
    for y in 0..a.h {
        for x in 0..a.w {
            for ch in 0..4 {
                win.clear();
                for yy in y.saturating_sub(r)..=(y + r).min(a.h - 1) {
                    for xx in x.saturating_sub(r)..=(x + r).min(a.w - 1) {
                        win.push(a.d[(yy * a.w + xx) * 4 + ch]);
                    }
                }
                let mid = win.len() / 2;
                let (_, m, _) = win.select_nth_unstable_by(mid, |p, q| p.total_cmp(q));
                out.d[(y * a.w + x) * 4 + ch] = *m;
            }
        }
        if y % 32 == 0 {
            host::progress(y as f32 / a.h as f32);
        }
    }
    out
}

fn dust(a: &Buf, r: usize, threshold: f32) -> Buf {
    let m = median(a, r);
    let mut out = a.clone();
    for (o, q) in out.d.chunks_exact_mut(4).zip(m.d.chunks_exact(4)) {
        let diff = (0..4).map(|i| (o[i] - q[i]).abs()).fold(0.0, f32::max);
        if diff > threshold {
            o.copy_from_slice(q);
        }
    }
    out
}

fn diffuse(a: &Buf, amount: f32) -> Buf {
    let mut rng = Rng::new(7);
    let mut out = Buf::new(a.w, a.h, 4);
    for y in 0..a.h {
        for x in 0..a.w {
            let sx = (x as f32 + rng.range(-amount, amount)).round();
            let sy = (y as f32 + rng.range(-amount, amount)).round();
            let i = (y * a.w + x) * 4;
            a.sample(sx, sy, &mut out.d[i..i + 4]);
        }
    }
    out
}

fn crystallize(a: &Buf, cell: usize) -> Buf {
    let (gw, gh) = (a.w / cell + 2, a.h / cell + 2);
    let mut rng = Rng::new(11);
    let pts: Vec<(f32, f32)> = (0..gw * gh)
        .map(|i| (((i % gw) as f32 + rng.range(0.1, 0.9)) * cell as f32, ((i / gw) as f32 + rng.range(0.1, 0.9)) * cell as f32))
        .collect();
    a.remap(|x, y| {
        let (gx, gy) = ((x as usize / cell) as isize, (y as usize / cell) as isize);
        let mut best = (f32::INFINITY, x, y);
        for oy in -1..=1 {
            for ox in -1..=1 {
                let cy = (gy + oy).clamp(0, gh as isize - 1) as usize;
                let cx = (gx + ox).clamp(0, gw as isize - 1) as usize;
                let (qx, qy) = pts[cy * gw + cx];
                let d = (qx - x).powi(2) + (qy - y).powi(2);
                if d < best.0 {
                    best = (d, qx, qy);
                }
            }
        }
        (best.1, best.2)
    })
}

fn offset(a: &Buf, dx: i64, dy: i64, wrap: bool) -> Buf {
    let mut out = Buf::new(a.w, a.h, 4);
    let (w, h) = (a.w as i64, a.h as i64);
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (x - dx, y - dy);
            let (sx, sy) = if wrap {
                (sx.rem_euclid(w), sy.rem_euclid(h))
            } else if sx < 0 || sy < 0 || sx >= w || sy >= h {
                continue;
            } else {
                (sx, sy)
            };
            let o = ((y * w + x) * 4) as usize;
            let s = ((sy * w + sx) * 4) as usize;
            out.d[o..o + 4].copy_from_slice(&a.d[s..s + 4]);
        }
    }
    out
}

fn halftone(s: &Buf, radius: f32, angles: [f32; 3]) -> Buf {
    let cell = radius.max(4.0).floor() * 2.0;
    let mut rgb = Buf::new(s.w, s.h, 3);
    for (o, q) in rgb.d.chunks_exact_mut(3).zip(s.d.chunks_exact(4)) {
        for i in 0..3 {
            o[i] = q[i] / 255.0;
        }
    }
    blur(&mut rgb, (cell / 4.0).floor(), Edge::Clamp);
    let mut out = s.clone();
    let mut v = [0.0f32; 3];
    for (ch, ang) in angles.iter().enumerate() {
        let (si, c) = ang.to_radians().sin_cos();
        for y in 0..s.h {
            for x in 0..s.w {
                let (xf, yf) = (x as f32, y as f32);
                let u = xf * c + yf * si;
                let vv = -xf * si + yf * c;
                let cu = ((u / cell).floor() + 0.5) * cell;
                let cv = ((vv / cell).floor() + 0.5) * cell;
                rgb.sample(cu * c - cv * si, cu * si + cv * c, &mut v);
                let ink = (1.0 - v[ch]).clamp(0.0, 1.0);
                let dist = (u - cu).hypot(vv - cv);
                let rdot = cell * std::f32::consts::FRAC_1_SQRT_2 * ink.sqrt();
                let cover = (rdot - dist + 0.5).clamp(0.0, 1.0);
                out.d[(y * s.w + x) * 4 + ch] = (1.0 - cover) * 255.0;
            }
        }
    }
    out
}

/// Smooth value noise in 0..1, several octaves.
fn noise(w: usize, h: usize, seed: u64) -> Vec<f32> {
    let mut rng = Rng::new(seed.wrapping_add(1));
    let mut out = vec![0.0f32; w * h];
    let (mut amp, mut total) = (1.0f32, 0.0f32);
    for o in 0..6 {
        let cells = 1usize << (o + 2);
        let g: Vec<f32> = (0..(cells + 2) * (cells + 2)).map(|_| rng.f32()).collect();
        let at = |x: usize, y: usize| g[y * (cells + 2) + x];
        for y in 0..h {
            let yy = if h > 1 { y as f32 / (h - 1) as f32 * cells as f32 } else { 0.0 };
            let y0 = yy as usize;
            let fy = yy - y0 as f32;
            let fy = fy * fy * (3.0 - 2.0 * fy);
            for x in 0..w {
                let xx = if w > 1 { x as f32 / (w - 1) as f32 * cells as f32 } else { 0.0 };
                let x0 = xx as usize;
                let fx = xx - x0 as f32;
                let fx = fx * fx * (3.0 - 2.0 * fx);
                let top = at(x0, y0) + (at(x0 + 1, y0) - at(x0, y0)) * fx;
                let bot = at(x0, y0 + 1) + (at(x0 + 1, y0 + 1) - at(x0, y0 + 1)) * fx;
                out[y * w + x] += (top + (bot - top) * fy) * amp;
            }
        }
        total += amp;
        amp *= 0.5;
    }
    for v in &mut out {
        *v /= total;
    }
    out
}

fn clouds(s: &Buf, seed: u64, fg: [u8; 4], bg: [u8; 4]) -> Buf {
    let n = noise(s.w, s.h, seed);
    let mut out = s.clone();
    for (q, t) in out.d.chunks_exact_mut(4).zip(n) {
        for i in 0..3 {
            q[i] = fg[i] as f32 + (bg[i] as f32 - fg[i] as f32) * t;
        }
        q[3] = 255.0;
    }
    out
}

fn vignette(s: &Buf, amount: f32, midpoint: f32) -> Buf {
    let (w, h) = (s.w as f32, s.h as f32);
    let m = midpoint / 100.0;
    let k = amount / 100.0;
    let mut out = s.clone();
    for y in 0..s.h {
        for x in 0..s.w {
            let d = ((x as f32 - w / 2.0) / (w / 2.0)).hypot((y as f32 - h / 2.0) / (h / 2.0)) / 2f32.sqrt();
            let t = ((d - m * 0.7) / (1.0 - m * 0.7).max(1e-3)).clamp(0.0, 1.0).powi(2);
            let q = out.at_mut(x, y);
            for v in &mut q[..3] {
                *v = if k < 0.0 { *v * (1.0 + k * t) } else { *v + (255.0 - *v) * k * t };
            }
        }
    }
    out
}

fn emboss(s: &Buf, angle: f32, height: f32, amount: f32) -> Buf {
    let l = s.luminance();
    let (si, c) = angle.to_radians().sin_cos();
    let (dx, dy) = (c * height, -si * height);
    let shifted = l.remap(|x, y| (x + dx, y + dy));
    let mut out = s.clone();
    for (i, q) in out.d.chunks_exact_mut(4).enumerate() {
        let g = (128.0 + (l.d[i] - shifted.d[i]) * amount / 100.0).clamp(0.0, 255.0);
        q[0] = g;
        q[1] = g;
        q[2] = g;
    }
    out
}

fn find_edges(s: &Buf) -> Buf {
    let mut out = s.clone();
    let (w, h) = (s.w as isize, s.h as isize);
    let at = |x: isize, y: isize, c: usize| s.d[((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 4) as usize + c];
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let gx = (at(x + 1, y, c) - at(x - 1, y, c)) * 2.0 + (at(x + 1, y - 1, c) - at(x - 1, y - 1, c)) + (at(x + 1, y + 1, c) - at(x - 1, y + 1, c));
                let gy = (at(x, y + 1, c) - at(x, y - 1, c)) * 2.0 + (at(x - 1, y + 1, c) - at(x - 1, y - 1, c)) + (at(x + 1, y + 1, c) - at(x + 1, y - 1, c));
                out.d[((y * w + x) * 4) as usize + c] = 255.0 - (gx.hypot(gy) / 4.0).clamp(0.0, 255.0);
            }
        }
    }
    out
}

/// Kuwahara filter: each pixel takes the mean colour of its least-varied quadrant.
fn oil_paint(s: &Buf, r: usize) -> Buf {
    let l = s.luminance();
    let k = r / 2 + 1;
    let mut m = Buf::new(s.w, s.h, 3);
    for (o, q) in m.d.chunks_exact_mut(3).zip(s.d.chunks_exact(4)) {
        o.copy_from_slice(&q[..3]);
    }
    let win = |b: &mut Buf| {
        lumen_pixels::box_axis(b, k, true, Edge::Clamp);
        lumen_pixels::box_axis(b, k, false, Edge::Clamp);
    };
    win(&mut m);
    let mut ml = l.clone();
    win(&mut ml);
    let mut l2 = Buf { w: l.w, h: l.h, c: 1, d: l.d.iter().map(|v| v * v).collect() };
    win(&mut l2);
    let var = Buf { w: l.w, h: l.h, c: 1, d: l2.d.iter().zip(&ml.d).map(|(a, b)| a - b * b).collect() };
    let off = r as f32 / 2.0 + 0.5;
    let mut out = s.clone();
    let (mut v, mut c) = ([0.0f32; 1], [0.0f32; 3]);
    for y in 0..s.h {
        for x in 0..s.w {
            let mut best = f32::INFINITY;
            let mut col = [0.0f32; 3];
            for (ox, oy) in [(-off, -off), (off, -off), (-off, off), (off, off)] {
                var.sample(x as f32 + ox, y as f32 + oy, &mut v);
                if v[0] < best {
                    best = v[0];
                    m.sample(x as f32 + ox, y as f32 + oy, &mut c);
                    col = c;
                }
            }
            out.at_mut(x, y)[..3].copy_from_slice(&col);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> (Vec<u8>, u32, u32) {
        let (w, h) = (40u32, 30u32);
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let speck = if (x * 7 + y * 13) % 29 == 0 { 255 } else { 0 };
                px.extend_from_slice(&[(x * 6) as u8, (y * 8) as u8 | speck, if (x / 5 + y / 5) % 2 == 0 { 255 } else { 0 }, 255]);
            }
        }
        (px, w, h)
    }

    #[test]
    fn every_filter_runs_and_changes_the_picture() {
        let all = ["motion-blur", "radial-blur", "pinch", "polar-coordinates", "ripple", "spherize", "twirl", "wave",
            "dust-scratches", "median", "diffuse", "crystallize", "minimum", "maximum", "offset", "color-halftone", "clouds",
            "difference-clouds", "vignette", "emboss", "find-edges", "oil-paint", "solarize", "high-pass"];
        for cmd in all {
            let (mut px, w, h) = picture();
            let before = px.clone();
            run(cmd, &Params::empty(), &mut Image { width: w, height: h, pixels: &mut px }).unwrap();
            assert!(px != before, "{cmd} changed nothing");
        }
        let (mut px, w, h) = picture();
        assert!(run("nope", &Params::empty(), &mut Image { width: w, height: h, pixels: &mut px }).is_err());
    }

    #[test]
    fn offset_wraps_and_transparent_pixels_stay_clean() {
        let mut px = vec![0u8; 4 * 4 * 4];
        px[0..4].copy_from_slice(&[255, 0, 0, 255]);
        run("offset", &Params::empty().with("horizontal", 1).with("vertical", 2), &mut Image { width: 4, height: 4, pixels: &mut px }).unwrap();
        assert_eq!(&px[(2 * 4 + 1) * 4..(2 * 4 + 1) * 4 + 4], &[255, 0, 0, 255]);
        let mut px = vec![0u8; 8 * 8 * 4];
        px[(4 * 8 + 4) * 4..(4 * 8 + 4) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
        run("motion-blur", &Params::empty().with("distance", 4), &mut Image { width: 8, height: 8, pixels: &mut px }).unwrap();
        for q in px.chunks_exact(4).filter(|q| q[3] > 0) {
            assert!(q[0] >= 250, "a blurred white dot stays white, without dark fringes: {q:?}");
        }
    }

    #[test]
    fn clouds_use_the_foreground_and_background_colours() {
        let (mut px, w, h) = picture();
        let p = Params::empty().with("_fg", "#ff0000").with("_bg", "#0000ff");
        run("clouds", &p, &mut Image { width: w, height: h, pixels: &mut px }).unwrap();
        assert!(px.chunks_exact(4).all(|q| q[1] == 0 && q[3] == 255 && q[0] as u32 + q[2] as u32 >= 253));
    }
}
