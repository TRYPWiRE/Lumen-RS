//! Rectangle, ellipse and line shapes, anti-aliased with tiny-skia, drawn onto a layer.

use crate::geom::Rect;
use crate::layer::Layer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Line,
}

#[derive(Clone, Copy, Debug)]
pub struct ShapeStyle {
    pub fill: Option<[u8; 4]>,
    pub stroke: Option<[u8; 4]>,
    pub width: f32,
}

fn paint(c: [u8; 4]) -> tiny_skia::Paint<'static> {
    let mut p = tiny_skia::Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

/// Draw a shape from a to b (document coordinates) onto `layer` with a normal blend.
pub fn draw(layer: &mut Layer, kind: ShapeKind, a: (f32, f32), b: (f32, f32), style: ShapeStyle) {
    let pad = style.width.ceil() as i32 + 2;
    let area = Rect::from_points(a.0.floor() as i32, a.1.floor() as i32, b.0.ceil() as i32, b.1.ceil() as i32).inflate(pad);
    if area.is_empty() || area.area() > 400_000_000 {
        return;
    }
    let Some(mut pm) = tiny_skia::Pixmap::new(area.w as u32, area.h as u32) else { return };
    // start from the layer's pixels so the shape blends over them
    let existing = layer.raster.read(area.translate(-layer.x, -layer.y));
    pm.data_mut().copy_from_slice(&existing);
    let (ax, ay, bx, by) = (a.0 - area.x as f32, a.1 - area.y as f32, b.0 - area.x as f32, b.1 - area.y as f32);
    let mut pb = tiny_skia::PathBuilder::new();
    match kind {
        ShapeKind::Rect | ShapeKind::Ellipse => {
            let Some(r) = tiny_skia::Rect::from_ltrb(ax.min(bx), ay.min(by), ax.max(bx).max(ax.min(bx) + 1.0),
                                                     ay.max(by).max(ay.min(by) + 1.0)) else { return };
            if kind == ShapeKind::Rect { pb.push_rect(r) } else { pb.push_oval(r) }
        }
        ShapeKind::Line => {
            pb.move_to(ax, ay);
            pb.line_to(bx, by);
        }
    }
    let Some(path) = pb.finish() else { return };
    let t = tiny_skia::Transform::identity();
    if kind != ShapeKind::Line {
        if let Some(f) = style.fill {
            pm.fill_path(&path, &paint(f), tiny_skia::FillRule::Winding, t, None);
        }
    }
    let stroke_col = if kind == ShapeKind::Line { style.stroke.or(style.fill) } else { style.stroke };
    if let Some(s) = stroke_col {
        let st = tiny_skia::Stroke { width: style.width.max(0.5), line_cap: tiny_skia::LineCap::Round,
                                     ..Default::default() };
        pm.stroke_path(&path, &paint(s), &st, t, None);
    }
    layer.raster.write(area.translate(-layer.x, -layer.y), pm.data());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_with_fill_and_stroke() {
        let mut l = Layer::new("S");
        draw(&mut l, ShapeKind::Rect, (10.0, 10.0), (50.0, 30.0),
             ShapeStyle { fill: Some([255, 0, 0, 255]), stroke: Some([0, 0, 255, 255]), width: 4.0 });
        assert_eq!(l.pixel(30, 20), [255, 0, 0, 255]);
        assert_eq!(l.pixel(10, 20), [0, 0, 255, 255]);
        assert_eq!(l.pixel(70, 20)[3], 0);
        let mut line = Layer::new("L");
        draw(&mut line, ShapeKind::Line, (0.0, 0.0), (40.0, 40.0), ShapeStyle { fill: None, stroke: Some([0, 0, 0, 255]), width: 3.0 });
        assert_eq!(line.pixel(20, 20)[3], 255);
    }
}
