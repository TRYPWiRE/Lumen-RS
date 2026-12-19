//! Basic Filters for Lumen. Runs inside Lumen's sandbox as WebAssembly; the same code is used natively to make
//! the catalogue previews and for tests.

use lumen_plugin_sdk::{host, Image, Params};

pub fn run(command: &str, p: &Params, img: &mut Image) -> Result<(), String> {
    let (w, h) = (img.width as usize, img.height as usize);
    let px = &mut *img.pixels;
    match command {
        "blur" => gaussian(px, w, h, 1.0),
        "box-blur" => {
            let r = p.int("radius", 3).clamp(1, 250) as usize;
            premul(px);
            box_blur(px, w, h, r, true);
            unpremul(px);
        }
        "gaussian-blur" => gaussian(px, w, h, p.f32("radius", 2.0).clamp(0.1, 250.0)),
        "sharpen" => unsharp(px, w, h, 0.6, 1.0, 0),
        "unsharp-mask" => unsharp(px, w, h, p.f32("amount", 100.0) / 100.0, p.f32("radius", 1.5), p.int("threshold", 0) as i32),
        "add-noise" => noise(px, p.f32("amount", 10.0), p.choice("distribution", 1) == 1, p.bool("mono", false)),
        "mosaic" => mosaic(px, w, h, p.int("cell", 10).clamp(2, 2000) as usize),
        "brightness-contrast" => brightness_contrast(px, p.f32("brightness", 0.0), p.f32("contrast", 0.0)),
        "posterize" => {
            let n = p.int("levels", 4).clamp(2, 255) as f32;
            map(px, |v| ((v as f32 / 255.0 * (n - 1.0)).round() / (n - 1.0) * 255.0).round() as u8);
        }
        "threshold" => {
            let t = p.int("level", 128).clamp(1, 255) as u32;
            for q in px.chunks_exact_mut(4) {
                let l = (q[0] as u32 * 299 + q[1] as u32 * 587 + q[2] as u32 * 114) / 1000;
                let v = if l >= t { 255 } else { 0 };
                q[0] = v;
                q[1] = v;
                q[2] = v;
            }
        }
        other => return Err(format!("Basic Filters doesn't have “{other}”.")),
    }
    if host::cancelled() {
        return Err("Cancelled".into());
    }
    host::progress(1.0);
    Ok(())
}

lumen_plugin_sdk::export_plugin!(run);

fn map(px: &mut [u8], f: impl Fn(u8) -> u8) {
    let lut: Vec<u8> = (0..=255u8).map(&f).collect();
    for q in px.chunks_exact_mut(4) {
        q[0] = lut[q[0] as usize];
        q[1] = lut[q[1] as usize];
        q[2] = lut[q[2] as usize];
    }
}

// Blurring straight colours makes dark halos at transparent edges, so blur premultiplied pixels.
fn premul(px: &mut [u8]) {
    for q in px.chunks_exact_mut(4) {
        let a = q[3] as u32;
        for c in 0..3 {
            q[c] = ((q[c] as u32 * a + 127) / 255) as u8;
        }
    }
}

fn unpremul(px: &mut [u8]) {
    for q in px.chunks_exact_mut(4) {
        let a = q[3] as u32;
        if a == 0 {
            q[0] = 0;
            q[1] = 0;
            q[2] = 0;
        } else if a < 255 {
            for c in 0..3 {
                q[c] = ((q[c] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// One pass of a box blur of radius r along rows and then columns (running sums: cost doesn't grow with r).
pub fn box_blur(px: &mut [u8], w: usize, h: usize, r: usize, report: bool) {
    if r == 0 || w == 0 || h == 0 {
        return;
    }
    let n = (2 * r + 1) as u32;
    let mut line = vec![0u8; w.max(h) * 4];
    for y in 0..h {
        if report && y % 64 == 0 {
            if host::cancelled() {
                return;
            }
            host::progress(y as f32 / h as f32 * 0.5);
        }
        let row = &mut px[y * w * 4..(y + 1) * w * 4];
        line[..w * 4].copy_from_slice(row);
        blur_line(&line[..w * 4], row, w, 4, r, n);
    }
    let mut col = vec![0u8; h * 4];
    let mut out = vec![0u8; h * 4];
    for x in 0..w {
        if report && x % 64 == 0 {
            if host::cancelled() {
                return;
            }
            host::progress(0.5 + x as f32 / w as f32 * 0.5);
        }
        for y in 0..h {
            col[y * 4..y * 4 + 4].copy_from_slice(&px[(y * w + x) * 4..(y * w + x) * 4 + 4]);
        }
        blur_line(&col, &mut out, h, 4, r, n);
        for y in 0..h {
            px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&out[y * 4..y * 4 + 4]);
        }
    }
}

fn blur_line(src: &[u8], dst: &mut [u8], len: usize, bpp: usize, r: usize, n: u32) {
    let at = |i: isize, c: usize| -> u32 { src[(i.clamp(0, len as isize - 1) as usize) * bpp + c] as u32 };
    for c in 0..bpp {
        let mut sum: u32 = 0;
        for i in -(r as isize)..=(r as isize) {
            sum += at(i, c);
        }
        for i in 0..len {
            dst[i * bpp + c] = ((sum + n / 2) / n) as u8;
            sum += at(i as isize + r as isize + 1, c);
            sum -= at(i as isize - r as isize, c);
        }
    }
}

/// Gaussian blur as three box blurs (within a few percent of a true Gaussian, at a fraction of the cost).
pub fn gaussian(px: &mut [u8], w: usize, h: usize, sigma: f32) {
    premul(px);
    for (i, r) in box_sizes(sigma).into_iter().enumerate() {
        if host::cancelled() {
            return;
        }
        host::progress(i as f32 / 3.0);
        box_blur(px, w, h, r, false);
    }
    unpremul(px);
}

/// Radii of three boxes approximating a Gaussian of this sigma (Kovesi's method).
pub fn box_sizes(sigma: f32) -> [usize; 3] {
    let n = 3.0f32;
    let wi = ((12.0 * sigma * sigma / n) + 1.0).sqrt();
    let mut wl = wi.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m = ((12.0 * sigma * sigma - n * (wl * wl) as f32 - 4.0 * n * wl as f32 - 3.0 * n) / (-4.0 * wl as f32 - 4.0)).round() as i32;
    let mut out = [0usize; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let size = if (i as i32) < m { wl } else { wu };
        *o = (((size - 1) / 2).max(0)) as usize;
    }
    out
}

fn unsharp(px: &mut [u8], w: usize, h: usize, amount: f32, radius: f32, threshold: i32) {
    let mut blurred = px.to_vec();
    gaussian(&mut blurred, w, h, radius.max(0.1));
    for (q, b) in px.chunks_exact_mut(4).zip(blurred.chunks_exact(4)) {
        for c in 0..3 {
            let d = q[c] as i32 - b[c] as i32;
            if d.abs() >= threshold {
                q[c] = (q[c] as f32 + d as f32 * amount).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Small, fast, repeatable random numbers (xorshift), so a preview and the final result match.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 32) as u32
    }
    fn unit(&mut self) -> f32 {
        self.next() as f32 / u32::MAX as f32
    }
    fn gauss(&mut self) -> f32 {
        // sum of uniforms: close to Gaussian, no trig needed
        (self.unit() + self.unit() + self.unit() + self.unit() - 2.0) * 1.732
    }
}

fn noise(px: &mut [u8], amount: f32, gaussian: bool, mono: bool) {
    let a = amount.clamp(0.0, 100.0) / 100.0 * 255.0 * if gaussian { 0.5 } else { 1.0 };
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for q in px.chunks_exact_mut(4) {
        let draw = |r: &mut Rng| if gaussian { r.gauss() } else { r.unit() * 2.0 - 1.0 };
        let n = draw(&mut rng);
        for c in 0..3 {
            let v = if mono { n } else { draw(&mut rng) };
            q[c] = (q[c] as f32 + v * a).round().clamp(0.0, 255.0) as u8;
        }
    }
}

fn mosaic(px: &mut [u8], w: usize, h: usize, cell: usize) {
    for cy in (0..h).step_by(cell) {
        for cx in (0..w).step_by(cell) {
            let (x1, y1) = ((cx + cell).min(w), (cy + cell).min(h));
            let mut sum = [0u64; 4];
            let mut n = 0u64;
            for y in cy..y1 {
                for x in cx..x1 {
                    let i = (y * w + x) * 4;
                    let a = px[i + 3] as u64;
                    for c in 0..3 {
                        sum[c] += px[i + c] as u64 * a;
                    }
                    sum[3] += a;
                    n += 1;
                }
            }
            let a = sum[3];
            let col = if a == 0 { [0u8; 4] } else {
                [(sum[0] / a) as u8, (sum[1] / a) as u8, (sum[2] / a) as u8, ((a + n / 2) / n) as u8]
            };
            for y in cy..y1 {
                for x in cx..x1 {
                    let i = (y * w + x) * 4;
                    px[i..i + 4].copy_from_slice(&col);
                }
            }
        }
    }
}

fn brightness_contrast(px: &mut [u8], brightness: f32, contrast: f32) {
    let b = brightness.clamp(-150.0, 150.0) / 150.0;
    let c = contrast.clamp(-50.0, 100.0) / 100.0;
    let k = if c >= 0.0 { 1.0 / (1.0 - c * 0.99) } else { 1.0 + c };
    map(px, |v| {
        let mut x = v as f32 / 255.0;
        x = if b >= 0.0 { x.powf(1.0 - b * 0.7) } else { x.powf(1.0 - b * 1.5) };
        x = (x - 0.5) * k + 0.5;
        (x.clamp(0.0, 1.0) * 255.0).round() as u8
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32) -> Vec<u8> {
        (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            if (x / 8 + y / 8) % 2 == 0 { [250, 20, 20, 255] } else { [20, 20, 250, 255] }
        }).collect()
    }

    fn apply(cmd: &str, p: Params, w: u32, h: u32) -> Vec<u8> {
        let mut px = img(w, h);
        let mut i = Image { width: w, height: h, pixels: &mut px };
        run(cmd, &p, &mut i).unwrap();
        px
    }

    #[test]
    fn every_command_runs() {
        for cmd in ["blur", "box-blur", "gaussian-blur", "sharpen", "unsharp-mask", "add-noise", "mosaic",
                    "brightness-contrast", "posterize", "threshold"] {
            let out = apply(cmd, Params::empty(), 40, 30);
            assert_eq!(out.len(), 40 * 30 * 4, "{cmd}");
        }
        let mut px = img(4, 4);
        assert!(run("nope", &Params::empty(), &mut Image { width: 4, height: 4, pixels: &mut px }).is_err());
    }

    #[test]
    fn blur_averages_and_keeps_flat_areas() {
        let flat: Vec<u8> = [100u8, 150, 200, 255].repeat(50 * 50);
        let mut px = flat.clone();
        gaussian(&mut px, 50, 50, 5.0);
        assert_eq!(px, flat, "blurring a flat colour changes nothing");
        let out = apply("gaussian-blur", Params::empty().with("radius", 6.0), 64, 64);
        let c = &out[(32 * 64 + 32) * 4..(32 * 64 + 32) * 4 + 4];
        assert!(c[0] > 60 && c[0] < 200 && c[2] > 60 && c[2] < 200, "checkerboard blurs towards purple: {c:?}");
        assert_eq!(box_sizes(2.0).len(), 3);
    }

    #[test]
    fn transparent_edges_dont_go_dark() {
        let (w, h) = (20, 1);
        let mut px: Vec<u8> = (0..w).flat_map(|x| if x < 10 { [255, 255, 255, 255] } else { [0, 0, 0, 0] }).collect();
        gaussian(&mut px, w, h, 2.0);
        let edge = &px[11 * 4..11 * 4 + 4];
        assert!(edge[3] > 0 && edge[0] > 240, "white fading out stays white: {edge:?}");
    }

    #[test]
    fn adjustments() {
        let out = apply("threshold", Params::empty().with("level", 128), 16, 16);
        assert!(out.chunks_exact(4).all(|p| p[0] == p[1] && (p[0] == 0 || p[0] == 255)));
        let out = apply("posterize", Params::empty().with("levels", 2), 16, 16);
        assert!(out.chunks_exact(4).all(|p| p[0] == 0 || p[0] == 255));
        let a = apply("add-noise", Params::empty().with("amount", 20.0), 16, 16);
        let b = apply("add-noise", Params::empty().with("amount", 20.0), 16, 16);
        assert_eq!(a, b, "noise is repeatable so previews match the result");
        let m = apply("mosaic", Params::empty().with("cell", 8), 16, 16);
        assert_eq!(&m[0..4], &m[7 * 4..7 * 4 + 4]);
    }
}

