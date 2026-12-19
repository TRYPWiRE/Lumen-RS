//! One open picture: the document plus how it's shown (zoom, scroll, GPU textures of the composited tiles,
//! marching ants).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui::{Color32, ColorImage, Pos2, Rect as ERect, Shape, Stroke, TextureHandle, TextureOptions, Vec2};
use lumen_core::{Document, Mask, TILE};

pub const ZOOMS: &[f32] = &[
    1.0 / 32.0, 1.0 / 24.0, 1.0 / 16.0, 1.0 / 12.0, 1.0 / 8.0, 1.0 / 6.0, 0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0, 1.0, 1.5,
    2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0, 64.0,
];

pub struct View {
    pub doc: Document,
    pub id: u64,
    pub zoom: f32,
    /// Offset of the picture's centre from the middle of the canvas area, in screen points.
    pub pan: Vec2,
    pub fit_pending: bool,
    /// Where the canvas area was last frame.
    pub viewport: ERect,
    /// Screen pixels per point (Windows display scaling).
    pub ppp: f32,
    textures: HashMap<(i32, i32), TextureHandle>,
    stale: HashSet<(i32, i32)>,
    size: (i32, i32),
    /// The selection the outline was made for (kept alive so it can be compared by pointer) and the outline.
    ants: Option<(Arc<Mask>, Arc<Vec<[Pos2; 2]>>)>,
}

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

const TEX: TextureOptions = TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(egui::TextureFilter::Linear),
};

impl View {
    pub fn new(doc: Document) -> View {
        View {
            doc,
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit_pending: true,
            viewport: ERect::NOTHING,
            ppp: 1.0,
            textures: HashMap::new(),
            stale: HashSet::new(),
            size: (0, 0),
            ants: None,
        }
    }

    pub fn title(&self) -> String {
        format!("{}{}", self.doc.name, if self.doc.is_dirty() { " •" } else { "" })
    }

    // ------------------------------------------------------------------ coordinates
    /// Top-left of the picture on screen, on a whole physical pixel (so 100% is pixel-exact).
    pub fn origin(&self) -> Pos2 {
        let s = &self.doc.state;
        let o = self.viewport.center() + self.pan - Vec2::new(s.w as f32, s.h as f32) * self.zoom * 0.5;
        let k = self.ppp.max(0.5);
        Pos2::new((o.x * k).round() / k, (o.y * k).round() / k)
    }

    pub fn to_doc(&self, p: Pos2) -> (f32, f32) {
        let o = self.origin();
        ((p.x - o.x) / self.zoom, (p.y - o.y) / self.zoom)
    }

    pub fn to_screen(&self, x: f32, y: f32) -> Pos2 {
        self.origin() + Vec2::new(x, y) * self.zoom
    }

    pub fn canvas_rect(&self) -> ERect {
        let s = &self.doc.state;
        ERect::from_min_size(self.origin(), Vec2::new(s.w as f32, s.h as f32) * self.zoom)
    }

    pub fn fit_zoom(&self, allow_enlarge: bool) -> f32 {
        let s = &self.doc.state;
        let avail = self.viewport.size() - Vec2::splat(40.0);
        let z = (avail.x / s.w as f32).min(avail.y / s.h as f32).max(1.0 / 64.0);
        if allow_enlarge { z.min(64.0) } else { z.min(1.0) }
    }

    pub fn fit(&mut self, allow_enlarge: bool) {
        self.zoom = self.fit_zoom(allow_enlarge);
        self.pan = Vec2::ZERO;
    }

    /// Zoom to `z`, keeping the picture point under `anchor` (screen) where it is.
    pub fn zoom_to(&mut self, z: f32, anchor: Pos2) {
        let z = z.clamp(1.0 / 64.0, 64.0);
        let (dx, dy) = self.to_doc(anchor);
        self.zoom = z;
        let now = self.to_screen(dx, dy);
        self.pan += anchor - now;
        self.clamp_pan();
    }

    pub fn zoom_step(&mut self, dir: i32, anchor: Pos2) {
        let z = if dir > 0 {
            ZOOMS.iter().copied().find(|&z| z > self.zoom * 1.001).unwrap_or(64.0)
        } else {
            ZOOMS.iter().rev().copied().find(|&z| z < self.zoom / 1.001).unwrap_or(1.0 / 64.0)
        };
        self.zoom_to(z, anchor);
    }

    /// Keep at least part of the picture on screen.
    pub fn clamp_pan(&mut self) {
        let s = &self.doc.state;
        let half = Vec2::new(s.w as f32, s.h as f32) * self.zoom * 0.5 + self.viewport.size() * 0.5 - Vec2::splat(48.0);
        self.pan = self.pan.clamp(-half.max(Vec2::ZERO), half.max(Vec2::ZERO));
    }

    // ------------------------------------------------------------------ drawing
    /// Composite what changed and upload the visible tiles that are out of date.
    pub fn sync(&mut self, ctx: &egui::Context) {
        self.ppp = ctx.pixels_per_point();
        let s = &self.doc.state;
        if self.size != (s.w, s.h) {
            self.size = (s.w, s.h);
            self.textures.clear();
            self.stale.clear();
            self.doc.cache.clear();
        }
        let changed = self.doc.cache.update(&self.doc.state);
        self.stale.extend(changed);
        let (nx, ny) = lumen_core::composite::tiles_across(&self.doc.state);
        self.textures.retain(|&(x, y), _| x < nx && y < ny);
        // upload only what's on screen; the rest waits until it's scrolled into view
        let vis = self.visible_tiles();
        for k in vis {
            if self.stale.contains(&k) || !self.textures.contains_key(&k) {
                if let Some(t) = self.doc.cache.tile(k.0, k.1) {
                    let img = ColorImage::from_rgba_premultiplied([TILE as usize, TILE as usize], &t.0);
                    match self.textures.get_mut(&k) {
                        Some(h) => h.set(img, TEX),
                        None => {
                            let h = ctx.load_texture(format!("doc{}-{}-{}", self.id, k.0, k.1), img, TEX);
                            self.textures.insert(k, h);
                        }
                    }
                    self.stale.remove(&k);
                }
            }
        }
    }

    fn visible_tiles(&self) -> Vec<(i32, i32)> {
        let s = &self.doc.state;
        let (x0, y0) = self.to_doc(self.viewport.min);
        let (x1, y1) = self.to_doc(self.viewport.max);
        let t = TILE as f32;
        let (nx, ny) = lumen_core::composite::tiles_across(s);
        let tx0 = ((x0 / t).floor() as i32).clamp(0, nx);
        let tx1 = ((x1 / t).ceil() as i32).clamp(0, nx);
        let ty0 = ((y0 / t).floor() as i32).clamp(0, ny);
        let ty1 = ((y1 / t).ceil() as i32).clamp(0, ny);
        (ty0..ty1).flat_map(|y| (tx0..tx1).map(move |x| (x, y))).collect()
    }

    pub fn paint(&mut self, painter: &egui::Painter, checker: &TextureHandle, time: f64) {
        let s = &self.doc.state;
        let canvas = self.canvas_rect();
        // drop shadow and the transparency checkerboard (8px squares on screen)
        painter.rect_filled(canvas.translate(Vec2::new(3.0, 3.0)), 0.0, Color32::from_black_alpha(70));
        let vis = canvas.intersect(self.viewport);
        if vis.is_positive() {
            let uv = ERect::from_min_max(
                Pos2::new((vis.min.x - canvas.min.x) / 16.0, (vis.min.y - canvas.min.y) / 16.0),
                Pos2::new((vis.max.x - canvas.min.x) / 16.0, (vis.max.y - canvas.min.y) / 16.0),
            );
            painter.image(checker.id(), vis, uv, Color32::WHITE);
        }
        let t = TILE as f32;
        for k in self.visible_tiles() {
            let Some(tex) = self.textures.get(&k) else { continue };
            let x0 = k.0 as f32 * t;
            let y0 = k.1 as f32 * t;
            let w = (s.w as f32 - x0).min(t);
            let h = (s.h as f32 - y0).min(t);
            let r = ERect::from_min_max(self.to_screen(x0, y0), self.to_screen(x0 + w, y0 + h));
            painter.image(tex.id(), r, ERect::from_min_max(Pos2::ZERO, Pos2::new(w / t, h / t)), Color32::WHITE);
        }
        // pixel grid when zoomed right in
        if self.zoom >= 12.0 {
            let (x0, y0) = self.to_doc(vis.min);
            let (x1, y1) = self.to_doc(vis.max);
            let stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(128, 128, 128, 60));
            for x in (x0.floor().max(0.0) as i32)..=(x1.ceil().min(s.w as f32) as i32) {
                let sx = self.to_screen(x as f32, 0.0).x;
                painter.line_segment([Pos2::new(sx, vis.min.y), Pos2::new(sx, vis.max.y)], stroke);
            }
            for y in (y0.floor().max(0.0) as i32)..=(y1.ceil().min(s.h as f32) as i32) {
                let sy = self.to_screen(0.0, y as f32).y;
                painter.line_segment([Pos2::new(vis.min.x, sy), Pos2::new(vis.max.x, sy)], stroke);
            }
        }
        if let Some(sel) = self.doc.state.selection.clone() {
            self.paint_ants(painter, &sel, time);
        }
    }

    fn paint_ants(&mut self, painter: &egui::Painter, sel: &Arc<Mask>, time: f64) {
        let segs = match &self.ants {
            Some((k, s)) if Arc::ptr_eq(k, sel) => s.clone(),
            _ => {
                let mut v: Vec<[Pos2; 2]> = sel.outline().into_iter()
                    .map(|((a, b), (c, d))| [Pos2::new(a as f32, b as f32), Pos2::new(c as f32, d as f32)]).collect();
                if v.len() > 150_000 {
                    // far too detailed to draw: show its bounds instead
                    v = match sel.bounds() {
                        Some(r) => {
                            let (a, b, c, d) = (r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32);
                            vec![[Pos2::new(a, b), Pos2::new(c, b)], [Pos2::new(c, b), Pos2::new(c, d)],
                                 [Pos2::new(c, d), Pos2::new(a, d)], [Pos2::new(a, d), Pos2::new(a, b)]]
                        }
                        None => vec![],
                    };
                }
                let s = Arc::new(v);
                self.ants = Some((sel.clone(), s.clone()));
                s
            }
        };
        let offset = ((time * 16.0) % 8.0) as f32;
        let clip = self.viewport.expand(2.0);
        let mut shapes = Vec::new();
        for seg in segs.iter() {
            let a = self.to_screen(seg[0].x, seg[0].y);
            let b = self.to_screen(seg[1].x, seg[1].y);
            if !clip.intersects(ERect::from_two_pos(a, b)) {
                continue;
            }
            let (a, b) = (snap(a), snap(b));
            shapes.push(Shape::line_segment([a, b], Stroke::new(1.0_f32, Color32::BLACK)));
            // dashes are aligned to the picture so they line up between segments
            let start = (seg[0].x + seg[0].y) * self.zoom;
            shapes.extend(Shape::dashed_line_with_offset(&[a, b], Stroke::new(1.0_f32, Color32::WHITE), &[4.0], &[4.0],
                                                         (start + offset).rem_euclid(8.0)));
        }
        painter.extend(shapes);
    }

    /// Forget GPU textures (e.g. when the tab is closed).
    pub fn release(&mut self) {
        self.textures.clear();
    }
}

fn snap(p: Pos2) -> Pos2 {
    Pos2::new(p.x.round() + 0.5, p.y.round() + 0.5)
}

/// The tiny repeating texture behind see-through pixels.
pub fn checker_texture(ctx: &egui::Context) -> TextureHandle {
    let mut img = ColorImage::new([16, 16], Color32::WHITE);
    for y in 0..16 {
        for x in 0..16 {
            if (x / 8 + y / 8) % 2 == 1 {
                img.pixels[y * 16 + x] = Color32::from_gray(204);
            }
        }
    }
    ctx.load_texture("checker", img, TextureOptions {
        magnification: egui::TextureFilter::Nearest,
        minification: egui::TextureFilter::Nearest,
        wrap_mode: egui::TextureWrapMode::Repeat,
        mipmap_mode: None,
    })
}
