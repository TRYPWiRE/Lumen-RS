//! Tool icons, drawn as vectors so they're sharp at any size and follow the theme's icon colour.

use egui::{epaint::PathShape, Color32, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use crate::tools::Tool;

pub fn tool(p: &Painter, r: Rect, t: Tool, c: Color32) {
    let s = r.width().min(r.height()) / 24.0;
    let at = |x: f32, y: f32| r.center() + Vec2::new((x - 12.0) * s, (y - 12.0) * s);
    let st = Stroke::new(1.6_f32 * s.max(0.7), c);
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), st));
    };
    let poly = |pts: &[(f32, f32)], fill: bool| {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| at(x, y)).collect();
        p.add(Shape::Path(PathShape { points: v, closed: true, fill: if fill { c } else { Color32::TRANSPARENT }, stroke: if fill { Stroke::NONE.into() } else { st.into() } }));
    };
    let dashed_rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let pts = vec![at(x0, y0), at(x1, y0), at(x1, y1), at(x0, y1), at(x0, y0)];
        p.extend(Shape::dashed_line(&pts, st, 2.5 * s, 2.0 * s));
    };
    match t {
        Tool::Move => {
            line(&[(12.0, 3.0), (12.0, 21.0)]);
            line(&[(3.0, 12.0), (21.0, 12.0)]);
            for (a, b, c2) in [((12.0, 3.0), (9.0, 6.0), (15.0, 6.0)), ((12.0, 21.0), (9.0, 18.0), (15.0, 18.0)),
                               ((3.0, 12.0), (6.0, 9.0), (6.0, 15.0)), ((21.0, 12.0), (18.0, 9.0), (18.0, 15.0))] {
                poly(&[a, b, c2], true);
            }
        }
        Tool::RectSelect => dashed_rect(4.0, 6.0, 20.0, 18.0),
        Tool::EllipseSelect => {
            let pts: Vec<Pos2> = (0..=40).map(|i| {
                let a = i as f32 / 40.0 * std::f32::consts::TAU;
                at(12.0 + 8.5 * a.cos(), 12.0 + 6.5 * a.sin())
            }).collect();
            p.extend(Shape::dashed_line(&pts, st, 2.5 * s, 2.0 * s));
        }
        Tool::Lasso => {
            let pts: Vec<Pos2> = (0..=36).map(|i| {
                let a = i as f32 / 36.0 * std::f32::consts::TAU;
                at(13.0 + 7.5 * a.cos(), 9.5 + 5.0 * a.sin())
            }).collect();
            p.add(Shape::line(pts, st));
            line(&[(7.0, 12.0), (6.0, 16.0), (8.0, 19.0), (6.0, 21.0)]);
        }
        Tool::Crop => {
            line(&[(7.0, 2.0), (7.0, 17.0), (22.0, 17.0)]);
            line(&[(2.0, 7.0), (17.0, 7.0), (17.0, 22.0)]);
        }
        Tool::Eyedropper => {
            line(&[(4.0, 20.0), (14.0, 10.0)]);
            poly(&[(13.0, 7.0), (17.0, 11.0), (21.0, 7.0), (17.0, 3.0)], true);
            line(&[(11.0, 9.0), (15.0, 13.0)]);
        }
        Tool::Brush => {
            poly(&[(20.0, 3.0), (21.0, 4.0), (12.0, 14.0), (10.0, 12.0)], true);
            poly(&[(9.0, 13.0), (11.0, 15.0), (9.0, 19.0), (4.0, 21.0), (5.5, 17.0)], true);
        }
        Tool::Pencil => {
            poly(&[(17.0, 3.0), (21.0, 7.0), (9.0, 19.0), (5.0, 15.0)], false);
            poly(&[(5.0, 15.0), (9.0, 19.0), (3.0, 21.0)], true);
        }
        Tool::Eraser => {
            poly(&[(14.0, 4.0), (21.0, 11.0), (12.0, 20.0), (5.0, 13.0)], false);
            poly(&[(5.0, 13.0), (9.5, 8.5), (16.5, 15.5), (12.0, 20.0)], true);
            line(&[(12.0, 20.0), (21.0, 20.0)]);
        }
        Tool::Bucket => {
            poly(&[(9.0, 4.0), (17.0, 12.0), (11.0, 18.0), (3.0, 10.0)], false);
            line(&[(3.0, 10.0), (17.0, 12.0)]);
            poly(&[(19.0, 13.0), (21.0, 17.0), (19.5, 19.0), (18.0, 17.0)], true);
        }
        Tool::Gradient => {
            for i in 0..8 {
                let x = 4.0 + i as f32 * 2.0;
                let a = (40 + i * 26) as u8;
                p.rect_filled(Rect::from_min_max(at(x, 6.0), at(x + 2.0, 18.0)), 0.0, c.gamma_multiply(a as f32 / 255.0));
            }
            p.rect_stroke(Rect::from_min_max(at(4.0, 6.0), at(20.0, 18.0)), 0.0, st, egui::StrokeKind::Middle);
        }
        Tool::Type => {
            line(&[(5.0, 7.0), (5.0, 4.0), (19.0, 4.0), (19.0, 7.0)]);
            line(&[(12.0, 4.0), (12.0, 20.0)]);
            line(&[(9.0, 20.0), (15.0, 20.0)]);
        }
        Tool::RectShape => {
            p.rect_filled(Rect::from_min_max(at(4.0, 6.0), at(20.0, 18.0)), 2.0 * s, c);
        }
        Tool::EllipseShape => {
            p.add(egui::epaint::EllipseShape { center: at(12.0, 12.0), radius: Vec2::new(8.5 * s, 6.5 * s), fill: c, stroke: Stroke::NONE });
        }
        Tool::Line => line(&[(4.0, 20.0), (20.0, 4.0)]),
        Tool::Hand => {
            for (i, h) in [7.0, 4.0, 4.5, 6.5].iter().enumerate() {
                let x = 8.0 + i as f32 * 3.0;
                line(&[(x, 13.0), (x, *h)]);
            }
            line(&[(6.0, 15.0), (4.0, 12.0)]);
            poly(&[(6.5, 12.0), (18.5, 12.0), (18.0, 17.0), (14.0, 21.0), (9.0, 21.0), (6.0, 16.0)], false);
        }
        Tool::Zoom => {
            p.circle_stroke(at(10.0, 10.0), 6.0 * s, st);
            line(&[(14.5, 14.5), (21.0, 21.0)]);
            line(&[(7.0, 10.0), (13.0, 10.0)]);
            line(&[(10.0, 7.0), (10.0, 13.0)]);
        }
    }
}

/// Eye for the layer visibility toggle.
pub fn eye(p: &Painter, r: Rect, on: bool, c: Color32) {
    let s = r.height() / 16.0;
    let at = |x: f32, y: f32| r.center() + Vec2::new((x - 8.0) * s, (y - 8.0) * s);
    if on {
        let top: Vec<Pos2> = (0..=16).map(|i| { let t = i as f32 / 16.0; at(2.0 + 12.0 * t, 8.0 - 4.5 * (t * std::f32::consts::PI).sin()) }).collect();
        let bot: Vec<Pos2> = (0..=16).map(|i| { let t = i as f32 / 16.0; at(2.0 + 12.0 * t, 8.0 + 4.5 * (t * std::f32::consts::PI).sin()) }).collect();
        p.add(Shape::line(top, Stroke::new(1.2_f32, c)));
        p.add(Shape::line(bot, Stroke::new(1.2_f32, c)));
        p.circle_filled(at(8.0, 8.0), 2.2 * s, c);
    } else {
        p.circle_filled(at(8.0, 8.0), 1.2 * s, c.gamma_multiply(0.4));
    }
}

/// Small padlock shown on locked layers.
pub fn lock(p: &Painter, r: Rect, c: Color32) {
    let s = r.height() / 16.0;
    let at = |x: f32, y: f32| r.center() + Vec2::new((x - 8.0) * s, (y - 8.0) * s);
    p.rect_filled(Rect::from_min_max(at(4.0, 8.0), at(12.0, 14.0)), 1.0, c);
    let arc: Vec<Pos2> = (0..=12).map(|i| { let a = std::f32::consts::PI * (1.0 + i as f32 / 12.0); at(8.0 + 2.8 * a.cos(), 8.0 + 3.5 * a.sin()) }).collect();
    p.add(Shape::line(arc, Stroke::new(1.4_f32 * s, c)));
}
