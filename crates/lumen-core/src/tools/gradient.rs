//! Gradient tool: linear or radial, foreground to background colour.

use crate::document::{DocState, EditError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientKind {
    Linear,
    Radial,
}

pub fn gradient(state: &mut DocState, a: (f32, f32), b: (f32, f32), c0: [u8; 4], c1: [u8; 4], kind: GradientKind,
                opacity: f32, reverse: bool) -> Result<(), EditError> {
    let (c0, c1) = if reverse { (c1, c0) } else { (c0, c1) };
    let mask = state.selection.clone();
    let r = state.selection_bounds();
    if r.is_empty() {
        return Err(EditError::Nothing("Nothing is selected."));
    }
    let l = state.active_layer_mut().ok_or(EditError::Nothing("No layer."))?;
    if !l.can_paint() {
        return Err(EditError::Locked("That layer is locked or is a type layer - rasterize it first."));
    }
    let keep_alpha = l.lock_alpha || l.background;
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = (dx * dx + dy * dy).max(1e-6);
    let len = len2.sqrt();
    let mut px = l.read_doc(r);
    let op = opacity.clamp(0.0, 1.0);
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        let x = (r.x + i as i32 % r.w) as f32 + 0.5;
        let y = (r.y + i as i32 / r.w) as f32 + 0.5;
        let t = match kind {
            GradientKind::Linear => ((x - a.0) * dx + (y - a.1) * dy) / len2,
            GradientKind::Radial => ((x - a.0).powi(2) + (y - a.1).powi(2)).sqrt() / len,
        }
        .clamp(0.0, 1.0);
        // a touch of noise hides banding in smooth gradients
        let n = (((x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663)) % 256) as f32 / 255.0 - 0.5;
        let col: [f32; 4] = std::array::from_fn(|k| c0[k] as f32 + (c1[k] as f32 - c0[k] as f32) * t + n * 0.8);
        let k = mask.as_ref().map_or(1.0, |m| m.get(r.x + i as i32 % r.w, r.y + i as i32 / r.w) as f32 / 255.0) * op;
        if k == 0.0 {
            continue;
        }
        let sa = col[3].clamp(0.0, 255.0) / 255.0 * k;
        let da = p[3] as f32 / 255.0;
        let oa = sa + da * (1.0 - sa);
        let a0 = p[3];
        for c in 0..3 {
            let v = if oa > 0.0 { (col[c] * sa + p[c] as f32 * da * (1.0 - sa)) / oa } else { 0.0 };
            p[c] = v.round().clamp(0.0, 255.0) as u8;
        }
        p[3] = if keep_alpha { a0 } else { (oa * 255.0).round() as u8 };
    }
    l.write_doc(r, &px);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_gradient_runs_from_a_to_b() {
        let mut s = DocState::new(100, 10, Some([255, 255, 255, 255]));
        gradient(&mut s, (0.0, 5.0), (100.0, 5.0), [0, 0, 0, 255], [255, 255, 255, 255], GradientKind::Linear, 1.0, false).unwrap();
        let l = &s.layers[0];
        assert!(l.pixel(1, 5)[0] < 6);
        assert!((l.pixel(50, 5)[0] as i32 - 128).abs() < 4);
        assert!(l.pixel(99, 5)[0] > 250);
    }
}
