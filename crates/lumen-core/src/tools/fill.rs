//! Paint Bucket: flood fill by colour similarity, with a scanline fill so even huge areas are quick.

use crate::composite::flatten;
use crate::document::{DocState, EditError};
use crate::selection::Mask;

/// Which pixels match the colour at (x, y): `tolerance` 0..=255 per channel; `contiguous` = only connected ones.
pub fn flood_mask(px: &[u8], w: i32, h: i32, x: i32, y: i32, tolerance: u8, contiguous: bool) -> Mask {
    let mut m = Mask::new(w, h);
    if x < 0 || y < 0 || x >= w || y >= h {
        return m;
    }
    let at = |i: usize| [px[i * 4], px[i * 4 + 1], px[i * 4 + 2], px[i * 4 + 3]];
    let seed = at((y * w + x) as usize);
    let t = tolerance as i32;
    let close = |c: [u8; 4]| {
        // fully transparent pixels all count as the same colour
        if c[3] == 0 && seed[3] == 0 {
            return true;
        }
        (0..4).all(|i| (c[i] as i32 - seed[i] as i32).abs() <= t)
    };
    if !contiguous {
        for i in 0..(w * h) as usize {
            if close(at(i)) {
                m.data[i] = 255;
            }
        }
        return m;
    }
    let mut stack = vec![(x, y)];
    while let Some((sx, sy)) = stack.pop() {
        let row = (sy * w) as usize;
        if m.data[row + sx as usize] != 0 {
            continue;
        }
        let mut l = sx;
        while l > 0 && m.data[row + (l - 1) as usize] == 0 && close(at(row + (l - 1) as usize)) {
            l -= 1;
        }
        let mut r = sx;
        while r + 1 < w && m.data[row + (r + 1) as usize] == 0 && close(at(row + (r + 1) as usize)) {
            r += 1;
        }
        m.data[row + l as usize..=row + r as usize].fill(255);
        for ny in [sy - 1, sy + 1] {
            if ny < 0 || ny >= h {
                continue;
            }
            let nrow = (ny * w) as usize;
            let mut xx = l;
            while xx <= r {
                let i = nrow + xx as usize;
                if m.data[i] == 0 && close(at(i)) {
                    stack.push((xx, ny));
                    // skip the rest of this run, it will be filled from the pushed seed
                    while xx <= r && m.data[nrow + xx as usize] == 0 && close(at(nrow + xx as usize)) {
                        xx += 1;
                    }
                } else {
                    xx += 1;
                }
            }
        }
    }
    m
}

/// Fill at (x, y) on the active layer. `sample_all` samples the merged picture instead of the layer.
pub fn bucket(state: &mut DocState, x: i32, y: i32, color: [u8; 4], tolerance: u8, contiguous: bool, opacity: f32,
              sample_all: bool) -> Result<bool, EditError> {
    let rect = state.rect();
    if !rect.contains(x, y) {
        return Ok(false);
    }
    let (w, h) = (state.w, state.h);
    let src = if sample_all { flatten(state) } else {
        let l = state.active_layer().ok_or(EditError::Nothing("No layer."))?;
        l.read_doc(rect)
    };
    let mut m = flood_mask(&src, w, h, x, y, tolerance, contiguous);
    if let Some(sel) = &state.selection {
        for (a, b) in m.data.iter_mut().zip(&sel.data) {
            *a = (*a as u32 * *b as u32 / 255) as u8;
        }
    }
    let Some(b) = m.bounds() else { return Ok(false) };
    let l = state.active_layer_mut().ok_or(EditError::Nothing("No layer."))?;
    if !l.can_paint() {
        return Err(EditError::Locked("That layer is locked or is a type layer - rasterize it first."));
    }
    let keep_alpha = l.lock_alpha || l.background;
    let mut px = l.read_doc(b);
    let op = opacity.clamp(0.0, 1.0);
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        let k = m.get(b.x + i as i32 % b.w, b.y + i as i32 / b.w) as f32 / 255.0 * op;
        if k == 0.0 {
            continue;
        }
        let a0 = p[3];
        // normal "over" blend of the fill colour
        let sa = color[3] as f32 / 255.0 * k;
        let da = p[3] as f32 / 255.0;
        let oa = sa + da * (1.0 - sa);
        for c in 0..3 {
            let v = if oa > 0.0 { (color[c] as f32 * sa + p[c] as f32 * da * (1.0 - sa)) / oa } else { 0.0 };
            p[c] = v.round().clamp(0.0, 255.0) as u8;
        }
        p[3] = if keep_alpha { a0 } else { (oa * 255.0).round() as u8 };
    }
    l.write_doc(b, &px);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Rect;

    #[test]
    fn contiguous_fill_stops_at_edges() {
        let (w, h) = (20, 10);
        let mut px = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            let i = ((y * w + 10) * 4) as usize;
            px[i..i + 3].copy_from_slice(&[0, 0, 0]); // a black wall at x = 10
        }
        let m = flood_mask(&px, w, h, 2, 2, 10, true);
        assert_eq!(m.bounds(), Some(Rect::new(0, 0, 10, 10)));
        let all = flood_mask(&px, w, h, 2, 2, 10, false);
        assert_eq!(all.data.iter().filter(|&&v| v == 255).count(), 190);
    }

    #[test]
    fn bucket_on_layer() {
        let mut s = DocState::new(30, 30, Some([255, 255, 255, 255]));
        assert!(bucket(&mut s, 5, 5, [255, 0, 0, 255], 32, true, 1.0, false).unwrap());
        assert_eq!(s.layers[0].pixel(29, 29), [255, 0, 0, 255]);
    }
}
