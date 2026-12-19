//! Sparse, copy-on-write tiled pixel storage.
//!
//! A `Raster` is an unbounded plane of premultiplied RGBA8 pixels in its own coordinates (a layer adds its
//! offset). Only tiles that have ever held a visible pixel exist; empty space costs nothing.

use std::collections::HashMap;
use std::sync::Arc;

use crate::color::{premultiply, unpremultiply};
use crate::geom::Rect;

pub const TILE: i32 = 256;
pub const TILE_PX: usize = (TILE * TILE) as usize;
pub const TILE_BYTES: usize = TILE_PX * 4;

/// 256×256 premultiplied RGBA pixels, plus a stamp that changes whenever the pixels may have changed (so caches
/// can tell an edited tile from an unchanged one even when it's edited in place).
pub struct Tile(pub Box<[u8]>, pub u64);

static STAMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn next_stamp() -> u64 {
    STAMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Default for Tile {
    fn default() -> Self {
        Tile(vec![0u8; TILE_BYTES].into_boxed_slice(), next_stamp())
    }
}

impl Clone for Tile {
    fn clone(&self) -> Self {
        Tile(self.0.clone(), next_stamp())
    }
}

impl Tile {
    /// Identifies this version of the pixels.
    #[inline]
    pub fn stamp(&self) -> u64 {
        self.1
    }

    pub fn is_clear(&self) -> bool {
        self.0.chunks_exact(4).all(|p| p[3] == 0)
    }
    #[inline]
    pub fn px(&self, x: i32, y: i32) -> [u8; 4] {
        let i = ((y * TILE + x) * 4) as usize;
        [self.0[i], self.0[i + 1], self.0[i + 2], self.0[i + 3]]
    }
}

impl std::fmt::Debug for Tile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tile")
    }
}

#[inline]
pub fn tile_of(v: i32) -> i32 {
    v.div_euclid(TILE)
}

#[derive(Clone, Default, Debug)]
pub struct Raster {
    tiles: HashMap<(i32, i32), Arc<Tile>>,
}

impl Raster {
    pub fn new() -> Self {
        Raster::default()
    }

    pub fn tile(&self, tx: i32, ty: i32) -> Option<&Arc<Tile>> {
        self.tiles.get(&(tx, ty))
    }

    pub fn tiles(&self) -> impl Iterator<Item = (&(i32, i32), &Arc<Tile>)> {
        self.tiles.iter()
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// A writable tile, created if missing; copied first if a snapshot still shares it.
    pub fn tile_mut(&mut self, tx: i32, ty: i32) -> &mut Tile {
        let t = Arc::make_mut(self.tiles.entry((tx, ty)).or_insert_with(|| Arc::new(Tile::default())));
        t.1 = next_stamp();
        t
    }

    pub fn set_tile(&mut self, tx: i32, ty: i32, tile: Option<Arc<Tile>>) {
        match tile {
            Some(t) => {
                self.tiles.insert((tx, ty), t);
            }
            None => {
                self.tiles.remove(&(tx, ty));
            }
        }
    }

    /// Drop tiles that ended up fully transparent (after erasing, moving, ...).
    pub fn prune(&mut self) {
        self.tiles.retain(|_, t| !t.is_clear());
    }

    pub fn clear(&mut self) {
        self.tiles.clear();
    }

    /// Tight bounds of the non-transparent pixels, in raster coordinates.
    pub fn bounds(&self) -> Option<Rect> {
        let mut out: Option<Rect> = None;
        for (&(tx, ty), t) in &self.tiles {
            let (mut x0, mut y0, mut x1, mut y1) = (TILE, TILE, -1, -1);
            for y in 0..TILE {
                let row = &t.0[(y * TILE * 4) as usize..((y + 1) * TILE * 4) as usize];
                let mut any = false;
                for x in 0..TILE {
                    if row[(x * 4 + 3) as usize] != 0 {
                        any = true;
                        x0 = x0.min(x);
                        x1 = x1.max(x);
                    }
                }
                if any {
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
            }
            if x1 >= 0 {
                let r = Rect::new(tx * TILE + x0, ty * TILE + y0, x1 - x0 + 1, y1 - y0 + 1);
                out = Some(match out {
                    Some(o) => o.union(&r),
                    None => r,
                });
            }
        }
        out
    }

    /// Bounds of the allocated tiles (fast, a little bigger than `bounds`).
    pub fn tile_bounds(&self) -> Option<Rect> {
        let mut out: Option<Rect> = None;
        for &(tx, ty) in self.tiles.keys() {
            let r = Rect::new(tx * TILE, ty * TILE, TILE, TILE);
            out = Some(out.map_or(r, |o| o.union(&r)));
        }
        out
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> [u8; 4] {
        match self.tiles.get(&(tile_of(x), tile_of(y))) {
            Some(t) => t.px(x.rem_euclid(TILE), y.rem_euclid(TILE)),
            None => [0; 4],
        }
    }

    pub fn put(&mut self, x: i32, y: i32, c: [u8; 4]) {
        let t = self.tile_mut(tile_of(x), tile_of(y));
        let i = ((y.rem_euclid(TILE) * TILE + x.rem_euclid(TILE)) * 4) as usize;
        t.0[i..i + 4].copy_from_slice(&c);
    }

    /// Visit every tile touching `r`, with the part of `r` inside that tile in tile-local coordinates.
    pub fn for_tiles_in(r: Rect, mut f: impl FnMut(i32, i32, Rect)) {
        if r.is_empty() {
            return;
        }
        for ty in tile_of(r.y)..=tile_of(r.bottom() - 1) {
            for tx in tile_of(r.x)..=tile_of(r.right() - 1) {
                let tr = Rect::new(tx * TILE, ty * TILE, TILE, TILE).intersect(&r);
                f(tx, ty, tr.translate(-tx * TILE, -ty * TILE));
            }
        }
    }

    /// Copy of the premultiplied pixels in `r` (row by row, 4 bytes a pixel).
    pub fn read(&self, r: Rect) -> Vec<u8> {
        let mut out = vec![0u8; (r.w.max(0) * r.h.max(0) * 4) as usize];
        Raster::for_tiles_in(r, |tx, ty, lr| {
            if let Some(t) = self.tiles.get(&(tx, ty)) {
                for y in 0..lr.h {
                    let src = (((lr.y + y) * TILE + lr.x) * 4) as usize;
                    let dy = ty * TILE + lr.y + y - r.y;
                    let dx = tx * TILE + lr.x - r.x;
                    let dst = ((dy * r.w + dx) * 4) as usize;
                    out[dst..dst + (lr.w * 4) as usize].copy_from_slice(&t.0[src..src + (lr.w * 4) as usize]);
                }
            }
        });
        out
    }

    /// Like `read`, in straight (non-premultiplied) RGBA.
    pub fn read_straight(&self, r: Rect) -> Vec<u8> {
        let mut v = self.read(r);
        crate::color::unpremultiply_buf(&mut v);
        v
    }

    /// Replace the pixels in `r` with premultiplied `data`. Fully transparent tiles are not created.
    pub fn write(&mut self, r: Rect, data: &[u8]) {
        assert_eq!(data.len(), (r.w * r.h * 4) as usize);
        Raster::for_tiles_in(r, |tx, ty, lr| {
            let mut any = false;
            'scan: for y in 0..lr.h {
                let dy = ty * TILE + lr.y + y - r.y;
                let dx = tx * TILE + lr.x - r.x;
                let s = ((dy * r.w + dx) * 4) as usize;
                for p in data[s..s + (lr.w * 4) as usize].chunks_exact(4) {
                    if p[3] != 0 {
                        any = true;
                        break 'scan;
                    }
                }
            }
            if !any && !self.tiles.contains_key(&(tx, ty)) {
                return;
            }
            let t = self.tile_mut(tx, ty);
            for y in 0..lr.h {
                let dst = (((lr.y + y) * TILE + lr.x) * 4) as usize;
                let dy = ty * TILE + lr.y + y - r.y;
                let dx = tx * TILE + lr.x - r.x;
                let s = ((dy * r.w + dx) * 4) as usize;
                t.0[dst..dst + (lr.w * 4) as usize].copy_from_slice(&data[s..s + (lr.w * 4) as usize]);
            }
        });
    }

    pub fn write_straight(&mut self, r: Rect, data: &[u8]) {
        let mut v = data.to_vec();
        crate::color::premultiply_buf(&mut v);
        self.write(r, &v);
    }

    /// A raster holding a straight RGBA image with its top-left at (x, y).
    pub fn from_straight(data: &[u8], w: i32, h: i32, x: i32, y: i32) -> Raster {
        let mut r = Raster::new();
        r.write_straight(Rect::new(x, y, w, h), data);
        r
    }

    /// Fill `r` with one straight colour.
    pub fn fill(&mut self, r: Rect, c: [u8; 4]) {
        let p = premultiply(c);
        Raster::for_tiles_in(r, |tx, ty, lr| {
            if p[3] == 0 && !self.tiles.contains_key(&(tx, ty)) {
                return;
            }
            let t = self.tile_mut(tx, ty);
            for y in lr.y..lr.bottom() {
                for x in lr.x..lr.right() {
                    let i = ((y * TILE + x) * 4) as usize;
                    t.0[i..i + 4].copy_from_slice(&p);
                }
            }
        });
    }

    /// Shift all pixels by (dx, dy). Whole-tile moves just re-key tiles; other moves re-tile.
    pub fn shifted(&self, dx: i32, dy: i32) -> Raster {
        if dx % TILE == 0 && dy % TILE == 0 {
            let mut out = Raster::new();
            for (&(tx, ty), t) in &self.tiles {
                out.tiles.insert((tx + dx / TILE, ty + dy / TILE), t.clone());
            }
            return out;
        }
        let mut out = Raster::new();
        for (&(tx, ty), t) in &self.tiles {
            let r = Rect::new(tx * TILE, ty * TILE, TILE, TILE);
            out.write(r.translate(dx, dy), &t.0);
        }
        out.prune();
        out
    }

    /// Straight colour at (x, y).
    pub fn get_straight(&self, x: i32, y: i32) -> [u8; 4] {
        unpremultiply(self.get(x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_write_across_tiles() {
        let mut r = Raster::new();
        let rect = Rect::new(-10, 250, 300, 20);
        let data: Vec<u8> = (0..rect.w * rect.h).flat_map(|i| [(i % 251) as u8, 7, 9, 255]).collect();
        r.write(rect, &data);
        assert_eq!(r.read(rect), data);
        assert_eq!(r.get(-10, 250), [0, 7, 9, 255]);
        assert_eq!(r.bounds(), Some(rect));
        assert_eq!(r.tile_count(), 6);
        let s = r.shifted(5, -3);
        assert_eq!(s.bounds(), Some(rect.translate(5, -3)));
        assert_eq!(s.read(rect.translate(5, -3)), data);
    }

    #[test]
    fn transparent_writes_make_no_tiles_and_cow_works() {
        let mut r = Raster::new();
        r.write(Rect::new(0, 0, 10, 10), &vec![0u8; 400]);
        assert!(r.is_empty());
        r.fill(Rect::new(0, 0, 10, 10), [255, 0, 0, 255]);
        let snap = r.clone();
        r.put(0, 0, [0, 0, 255, 255]);
        assert_eq!(snap.get(0, 0), [255, 0, 0, 255], "the snapshot keeps its pixels");
        assert_eq!(r.get(0, 0), [0, 0, 255, 255]);
        r.fill(Rect::new(0, 0, 10, 10), [0, 0, 0, 0]);
        r.prune();
        assert!(r.is_empty());
    }
}
