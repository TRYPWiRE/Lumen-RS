//! A document: its current state plus history. Every step of history is a full `DocState`, but because tiles
//! and selection masks are shared, a step only costs the tiles that actually changed.

use std::path::PathBuf;
use std::sync::Arc;

use crate::blend::BlendMode;
use crate::composite::{merge_into, CompositeCache};
use crate::geom::Rect;
use crate::layer::Layer;
use crate::raster::Raster;
use crate::selection::{Mask, SelectOp};

pub const MAX_HISTORY: usize = 60;

#[derive(Clone, Debug)]
pub struct DocState {
    pub w: i32,
    pub h: i32,
    /// Bottom to top.
    pub layers: Vec<Layer>,
    pub active: usize,
    pub selection: Option<Arc<Mask>>,
    pub dpi: f32,
}

impl DocState {
    /// A new canvas; `background` = Some(colour) for an opaque Background layer, None for a transparent layer.
    pub fn new(w: i32, h: i32, background: Option<[u8; 4]>) -> Self {
        let layer = match background {
            Some(c) if c[3] > 0 => Layer::background(w, h, c),
            _ => Layer::new("Layer 1"),
        };
        DocState { w, h, layers: vec![layer], active: 0, selection: None, dpi: 72.0 }
    }

    pub fn rect(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    pub fn active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active)
    }

    pub fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        self.layers.get_mut(self.active)
    }

    /// The selection, or the whole canvas when nothing is selected.
    pub fn selection_or_all(&self) -> Mask {
        match &self.selection {
            Some(m) => (**m).clone(),
            None => Mask::full(self.w, self.h),
        }
    }

    pub fn selection_bounds(&self) -> Rect {
        match &self.selection {
            Some(m) => m.bounds().unwrap_or_default(),
            None => self.rect(),
        }
    }

    pub fn unique_name(&self, base: &str) -> String {
        for n in 1.. {
            let name = format!("{base} {n}");
            if !self.layers.iter().any(|l| l.name == name) {
                return name;
            }
        }
        unreachable!()
    }

    pub fn clamp_active(&mut self) {
        if self.layers.is_empty() {
            self.layers.push(Layer::new("Layer 1"));
        }
        self.active = self.active.min(self.layers.len() - 1);
    }
}

#[derive(Debug)]
pub enum EditError {
    Locked(&'static str),
    Nothing(&'static str),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::Locked(s) | EditError::Nothing(s) => f.write_str(s),
        }
    }
}

pub struct Document {
    pub state: DocState,
    history: Vec<(String, DocState)>,
    cursor: usize,
    saved_at: Option<usize>,
    pub name: String,
    pub path: Option<PathBuf>,
    /// For Select ▸ Reselect.
    pub last_selection: Option<Arc<Mask>>,
    pub cache: CompositeCache,
}

impl Document {
    pub fn new(name: impl Into<String>, state: DocState) -> Self {
        let mut d = Document {
            history: vec![("Open".into(), state.clone())],
            state,
            cursor: 0,
            saved_at: None,
            name: name.into(),
            path: None,
            last_selection: None,
            cache: CompositeCache::default(),
        };
        d.saved_at = Some(0);
        d
    }

    pub fn blank(name: impl Into<String>, w: i32, h: i32, background: Option<[u8; 4]>) -> Self {
        let mut d = Document::new(name, DocState::new(w, h, background));
        d.history[0].0 = "New".into();
        d
    }

    // ------------------------------------------------------------------ history
    /// Record the current state as a step called `label`.
    pub fn commit(&mut self, label: &str) {
        self.state.clamp_active();
        self.history.truncate(self.cursor + 1);
        if self.saved_at.map_or(false, |s| s > self.cursor) {
            self.saved_at = None;
        }
        self.history.push((label.to_string(), self.state.clone()));
        self.cursor = self.history.len() - 1;
        while self.history.len() > MAX_HISTORY {
            self.history.remove(0);
            self.cursor -= 1;
            self.saved_at = match self.saved_at {
                Some(0) | None => None,
                Some(s) => Some(s - 1),
            };
        }
    }

    /// Throw away changes made since the last step (e.g. a cancelled stroke or dialog preview).
    pub fn revert(&mut self) {
        self.state = self.history[self.cursor].1.clone();
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    pub fn undo(&mut self) -> bool {
        if !self.can_undo() {
            return false;
        }
        self.cursor -= 1;
        self.revert();
        true
    }

    pub fn redo(&mut self) -> bool {
        if !self.can_redo() {
            return false;
        }
        self.cursor += 1;
        self.revert();
        true
    }

    pub fn jump_to(&mut self, i: usize) {
        if i < self.history.len() {
            self.cursor = i;
            self.revert();
        }
    }

    pub fn history_labels(&self) -> impl Iterator<Item = &str> {
        self.history.iter().map(|(l, _)| l.as_str())
    }

    pub fn history_pos(&self) -> usize {
        self.cursor
    }

    pub fn undo_label(&self) -> Option<&str> {
        if self.can_undo() { Some(&self.history[self.cursor].0) } else { None }
    }

    pub fn redo_label(&self) -> Option<&str> {
        if self.can_redo() { Some(&self.history[self.cursor + 1].0) } else { None }
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_at != Some(self.cursor)
    }

    pub fn mark_saved(&mut self) {
        self.saved_at = Some(self.cursor);
    }

    pub fn mark_dirty(&mut self) {
        self.saved_at = None;
    }

    // ------------------------------------------------------------------ layers
    pub fn add_layer(&mut self, name: Option<String>) {
        let s = &mut self.state;
        let name = name.unwrap_or_else(|| s.unique_name("Layer"));
        let at = (s.active + 1).min(s.layers.len());
        s.layers.insert(at, Layer::new(name));
        s.active = at;
        self.commit("New Layer");
    }

    pub fn duplicate_layer(&mut self) {
        let s = &mut self.state;
        let Some(l) = s.active_layer() else { return };
        let mut copy = l.clone();
        copy.id = crate::layer::new_id();
        copy.name = format!("{} copy", l.name);
        copy.background = false;
        let at = s.active + 1;
        s.layers.insert(at, copy);
        s.active = at;
        self.commit("Duplicate Layer");
    }

    pub fn delete_layer(&mut self) -> Result<(), EditError> {
        let s = &mut self.state;
        if s.layers.len() <= 1 {
            return Err(EditError::Nothing("A picture needs at least one layer."));
        }
        s.layers.remove(s.active);
        s.active = s.active.saturating_sub(1);
        self.commit("Delete Layer");
        Ok(())
    }

    pub fn rename_layer(&mut self, i: usize, name: &str) {
        let name = name.trim();
        if let Some(l) = self.state.layers.get_mut(i) {
            if !name.is_empty() && l.name != name {
                l.name = name.chars().take(100).collect();
                self.commit("Rename Layer");
            }
        }
    }

    pub fn set_active(&mut self, i: usize) {
        if i < self.state.layers.len() {
            self.state.active = i;
        }
    }

    /// Move the active layer: "front", "forward", "backward", "back".
    pub fn arrange(&mut self, how: &str) {
        let s = &mut self.state;
        let n = s.layers.len();
        let from = s.active;
        if s.layers[from].background {
            return;
        }
        let bottom = if s.layers[0].background { 1 } else { 0 };
        let to = match how {
            "front" => n - 1,
            "forward" => (from + 1).min(n - 1),
            "backward" => from.saturating_sub(1).max(bottom),
            "back" => bottom,
            _ => from,
        };
        if to != from {
            let l = s.layers.remove(from);
            s.layers.insert(to, l);
            s.active = to;
            self.commit("Arrange");
        }
    }

    /// Move layer `from` to position `to` (drag and drop in the Layers panel).
    pub fn move_layer(&mut self, from: usize, to: usize) {
        let s = &mut self.state;
        if from >= s.layers.len() || to >= s.layers.len() || from == to || s.layers[from].background {
            return;
        }
        let to = if s.layers[0].background { to.max(1) } else { to };
        let l = s.layers.remove(from);
        s.layers.insert(to.min(s.layers.len()), l);
        s.active = to.min(s.layers.len() - 1);
        self.commit("Move Layer");
    }

    pub fn merge_down(&mut self) -> Result<(), EditError> {
        let s = &mut self.state;
        if s.active == 0 {
            return Err(EditError::Nothing("There's no layer below to merge into."));
        }
        let top = s.layers.remove(s.active);
        s.active -= 1;
        let below = &mut s.layers[s.active];
        if below.text.is_some() {
            below.text = None; // it becomes ordinary pixels
        }
        merge_into(below, &top);
        self.commit("Merge Down");
        Ok(())
    }

    pub fn merge_visible(&mut self) {
        let s = &mut self.state;
        let visible: Vec<usize> = (0..s.layers.len()).filter(|&i| s.layers[i].visible).collect();
        if visible.len() < 2 {
            return;
        }
        let base_i = visible[0];
        let mut base = s.layers[base_i].clone();
        base.text = None;
        if base.blend != BlendMode::Normal || base.opacity < 1.0 || base.fill < 1.0 {
            // bake the bottom layer's own look first
            let mut fresh = Layer::new(base.name.clone());
            fresh.background = base.background;
            merge_into(&mut fresh, &base);
            base = fresh;
        }
        for &i in &visible[1..] {
            let l = s.layers[i].clone();
            merge_into(&mut base, &l);
        }
        let mut out: Vec<Layer> = Vec::new();
        for (i, l) in s.layers.drain(..).enumerate() {
            if i == base_i {
                out.push(base.clone());
            } else if !visible.contains(&i) {
                out.push(l);
            }
        }
        s.active = out.iter().position(|l| l.id == base.id).unwrap_or(0);
        s.layers = out;
        self.commit("Merge Visible");
    }

    pub fn flatten_image(&mut self) {
        let s = &mut self.state;
        let mut bg = Layer::background(s.w, s.h, [255, 255, 255, 255]);
        for l in &s.layers {
            merge_into(&mut bg, l);
        }
        s.layers = vec![bg];
        s.active = 0;
        self.commit("Flatten Image");
    }

    pub fn background_to_layer(&mut self) {
        if let Some(l) = self.state.layers.get_mut(self.state.active) {
            if l.background {
                l.background = false;
                l.lock_alpha = false;
                l.lock_position = false;
                l.name = "Layer 0".into();
                self.commit("Layer from Background");
            }
        }
    }

    pub fn layer_to_background(&mut self) {
        let s = &mut self.state;
        if s.layers.iter().any(|l| l.background) {
            return;
        }
        let mut l = s.layers.remove(s.active);
        let mut bg = Layer::background(s.w, s.h, [255, 255, 255, 255]);
        l.text = None;
        merge_into(&mut bg, &l);
        bg.id = l.id;
        s.layers.insert(0, bg);
        s.active = 0;
        self.commit("Background from Layer");
    }

    /// Ctrl+J / Shift+Ctrl+J: the selected pixels (or the whole layer) to a new layer.
    pub fn layer_via_copy(&mut self, cut: bool) -> Result<(), EditError> {
        let s = &mut self.state;
        let Some(src) = s.active_layer().cloned() else { return Ok(()) };
        if cut && !src.can_paint() {
            return Err(EditError::Locked("That layer is locked."));
        }
        let mask = s.selection.clone();
        let mut nl = Layer::new(s.unique_name("Layer"));
        let r = match &mask {
            Some(m) => m.bounds().unwrap_or_default(),
            None => src.bounds().unwrap_or_default(),
        };
        if r.is_empty() {
            return Err(EditError::Nothing("Nothing is selected."));
        }
        let mut px = src.read_doc(r);
        if let Some(m) = &mask {
            apply_mask(&mut px, r, m);
        }
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            return Err(EditError::Nothing("The selected area is empty."));
        }
        nl.write_doc(r, &px);
        if cut {
            let l = &mut s.layers[s.active];
            erase_masked(l, r, mask.as_deref(), [255, 255, 255, 255]);
        }
        let at = s.active + 1;
        s.layers.insert(at, nl);
        s.active = at;
        self.commit(if cut { "Layer via Cut" } else { "Layer via Copy" });
        Ok(())
    }

    // ------------------------------------------------------------------ pixels
    /// Fill the selection (or everything) on the active layer with a colour.
    pub fn fill(&mut self, color: [u8; 4], label: &str) -> Result<(), EditError> {
        let s = &mut self.state;
        let mask = s.selection.clone();
        let r = s.selection_bounds();
        let l = s.active_layer_mut().ok_or(EditError::Nothing("No layer."))?;
        if !l.can_paint() {
            return Err(EditError::Locked("That layer is locked or is a type layer - rasterize it first."));
        }
        let mut px = l.read_doc(r);
        let keep_alpha = l.lock_alpha;
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            let (x, y) = (r.x + (i as i32 % r.w), r.y + (i as i32 / r.w));
            let m = mask.as_ref().map_or(255, |m| m.get(x, y)) as f32 / 255.0;
            if m == 0.0 {
                continue;
            }
            let a = p[3];
            for c in 0..4 {
                p[c] = (p[c] as f32 + (color[c] as f32 - p[c] as f32) * m).round() as u8;
            }
            if keep_alpha {
                p[3] = a;
            }
        }
        l.write_doc(r, &px);
        self.commit(label);
        Ok(())
    }

    /// Delete the selected pixels (Background layers become the background colour).
    pub fn clear(&mut self, background: [u8; 4]) -> Result<(), EditError> {
        let s = &mut self.state;
        let mask = s.selection.clone();
        let r = s.selection_bounds();
        let l = s.active_layer_mut().ok_or(EditError::Nothing("No layer."))?;
        if !l.can_paint() {
            return Err(EditError::Locked("That layer is locked."));
        }
        erase_masked(l, r, mask.as_deref(), background);
        self.commit("Clear");
        Ok(())
    }

    /// Run a pixel operation on the selected part of the active layer. `f` gets straight RGBA for the selection's
    /// bounding box and returns the new pixels; the result is blended through the selection's soft edges.
    pub fn apply_filter(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Vec<u8>, i32, i32),
    ) -> Result<(), EditError> {
        self.apply_filter_preview(f)?;
        self.commit(label);
        Ok(())
    }

    /// Put `px` (straight RGBA covering the whole canvas) on a new layer just above or below the active layer,
    /// keeping the active layer selected. Not recorded as a step: `commit` it, or `revert` to throw it away.
    pub fn add_effect_layer(&mut self, name: &str, blend: BlendMode, above: bool, px: &[u8]) -> Result<(), EditError> {
        let s = &mut self.state;
        let canvas = s.rect();
        if px.len() != (canvas.w * canvas.h * 4) as usize {
            return Err(EditError::Nothing("The effect returned the wrong size."));
        }
        if s.layers.is_empty() {
            return Err(EditError::Nothing("No layer."));
        }
        let mut l = Layer::new(s.unique_name(name));
        l.blend = blend;
        l.write_doc(canvas, px);
        l.raster.prune();
        let at = if above { s.active + 1 } else { s.active };
        s.layers.insert(at.min(s.layers.len()), l);
        if !above {
            s.active += 1;
        }
        Ok(())
    }

    /// Like `apply_filter` but without recording a step (for live previews; `revert` throws it away).
    pub fn apply_filter_preview(&mut self, f: impl FnOnce(&mut Vec<u8>, i32, i32)) -> Result<(), EditError> {
        let s = &mut self.state;
        let mask = s.selection.clone();
        let canvas = s.rect();
        let l = s.active_layer_mut().ok_or(EditError::Nothing("No layer."))?;
        if !l.can_paint() {
            return Err(EditError::Locked("That layer is locked or is a type layer - rasterize it first."));
        }
        let r = match &mask {
            Some(m) => m.bounds().unwrap_or_default(),
            None => canvas,
        };
        if r.is_empty() {
            return Err(EditError::Nothing("Nothing is selected."));
        }
        let before = l.read_doc(r);
        let mut after = before.clone();
        f(&mut after, r.w, r.h);
        if after.len() != before.len() {
            return Err(EditError::Nothing("The filter returned the wrong size."));
        }
        if let Some(m) = &mask {
            for (i, (a, b)) in after.chunks_exact_mut(4).zip(before.chunks_exact(4)).enumerate() {
                let k = m.get(r.x + (i as i32 % r.w), r.y + (i as i32 / r.w)) as f32 / 255.0;
                if k < 1.0 {
                    for c in 0..4 {
                        a[c] = (b[c] as f32 + (a[c] as f32 - b[c] as f32) * k).round() as u8;
                    }
                }
            }
        }
        if l.lock_alpha || l.background {
            for (a, b) in after.chunks_exact_mut(4).zip(before.chunks_exact(4)) {
                a[3] = b[3];
            }
        }
        l.write_doc(r, &after);
        l.raster.prune();
        Ok(())
    }

    // ------------------------------------------------------------------ selection
    pub fn select(&mut self, shape: Mask, op: SelectOp) {
        let new = Mask::combine(self.state.selection.as_deref(), shape, op).map(Arc::new);
        if let Some(old) = &self.state.selection {
            self.last_selection = Some(old.clone());
        }
        self.state.selection = new;
        self.commit(if self.state.selection.is_some() { "Select" } else { "Deselect" });
    }

    pub fn select_all(&mut self) {
        self.state.selection = Some(Arc::new(Mask::full(self.state.w, self.state.h)));
        self.commit("Select All");
    }

    pub fn deselect(&mut self) {
        if let Some(old) = self.state.selection.take() {
            self.last_selection = Some(old);
            self.commit("Deselect");
        }
    }

    pub fn reselect(&mut self) {
        if let Some(m) = self.last_selection.clone() {
            if m.w == self.state.w && m.h == self.state.h {
                self.state.selection = Some(m);
                self.commit("Reselect");
            }
        }
    }

    pub fn invert_selection(&mut self) {
        let s = &mut self.state;
        let inv = match &s.selection {
            Some(m) => m.inverted(),
            None => Mask::full(s.w, s.h),
        };
        s.selection = if inv.data.iter().any(|&v| v != 0) { Some(Arc::new(inv)) } else { None };
        self.commit("Inverse");
    }

    pub fn modify_selection(&mut self, label: &str, f: impl FnOnce(&Mask) -> Mask) {
        if let Some(m) = self.state.selection.clone() {
            let out = f(&m);
            self.state.selection = if out.data.iter().any(|&v| v != 0) { Some(Arc::new(out)) } else { None };
            self.commit(label);
        }
    }

    /// Ctrl+click on a layer thumbnail: select its pixels.
    pub fn select_layer_pixels(&mut self, i: usize) {
        let s = &mut self.state;
        let Some(l) = s.layers.get(i) else { return };
        let mut m = Mask::new(s.w, s.h);
        let px = l.read_doc(s.rect());
        for (d, p) in m.data.iter_mut().zip(px.chunks_exact(4)) {
            *d = p[3];
        }
        s.selection = if m.data.iter().any(|&v| v != 0) { Some(Arc::new(m)) } else { None };
        self.commit("Select Layer Pixels");
    }
}

/// Multiply straight pixels' alpha by the mask.
pub fn apply_mask(px: &mut [u8], r: Rect, m: &Mask) {
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        let k = m.get(r.x + (i as i32 % r.w), r.y + (i as i32 / r.w)) as u32;
        p[3] = crate::color::div255(p[3] as u32 * k) as u8;
    }
}

/// Erase masked pixels in `r` (document coordinates). Background / alpha-locked layers get `background` instead.
pub fn erase_masked(l: &mut Layer, r: Rect, mask: Option<&Mask>, background: [u8; 4]) {
    let mut px = l.read_doc(r);
    let solid = l.background || l.lock_alpha;
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        let k = mask.map_or(255, |m| m.get(r.x + (i as i32 % r.w), r.y + (i as i32 / r.w))) as f32 / 255.0;
        if k == 0.0 {
            continue;
        }
        if solid {
            for c in 0..3 {
                p[c] = (p[c] as f32 + (background[c] as f32 - p[c] as f32) * k).round() as u8;
            }
        } else {
            p[3] = (p[3] as f32 * (1.0 - k)).round() as u8;
        }
    }
    l.write_doc(r, &px);
    l.raster.prune();
}

/// Make an empty raster the size of the canvas (used by a few operations).
pub fn canvas_raster(w: i32, h: i32, color: [u8; 4]) -> Raster {
    let mut r = Raster::new();
    r.fill(Rect::new(0, 0, w, h), color);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composite::flatten;

    #[test]
    fn history_shares_tiles_and_undoes() {
        let mut d = Document::blank("t", 300, 200, Some([255, 255, 255, 255]));
        assert!(!d.is_dirty());
        d.add_layer(None);
        d.fill([255, 0, 0, 255], "Fill").unwrap();
        assert!(d.is_dirty());
        assert_eq!(flatten(&d.state)[0..4], [255, 0, 0, 255]);
        d.undo();
        assert_eq!(flatten(&d.state)[0..4], [255, 255, 255, 255]);
        d.redo();
        assert_eq!(flatten(&d.state)[0..4], [255, 0, 0, 255]);
        d.undo();
        d.undo();
        assert!(!d.is_dirty(), "back where it was saved");
        d.add_layer(Some("X".into()));
        assert!(!d.can_redo(), "a new step drops the redo branch");
        assert_eq!(d.history_labels().collect::<Vec<_>>(), vec!["New", "New Layer"]);
        for _ in 0..(MAX_HISTORY + 10) {
            d.select_all();
        }
        assert_eq!(d.history_labels().count(), MAX_HISTORY);
        assert!(d.is_dirty());
    }

    #[test]
    fn selection_limits_fill_and_layer_via_copy() {
        let mut d = Document::blank("t", 100, 100, Some([255, 255, 255, 255]));
        d.select(Mask::rect(100, 100, Rect::new(10, 10, 20, 20)), SelectOp::Replace);
        d.fill([0, 0, 255, 255], "Fill").unwrap();
        let f = flatten(&d.state);
        assert_eq!(&f[(15 * 100 + 15) * 4..(15 * 100 + 15) * 4 + 4], &[0, 0, 255, 255]);
        assert_eq!(&f[0..4], &[255, 255, 255, 255]);
        d.layer_via_copy(false).unwrap();
        assert_eq!(d.state.layers.len(), 2);
        assert_eq!(d.state.layers[1].bounds(), Some(Rect::new(10, 10, 20, 20)));
        d.state.active = 0;
        d.clear([255, 255, 255, 255]).unwrap();
        assert_eq!(d.state.layers[0].pixel(15, 15), [255, 255, 255, 255], "background clears to white");
        d.invert_selection();
        assert_eq!(d.state.selection.as_ref().unwrap().get(15, 15), 0);
        d.deselect();
        d.reselect();
        assert!(d.state.selection.is_some());
    }

    #[test]
    fn merge_and_flatten_keep_the_look() {
        let mut d = Document::blank("t", 64, 64, Some([200, 200, 200, 255]));
        d.add_layer(None);
        d.fill([255, 0, 0, 255], "Fill").unwrap();
        d.state.layers[1].opacity = 0.5;
        d.state.layers[1].blend = BlendMode::Multiply;
        d.commit("Layer Properties");
        let look = flatten(&d.state);
        d.merge_visible();
        assert_eq!(d.state.layers.len(), 1);
        assert_eq!(flatten(&d.state), look);
        d.undo();
        d.flatten_image();
        assert_eq!(flatten(&d.state), look);
        assert!(d.state.layers[0].background);
    }
}
