//! Texture fill for the Watermark Remover: the hole is rebuilt from real patches of the picture around it
//! (multi-scale PatchMatch, as in Wexler et al. / Photoshop's Content-Aware Fill), so stripes, grass, fabric
//! and edges carry on through it instead of being smoothed into a blur.
//!
//! For video, [`Fill::next`] carries the patch matches over from the previous frame (shifted by the camera's
//! movement), which keeps the fill steady from frame to frame instead of shimmering, and is much quicker.
//! Plain Rust, single-threaded: it also runs in the plugin sandbox.

use image::{GrayImage, RgbaImage};

/// Patch radius (7×7 patches).
const R: i32 = 3;

/// A tiny, fast random number generator (xorshift), seeded so results repeat exactly.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u32) -> u32 {
        (self.next() % n.max(1) as u64) as u32
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + self.below((hi - lo + 1) as u32) as i32
    }
}

/// One level of the pyramid.
#[derive(Clone)]
struct Level {
    w: i32,
    h: i32,
    /// RGB, 3 floats a pixel; hole pixels hold the current guess
    px: Vec<f32>,
    hole: Vec<bool>,
    /// patch centres that may be copied from (the whole patch is known and inside)
    ok: Vec<bool>,
    ok_list: Vec<u32>,
    /// patch centres whose patch touches the hole: these get matched
    targets: Vec<u32>,
}

impl Level {
    fn new(w: i32, h: i32, px: Vec<f32>, hole: Vec<bool>) -> Level {
        let n = (w * h) as usize;
        // grow the hole by the patch radius: a centre is a target if its patch touches the hole, and a
        // source if its patch doesn't
        let grown = grow(&hole, w, h, R);
        let mut ok = vec![false; n];
        let mut ok_list = Vec::new();
        let mut targets = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if grown[i] {
                    targets.push(i as u32);
                } else if x >= R && y >= R && x < w - R && y < h - R {
                    ok[i] = true;
                    ok_list.push(i as u32);
                }
            }
        }
        Level { w, h, px, hole, ok, ok_list, targets }
    }

    /// Sum of squared differences between the patch at target `t` and source `s`, stopping early past `cut`.
    #[inline]
    fn dist(&self, t: u32, s: u32, cut: f32) -> f32 {
        let (tx, ty) = ((t as i32) % self.w, (t as i32) / self.w);
        let (sx, sy) = ((s as i32) % self.w, (s as i32) / self.w);
        let mut d = 0.0;
        for dy in -R..=R {
            let (ty2, sy2) = (ty + dy, sy + dy);
            if ty2 < 0 || ty2 >= self.h {
                continue;
            }
            let trow = (ty2 * self.w) as usize;
            let srow = (sy2 * self.w) as usize;
            for dx in -R..=R {
                let tx2 = tx + dx;
                if tx2 < 0 || tx2 >= self.w {
                    continue;
                }
                let a = (trow + tx2 as usize) * 3;
                let b = (srow + (sx + dx) as usize) * 3;
                let (p, q) = (&self.px[a..a + 3], &self.px[b..b + 3]);
                let (e0, e1, e2) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
                d += e0 * e0 + e1 * e1 + e2 * e2;
            }
            if d > cut {
                return d;
            }
        }
        d
    }
}

fn grow(m: &[bool], w: i32, h: i32, r: i32) -> Vec<bool> {
    let mut tmp = vec![false; m.len()];
    for y in 0..h {
        for x in 0..w {
            if m[(y * w + x) as usize] {
                for xx in (x - r).max(0)..=(x + r).min(w - 1) {
                    tmp[(y * w + xx) as usize] = true;
                }
            }
        }
    }
    let mut out = vec![false; m.len()];
    for y in 0..h {
        for x in 0..w {
            if tmp[(y * w + x) as usize] {
                for yy in (y - r).max(0)..=(y + r).min(h - 1) {
                    out[(yy * w + x) as usize] = true;
                }
            }
        }
    }
    out
}

/// Half size: known colours averaged; a coarse pixel is a hole if any of its fine pixels is.
fn shrink(l: &Level) -> Level {
    let (w, h) = ((l.w + 1) / 2, (l.h + 1) / 2);
    let mut px = vec![0f32; (w * h * 3) as usize];
    let mut hole = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let j = (y * w + x) as usize;
            let mut s = [0f32; 3];
            let mut n = 0.0;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (fx, fy) = ((2 * x + dx).min(l.w - 1), (2 * y + dy).min(l.h - 1));
                let i = (fy * l.w + fx) as usize;
                if l.hole[i] {
                    hole[j] = true;
                } else {
                    for c in 0..3 {
                        s[c] += l.px[i * 3 + c];
                    }
                    n += 1.0;
                }
            }
            if n > 0.0 {
                for c in 0..3 {
                    px[j * 3 + c] = s[c] / n;
                }
            }
        }
    }
    Level::new(w, h, px, hole)
}

/// Smooth first guess for the hole (push-pull: colours flow in from all sides).
fn rough_fill(l: &mut Level) {
    let (w, h) = (l.w as usize, l.h as usize);
    let mut lv: Vec<(Vec<f32>, Vec<f32>, usize, usize)> = Vec::new();
    let wt: Vec<f32> = l.hole.iter().map(|&b| if b { 0.0 } else { 1.0 }).collect();
    let c: Vec<f32> = (0..w * h * 3).map(|i| l.px[i] * wt[i / 3]).collect();
    lv.push((c, wt, w, h));
    while {
        let (_, wt, lw, lh) = lv.last().unwrap();
        *lw.min(lh) > 1 && wt.iter().any(|v| *v <= 0.0)
    } {
        let (c, wt, lw, lh) = lv.last().unwrap();
        let (nw, nh) = (lw.div_ceil(2), lh.div_ceil(2));
        let mut nc = vec![0f32; nw * nh * 3];
        let mut nwt = vec![0f32; nw * nh];
        for y in 0..*lh {
            for x in 0..*lw {
                let (i, j) = (y * lw + x, (y / 2) * nw + x / 2);
                for k in 0..3 {
                    nc[j * 3 + k] += c[i * 3 + k];
                }
                nwt[j] += wt[i];
            }
        }
        lv.push((nc, nwt, nw, nh));
    }
    let (c, wt, mut pw, mut ph) = lv.last().cloned().unwrap();
    let mut est: Vec<f32> = (0..c.len()).map(|i| if wt[i / 3] > 0.0 { c[i] / wt[i / 3] } else { 127.0 }).collect();
    for (c, wt, lw, lh) in lv.iter().rev().skip(1) {
        let mut next = vec![0f32; lw * lh * 3];
        for y in 0..*lh {
            for x in 0..*lw {
                let i = y * lw + x;
                // bilinear from the coarser level (smooth, no blocks)
                let fx = ((x as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (pw - 1) as f32);
                let fy = ((y as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (ph - 1) as f32);
                let (x0, y0) = (fx as usize, fy as usize);
                let (x1, y1) = ((x0 + 1).min(pw - 1), (y0 + 1).min(ph - 1));
                let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
                for k in 0..3 {
                    let g = |xx: usize, yy: usize| est[(yy * pw + xx) * 3 + k];
                    let up = (g(x0, y0) * (1.0 - ax) + g(x1, y0) * ax) * (1.0 - ay) + (g(x0, y1) * (1.0 - ax) + g(x1, y1) * ax) * ay;
                    let own = if wt[i] > 0.0 { c[i * 3 + k] / wt[i] } else { up };
                    let a = wt[i].min(1.0);
                    next[i * 3 + k] = own * a + up * (1.0 - a);
                }
            }
        }
        est = next;
        pw = *lw;
        ph = *lh;
    }
    for i in 0..w * h {
        if l.hole[i] {
            for k in 0..3 {
                l.px[i * 3 + k] = est[i * 3 + k];
            }
        }
    }
}

/// First guess at the coarsest level, peeled in from the edge: each pixel on the hole's edge gets the centre
/// of the patch that best matches its known neighbours, then the next ring in, and so on. Starting from real
/// texture (rather than a smooth guess) keeps the search from settling on flat patches.
fn onion_peel(l: &mut Level, rng: &mut Rng) {
    let (w, h) = (l.w, l.h);
    let mut known: Vec<bool> = l.hole.iter().map(|b| !b).collect();
    // candidate sources (all of them if few, otherwise a spread-out sample)
    let cands: Vec<u32> = if l.ok_list.len() <= 6000 { l.ok_list.clone() } else {
        (0..6000).map(|_| l.ok_list[rng.below(l.ok_list.len() as u32) as usize]).collect()
    };
    loop {
        let edge: Vec<i32> = (0..w * h).filter(|&i| {
            if known[i as usize] {
                return false;
            }
            let (x, y) = (i % w, i / w);
            [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)].iter().any(|&(a, b)| a >= 0 && b >= 0 && a < w && b < h && known[(b * w + a) as usize])
        }).collect();
        if edge.is_empty() {
            break;
        }
        let mut set = Vec::with_capacity(edge.len());
        for &t in &edge {
            let (tx, ty) = (t % w, t / w);
            let mut best = (f32::MAX, cands[0]);
            for &s in &cands {
                let (sx, sy) = (s as i32 % w, s as i32 / w);
                let (mut d, mut n) = (0f32, 0u32);
                for dy in -R..=R {
                    let y = ty + dy;
                    if y < 0 || y >= h {
                        continue;
                    }
                    for dx in -R..=R {
                        let x = tx + dx;
                        if x < 0 || x >= w || !known[(y * w + x) as usize] {
                            continue;
                        }
                        let (a, b) = (((y * w + x) * 3) as usize, (((sy + dy) * w + sx + dx) * 3) as usize);
                        for c in 0..3 {
                            let e = l.px[a + c] - l.px[b + c];
                            d += e * e;
                        }
                        n += 1;
                    }
                }
                let d = if n > 0 { d / n as f32 } else { f32::MAX };
                if d < best.0 {
                    best = (d, s);
                }
            }
            set.push((t, best.1));
        }
        for (t, s) in set {
            let (t, s) = (t as usize, s as usize);
            for c in 0..3 {
                l.px[t * 3 + c] = l.px[s * 3 + c];
            }
            known[t] = true;
        }
    }
}

/// Matches for one level: for each target (index into `targets`), the source centre and its distance.
struct Nnf {
    src: Vec<u32>,
    d: Vec<f32>,
}

fn random_ok(l: &Level, rng: &mut Rng) -> u32 {
    l.ok_list[rng.below(l.ok_list.len() as u32) as usize]
}

/// PatchMatch: improve every target's match by trying its neighbours' matches and random nearby ones.
fn search(l: &Level, nnf: &mut Nnf, iters: usize, rng: &mut Rng) {
    // where each pixel sits in `targets` (for the neighbour lookups)
    let mut slot = vec![u32::MAX; (l.w * l.h) as usize];
    for (k, &t) in l.targets.iter().enumerate() {
        slot[t as usize] = k as u32;
    }
    for k in 0..l.targets.len() {
        nnf.d[k] = l.dist(l.targets[k], nnf.src[k], f32::MAX);
    }
    let w = l.w;
    let span = l.w.max(l.h);
    for it in 0..iters {
        let fwd = it % 2 == 0;
        let step: i32 = if fwd { 1 } else { -1 };
        let order: Box<dyn Iterator<Item = usize>> = if fwd { Box::new(0..l.targets.len()) } else { Box::new((0..l.targets.len()).rev()) };
        for k in order {
            let t = l.targets[k] as i32;
            let (tx, ty) = (t % w, t / w);
            let mut best = nnf.src[k];
            let mut bd = nnf.d[k];
            // propagation: the left/up (or right/down) neighbour's match, moved by one
            for (nx, ny) in [(tx - step, ty), (tx, ty - step)] {
                if nx < 0 || ny < 0 || nx >= w || ny >= l.h {
                    continue;
                }
                let ns = slot[(ny * w + nx) as usize];
                if ns == u32::MAX {
                    continue;
                }
                let s = nnf.src[ns as usize] as i32;
                let (sx, sy) = (s % w + (tx - nx), s / w + (ty - ny));
                if sx < 0 || sy < 0 || sx >= w || sy >= l.h {
                    continue;
                }
                let c = (sy * w + sx) as u32;
                if c != best && l.ok[c as usize] {
                    let d = l.dist(t as u32, c, bd);
                    if d < bd {
                        bd = d;
                        best = c;
                    }
                }
            }
            // random search around the best match, narrowing each time
            let (bx, by) = ((best as i32) % w, (best as i32) / w);
            let mut rad = span;
            while rad >= 1 {
                let sx = (bx + rng.range(-rad, rad)).clamp(0, w - 1);
                let sy = (by + rng.range(-rad, rad)).clamp(0, l.h - 1);
                let c = (sy * w + sx) as u32;
                if l.ok[c as usize] {
                    let d = l.dist(t as u32, c, bd);
                    if d < bd {
                        bd = d;
                        best = c;
                    }
                }
                rad /= 2;
            }
            nnf.src[k] = best;
            nnf.d[k] = bd;
        }
    }
}

/// Rebuild the hole from the matched patches: each hole pixel is the weighted average of what every patch
/// covering it says it should be (good matches count more).
fn vote(l: &mut Level, nnf: &Nnf) {
    let n = (l.w * l.h) as usize;
    let mut acc = vec![0f32; n * 3];
    let mut wsum = vec![0f32; n];
    // weight from how good each match is, scaled by a typical match distance
    let mut ds: Vec<f32> = nnf.d.clone();
    let n_d = ds.len();
    let sigma = if n_d == 0 { 1.0 } else { *ds.select_nth_unstable_by((n_d * 3 / 4).min(n_d - 1), |a, b| a.total_cmp(b)).1 }.max(1.0);
    for (k, &t) in l.targets.iter().enumerate() {
        let wgt = (-nnf.d[k] / (2.0 * sigma)).exp().max(1e-4);
        let (t, s) = (t as i32, nnf.src[k] as i32);
        let (tx, ty, sx, sy) = (t % l.w, t / l.w, s % l.w, s / l.w);
        for dy in -R..=R {
            let y = ty + dy;
            if y < 0 || y >= l.h {
                continue;
            }
            for dx in -R..=R {
                let x = tx + dx;
                if x < 0 || x >= l.w {
                    continue;
                }
                let i = (y * l.w + x) as usize;
                if !l.hole[i] {
                    continue;
                }
                let j = ((sy + dy) * l.w + sx + dx) as usize;
                for c in 0..3 {
                    acc[i * 3 + c] += l.px[j * 3 + c] * wgt;
                }
                wsum[i] += wgt;
            }
        }
    }
    for i in 0..n {
        if l.hole[i] && wsum[i] > 0.0 {
            for c in 0..3 {
                l.px[i * 3 + c] = acc[i * 3 + c] / wsum[i];
            }
        }
    }
}

/// Sharp rebuild for the final picture: each hole pixel is copied from the centre of its own best match
/// (averaging many patches, as [`vote`] does, is steadier while searching but softens texture).
fn copy_centres(l: &mut Level, nnf: &Nnf) {
    let old = l.px.clone();
    for (k, &t) in l.targets.iter().enumerate() {
        let t = t as usize;
        if l.hole[t] {
            let s = nnf.src[k] as usize;
            l.px[t * 3..t * 3 + 3].copy_from_slice(&old[s * 3..s * 3 + 3]);
        }
    }
}

/// Seamless blend: patches copied from elsewhere can be a shade lighter or darker than the area they land in,
/// which shows as a faint outline. What the patches say the pixels just outside the hole should be is compared
/// with what they really are, and that difference is spread smoothly across the hole (a membrane, as in
/// Poisson blending).
fn seam_fix(l: &mut Level, nnf: &Nnf) {
    let n = (l.w * l.h) as usize;
    let near = grow(&l.hole, l.w, l.h, 2);
    let mut acc = vec![0f32; n * 3];
    let mut wsum = vec![0f32; n];
    for (k, &t) in l.targets.iter().enumerate() {
        let (t, s) = (t as i32, nnf.src[k] as i32);
        let (tx, ty, sx, sy) = (t % l.w, t / l.w, s % l.w, s / l.w);
        for dy in -R..=R {
            let y = ty + dy;
            if y < 0 || y >= l.h {
                continue;
            }
            for dx in -R..=R {
                let x = tx + dx;
                if x < 0 || x >= l.w {
                    continue;
                }
                let i = (y * l.w + x) as usize;
                if l.hole[i] || !near[i] {
                    continue;
                }
                let j = ((sy + dy) * l.w + sx + dx) as usize;
                for c in 0..3 {
                    acc[i * 3 + c] += l.px[j * 3 + c];
                }
                wsum[i] += 1.0;
            }
        }
    }
    // the difference, known on the ring, spread over everything else
    let mut diff = Level { w: l.w, h: l.h, px: vec![0.0; n * 3], hole: vec![true; n], ok: Vec::new(), ok_list: Vec::new(), targets: Vec::new() };
    let mut any = false;
    for i in 0..n {
        if wsum[i] > 0.0 {
            diff.hole[i] = false;
            any = true;
            for c in 0..3 {
                diff.px[i * 3 + c] = l.px[i * 3 + c] - acc[i * 3 + c] / wsum[i];
            }
        }
    }
    if !any {
        return;
    }
    rough_fill(&mut diff);
    for i in 0..n {
        if l.hole[i] {
            for c in 0..3 {
                l.px[i * 3 + c] += diff.px[i * 3 + c].clamp(-80.0, 80.0);
            }
        }
    }
}

/// The working area around the hole: the hole's box plus room for source patches.
fn crop_box(mask: &GrayImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = mask.dimensions();
    let (x0, y0, x1, y1) = crate::ai::mask_bounds(mask)?;
    let (bw, bh) = (x1 - x0, y1 - y0);
    let m = ((bw.min(bh) as f32 * 1.6).max(bw.max(bh) as f32 * 0.25)).clamp(40.0, 220.0) as u32;
    Some((x0.saturating_sub(m), y0.saturating_sub(m), (x1 + m).min(w), (y1 + m).min(h)))
}

/// The state carried from one video frame to the next.
#[derive(Clone)]
pub struct Fill {
    crop: (u32, u32, u32, u32),
    /// for each finest-level target, its source centre (in crop coordinates)
    src: Vec<u32>,
    targets: Vec<u32>,
    w: i32,
}

fn level_from(img: &RgbaImage, mask: &GrayImage, crop: (u32, u32, u32, u32)) -> Level {
    let (x0, y0, x1, y1) = crop;
    let (w, h) = ((x1 - x0) as i32, (y1 - y0) as i32);
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    let mut hole = Vec::with_capacity((w * h) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.get_pixel(x, y);
            px.extend_from_slice(&[p[0] as f32, p[1] as f32, p[2] as f32]);
            hole.push(mask.get_pixel(x, y)[0] > 127);
        }
    }
    Level::new(w, h, px, hole)
}

fn write_back(img: &RgbaImage, l: &Level, crop: (u32, u32, u32, u32)) -> RgbaImage {
    let mut out = img.clone();
    let (x0, y0, ..) = crop;
    for (i, &is_hole) in l.hole.iter().enumerate() {
        if is_hole {
            let (x, y) = (x0 + (i as i32 % l.w) as u32, y0 + (i as i32 / l.w) as u32);
            let p = out.get_pixel_mut(x, y);
            for c in 0..3 {
                p[c] = l.px[i * 3 + c].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

impl Fill {
    /// Fill `mask` (255 = remove) in `img` from scratch. Returns the picture and the state for the next frame.
    pub fn new(img: &RgbaImage, mask: &GrayImage) -> (RgbaImage, Option<Fill>) {
        let Some(crop) = crop_box(mask) else { return (img.clone(), None) };
        let fine = level_from(img, mask, crop);
        if fine.ok_list.is_empty() || fine.targets.is_empty() {
            return (crate::ai::fill_fast(img, mask), None);
        }
        // levels: shrink until the hole is only a few pixels thick
        let (bx0, by0, bx1, by1) = crate::ai::mask_bounds(mask).unwrap();
        let thick = (bx1 - bx0).min(by1 - by0).max(1) as f32;
        let mut pyr = vec![fine];
        let mut thick_now = thick;
        while thick_now > (2 * R) as f32 + 2.0 {
            let next = shrink(pyr.last().unwrap());
            if next.w < 4 * (2 * R + 1) || next.h < 4 * (2 * R + 1) || next.ok_list.len() < 64 {
                break;
            }
            pyr.push(next);
            thick_now /= 2.0;
        }
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let top = pyr.len() - 1;
        onion_peel(&mut pyr[top], &mut rng);
        let mut nnf = {
            let l = &pyr[top];
            Nnf { src: (0..l.targets.len()).map(|_| random_ok(l, &mut rng)).collect(), d: vec![0.0; l.targets.len()] }
        };
        for lvl in (0..=top).rev() {
            if lvl != top {
                // carry the matches down a level, then rebuild the finer hole from them
                let (coarse, fine) = (&pyr[lvl + 1], &pyr[lvl]);
                let mut cslot = vec![u32::MAX; (coarse.w * coarse.h) as usize];
                for (k, &t) in coarse.targets.iter().enumerate() {
                    cslot[t as usize] = k as u32;
                }
                let mut src = Vec::with_capacity(fine.targets.len());
                for &t in &fine.targets {
                    let (tx, ty) = (t as i32 % fine.w, t as i32 / fine.w);
                    let (cx, cy) = ((tx / 2).min(coarse.w - 1), (ty / 2).min(coarse.h - 1));
                    let k = cslot[(cy * coarse.w + cx) as usize];
                    let c = if k != u32::MAX {
                        let s = nnf.src[k as usize] as i32;
                        let (sx, sy) = (2 * (s % coarse.w) + tx % 2, 2 * (s / coarse.w) + ty % 2);
                        if sx < fine.w && sy < fine.h && fine.ok[(sy * fine.w + sx) as usize] { Some((sy * fine.w + sx) as u32) } else { None }
                    } else {
                        // a target here that wasn't one above (near the edge of the hole): match where it is
                        let s = (cy * 2 * fine.w + cx * 2).min(fine.w * fine.h - 1);
                        fine.ok[s as usize].then_some(s as u32)
                    };
                    src.push(c.unwrap_or_else(|| random_ok(fine, &mut rng)));
                }
                nnf = Nnf { d: vec![0.0; src.len()], src };
                let l = &mut pyr[lvl];
                vote(l, &nnf);
            }
            // a few rounds of match-then-rebuild; more at the coarse levels, where it's cheap
            let rounds = if lvl == 0 { 2 } else if lvl == top { 6 } else { 3 };
            for _ in 0..rounds {
                search(&pyr[lvl], &mut nnf, if lvl == 0 { 2 } else { 4 }, &mut rng);
                vote(&mut pyr[lvl], &nnf);
            }
        }
        let mut fin = pyr[0].clone();
        copy_centres(&mut fin, &nnf);
        seam_fix(&mut fin, &nnf);
        let out = write_back(img, &fin, crop);
        let state = Fill { crop, src: nnf.src, targets: pyr[0].targets.clone(), w: pyr[0].w };
        (out, Some(state))
    }

    /// The next video frame: starts from the last frame's matches, moved by the camera's movement `shift`
    /// (pixels the scene moved by since the last frame), then refines them. Steady and quick.
    pub fn next(&self, img: &RgbaImage, mask: &GrayImage, shift: (i32, i32)) -> (RgbaImage, Fill) {
        let mut l = level_from(img, mask, self.crop);
        if l.targets != self.targets || l.ok_list.is_empty() {
            let (o, s) = Fill::new(img, mask);
            return (o, s.unwrap_or_else(|| self.clone()));
        }
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let w = self.w;
        let mut slot = vec![u32::MAX; (l.w * l.h) as usize];
        for (k, &t) in l.targets.iter().enumerate() {
            slot[t as usize] = k as u32;
        }
        let (dx, dy) = shift;
        let src: Vec<u32> = l.targets.iter().enumerate().map(|(k, &t)| {
            // the content now at t was at t - shift last frame; its match has moved by shift too
            let (tx, ty) = (t as i32 % w, t as i32 / w);
            let (px, py) = (tx - dx, ty - dy);
            let from = if px >= 0 && py >= 0 && px < w && py < l.h { slot[(py * w + px) as usize] } else { u32::MAX };
            let s = self.src[if from != u32::MAX { from as usize } else { k }] as i32;
            let (sx, sy) = (s % w + dx, s / w + dy);
            if sx >= 0 && sy >= 0 && sx < w && sy < l.h && l.ok[(sy * w + sx) as usize] { (sy * w + sx) as u32 } else { self.src[k] }
        }).collect();
        let mut nnf = Nnf { d: vec![0.0; src.len()], src };
        rough_fill(&mut l);
        vote(&mut l, &nnf);
        search(&l, &mut nnf, 2, &mut rng);
        vote(&mut l, &nnf);
        copy_centres(&mut l, &nnf);
        seam_fix(&mut l, &nnf);
        let out = write_back(img, &l, self.crop);
        (out, Fill { crop: self.crop, src: nnf.src, targets: self.targets.clone(), w })
    }
}

/// Grey copy of the area around the hole (scale 1/`f`), with where the hole is.
struct Gray {
    g: Vec<f32>,
    hole: Vec<bool>,
    w: i32,
    h: i32,
}

fn gray(img: &RgbaImage, mask: &GrayImage, crop: (u32, u32, u32, u32), f: u32) -> Gray {
    let (x0, y0, x1, y1) = crop;
    let (w, h) = (x1 - x0, y1 - y0);
    let (gw, gh) = ((w / f).max(1), (h / f).max(1));
    let mut g = vec![0f32; (gw * gh) as usize];
    let mut hole = vec![false; (gw * gh) as usize];
    for y in 0..(gh * f).min(h) {
        for x in 0..(gw * f).min(w) {
            let p = img.get_pixel(x0 + x, y0 + y);
            let i = ((y / f) * gw + x / f) as usize;
            g[i] += (p[0] as f32 * 0.3 + p[1] as f32 * 0.59 + p[2] as f32 * 0.11) / (f * f) as f32;
            if mask.get_pixel(x0 + x, y0 + y)[0] > 127 {
                hole[i] = true;
            }
        }
    }
    Gray { g, hole: grow(&hole, gw as i32, gh as i32, 2), w: gw as i32, h: gh as i32 }
}

/// Mean absolute difference when `b` is `a` moved by (dx, dy), over pixels known in both.
fn align_cost(a: &Gray, b: &Gray, dx: i32, dy: i32, step: i32) -> f32 {
    let (mut s, mut n) = (0f32, 0u32);
    let mut y = 0;
    while y < b.h {
        let py = y - dy;
        if py >= 0 && py < a.h {
            let mut x = 0;
            while x < b.w {
                let px = x - dx;
                if px >= 0 && px < a.w {
                    let (i, j) = ((y * b.w + x) as usize, (py * a.w + px) as usize);
                    if !b.hole[i] && !a.hole[j] {
                        s += (b.g[i] - a.g[j]).abs();
                        n += 1;
                    }
                }
                x += step;
            }
        }
        y += step;
    }
    if n < (b.w * b.h / (8 * step * step)).max(32) as u32 { f32::MAX } else { s / n as f32 }
}

/// Where the area around the hole in `a` is found in `b`: the scene moved by the returned (dx, dy) (to a
/// fraction of a pixel), and how well it lines up (mean grey difference, 0-255; lower is better).
/// `guess` is where to look; `wide` also searches up to 64 pixels around it.
pub fn align(a: &RgbaImage, b: &RgbaImage, mask: &GrayImage, guess: (i32, i32), wide: bool) -> Option<((f32, f32), f32)> {
    let crop = crop_box(mask)?;
    let mut c = guess;
    if wide {
        let (qa, qb) = (gray(a, mask, crop, 4), gray(b, mask, crop, 4));
        let (gx, gy) = (guess.0 / 4, guess.1 / 4);
        let mut best = (gx, gy);
        let mut bc = align_cost(&qa, &qb, gx, gy, 1);
        let lim = (qa.w.min(qa.h) / 3).clamp(2, 16);
        for dy in -lim..=lim {
            for dx in -lim..=lim {
                let cc = align_cost(&qa, &qb, gx + dx, gy + dy, 1);
                if cc < bc - 0.05 {
                    bc = cc;
                    best = (gx + dx, gy + dy);
                }
            }
        }
        c = (best.0 * 4, best.1 * 4);
    }
    let (fa, fb) = (gray(a, mask, crop, 1), gray(b, mask, crop, 1));
    let r = if wide { 3 } else { 4 };
    let mut costs = vec![f32::MAX; ((2 * r + 1) * (2 * r + 1)) as usize];
    let mut best = (0, 0);
    let mut bc = f32::MAX;
    for dy in -r..=r {
        for dx in -r..=r {
            let cc = align_cost(&fa, &fb, c.0 + dx, c.1 + dy, 2);
            costs[((dy + r) * (2 * r + 1) + dx + r) as usize] = cc;
            if cc < bc {
                bc = cc;
                best = (dx, dy);
            }
        }
    }
    if bc == f32::MAX {
        return None;
    }
    // a fraction of a pixel: fit a parabola through the best cost and its neighbours
    let at = |dx: i32, dy: i32| -> Option<f32> {
        (dx.abs() <= r && dy.abs() <= r).then(|| costs[((dy + r) * (2 * r + 1) + dx + r) as usize]).filter(|v| *v < f32::MAX)
    };
    let sub = |m: Option<f32>, z: f32, p: Option<f32>| -> f32 {
        match (m, p) {
            (Some(m), Some(p)) => {
                let den = m - 2.0 * z + p;
                if den > 1e-6 { (0.5 * (m - p) / den).clamp(-0.5, 0.5) } else { 0.0 }
            }
            _ => 0.0,
        }
    };
    let (bx, by) = best;
    let fx = sub(at(bx - 1, by), bc, at(bx + 1, by));
    let fy = sub(at(bx, by - 1), bc, at(bx, by + 1));
    Some((((c.0 + bx) as f32 + fx, (c.1 + by) as f32 + fy), bc))
}

/// How far the scene around the hole moved between two frames (whole pixels; (0, 0) unless clearly moving).
pub fn motion(prev: &RgbaImage, cur: &RgbaImage, mask: &GrayImage) -> (i32, i32) {
    let Some(((dx, dy), c)) = align(prev, cur, mask, (0, 0), true) else { return (0, 0) };
    let Some(crop) = crop_box(mask) else { return (0, 0) };
    let still = align_cost(&gray(prev, mask, crop, 1), &gray(cur, mask, crop, 1), 0, 0, 2);
    let d = (dx.round() as i32, dy.round() as i32);
    if d != (0, 0) && c > still * 0.85 { (0, 0) } else { d }
}

/// Copy the hidden background in from another frame of the video: `src`'s scene is `target`'s moved by `shift`
/// (from [`align`]). Hole pixels of `todo` (255 = still to fill) whose spot in `src` is visible there (not
/// under `mask`, inside the picture) are taken from `src` and cleared in `todo`. Returns how many.
pub fn borrow(target: &mut RgbaImage, todo: &mut GrayImage, src: &RgbaImage, mask: &GrayImage, shift: (f32, f32)) -> usize {
    let (w, h) = target.dimensions();
    let Some((x0, y0, x1, y1)) = crate::ai::mask_bounds(todo) else { return 0 };
    let mut n = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            if todo.get_pixel(x, y)[0] <= 127 {
                continue;
            }
            let (sx, sy) = (x as f32 + shift.0, y as f32 + shift.1);
            if sx < 0.0 || sy < 0.0 || sx > (w - 2) as f32 || sy > (h - 2) as f32 {
                continue;
            }
            let (ix, iy) = (sx as u32, sy as u32);
            // every pixel the sample touches must be clear of the watermark there
            if [(ix, iy), (ix + 1, iy), (ix, iy + 1), (ix + 1, iy + 1)].iter().any(|&(a, b)| mask.get_pixel(a, b)[0] > 0) {
                continue;
            }
            let (ax, ay) = (sx - ix as f32, sy - iy as f32);
            let (p00, p10, p01, p11) = (src.get_pixel(ix, iy), src.get_pixel(ix + 1, iy), src.get_pixel(ix, iy + 1), src.get_pixel(ix + 1, iy + 1));
            let t = target.get_pixel_mut(x, y);
            for c in 0..3 {
                let v = (p00[c] as f32 * (1.0 - ax) + p10[c] as f32 * ax) * (1.0 - ay) + (p01[c] as f32 * (1.0 - ax) + p11[c] as f32 * ax) * ay;
                t[c] = v.round().clamp(0.0, 255.0) as u8;
            }
            todo.put_pixel(x, y, image::Luma([0]));
            n += 1;
        }
    }
    n
}

/// Fill a single picture's hole with real texture (for pictures; videos use [`Fill`]).
pub fn texture_fill(img: &RgbaImage, mask: &GrayImage) -> RgbaImage {
    Fill::new(img, mask).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stripes_carry_on_through_the_hole() {
        // diagonal stripes with a white box over them
        let img = RgbaImage::from_fn(160, 120, |x, y| {
            let on = ((x + y) / 8) % 2 == 0;
            if (60..100).contains(&x) && (50..70).contains(&y) { image::Rgba([255, 255, 255, 255]) }
            else if on { image::Rgba([200, 40, 40, 255]) } else { image::Rgba([30, 30, 160, 255]) }
        });
        let mask = GrayImage::from_fn(160, 120, |x, y| image::Luma([if (58..102).contains(&x) && (48..72).contains(&y) { 255 } else { 0 }]));
        let out = texture_fill(&img, &mask);
        // inside the hole the pixels should be stripe colours again (not a grey-purple blur)
        let mut wrong = 0;
        for y in 50..70 {
            for x in 60..100 {
                let p = out.get_pixel(x, y);
                let on = ((x + y) / 8) % 2 == 0;
                let want = if on { [200, 40, 40] } else { [30, 30, 160] };
                if (0..3).any(|c| (p[c] as i32 - want[c]).abs() > 60) {
                    wrong += 1;
                }
            }
        }
        assert!(wrong < 800 / 6, "{wrong} of 800 pixels don't continue the stripes");
    }

    /// Manual check: LUMEN_IP_IN, LUMEN_IP_MASK, LUMEN_IP_OUT (pictures).
    #[test]
    #[ignore]
    fn manual_picture() {
        let (Ok(i), Ok(m), Ok(o)) = (std::env::var("LUMEN_IP_IN"), std::env::var("LUMEN_IP_MASK"), std::env::var("LUMEN_IP_OUT")) else { return };
        let img = image::open(i).unwrap().to_rgba8();
        let mask = crate::ai::morph(&image::open(m).unwrap().to_luma8(), 3, true);
        let t = std::time::Instant::now();
        let out = texture_fill(&img, &mask);
        eprintln!("{:.2}s", t.elapsed().as_secs_f32());
        out.save(o).unwrap();
    }
}
