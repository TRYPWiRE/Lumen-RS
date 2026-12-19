//! Whole-picture changes: Image Size, Canvas Size, rotation, flips and cropping.

use std::sync::Arc;

use image::{imageops, ImageBuffer, Rgba};

use crate::document::DocState;
use crate::geom::Rect;
use crate::layer::Layer;
use crate::raster::Raster;
use crate::selection::Mask;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resample {
    Nearest,
    Bilinear,
    Bicubic,
    Lanczos,
}

impl Resample {
    fn filter(self) -> imageops::FilterType {
        match self {
            Resample::Nearest => imageops::FilterType::Nearest,
            Resample::Bilinear => imageops::FilterType::Triangle,
            Resample::Bicubic => imageops::FilterType::CatmullRom,
            Resample::Lanczos => imageops::FilterType::Lanczos3,
        }
    }
}

/// Resize premultiplied RGBA (resizing premultiplied pixels avoids dark fringes at transparent edges).
pub fn resize_premul(px: &[u8], w: u32, h: u32, nw: u32, nh: u32, how: Resample) -> Vec<u8> {
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(w, h, px.to_vec()).expect("size");
    let mut out = imageops::resize(&img, nw.max(1), nh.max(1), how.filter()).into_raw();
    // filters can overshoot; colour can't exceed alpha in premultiplied pixels
    for p in out.chunks_exact_mut(4) {
        for c in 0..3 {
            p[c] = p[c].min(p[3]);
        }
    }
    out
}

pub fn image_size(s: &mut DocState, nw: i32, nh: i32, how: Resample) {
    if nw < 1 || nh < 1 || (nw == s.w && nh == s.h) {
        return;
    }
    let (sx, sy) = (nw as f64 / s.w as f64, nh as f64 / s.h as f64);
    for l in &mut s.layers {
        if let Some(t) = &mut l.text {
            t.size = (t.size as f64 * sy) as f32;
            t.x = (t.x as f64 * sx) as f32;
            t.y = (t.y as f64 * sy) as f32;
            crate::tools::text::render(l);
            continue;
        }
        let Some(b) = l.raster.bounds() else { continue };
        let px = l.raster.read(b);
        let dx = ((b.x + l.x) as f64 * sx).round() as i32;
        let dy = ((b.y + l.y) as f64 * sy).round() as i32;
        let dw = ((b.w as f64 * sx).round() as i32).max(1);
        let dh = ((b.h as f64 * sy).round() as i32).max(1);
        let out = resize_premul(&px, b.w as u32, b.h as u32, dw as u32, dh as u32, how);
        let mut r = Raster::new();
        r.write(Rect::new(dx, dy, dw, dh), &out);
        l.raster = r;
        l.x = 0;
        l.y = 0;
    }
    s.w = nw;
    s.h = nh;
    s.selection = None;
    fix_background(s);
}

/// `anchor` 0..=8 (row-major 3x3: 0 = top-left, 4 = centre).
pub fn canvas_size(s: &mut DocState, nw: i32, nh: i32, anchor: u8, fill: [u8; 4]) {
    if nw < 1 || nh < 1 {
        return;
    }
    let (ax, ay) = ((anchor % 3) as i32, (anchor / 3).min(2) as i32);
    let dx = (nw - s.w) * ax / 2;
    let dy = (nh - s.h) * ay / 2;
    for l in &mut s.layers {
        l.x += dx;
        l.y += dy;
        if let Some(t) = &mut l.text {
            t.x += dx as f32;
            t.y += dy as f32;
        }
    }
    s.w = nw;
    s.h = nh;
    s.selection = None;
    for l in &mut s.layers {
        if l.background {
            let mut bg = Layer::background(nw, nh, fill);
            crate::composite::merge_into(&mut bg, l);
            l.raster = bg.raster;
            l.x = 0;
            l.y = 0;
        }
    }
    crop_all(s);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Cw90,
    Ccw90,
    R180,
    FlipH,
    FlipV,
}

fn turn_rect(r: Rect, w: i32, h: i32, t: Turn) -> Rect {
    match t {
        Turn::Cw90 => Rect::new(h - (r.y + r.h), r.x, r.h, r.w),
        Turn::Ccw90 => Rect::new(r.y, w - (r.x + r.w), r.h, r.w),
        Turn::R180 => Rect::new(w - (r.x + r.w), h - (r.y + r.h), r.w, r.h),
        Turn::FlipH => Rect::new(w - (r.x + r.w), r.y, r.w, r.h),
        Turn::FlipV => Rect::new(r.x, h - (r.y + r.h), r.w, r.h),
    }
}

/// Turn a block of 4-byte (or 1-byte, `bpp`) pixels.
pub fn turn_pixels(px: &[u8], w: i32, h: i32, bpp: usize, t: Turn) -> Vec<u8> {
    let mut out = vec![0u8; px.len()];
    let (nw, _nh) = match t {
        Turn::Cw90 | Turn::Ccw90 => (h, w),
        _ => (w, h),
    };
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match t {
                Turn::Cw90 => (h - 1 - y, x),
                Turn::Ccw90 => (y, w - 1 - x),
                Turn::R180 => (w - 1 - x, h - 1 - y),
                Turn::FlipH => (w - 1 - x, y),
                Turn::FlipV => (x, h - 1 - y),
            };
            let s = ((y * w + x) as usize) * bpp;
            let d = ((ny * nw + nx) as usize) * bpp;
            out[d..d + bpp].copy_from_slice(&px[s..s + bpp]);
        }
    }
    out
}

pub fn turn(s: &mut DocState, t: Turn) {
    let (w, h) = (s.w, s.h);
    for l in &mut s.layers {
        let Some(b) = l.raster.bounds() else { continue };
        let doc = b.translate(l.x, l.y);
        let px = l.raster.read(b);
        let out = turn_pixels(&px, b.w, b.h, 4, t);
        let nr = turn_rect(doc, w, h, t);
        let mut r = Raster::new();
        r.write(nr, &out);
        l.raster = r;
        l.x = 0;
        l.y = 0;
        l.text = None; // a turned type layer becomes pixels
    }
    if matches!(t, Turn::Cw90 | Turn::Ccw90) {
        s.w = h;
        s.h = w;
    }
    if let Some(m) = &s.selection {
        let data = turn_pixels(&m.data, w, h, 1, t);
        s.selection = Some(Arc::new(Mask { w: s.w, h: s.h, data }));
    }
}

/// Crop the canvas to `r` (pixels outside are deleted, like Photoshop's default).
pub fn crop(s: &mut DocState, r: Rect) {
    let r = r.intersect(&s.rect());
    if r.is_empty() {
        return;
    }
    for l in &mut s.layers {
        l.x -= r.x;
        l.y -= r.y;
        if let Some(t) = &mut l.text {
            t.x -= r.x as f32;
            t.y -= r.y as f32;
        }
    }
    let sel = s.selection.take();
    s.w = r.w;
    s.h = r.h;
    if let Some(m) = sel {
        let mut nm = Mask::new(r.w, r.h);
        for y in 0..r.h {
            for x in 0..r.w {
                nm.data[(y * r.w + x) as usize] = m.get(x + r.x, y + r.y);
            }
        }
        if nm.data.iter().any(|&v| v != 0) {
            s.selection = Some(Arc::new(nm));
        }
    }
    crop_all(s);
}

/// Drop every pixel outside the canvas.
fn crop_all(s: &mut DocState) {
    let canvas = s.rect();
    for l in &mut s.layers {
        if l.text.is_some() {
            continue;
        }
        let Some(b) = l.raster.tile_bounds() else { continue };
        let doc = b.translate(l.x, l.y);
        if canvas.intersect(&doc) == doc {
            continue;
        }
        let keep = canvas.intersect(&doc);
        let px = l.raster.read(keep.translate(-l.x, -l.y));
        let mut r = Raster::new();
        r.write(keep, &px);
        l.raster = r;
        l.x = 0;
        l.y = 0;
    }
}

fn fix_background(s: &mut DocState) {
    let (w, h) = (s.w, s.h);
    for l in &mut s.layers {
        if l.background {
            let mut bg = Layer::background(w, h, [255, 255, 255, 255]);
            crate::composite::merge_into(&mut bg, l);
            l.raster = bg.raster;
            l.x = 0;
            l.y = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composite::flatten;

    fn doc() -> DocState {
        let mut s = DocState::new(40, 20, Some([255, 255, 255, 255]));
        let mut l = Layer::new("dot");
        l.raster.fill(Rect::new(0, 0, 4, 2), [255, 0, 0, 255]);
        s.layers.push(l);
        s
    }

    #[test]
    fn turns_round_trip() {
        let s0 = doc();
        let mut s = s0.clone();
        turn(&mut s, Turn::Cw90);
        assert_eq!((s.w, s.h), (20, 40));
        assert_eq!(s.layers[1].bounds(), Some(Rect::new(18, 0, 2, 4)));
        turn(&mut s, Turn::Ccw90);
        assert_eq!(flatten(&s), flatten(&s0));
        let mut f = s0.clone();
        turn(&mut f, Turn::FlipH);
        assert_eq!(f.layers[1].bounds(), Some(Rect::new(36, 0, 4, 2)));
        turn(&mut f, Turn::FlipH);
        assert_eq!(flatten(&f), flatten(&s0));
        let mut r = s0.clone();
        turn(&mut r, Turn::R180);
        turn(&mut r, Turn::R180);
        assert_eq!(flatten(&r), flatten(&s0));
    }

    #[test]
    fn sizes_and_crop() {
        let mut s = doc();
        image_size(&mut s, 80, 40, Resample::Nearest);
        assert_eq!((s.w, s.h), (80, 40));
        assert_eq!(s.layers[1].bounds(), Some(Rect::new(0, 0, 8, 4)));
        canvas_size(&mut s, 100, 40, 4, [0, 0, 0, 255]);
        assert_eq!(s.layers[1].bounds(), Some(Rect::new(10, 0, 8, 4)));
        assert_eq!(s.layers[0].pixel(2, 2), [0, 0, 0, 255], "new canvas area is the fill colour");
        assert_eq!(s.layers[0].pixel(50, 20), [255, 255, 255, 255]);
        crop(&mut s, Rect::new(12, 0, 10, 10));
        assert_eq!((s.w, s.h), (10, 10));
        assert_eq!(s.layers[1].bounds(), Some(Rect::new(0, 0, 6, 4)));
    }
}
