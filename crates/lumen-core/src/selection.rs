//! Selections: an 8-bit mask the size of the canvas (255 = selected), shared with Arc so history is cheap.

use std::sync::Arc;

use crate::geom::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectOp {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
}

impl Mask {
    pub fn new(w: i32, h: i32) -> Self {
        Mask { w, h, data: vec![0; (w * h) as usize] }
    }

    pub fn full(w: i32, h: i32) -> Self {
        Mask { w, h, data: vec![255; (w * h) as usize] }
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            0
        } else {
            self.data[(y * self.w + x) as usize]
        }
    }

    pub fn rect(w: i32, h: i32, r: Rect) -> Self {
        let mut m = Mask::new(w, h);
        let r = r.intersect(&Rect::new(0, 0, w, h));
        for y in r.y..r.bottom() {
            let row = (y * w) as usize;
            m.data[row + r.x as usize..row + r.right() as usize].fill(255);
        }
        m
    }

    /// Anti-aliased polygon / ellipse via tiny-skia.
    pub fn path(w: i32, h: i32, build: impl FnOnce(&mut tiny_skia::PathBuilder), antialias: bool) -> Self {
        let mut pb = tiny_skia::PathBuilder::new();
        build(&mut pb);
        let mut m = Mask::new(w, h);
        if let (Some(path), Some(mut pm)) = (pb.finish(), tiny_skia::Pixmap::new(w as u32, h as u32)) {
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(0, 0, 0, 255);
            paint.anti_alias = antialias;
            pm.fill_path(&path, &paint, tiny_skia::FillRule::EvenOdd, tiny_skia::Transform::identity(), None);
            for (d, p) in m.data.iter_mut().zip(pm.data().chunks_exact(4)) {
                *d = p[3];
            }
        }
        m
    }

    pub fn ellipse(w: i32, h: i32, r: Rect) -> Self {
        Mask::path(w, h, |pb| {
            if let Some(rr) = tiny_skia::Rect::from_xywh(r.x as f32, r.y as f32, r.w.max(1) as f32, r.h.max(1) as f32) {
                pb.push_oval(rr);
            }
        }, true)
    }

    pub fn polygon(w: i32, h: i32, pts: &[(f32, f32)]) -> Self {
        Mask::path(w, h, |pb| {
            if let Some(&(x, y)) = pts.first() {
                pb.move_to(x, y);
                for &(x, y) in &pts[1..] {
                    pb.line_to(x, y);
                }
                pb.close();
            }
        }, true)
    }

    /// Combine `shape` into `current` (None = nothing selected).
    pub fn combine(current: Option<&Mask>, shape: Mask, op: SelectOp) -> Option<Mask> {
        let out = match (op, current) {
            (SelectOp::Replace, _) | (SelectOp::Add, None) => shape,
            (SelectOp::Subtract, None) | (SelectOp::Intersect, None) => return None,
            (SelectOp::Add, Some(c)) => zip(c, &shape, |a, b| a.max(b)),
            (SelectOp::Subtract, Some(c)) => zip(c, &shape, |a, b| a.min(255 - b)),
            (SelectOp::Intersect, Some(c)) => zip(c, &shape, |a, b| a.min(b)),
        };
        if out.data.iter().all(|&v| v == 0) { None } else { Some(out) }
    }

    pub fn inverted(&self) -> Mask {
        Mask { w: self.w, h: self.h, data: self.data.iter().map(|v| 255 - v).collect() }
    }

    pub fn bounds(&self) -> Option<Rect> {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, -1, -1);
        for y in 0..self.h {
            let row = &self.data[(y * self.w) as usize..((y + 1) * self.w) as usize];
            if let Some(a) = row.iter().position(|&v| v != 0) {
                let b = row.iter().rposition(|&v| v != 0).unwrap();
                x0 = x0.min(a as i32);
                x1 = x1.max(b as i32);
                y0 = y0.min(y);
                y1 = y;
            }
        }
        if x1 < 0 { None } else { Some(Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1)) }
    }

    /// Edges between selected and unselected pixels, as horizontal and vertical unit-length runs merged into
    /// longer segments: ((x0, y0), (x1, y1)). Used to draw marching ants; computed once per selection.
    pub fn outline(&self) -> Vec<((i32, i32), (i32, i32))> {
        let Some(b) = self.bounds() else { return Vec::new() };
        let (w, h) = (self.w as usize, self.h as usize);
        // only the selection's bounding box (plus its border) can have edges
        let (x0, x1) = (b.x as usize, (b.right() as usize).min(w));
        let (y0, y1) = (b.y as usize, (b.bottom() as usize).min(h));
        let sel = |x: usize, y: usize| self.data[y * w + x] >= 128;
        let mut segs = Vec::new();
        // horizontal edges: between row y-1 and y
        for y in y0..=y1 {
            let mut start: Option<usize> = None;
            for x in x0..=x1 {
                let edge = x < x1 && {
                    let above = y > 0 && sel(x, y - 1);
                    let below = y < h && sel(x, y);
                    above != below
                };
                match (edge, start) {
                    (true, None) => start = Some(x),
                    (false, Some(s)) => {
                        segs.push(((s as i32, y as i32), (x as i32, y as i32)));
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        for x in x0..=x1 {
            let mut start: Option<usize> = None;
            for y in y0..=y1 {
                let edge = y < y1 && {
                    let left = x > 0 && sel(x - 1, y);
                    let right = x < w && sel(x, y);
                    left != right
                };
                match (edge, start) {
                    (true, None) => start = Some(y),
                    (false, Some(s)) => {
                        segs.push(((x as i32, s as i32), (x as i32, y as i32)));
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        segs
    }

    /// Soften the edge by a box blur of radius r (twice, close to Gaussian).
    pub fn feathered(&self, r: i32) -> Mask {
        if r < 1 {
            return self.clone();
        }
        let mut out = self.clone();
        for _ in 0..2 {
            out = box_blur_mask(&out, r);
        }
        out
    }

    /// Grow (n > 0) or shrink (n < 0) by |n| pixels (square).
    pub fn grown(&self, n: i32) -> Mask {
        if n == 0 {
            return self.clone();
        }
        // shrinking = growing the unselected part
        let src = if n > 0 { self.clone() } else { self.inverted() };
        let b = box_max(&src, n.abs());
        if n < 0 { b.inverted() } else { b }
    }
}

pub type SharedMask = Arc<Mask>;

fn zip(a: &Mask, b: &Mask, f: impl Fn(u8, u8) -> u8) -> Mask {
    Mask { w: a.w, h: a.h, data: a.data.iter().zip(&b.data).map(|(&x, &y)| f(x, y)).collect() }
}

fn box_blur_mask(m: &Mask, r: i32) -> Mask {
    let (w, h) = (m.w as usize, m.h as usize);
    let r = r as usize;
    let mut tmp = vec![0u32; w * h];
    let mut out = Mask::new(m.w, m.h);
    let n = (2 * r + 1) as u32;
    for y in 0..h {
        let row = &m.data[y * w..(y + 1) * w];
        let mut acc: u32 = 0;
        // window -r..=r with the edges repeated (also right when r is wider than the row)
        for i in -(r as isize)..=(r as isize) {
            acc += row[i.clamp(0, w as isize - 1) as usize] as u32;
        }
        for x in 0..w {
            tmp[y * w + x] = acc;
            let add = row[(x + r + 1).min(w - 1)] as u32;
            let sub = row[x.saturating_sub(r)] as u32;
            acc = acc + add - sub;
        }
    }
    for x in 0..w {
        let mut acc: u32 = 0;
        for i in -(r as isize)..=(r as isize) {
            acc += tmp[i.clamp(0, h as isize - 1) as usize * w + x];
        }
        for y in 0..h {
            out.data[y * w + x] = ((acc + n * n / 2) / (n * n)).min(255) as u8;
            let add = tmp[(y + r + 1).min(h - 1) * w + x];
            let sub = tmp[y.saturating_sub(r) * w + x];
            acc = acc + add - sub;
        }
    }
    out
}

/// Largest value within r of each pixel (a square), in O(1) per pixel whatever r is (van Herk / Gil-Werman).
fn box_max(m: &Mask, r: i32) -> Mask {
    let (w, h) = (m.w as usize, m.h as usize);
    let r = r.max(0) as usize;
    let mut tmp = vec![0u8; w * h];
    let mut line = Vec::new();
    let mut out_line = Vec::new();
    for y in 0..h {
        line.clear();
        line.extend_from_slice(&m.data[y * w..(y + 1) * w]);
        running_max(&line, r, &mut out_line);
        tmp[y * w..(y + 1) * w].copy_from_slice(&out_line);
    }
    let mut out = Mask::new(m.w, m.h);
    for x in 0..w {
        line.clear();
        line.extend((0..h).map(|y| tmp[y * w + x]));
        running_max(&line, r, &mut out_line);
        for y in 0..h {
            out.data[y * w + x] = out_line[y];
        }
    }
    out
}

/// out[i] = max(src[i-r ..= i+r]) (clipped to the ends).
fn running_max(src: &[u8], r: usize, out: &mut Vec<u8>) {
    let n = src.len();
    out.clear();
    out.resize(n, 0);
    if n == 0 {
        return;
    }
    let k = 2 * r + 1;
    if k >= 2 * n {
        let m = *src.iter().max().unwrap();
        out.fill(m);
        return;
    }
    // pad with zeros (0 never wins a max) so every window is full
    let padded_len = n + 2 * r;
    let at = |i: usize| if i < r || i >= r + n { 0 } else { src[i - r] };
    let mut pre = vec![0u8; padded_len];
    let mut suf = vec![0u8; padded_len];
    for i in 0..padded_len {
        pre[i] = if i % k == 0 { at(i) } else { pre[i - 1].max(at(i)) };
    }
    for i in (0..padded_len).rev() {
        suf[i] = if i == padded_len - 1 || (i + 1) % k == 0 { at(i) } else { suf[i + 1].max(at(i)) };
    }
    for (i, o) in out.iter_mut().enumerate() {
        // window in padded coordinates: i ..= i + 2r
        *o = suf[i].max(pre[i + 2 * r]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combine_and_bounds() {
        let a = Mask::rect(20, 20, Rect::new(2, 2, 10, 10));
        assert_eq!(a.bounds(), Some(Rect::new(2, 2, 10, 10)));
        let b = Mask::rect(20, 20, Rect::new(8, 8, 10, 10));
        let add = Mask::combine(Some(&a), b.clone(), SelectOp::Add).unwrap();
        assert_eq!(add.bounds(), Some(Rect::new(2, 2, 16, 16)));
        let int = Mask::combine(Some(&a), b.clone(), SelectOp::Intersect).unwrap();
        assert_eq!(int.bounds(), Some(Rect::new(8, 8, 4, 4)));
        let sub = Mask::combine(Some(&a), Mask::rect(20, 20, Rect::new(0, 0, 20, 20)), SelectOp::Subtract);
        assert!(sub.is_none(), "subtracting everything leaves no selection");
        assert_eq!(a.outline().len(), 4);
        let edge = Mask::rect(20, 20, Rect::new(0, 0, 20, 5));
        let mut o = edge.outline();
        o.sort();
        assert_eq!(o, vec![((0, 0), (0, 5)), ((0, 0), (20, 0)), ((0, 5), (20, 5)), ((20, 0), (20, 5))], "edges on the canvas border");
        assert!(Mask::new(5, 5).outline().is_empty());
        let e = Mask::ellipse(40, 40, Rect::new(0, 0, 40, 40));
        assert_eq!(e.get(20, 20), 255);
        assert_eq!(e.get(0, 0), 0);
        assert_eq!(a.grown(2).bounds(), Some(Rect::new(0, 0, 14, 14)));
        assert_eq!(a.grown(-2).bounds(), Some(Rect::new(4, 4, 6, 6)));
        // fast max matches the slow definition
        let mut rng = 12345u32;
        let noisy = Mask { w: 37, h: 23, data: (0..37 * 23).map(|_| { rng = rng.wrapping_mul(1103515245).wrapping_add(12345); if (rng >> 16) % 13 == 0 { 255 } else { (rng >> 8) as u8 / 4 } }).collect() };
        for r in [0, 1, 3, 7, 40] {
            let fast = box_max(&noisy, r);
            for y in 0..23 {
                for x in 0..37 {
                    let mut m = 0;
                    for yy in (y - r).max(0)..=(y + r).min(22) {
                        for xx in (x - r).max(0)..=(x + r).min(36) {
                            m = m.max(noisy.get(xx, yy));
                        }
                    }
                    assert_eq!(fast.get(x, y), m, "r={r} at {x},{y}");
                }
            }
        }
        let tiny = Mask::rect(3, 3, Rect::new(1, 1, 1, 1));
        let ft = tiny.feathered(10);
        assert!(ft.data.iter().all(|&v| v > 0 && v < 60), "wide feather on a tiny mask stays an average: {:?}", ft.data);
        let f = a.feathered(2);
        assert!(f.get(2, 6) > 0 && f.get(2, 6) < 255);
    }
}
