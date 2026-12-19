//! Flattening layers into what's shown on screen, one tile at a time, in parallel, with a cache that
//! recomputes a tile only when something under it changed.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rayon::prelude::*;

use crate::blend::blend_span;
use crate::document::DocState;
use crate::geom::Rect;
use crate::layer::Layer;
use crate::raster::{tile_of, Raster, Tile, TILE};

/// Blend every visible layer into the document tile (tx, ty). Pixels outside the canvas stay transparent.
pub fn composite_tile(state: &DocState, tx: i32, ty: i32) -> Tile {
    let mut out = Tile::default();
    let tile_rect = Rect::new(tx * TILE, ty * TILE, TILE, TILE).intersect(&Rect::new(0, 0, state.w, state.h));
    if tile_rect.is_empty() {
        return out;
    }
    for layer in &state.layers {
        blend_layer_into_tile(layer, &mut out, tx, ty, tile_rect);
    }
    out
}

/// When a single plain layer (Normal, full opacity, tile-aligned) is all there is under an inside tile, the
/// composite is exactly that layer's tile: share it instead of copying (halves memory for a flat photo).
fn shared_tile(state: &DocState, tx: i32, ty: i32) -> Option<Arc<Tile>> {
    let full = Rect::new(tx * TILE, ty * TILE, TILE, TILE);
    if full.intersect(&Rect::new(0, 0, state.w, state.h)) != full {
        return None;
    }
    let mut found = None;
    for l in &state.layers {
        if l.effective_opacity() == 0 {
            continue;
        }
        let local = full.translate(-l.x, -l.y);
        let mut any = false;
        for lty in tile_of(local.y)..=tile_of(local.bottom() - 1) {
            for ltx in tile_of(local.x)..=tile_of(local.right() - 1) {
                any |= l.raster.tile(ltx, lty).is_some();
            }
        }
        if !any {
            continue;
        }
        if found.is_some() || l.x % TILE != 0 || l.y % TILE != 0 || l.blend != crate::BlendMode::Normal
            || l.effective_opacity() != 255 {
            return None;
        }
        found = Some(l.raster.tile(tile_of(local.x), tile_of(local.y))?.clone());
    }
    found
}

/// Blend one layer into a document tile, limited to `clip` (document coordinates).
pub fn blend_layer_into_tile(layer: &Layer, out: &mut Tile, tx: i32, ty: i32, clip: Rect) {
    let op = layer.effective_opacity();
    if op == 0 {
        return;
    }
    // the clip rectangle in layer coordinates, split by the layer's own tiles
    let local = clip.translate(-layer.x, -layer.y);
    Raster::for_tiles_in(local, |ltx, lty, lr| {
        let Some(src) = layer.raster.tile(ltx, lty) else { return };
        for y in 0..lr.h {
            let ly = lr.y + y;
            let doc_y = lty * TILE + ly + layer.y;
            let doc_x = ltx * TILE + lr.x + layer.x;
            let oy = doc_y - ty * TILE;
            let ox = doc_x - tx * TILE;
            let s = ((ly * TILE + lr.x) * 4) as usize;
            let d = ((oy * TILE + ox) * 4) as usize;
            let n = (lr.w * 4) as usize;
            blend_span(layer.blend, &mut out.0[d..d + n], &src.0[s..s + n], op, doc_x, doc_y, layer.id as u32);
        }
    });
}

/// Changes whenever anything that affects the tile changes (tile pointers, offsets, opacity, mode, size).
fn signature(state: &DocState, tx: i32, ty: i32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (state.w, state.h).hash(&mut h);
    let rect = Rect::new(tx * TILE, ty * TILE, TILE, TILE);
    for l in &state.layers {
        let op = l.effective_opacity();
        if op == 0 {
            continue;
        }
        let local = rect.translate(-l.x, -l.y);
        let mut any = false;
        for lty in tile_of(local.y)..=tile_of(local.bottom() - 1) {
            for ltx in tile_of(local.x)..=tile_of(local.right() - 1) {
                if let Some(t) = l.raster.tile(ltx, lty) {
                    (ltx, lty, t.stamp()).hash(&mut h);
                    any = true;
                }
            }
        }
        if any {
            // only layers that actually have pixels here can change this tile
            (l.id, l.x, l.y, op, l.blend).hash(&mut h);
        }
    }
    h.finish()
}

#[derive(Default)]
pub struct CompositeCache {
    tiles: HashMap<(i32, i32), (u64, Arc<Tile>)>,
}

impl CompositeCache {
    /// Bring every tile of the canvas up to date; returns the tiles that changed.
    pub fn update(&mut self, state: &DocState) -> Vec<(i32, i32)> {
        let (nx, ny) = tiles_across(state);
        let coords: Vec<(i32, i32)> = (0..ny).flat_map(|y| (0..nx).map(move |x| (x, y))).collect();
        self.tiles.retain(|&(x, y), _| x < nx && y < ny);
        let stale: Vec<((i32, i32), u64)> = coords
            .par_iter()
            .filter_map(|&(x, y)| {
                let sig = signature(state, x, y);
                match self.tiles.get(&(x, y)) {
                    Some((s, _)) if *s == sig => None,
                    _ => Some(((x, y), sig)),
                }
            })
            .collect();
        let fresh: Vec<((i32, i32), u64, Arc<Tile>)> = stale
            .par_iter()
            .map(|&((x, y), sig)| {
                let t = shared_tile(state, x, y).unwrap_or_else(|| {
                    let mut t = composite_tile(state, x, y);
                    extend_edges(&mut t, state, x, y);
                    Arc::new(t)
                });
                ((x, y), sig, t)
            })
            .collect();
        let mut changed = Vec::with_capacity(fresh.len());
        for (k, sig, t) in fresh {
            self.tiles.insert(k, (sig, t));
            changed.push(k);
        }
        changed
    }

    pub fn tile(&self, tx: i32, ty: i32) -> Option<&Arc<Tile>> {
        self.tiles.get(&(tx, ty)).map(|(_, t)| t)
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
    }
}

/// For tiles on the canvas edge, repeat the last row/column of the picture into the part outside the canvas.
/// The screen samples a little past the edge when zoomed (and mipmaps average across it); without this the
/// border would fade into the checkerboard. Only the on-screen cache does this; flattening never reads there.
fn extend_edges(t: &mut Tile, state: &DocState, tx: i32, ty: i32) {
    let vw = (state.w - tx * TILE).min(TILE);
    let vh = (state.h - ty * TILE).min(TILE);
    if vw <= 0 || vh <= 0 || (vw == TILE && vh == TILE) {
        return;
    }
    let (vw, vh, n) = (vw as usize, vh as usize, TILE as usize);
    if vw < n {
        for y in 0..vh {
            let row = &mut t.0[y * n * 4..(y + 1) * n * 4];
            let (a, b) = row.split_at_mut(vw * 4);
            let edge = [a[vw * 4 - 4], a[vw * 4 - 3], a[vw * 4 - 2], a[vw * 4 - 1]];
            for p in b.chunks_exact_mut(4) {
                p.copy_from_slice(&edge);
            }
        }
    }
    if vh < n {
        let (top, rest) = t.0.split_at_mut(vh * n * 4);
        let last = &top[(vh - 1) * n * 4..];
        for row in rest.chunks_exact_mut(n * 4) {
            row.copy_from_slice(last);
        }
    }
}

pub fn tiles_across(state: &DocState) -> (i32, i32) {
    ((state.w + TILE - 1) / TILE, (state.h + TILE - 1) / TILE)
}

/// The whole picture flattened, as premultiplied RGBA.
pub fn flatten_premul(state: &DocState) -> Vec<u8> {
    let (w, h) = (state.w as usize, state.h as usize);
    let (nx, ny) = tiles_across(state);
    let tiles: Vec<((i32, i32), Tile)> = (0..ny)
        .flat_map(|y| (0..nx).map(move |x| (x, y)))
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|(x, y)| ((x, y), composite_tile(state, x, y)))
        .collect();
    let mut out = vec![0u8; w * h * 4];
    for ((tx, ty), t) in tiles {
        let r = Rect::new(tx * TILE, ty * TILE, TILE, TILE).intersect(&Rect::new(0, 0, state.w, state.h));
        for y in 0..r.h {
            let s = ((y * TILE) * 4) as usize;
            let d = (((r.y + y) as usize * w) + r.x as usize) * 4;
            out[d..d + (r.w * 4) as usize].copy_from_slice(&t.0[s..s + (r.w * 4) as usize]);
        }
    }
    out
}

/// A region of the flattened picture (premultiplied), compositing only the tiles it touches.
pub fn flatten_region_premul(state: &DocState, r: Rect) -> Vec<u8> {
    let r = r.intersect(&Rect::new(0, 0, state.w, state.h));
    let mut out = vec![0u8; (r.w.max(0) * r.h.max(0) * 4) as usize];
    if r.is_empty() {
        return out;
    }
    let (tx0, ty0) = (r.x / TILE, r.y / TILE);
    let (tx1, ty1) = ((r.right() - 1) / TILE, (r.bottom() - 1) / TILE);
    let coords: Vec<(i32, i32)> = (ty0..=ty1).flat_map(|y| (tx0..=tx1).map(move |x| (x, y))).collect();
    let tiles: Vec<((i32, i32), Tile)> = coords.into_par_iter().map(|(x, y)| ((x, y), composite_tile(state, x, y))).collect();
    for ((tx, ty), t) in tiles {
        let tr = Rect::new(tx * TILE, ty * TILE, TILE, TILE).intersect(&r);
        for y in tr.y..tr.bottom() {
            let s = (((y - ty * TILE) * TILE + (tr.x - tx * TILE)) * 4) as usize;
            let d = (((y - r.y) * r.w + (tr.x - r.x)) * 4) as usize;
            out[d..d + (tr.w * 4) as usize].copy_from_slice(&t.0[s..s + (tr.w * 4) as usize]);
        }
    }
    out
}

/// The whole picture flattened, straight RGBA.
pub fn flatten(state: &DocState) -> Vec<u8> {
    let mut v = flatten_premul(state);
    crate::color::unpremultiply_buf(&mut v);
    v
}

/// Blend `src` onto `dst` (both layers keep their own offsets), as Merge Down does.
pub fn merge_into(dst: &mut Layer, src: &Layer) {
    let op = src.effective_opacity();
    let Some(b) = src.bounds() else { return };
    if op == 0 {
        return;
    }
    // work in document tiles so memory stays small
    Raster::for_tiles_in(b, |tx, ty, lr| {
        let r = lr.translate(tx * TILE, ty * TILE);
        let local_dst = r.translate(-dst.x, -dst.y);
        let mut d = dst.raster.read(local_dst);
        let s = src.raster.read(r.translate(-src.x, -src.y));
        for y in 0..r.h as usize {
            let n = r.w as usize * 4;
            let row = y * n;
            blend_span(src.blend, &mut d[row..row + n], &s[row..row + n], op, r.x, r.y + y as i32, src.id as u32);
        }
        if dst.lock_alpha || dst.background {
            // the merged result can't become see-through where the bottom layer is opaque
            let orig = dst.raster.read(local_dst);
            for (p, o) in d.chunks_exact_mut(4).zip(orig.chunks_exact(4)) {
                if o[3] == 255 && p[3] != 255 {
                    p[3] = 255;
                }
            }
        }
        dst.raster.write(local_dst, &d);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_sees_in_place_edits() {
        let mut s = DocState::new(300, 300, Some([255, 255, 255, 255]));
        let mut cache = CompositeCache::default();
        cache.update(&s);
        // the tile isn't shared, so this edits it in place
        s.layers[0].raster.tile_mut(0, 0).0[0..4].copy_from_slice(&[0, 0, 0, 255]);
        let changed = cache.update(&s);
        assert_eq!(changed, vec![(0, 0)]);
        assert_eq!(cache.tile(0, 0).unwrap().px(0, 0), [0, 0, 0, 255]);
        s.layers[0].raster.tile_mut(0, 0).0[4..8].copy_from_slice(&[0, 0, 0, 255]);
        assert_eq!(cache.update(&s), vec![(0, 0)], "a second in-place edit is seen too");
        assert!(cache.update(&s).is_empty());
    }

    #[test]
    fn shared_tiles_match_real_compositing() {
        let mut s = DocState::new(600, 520, Some([20, 40, 60, 255]));
        let mut cache = CompositeCache::default();
        cache.update(&s);
        // inside tile shared, edge tile composited; both look the same as compositing
        assert!(Arc::ptr_eq(cache.tile(0, 0).unwrap(), s.layers[0].raster.tile(0, 0).unwrap()));
        for (x, y) in [(0, 0), (1, 1)] {
            assert_eq!(cache.tile(x, y).unwrap().0, composite_tile(&s, x, y).0, "tile {x},{y}");
        }
        // the corner tile matches inside the canvas and repeats the edge outside it
        let c = cache.tile(2, 2).unwrap();
        let real = composite_tile(&s, 2, 2);
        assert_eq!(c.px(87, 7), real.px(87, 7));
        assert_eq!(c.px(200, 7), real.px(87, 7), "edge column repeated");
        assert_eq!(c.px(5, 200), real.px(5, 7), "edge row repeated");
        // a second layer on top stops the sharing there
        let mut top = Layer::new("top");
        top.raster.fill(Rect::new(10, 10, 20, 20), [255, 0, 0, 128]);
        s.layers.push(top);
        cache.update(&s);
        assert!(!Arc::ptr_eq(cache.tile(0, 0).unwrap(), s.layers[0].raster.tile(0, 0).unwrap()));
        assert_eq!(cache.tile(0, 0).unwrap().0, composite_tile(&s, 0, 0).0);
        assert!(Arc::ptr_eq(cache.tile(1, 1).unwrap(), s.layers[0].raster.tile(1, 1).unwrap()));
    }
    use crate::blend::BlendMode;

    fn doc(w: i32, h: i32) -> DocState {
        DocState::new(w, h, Some([255, 255, 255, 255]))
    }

    #[test]
    fn cache_recomputes_only_changed_tiles() {
        let mut s = doc(600, 300);
        let mut l = Layer::new("Paint");
        l.raster.fill(Rect::new(10, 10, 20, 20), [255, 0, 0, 255]);
        s.layers.push(l);
        let mut c = CompositeCache::default();
        assert_eq!(c.update(&s).len(), 3 * 2);
        assert!(c.update(&s).is_empty());
        s.layers[1].raster.put(300, 5, [0, 0, 255, 255]);          // tile (1, 0)
        assert_eq!(c.update(&s), vec![(1, 0)]);
        s.layers[1].opacity = 0.5;                                    // everywhere the layer has pixels
        let mut ch = c.update(&s);
        ch.sort();
        assert_eq!(ch, vec![(0, 0), (1, 0)]);
        let t = c.tile(0, 0).unwrap();
        assert_eq!(t.px(15, 15), [255, 127, 127, 255]);
        s.layers[1].x = 260;                                          // moving the layer
        assert!(!c.update(&s).is_empty());
        assert_eq!(c.tile(1, 0).unwrap().px(15 + 4, 15), [255, 127, 127, 255]);
    }

    #[test]
    fn flatten_and_merge() {
        let mut s = doc(40, 30);
        let mut l = Layer::new("Top");
        l.raster.fill(Rect::new(0, 0, 10, 10), [0, 0, 0, 255]);
        l.blend = BlendMode::Multiply;
        l.x = 5;
        s.layers.push(l);
        let flat = flatten(&s);
        let px = |x: usize, y: usize| &flat[(y * 40 + x) * 4..(y * 40 + x) * 4 + 4];
        assert_eq!(px(6, 1), &[0, 0, 0, 255]);
        assert_eq!(px(1, 1), &[255, 255, 255, 255]);
        assert_eq!(px(16, 1), &[255, 255, 255, 255]);
        let top = s.layers.pop().unwrap();
        merge_into(&mut s.layers[0], &top);
        assert_eq!(flatten(&s), flat);
    }
}
