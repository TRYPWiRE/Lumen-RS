//! Layer Effects for Lumen: Photoshop layer styles, each made on its own layer (like Layer Style ▸ Create Layer).
//! Lumen hands over the active layer (the whole canvas) and puts what comes back on a new layer.

use lumen_pixels::{blur, Buf, Edge};
use lumen_plugin_sdk::{host, Image, Params};

pub fn run(command: &str, p: &Params, img: &mut Image) -> Result<(), String> {
    let (w, h) = (img.width as usize, img.height as usize);
    let px = &mut *img.pixels;
    let a = Buf::channel(px, w, h, 3);
    let f = |k: &str, d: f32| p.f32(k, d);
    let col = |k: &str, d: [u8; 4]| p.color(k, d);
    let angle = |p: &Params| {
        let t = p.f32("angle", 120.0).to_radians();
        (t.cos(), t.sin())
    };
    match command {
        "drop-shadow" => {
            let (c, s) = angle(p);
            let d = f("distance", 5.0);
            let m = spread_blur(&shift(&a, -c * d, s * d), f("spread", 0.0), f("size", 5.0));
            colour_layer(px, &m, col("color", [0, 0, 0, 255]), f("opacity", 75.0));
        }
        "outer-glow" => {
            let m = spread_blur(&a, f("spread", 0.0), f("size", 10.0));
            colour_layer(px, &m, col("color", [255, 255, 190, 255]), f("opacity", 75.0));
        }
        "inner-shadow" => {
            let (c, s) = angle(p);
            let d = f("distance", 5.0);
            let mut m = shift(&invert(&a), -c * d, s * d);
            soft(&mut m, f("size", 5.0));
            mul(&mut m, &a);
            colour_layer(px, &m, col("color", [0, 0, 0, 255]), f("opacity", 75.0));
        }
        "inner-glow" => {
            let mut m = invert(&a);
            soft(&mut m, f("size", 10.0));
            for v in &mut m.d {
                *v = (*v * 2.0).clamp(0.0, 1.0);
            }
            mul(&mut m, &a);
            colour_layer(px, &m, col("color", [255, 255, 190, 255]), f("opacity", 75.0));
        }
        "stroke" => {
            let size = f("size", 3.0);
            let hard = Buf { w, h, c: 1, d: a.d.iter().map(|v| if *v > 0.5 { 1.0 } else { 0.0 }).collect() };
            let m = match p.choice("position", 0) {
                0 => sub(&dilate(&hard, size), &hard),
                1 => sub(&hard, &erode(&hard, size)),
                _ => sub(&dilate(&hard, size / 2.0), &erode(&hard, size / 2.0)),
            };
            colour_layer(px, &m, col("color", [0, 0, 0, 255]), f("opacity", 100.0));
        }
        "color-overlay" => colour_layer(px, &a, col("color", [0, 0, 0, 255]), f("opacity", 100.0)),
        "gradient-overlay" => {
            let (mut c0, mut c1) = (col("start", [0, 0, 0, 255]), col("end", [255; 4]));
            if p.bool("reverse", false) {
                std::mem::swap(&mut c0, &mut c1);
            }
            let (c, s) = {
                let t = f("angle", 90.0).to_radians();
                (t.cos(), t.sin())
            };
            let (wf, hf) = (w as f32, h as f32);
            let range = ((wf / 2.0 * c).abs() + (hf / 2.0 * s).abs()).max(1e-3);
            let op = f("opacity", 100.0) / 100.0;
            for y in 0..h {
                for x in 0..w {
                    let proj = (x as f32 - wf / 2.0) * c - (y as f32 - hf / 2.0) * s;
                    let g = (proj / (2.0 * range) + 0.5).clamp(0.0, 1.0);
                    let i = (y * w + x) * 4;
                    for k in 0..3 {
                        px[i + k] = (c0[k] as f32 + (c1[k] as f32 - c0[k] as f32) * g + 0.5) as u8;
                    }
                    px[i + 3] = (a.d[y * w + x] * 255.0 * op + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        "bevel-emboss" => {
            let size = f("size", 6.0);
            let mut hgt = a.clone();
            soft(&mut hgt, size * 2.0);
            let k = size * f("depth", 100.0) / 100.0;
            for v in &mut hgt.d {
                *v *= k;
            }
            let (t, al) = (f("angle", 120.0).to_radians(), f("altitude", 30.0).to_radians());
            let (lx, ly, lz) = (t.cos() * al.cos(), -t.sin() * al.cos(), al.sin());
            let at = |x: usize, y: usize| hgt.d[y * w + x];
            for y in 0..h {
                for x in 0..w {
                    let gx = if w < 2 { 0.0 } else if x == 0 { at(1, y) - at(0, y) } else if x == w - 1 { at(x, y) - at(x - 1, y) } else { (at(x + 1, y) - at(x - 1, y)) / 2.0 };
                    let gy = if h < 2 { 0.0 } else if y == 0 { at(x, 1) - at(x, 0) } else if y == h - 1 { at(x, y) - at(x, y - 1) } else { (at(x, y + 1) - at(x, y - 1)) / 2.0 };
                    let shade = (-gx * lx - gy * ly + lz) / (gx * gx + gy * gy + 1.0).sqrt();
                    // as Photoshop does it: white light where the edge faces the light, black shade where it
                    // faces away (at 75%), so the layer's own colours only get lighter or darker. (One grey
                    // Overlay layer shifted saturated colours: orange went red in the shade.)
                    let v = ((shade - lz) * 2.0).clamp(-1.0, 1.0) * 0.75;
                    let i = (y * w + x) * 4;
                    let g = if v >= 0.0 { 255 } else { 0 };
                    px[i] = g;
                    px[i + 1] = g;
                    px[i + 2] = g;
                    px[i + 3] = (a.d[y * w + x] * v.abs() * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        other => return Err(format!("Layer Effects doesn't have “{other}”.")),
    }
    if host::cancelled() {
        return Err("Cancelled".into());
    }
    host::progress(1.0);
    Ok(())
}

lumen_plugin_sdk::export_plugin!(run);

/// Fill with one colour, using the mask as alpha.
fn colour_layer(px: &mut [u8], m: &Buf, c: [u8; 4], opacity: f32) {
    let k = 255.0 * opacity / 100.0;
    for (q, v) in px.chunks_exact_mut(4).zip(&m.d) {
        q[0] = c[0];
        q[1] = c[1];
        q[2] = c[2];
        q[3] = (v.clamp(0.0, 1.0) * k + 0.5).clamp(0.0, 255.0) as u8;
    }
}

/// Photoshop's "Size": a soft edge (three box blurs of size / 3), with nothing outside the canvas.
fn soft(m: &mut Buf, size: f32) {
    blur(m, size / 3.0, Edge::Zero);
}

fn invert(m: &Buf) -> Buf {
    Buf { w: m.w, h: m.h, c: 1, d: m.d.iter().map(|v| 1.0 - v).collect() }
}

fn mul(m: &mut Buf, k: &Buf) {
    for (a, b) in m.d.iter_mut().zip(&k.d) {
        *a = a.clamp(0.0, 1.0) * b;
    }
}

fn sub(a: &Buf, b: &Buf) -> Buf {
    Buf { w: a.w, h: a.h, c: 1, d: a.d.iter().zip(&b.d).map(|(x, y)| (x - y).clamp(0.0, 1.0)).collect() }
}

/// Move the mask by whole pixels; what comes in from outside is empty.
fn shift(m: &Buf, dx: f32, dy: f32) -> Buf {
    let (dx, dy) = (dx.round() as isize, dy.round() as isize);
    let mut out = Buf::new(m.w, m.h, 1);
    for y in 0..m.h as isize {
        let sy = y - dy;
        if sy < 0 || sy >= m.h as isize {
            continue;
        }
        for x in 0..m.w as isize {
            let sx = x - dx;
            if sx >= 0 && sx < m.w as isize {
                out.d[(y as usize) * m.w + x as usize] = m.d[(sy as usize) * m.w + sx as usize];
            }
        }
    }
    out
}

/// Spread + Size: a soft edge, made harder by spread.
fn spread_blur(m: &Buf, spread: f32, size: f32) -> Buf {
    if size <= 0.0 {
        return m.clone();
    }
    let k = spread / 100.0;
    let mut g = if k > 0.0 { dilate(m, size * k) } else { m.clone() };
    soft(&mut g, size * (1.0 - k) + 1e-3);
    for v in &mut g.d {
        *v = v.clamp(0.0, 1.0);
    }
    g
}

/// Round dilation by r pixels (repeated small discs make a big round one).
fn dilate(m: &Buf, r: f32) -> Buf {
    let mut r = r.round() as isize;
    let mut cur = m.clone();
    while r > 0 {
        let step = r.min(4);
        let disc: Vec<(isize, isize)> = (-step..=step)
            .flat_map(|y| (-step..=step).map(move |x| (x, y)))
            .filter(|(x, y)| x * x + y * y <= step * step + step)
            .collect();
        let mut out = cur.clone();
        let (w, h) = (cur.w as isize, cur.h as isize);
        for y in 0..h {
            for x in 0..w {
                let mut best = out.d[(y * w + x) as usize];
                for (ox, oy) in &disc {
                    let (sx, sy) = (x + ox, y + oy);
                    if sx >= 0 && sy >= 0 && sx < w && sy < h {
                        best = best.max(cur.d[(sy * w + sx) as usize]);
                    }
                }
                out.d[(y * w + x) as usize] = best;
            }
        }
        cur = out;
        r -= step;
    }
    cur
}

fn erode(m: &Buf, r: f32) -> Buf {
    invert(&dilate(&invert(m), r))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white square in the middle of an empty 40×40 layer.
    fn square() -> Vec<u8> {
        let mut px = vec![0u8; 40 * 40 * 4];
        for y in 12..28 {
            for x in 12..28 {
                px[(y * 40 + x) * 4..(y * 40 + x) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        px
    }

    fn alpha(px: &[u8], x: usize, y: usize) -> u8 {
        px[(y * 40 + x) * 4 + 3]
    }

    fn go(cmd: &str, p: Params) -> Vec<u8> {
        let mut px = square();
        run(cmd, &p, &mut Image { width: 40, height: 40, pixels: &mut px }).unwrap();
        px
    }

    #[test]
    fn styles_land_where_they_should() {
        // drop shadow at 120° (light from the top left): down and to the right of the square
        let s = go("drop-shadow", Params::empty().with("distance", 6).with("size", 0).with("opacity", 100));
        assert!(alpha(&s, 30, 32) > 200 && alpha(&s, 13, 13) == 0);
        let g = go("outer-glow", Params::empty().with("size", 6));
        assert!(alpha(&g, 9, 20) > 0 && alpha(&g, 1, 1) == 0);
        let st = go("stroke", Params::empty().with("size", 3));
        assert!(alpha(&st, 10, 20) == 255 && alpha(&st, 20, 20) == 0 && alpha(&st, 5, 20) == 0);
        let inside = go("stroke", Params::empty().with("size", 3).with("position", 1));
        assert!(alpha(&inside, 13, 20) == 255 && alpha(&inside, 20, 20) == 0 && alpha(&inside, 10, 20) == 0);
        let ig = go("inner-glow", Params::empty().with("size", 6));
        assert!(alpha(&ig, 12, 20) > alpha(&ig, 20, 20) && alpha(&ig, 5, 5) == 0);
        let co = go("color-overlay", Params::empty().with("color", "#ff0000"));
        assert_eq!(&co[(20 * 40 + 20) * 4..(20 * 40 + 20) * 4 + 4], &[255, 0, 0, 255]);
        for cmd in ["inner-shadow", "gradient-overlay", "bevel-emboss"] {
            let px = go(cmd, Params::empty());
            assert!(px.chunks_exact(4).any(|q| q[3] > 0), "{cmd} made nothing");
            assert_eq!(alpha(&px, 2, 2), 0, "{cmd} spilled outside the layer");
        }
    }
}
