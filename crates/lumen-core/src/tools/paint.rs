//! Brush, pencil and eraser strokes.
//!
//! A stroke builds up a coverage map (how much paint each pixel received, never more than one dab's worth) and
//! re-renders only the tiles it touched from the layer as it was before the stroke. That's what makes opacity
//! behave like Photoshop's: overlapping dabs in one stroke don't pile up past the stroke's opacity.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::color::div255;
use crate::document::DocState;
use crate::geom::Rect;
use crate::raster::{tile_of, Raster, TILE, TILE_PX};
use crate::selection::Mask;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeKind {
    Brush,
    Pencil,
    Eraser,
}

#[derive(Clone, Copy, Debug)]
pub struct BrushSettings {
    pub size: f32,
    /// 0..=1
    pub hardness: f32,
    /// 0..=1
    pub opacity: f32,
    pub color: [u8; 4],
    /// What the eraser paints on a Background layer.
    pub background: [u8; 4],
    pub kind: StrokeKind,
}

pub struct Stroke {
    pub settings: BrushSettings,
    layer: usize,
    base: Raster,
    lx: i32,
    ly: i32,
    coverage: HashMap<(i32, i32), Box<[u8]>>,
    dirty: HashSet<(i32, i32)>,
    last: Option<(f32, f32)>,
    carry: f32,
    selection: Option<Arc<Mask>>,
    solid: bool,
    keep_alpha: bool,
    /// The canvas in layer coordinates: painting outside it does nothing (and allocates nothing).
    clip: Rect,
}

impl Stroke {
    pub fn begin(state: &DocState, settings: BrushSettings) -> Option<Stroke> {
        let l = state.active_layer()?;
        if !l.can_paint() || !l.visible {
            return None;
        }
        Some(Stroke {
            settings,
            layer: state.active,
            base: l.raster.clone(),
            lx: l.x,
            ly: l.y,
            coverage: HashMap::new(),
            dirty: HashSet::new(),
            last: None,
            carry: 0.0,
            selection: state.selection.clone(),
            solid: l.background,
            keep_alpha: l.lock_alpha,
            clip: Rect::new(-l.x, -l.y, state.w, state.h),
        })
    }

    fn spacing(&self) -> f32 {
        let s = self.settings.size.max(1.0);
        (if self.settings.kind == StrokeKind::Pencil { s * 0.25 } else { s * 0.1 }).max(0.5)
    }

    /// Add a point (document coordinates) and paint up to it.
    pub fn to(&mut self, state: &mut DocState, x: f32, y: f32) {
        match self.last {
            None => {
                self.dab(x, y);
                self.last = Some((x, y));
            }
            Some((px, py)) => {
                let (dx, dy) = (x - px, y - py);
                let dist = (dx * dx + dy * dy).sqrt();
                let step = self.spacing();
                let mut t = step - self.carry;
                while t <= dist {
                    let f = t / dist;
                    self.dab(px + dx * f, py + dy * f);
                    t += step;
                }
                self.carry = dist - (t - step);
                self.last = Some((x, y));
            }
        }
        self.render(state);
    }

    fn dab(&mut self, cx: f32, cy: f32) {
        let r = (self.settings.size / 2.0).max(0.5);
        let pencil = self.settings.kind == StrokeKind::Pencil;
        let hard = if pencil { 1.0 } else { self.settings.hardness.clamp(0.0, 1.0) };
        // stroke coordinates are layer coordinates
        let (cx, cy) = (cx - self.lx as f32, cy - self.ly as f32);
        let x0 = (cx - r - 1.0).floor() as i32;
        let y0 = (cy - r - 1.0).floor() as i32;
        let x1 = (cx + r + 1.0).ceil() as i32;
        let y1 = (cy + r + 1.0).ceil() as i32;
        let inner = r * hard;
        let area = Rect::new(x0, y0, x1 - x0, y1 - y0).intersect(&self.clip);
        if area.is_empty() {
            return;
        }
        Raster::for_tiles_in(area, |tx, ty, lr| {
            let cov = self.coverage.entry((tx, ty)).or_insert_with(|| vec![0u8; TILE_PX].into_boxed_slice());
            let mut touched = false;
            for y in lr.y..lr.bottom() {
                let py = (ty * TILE + y) as f32 + 0.5;
                for x in lr.x..lr.right() {
                    let px = (tx * TILE + x) as f32 + 0.5;
                    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                    let v = if pencil {
                        if d <= r.max(0.5) { 1.0 } else { 0.0 }
                    } else if d <= inner {
                        if hard >= 1.0 { (r - d + 0.5).clamp(0.0, 1.0) } else { 1.0 }
                    } else if d >= r {
                        if hard >= 1.0 { (r - d + 0.5).clamp(0.0, 1.0) } else { 0.0 }
                    } else {
                        let t = (d - inner) / (r - inner).max(1e-3);
                        let t = 1.0 - t;
                        t * t * (3.0 - 2.0 * t)
                    };
                    if v > 0.0 {
                        let i = (y * TILE + x) as usize;
                        let nv = (v * 255.0 + 0.5) as u8;
                        if nv > cov[i] {
                            cov[i] = nv;
                            touched = true;
                        }
                    }
                }
            }
            if touched {
                self.dirty.insert((tx, ty));
            }
        });
    }

    /// Re-draw the touched tiles of the layer: before-stroke pixels plus coverage × opacity × selection.
    fn render(&mut self, state: &mut DocState) {
        let Some(layer) = state.layers.get_mut(self.layer) else { return };
        let s = self.settings;
        let op = (s.opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
        let paint = crate::color::premultiply(s.color);
        let bgp = crate::color::premultiply([s.background[0], s.background[1], s.background[2], 255]);
        for &(tx, ty) in &self.dirty {
            let cov = &self.coverage[&(tx, ty)];
            let base = self.base.tile(tx, ty).cloned();
            let out = layer.raster.tile_mut(tx, ty);
            match &base {
                Some(b) => out.0.copy_from_slice(&b.0),
                None => out.0.fill(0),
            }
            for i in 0..TILE_PX {
                let mut k = div255(cov[i] as u32 * op);
                if k == 0 {
                    continue;
                }
                if let Some(m) = &self.selection {
                    let x = tx * TILE + (i as i32 % TILE) + self.lx;
                    let y = ty * TILE + (i as i32 / TILE) + self.ly;
                    k = div255(k * m.get(x, y) as u32);
                    if k == 0 {
                        continue;
                    }
                }
                let p = &mut out.0[i * 4..i * 4 + 4];
                match s.kind {
                    StrokeKind::Eraser if !self.solid && !self.keep_alpha => {
                        for c in p.iter_mut() {
                            *c = div255(*c as u32 * (255 - k)) as u8;
                        }
                    }
                    kind => {
                        let src = if kind == StrokeKind::Eraser { bgp } else { paint };
                        if self.keep_alpha || self.solid {
                            // keep each pixel's own alpha, change its colour
                            let a = p[3] as u32;
                            if a == 0 {
                                continue;
                            }
                            for c in 0..3 {
                                let target = div255(src[c] as u32 * a);
                                p[c] = (p[c] as i32 + ((target as i32 - p[c] as i32) * k as i32) / 255) as u8;
                            }
                        } else {
                            let sa = div255(src[3] as u32 * k);
                            for c in 0..4 {
                                p[c] = (div255(src[c] as u32 * k) + div255(p[c] as u32 * (255 - sa))).min(255) as u8;
                            }
                        }
                    }
                }
            }
        }
        self.dirty.clear();
    }

    /// Tidy up after the last point (drop tiles an eraser emptied).
    pub fn finish(self, state: &mut DocState) {
        if let Some(l) = state.layers.get_mut(self.layer) {
            for &(tx, ty) in self.coverage.keys() {
                if l.raster.tile(tx, ty).map_or(false, |t| t.is_clear()) {
                    l.raster.set_tile(tx, ty, None);
                }
            }
        }
    }

    pub fn touched(&self) -> bool {
        !self.coverage.is_empty()
    }
}

/// Tile coordinates covered by a document rectangle in a layer's space (helper for tests and UI).
pub fn tiles_for(r: Rect) -> Vec<(i32, i32)> {
    let mut v = Vec::new();
    for ty in tile_of(r.y)..=tile_of(r.bottom() - 1) {
        for tx in tile_of(r.x)..=tile_of(r.right() - 1) {
            v.push((tx, ty));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;
    use crate::layer::Layer;

    fn settings(kind: StrokeKind) -> BrushSettings {
        BrushSettings { size: 10.0, hardness: 1.0, opacity: 1.0, color: [255, 0, 0, 255], background: [255, 255, 255, 255], kind }
    }

    #[test]
    fn stroke_paints_along_the_line_and_opacity_does_not_build_up() {
        let mut d = Document::blank("t", 200, 100, None);
        let mut s = Stroke::begin(&d.state, BrushSettings { opacity: 0.5, ..settings(StrokeKind::Brush) }).unwrap();
        s.to(&mut d.state, 10.0, 50.0);
        s.to(&mut d.state, 190.0, 50.0);
        s.to(&mut d.state, 10.0, 50.0); // back over the same pixels
        s.finish(&mut d.state);
        let l = &d.state.layers[0];
        assert_eq!(l.pixel(100, 50)[3], 128, "half opacity even where the stroke crossed itself");
        assert_eq!(l.pixel(100, 70)[3], 0);
    }

    #[test]
    fn painting_off_the_canvas_allocates_nothing() {
        let mut d = Document::blank("t", 300, 300, None);
        let mut st = Stroke::begin(&d.state, settings(StrokeKind::Brush)).unwrap();
        st.to(&mut d.state, -5000.0, -5000.0);
        st.to(&mut d.state, -9000.0, 4000.0);
        st.finish(&mut d.state);
        assert_eq!(d.state.layers[0].raster.tile_count(), 0);
    }

    #[test]
    fn eraser_and_background_and_selection() {
        let mut d = Document::blank("t", 100, 100, Some([255, 255, 255, 255]));
        let mut s = Stroke::begin(&d.state, settings(StrokeKind::Eraser)).unwrap();
        s.to(&mut d.state, 50.0, 50.0);
        s.finish(&mut d.state);
        assert_eq!(d.state.layers[0].pixel(50, 50), [255, 255, 255, 255], "background layer stays opaque");
        let mut l = Layer::new("L");
        l.raster.fill(Rect::new(0, 0, 100, 100), [0, 255, 0, 255]);
        d.state.layers.push(l);
        d.state.active = 1;
        d.state.selection = Some(Arc::new(Mask::rect(100, 100, Rect::new(0, 0, 50, 100))));
        let mut s = Stroke::begin(&d.state, settings(StrokeKind::Eraser)).unwrap();
        s.to(&mut d.state, 50.0, 50.0);
        s.finish(&mut d.state);
        assert_eq!(d.state.layers[1].pixel(47, 50)[3], 0, "erased inside the selection");
        assert_eq!(d.state.layers[1].pixel(52, 50)[3], 255, "untouched outside it");
    }

    #[test]
    fn soft_brush_fades_and_layer_offset_respected() {
        let mut d = Document::blank("t", 100, 100, None);
        d.state.layers[0].x = 30;
        let mut s = Stroke::begin(&d.state, BrushSettings { size: 40.0, hardness: 0.0, ..settings(StrokeKind::Brush) }).unwrap();
        s.to(&mut d.state, 50.0, 50.0);
        s.finish(&mut d.state);
        let l = &d.state.layers[0];
        assert!(l.pixel(50, 50)[3] > 240);
        let mid = l.pixel(60, 50)[3];
        assert!(mid > 20 && mid < 240, "{mid}");
        assert_eq!(l.raster.get(20, 50)[3], l.pixel(50, 50)[3], "stored at layer coordinates");
    }
}
