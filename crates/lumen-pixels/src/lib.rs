//! Pixel maths shared by Lumen's plugins. Everything is plain Rust, so it builds for WebAssembly too.

/// A float picture with `c` channels a pixel, row by row.
#[derive(Clone)]
pub struct Buf {
    pub w: usize,
    pub h: usize,
    pub c: usize,
    pub d: Vec<f32>,
}

impl Buf {
    pub fn new(w: usize, h: usize, c: usize) -> Buf {
        Buf { w, h, c, d: vec![0.0; w * h * c] }
    }
    pub fn filled(w: usize, h: usize, c: usize, v: f32) -> Buf {
        Buf { w, h, c, d: vec![v; w * h * c] }
    }
    /// Straight RGBA8 → premultiplied RGBA floats (0..255). Blurring and warping premultiplied pixels avoids
    /// dark fringes at transparent edges.
    pub fn premul(px: &[u8], w: usize, h: usize) -> Buf {
        let mut d = Vec::with_capacity(w * h * 4);
        for q in px.chunks_exact(4) {
            let a = q[3] as f32 / 255.0;
            d.extend_from_slice(&[q[0] as f32 * a, q[1] as f32 * a, q[2] as f32 * a, q[3] as f32]);
        }
        Buf { w, h, c: 4, d }
    }
    /// Premultiplied floats back to straight RGBA8.
    pub fn write_premul(&self, px: &mut [u8]) {
        for (q, s) in px.chunks_exact_mut(4).zip(self.d.chunks_exact(4)) {
            let a = s[3].clamp(0.0, 255.0);
            q[3] = (a + 0.5) as u8;
            if q[3] == 0 {
                q[0] = 0;
                q[1] = 0;
                q[2] = 0;
            } else {
                let k = 255.0 / a;
                for c in 0..3 {
                    q[c] = (s[c] * k + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    /// Straight RGBA8 → straight RGBA floats.
    pub fn straight(px: &[u8], w: usize, h: usize) -> Buf {
        Buf { w, h, c: 4, d: px.iter().map(|&v| v as f32).collect() }
    }
    pub fn write_straight(&self, px: &mut [u8]) {
        for (q, s) in px.iter_mut().zip(&self.d) {
            *q = (s + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    /// One channel of a straight RGBA8 picture, as 0..1 (e.g. the alpha mask).
    pub fn channel(px: &[u8], w: usize, h: usize, ch: usize) -> Buf {
        Buf { w, h, c: 1, d: px.chunks_exact(4).map(|q| q[ch] as f32 / 255.0).collect() }
    }
    /// Luminance (0..255) of an RGBA buffer.
    pub fn luminance(&self) -> Buf {
        Buf { w: self.w, h: self.h, c: 1, d: self.d.chunks_exact(self.c).map(|p| p[0] * 0.299 + p[1] * 0.587 + p[2] * 0.114).collect() }
    }
    #[inline]
    pub fn at(&self, x: usize, y: usize) -> &[f32] {
        let i = (y * self.w + x) * self.c;
        &self.d[i..i + self.c]
    }
    #[inline]
    pub fn at_mut(&mut self, x: usize, y: usize) -> &mut [f32] {
        let i = (y * self.w + x) * self.c;
        &mut self.d[i..i + self.c]
    }
    /// Bilinear sample at a float position, clamped to the edges. Writes `c` values into `out`.
    #[inline]
    pub fn sample(&self, x: f32, y: f32, out: &mut [f32]) {
        let x = if x.is_finite() { x.clamp(0.0, (self.w - 1) as f32) } else { 0.0 };
        let y = if y.is_finite() { y.clamp(0.0, (self.h - 1) as f32) } else { 0.0 };
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let c = self.c;
        let (a, b, cc, d) = ((y0 * self.w + x0) * c, (y0 * self.w + x1) * c, (y1 * self.w + x0) * c, (y1 * self.w + x1) * c);
        for k in 0..c {
            let top = self.d[a + k] + (self.d[b + k] - self.d[a + k]) * fx;
            let bot = self.d[cc + k] + (self.d[d + k] - self.d[cc + k]) * fx;
            out[k] = top + (bot - top) * fy;
        }
    }
    /// A new picture where each pixel is sampled from `f(x, y)` → source position.
    pub fn remap(&self, f: impl Fn(f32, f32) -> (f32, f32)) -> Buf {
        let mut out = Buf::new(self.w, self.h, self.c);
        let c = self.c;
        for y in 0..self.h {
            for x in 0..self.w {
                let (sx, sy) = f(x as f32, y as f32);
                let i = (y * self.w + x) * c;
                self.sample(sx, sy, &mut out.d[i..i + c]);
            }
        }
        out
    }
}

/// Edges for blurs: repeat the edge pixels, or treat outside as zero.
#[derive(Clone, Copy, PartialEq)]
pub enum Edge {
    Clamp,
    Zero,
}

/// Box blur of radius r along one axis (window 2r+1).
pub fn box_axis(b: &mut Buf, r: usize, vertical: bool, edge: Edge) {
    if r == 0 {
        return;
    }
    let (n, lines) = if vertical { (b.h, b.w) } else { (b.w, b.h) };
    let c = b.c;
    let stride = if vertical { b.w * c } else { c };
    let line_step = if vertical { c } else { b.w * c };
    let win = (2 * r + 1) as f32;
    let mut line = vec![0.0f32; n];
    let mut out = vec![0.0f32; n];
    for l in 0..lines {
        for ch in 0..c {
            let base = l * line_step + ch;
            for (i, v) in line.iter_mut().enumerate() {
                *v = b.d[base + i * stride];
            }
            let get = |i: isize| -> f32 {
                if i < 0 {
                    if edge == Edge::Clamp { line[0] } else { 0.0 }
                } else if i as usize >= n {
                    if edge == Edge::Clamp { line[n - 1] } else { 0.0 }
                } else {
                    line[i as usize]
                }
            };
            let mut s: f64 = 0.0;
            for i in -(r as isize)..=(r as isize) {
                s += get(i) as f64;
            }
            for (i, o) in out.iter_mut().enumerate() {
                *o = (s / win as f64) as f32;
                let i = i as isize;
                s += get(i + r as isize + 1) as f64 - get(i - r as isize) as f64;
            }
            for (i, v) in out.iter().enumerate() {
                b.d[base + i * stride] = *v;
            }
        }
    }
}

/// Three box passes each way: close to a Gaussian blur of radius r.
pub fn blur(b: &mut Buf, r: f32, edge: Edge) {
    let r = r.max(0.0).round() as usize;
    if r == 0 {
        return;
    }
    for _ in 0..3 {
        box_axis(b, r, false, edge);
        box_axis(b, r, true, edge);
    }
}

/// Square minimum or maximum filter of radius r (edges repeat).
pub fn min_max(b: &Buf, r: usize, max: bool) -> Buf {
    let pick = |a: f32, v: f32| if max { a.max(v) } else { a.min(v) };
    let mut cur = b.clone();
    for vertical in [false, true] {
        let mut out = cur.clone();
        let c = cur.c;
        for y in 0..cur.h {
            for x in 0..cur.w {
                for ch in 0..c {
                    let mut acc = cur.d[(y * cur.w + x) * c + ch];
                    for k in 1..=r {
                        let (a, bb) = if vertical {
                            (y.saturating_sub(k), (y + k).min(cur.h - 1))
                        } else {
                            (x.saturating_sub(k), (x + k).min(cur.w - 1))
                        };
                        let (i1, i2) = if vertical { ((a * cur.w + x) * c, (bb * cur.w + x) * c) } else { ((y * cur.w + a) * c, (y * cur.w + bb) * c) };
                        acc = pick(pick(acc, cur.d[i1 + ch]), cur.d[i2 + ch]);
                    }
                    out.d[(y * cur.w + x) * c + ch] = acc;
                }
            }
        }
        cur = out;
    }
    cur
}

/// A small, fast, seedable random number generator (xorshift*), the same on every computer.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// 0.0..1.0
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
}

/// "#rrggbb" for a colour.
pub fn hex(c: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// A 256-entry table through (x, y) points (0..255) by monotone cubic interpolation (Fritsch–Carlson).
pub fn monotone_curve(points: &[(f64, f64)]) -> [u8; 256] {
    let mut pts: Vec<(i64, f64)> = points.iter().map(|(x, y)| (x.round().clamp(0.0, 255.0) as i64, y.clamp(0.0, 255.0))).collect();
    pts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup_by_key(|p| p.0);
    let xs: Vec<f64> = pts.iter().map(|p| p.0 as f64).collect();
    let ys: Vec<f64> = pts.iter().map(|p| p.1).collect();
    let n = xs.len();
    if n == 1 {
        return [(ys[0] + 0.5) as u8; 256];
    }
    let d: Vec<f64> = (0..n - 1).map(|k| (ys[k + 1] - ys[k]) / (xs[k + 1] - xs[k]).max(1e-9)).collect();
    let mut m = vec![0.0; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for k in 1..n - 1 {
        m[k] = (d[k - 1] + d[k]) / 2.0;
    }
    for k in 0..n - 1 {
        if d[k] == 0.0 {
            m[k] = 0.0;
            m[k + 1] = 0.0;
        } else {
            let (a, b) = (m[k] / d[k], m[k + 1] / d[k]);
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[k] = t * a * d[k];
                m[k + 1] = t * b * d[k];
            }
        }
    }
    std::array::from_fn(|x| {
        let x = x as f64;
        let y = if x <= xs[0] {
            ys[0]
        } else if x >= xs[n - 1] {
            ys[n - 1]
        } else {
            let k = xs.iter().position(|&v| v > x).unwrap_or(n - 1).saturating_sub(1).min(n - 2);
            let hh = xs[k + 1] - xs[k];
            let t = ((x - xs[k]) / hh.max(1e-9)).clamp(0.0, 1.0);
            let (t2, t3) = (t * t, t * t * t);
            (2.0 * t3 - 3.0 * t2 + 1.0) * ys[k] + (t3 - 2.0 * t2 + t) * hh * m[k] + (-2.0 * t3 + 3.0 * t2) * ys[k + 1] + (t3 - t2) * hh * m[k + 1]
        };
        (y + 0.5).clamp(0.0, 255.0) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_flat_colours_and_spreads_points() {
        let mut b = Buf::filled(9, 9, 1, 0.0);
        b.d[4 * 9 + 4] = 81.0;
        let total: f32 = b.d.iter().sum();
        blur(&mut b, 1.0, Edge::Zero);
        let after: f32 = b.d.iter().sum();
        assert!((total - after).abs() < 0.01);
        assert!(b.d[4 * 9 + 4] < 81.0 && b.d[4 * 9 + 5] > 0.0);
        let mut f = Buf::filled(5, 5, 2, 7.0);
        blur(&mut f, 2.0, Edge::Clamp);
        assert!(f.d.iter().all(|v| (v - 7.0).abs() < 1e-3));
    }

    #[test]
    fn premul_round_trip_and_sampling() {
        let px = vec![200, 100, 50, 128, 10, 20, 30, 255];
        let b = Buf::premul(&px, 2, 1);
        let mut out = vec![0; 8];
        b.write_premul(&mut out);
        for (a, b) in px.iter().zip(&out) {
            assert!((*a as i32 - *b as i32).abs() <= 1);
        }
        let mut s = [0.0; 4];
        b.sample(0.5, 0.0, &mut s);
        assert!((s[3] - 191.5).abs() < 0.01);
    }

    #[test]
    fn min_max_spread() {
        let mut b = Buf::filled(5, 5, 1, 0.0);
        b.d[12] = 1.0;
        let m = min_max(&b, 1, true);
        assert_eq!(m.d.iter().filter(|v| **v == 1.0).count(), 9);
        assert_eq!(min_max(&m, 1, false).d.iter().filter(|v| **v == 1.0).count(), 1);
    }
}
