//! Layers.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::blend::BlendMode;
use crate::geom::Rect;
use crate::raster::Raster;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn new_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// What a type layer says and how it looks. The pixels are re-drawn from this whenever it changes.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TextData {
    pub text: String,
    pub font: String,
    pub size: f32,
    pub color: [u8; 4],
    pub bold: bool,
    pub italic: bool,
    pub align: u8, // 0 left, 1 centre, 2 right
    pub line_spacing: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for TextData {
    fn default() -> Self {
        TextData {
            text: String::new(),
            font: String::new(),
            size: 48.0,
            color: [0, 0, 0, 255],
            bold: false,
            italic: false,
            align: 0,
            line_spacing: 1.2,
            x: 0.0,
            y: 0.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: u64,
    pub name: String,
    /// Pixels in layer coordinates; document position = layer position + (x, y).
    pub raster: Raster,
    pub x: i32,
    pub y: i32,
    pub visible: bool,
    /// 0..=1
    pub opacity: f32,
    /// 0..=1 (Photoshop's "Fill")
    pub fill: f32,
    pub blend: BlendMode,
    pub lock_alpha: bool,
    pub lock_pixels: bool,
    pub lock_position: bool,
    /// The opaque, locked bottom layer of a new picture (like Photoshop's Background).
    pub background: bool,
    pub text: Option<TextData>,
}

impl Layer {
    pub fn new(name: impl Into<String>) -> Self {
        Layer {
            id: new_id(),
            name: name.into(),
            raster: Raster::new(),
            x: 0,
            y: 0,
            visible: true,
            opacity: 1.0,
            fill: 1.0,
            blend: BlendMode::Normal,
            lock_alpha: false,
            lock_pixels: false,
            lock_position: false,
            background: false,
            text: None,
        }
    }

    pub fn background(w: i32, h: i32, color: [u8; 4]) -> Self {
        let mut l = Layer::new("Background");
        l.raster.fill(Rect::new(0, 0, w, h), [color[0], color[1], color[2], 255]);
        l.background = true;
        l
    }

    /// Pixel bounds in document coordinates.
    pub fn bounds(&self) -> Option<Rect> {
        self.raster.bounds().map(|r| r.translate(self.x, self.y))
    }

    /// Straight colour at a document position.
    pub fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        self.raster.get_straight(x - self.x, y - self.y)
    }

    pub fn effective_opacity(&self) -> u32 {
        if !self.visible {
            return 0;
        }
        (self.opacity.clamp(0.0, 1.0) * self.fill.clamp(0.0, 1.0) * 255.0).round() as u32
    }

    /// Read straight pixels of a document rectangle.
    pub fn read_doc(&self, r: Rect) -> Vec<u8> {
        self.raster.read_straight(r.translate(-self.x, -self.y))
    }

    /// Write straight pixels to a document rectangle.
    pub fn write_doc(&mut self, r: Rect, data: &[u8]) {
        let r = r.translate(-self.x, -self.y);
        self.raster.write_straight(r, data);
    }

    /// Bake the offset into the pixels (x = y = 0). Used before operations that need it.
    pub fn normalize_offset(&mut self) {
        if self.x != 0 || self.y != 0 {
            self.raster = self.raster.shifted(self.x, self.y);
            self.x = 0;
            self.y = 0;
        }
    }

    pub fn can_paint(&self) -> bool {
        !self.lock_pixels && self.text.is_none()
    }
}
