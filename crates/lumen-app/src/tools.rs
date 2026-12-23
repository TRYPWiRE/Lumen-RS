//! The toolbox: what each tool does with the mouse on the canvas.

use egui::{Color32, Key, Modifiers, Pos2, Rect as ERect, Stroke as EStroke, Vec2};
use lumen_core::tools::{fill, gradient, paint, shapes, text};
use lumen_core::{Layer, Mask, Rect, SelectOp, TextData};

use crate::settings::Settings;
use crate::view::View;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Move,
    RectSelect,
    EllipseSelect,
    Lasso,
    Crop,
    Eyedropper,
    Brush,
    Pencil,
    Eraser,
    Bucket,
    Gradient,
    Type,
    RectShape,
    EllipseShape,
    Line,
    Hand,
    Zoom,
}

/// Toolbar groups (like Photoshop's flyouts). The first tool is the default for the group.
pub const GROUPS: &[&[Tool]] = &[
    &[Tool::Move],
    &[Tool::RectSelect, Tool::EllipseSelect],
    &[Tool::Lasso],
    &[Tool::Crop],
    &[Tool::Eyedropper],
    &[Tool::Brush, Tool::Pencil],
    &[Tool::Eraser],
    &[Tool::Bucket, Tool::Gradient],
    &[Tool::Type],
    &[Tool::RectShape, Tool::EllipseShape, Tool::Line],
    &[Tool::Hand],
    &[Tool::Zoom],
];

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Move => "Move Tool",
            Tool::RectSelect => "Rectangular Marquee Tool",
            Tool::EllipseSelect => "Elliptical Marquee Tool",
            Tool::Lasso => "Lasso Tool",
            Tool::Crop => "Crop Tool",
            Tool::Eyedropper => "Eyedropper Tool",
            Tool::Brush => "Brush Tool",
            Tool::Pencil => "Pencil Tool",
            Tool::Eraser => "Eraser Tool",
            Tool::Bucket => "Paint Bucket Tool",
            Tool::Gradient => "Gradient Tool",
            Tool::Type => "Horizontal Type Tool",
            Tool::RectShape => "Rectangle Tool",
            Tool::EllipseShape => "Ellipse Tool",
            Tool::Line => "Line Tool",
            Tool::Hand => "Hand Tool",
            Tool::Zoom => "Zoom Tool",
        }
    }

    pub fn key(self) -> Key {
        match self {
            Tool::Move => Key::V,
            Tool::RectSelect | Tool::EllipseSelect => Key::M,
            Tool::Lasso => Key::L,
            Tool::Crop => Key::C,
            Tool::Eyedropper => Key::I,
            Tool::Brush | Tool::Pencil => Key::B,
            Tool::Eraser => Key::E,
            Tool::Bucket | Tool::Gradient => Key::G,
            Tool::Type => Key::T,
            Tool::RectShape | Tool::EllipseShape | Tool::Line => Key::U,
            Tool::Hand => Key::H,
            Tool::Zoom => Key::Z,
        }
    }

    fn uses_size(self) -> bool {
        matches!(self, Tool::Brush | Tool::Pencil | Tool::Eraser)
    }
}

enum Drag {
    None,
    Pan { start: Pos2, pan: Vec2 },
    Marquee { a: (f32, f32), b: (f32, f32), op: SelectOp },
    Lasso { pts: Vec<(f32, f32)>, op: SelectOp },
    Crop { a: (f32, f32), b: (f32, f32) },
    Paint(Box<paint::Stroke>),
    Gradient { a: (f32, f32), b: (f32, f32) },
    Shape { a: (f32, f32), b: (f32, f32) },
    Move { start: (f32, f32), x: i32, y: i32, moved: bool },
}

/// A type layer being edited.
pub struct TypeEdit {
    pub layer_id: u64,
    pub is_new: bool,
    pub before: Option<TextData>,
    /// The text box takes the keyboard once, when editing starts.
    pub focused: bool,
}

pub struct ToolState {
    pub tool: Tool,
    /// The tool each group shows.
    pub group_choice: Vec<Tool>,
    pub select_op: SelectOp,
    pub feather: i32,
    pub gradient_radial: bool,
    pub gradient_reverse: bool,
    drag: Drag,
    pub crop: Option<Rect>,
    pub typing: Option<TypeEdit>,
    pub cursor_doc: Option<(f32, f32)>,
    last_paint: Option<(f32, f32)>,
    pub message: Option<String>,
}

impl Default for ToolState {
    fn default() -> Self {
        ToolState {
            tool: Tool::Brush,
            group_choice: GROUPS.iter().map(|g| g[0]).collect(),
            select_op: SelectOp::Replace,
            feather: 0,
            gradient_radial: false,
            gradient_reverse: false,
            drag: Drag::None,
            crop: None,
            typing: None,
            cursor_doc: None,
            last_paint: None,
            message: None,
        }
    }
}

/// What a finished interaction needs the app to do.
pub enum Outcome {
    Nothing,
    /// Sampled a colour (foreground, or background with Alt).
    Picked([u8; 4], bool),
}

fn op_from(m: Modifiers, default: SelectOp) -> SelectOp {
    match (m.shift, m.alt) {
        (true, true) => SelectOp::Intersect,
        (true, false) => SelectOp::Add,
        (false, true) => SelectOp::Subtract,
        _ => default,
    }
}

fn rect_of(a: (f32, f32), b: (f32, f32)) -> Rect {
    Rect::from_points(a.0.min(b.0).floor() as i32, a.1.min(b.1).floor() as i32,
                      a.0.max(b.0).ceil() as i32, a.1.max(b.1).ceil() as i32)
}

/// Shift makes squares/circles and 45° lines.
fn constrain(a: (f32, f32), b: (f32, f32), square: bool, line: bool) -> (f32, f32) {
    if line {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let ang = dy.atan2(dx);
        let snap = (ang / std::f32::consts::FRAC_PI_4).round() * std::f32::consts::FRAC_PI_4;
        let len = (dx * dx + dy * dy).sqrt();
        return (a.0 + len * snap.cos(), a.1 + len * snap.sin());
    }
    if square {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let s = dx.abs().max(dy.abs());
        return (a.0 + s * dx.signum(), a.1 + s * dy.signum());
    }
    b
}

impl ToolState {
    pub fn set_tool(&mut self, t: Tool) {
        if self.tool != t {
            self.drag = Drag::None;
            if t != Tool::Crop {
                self.crop = None;
            }
        }
        self.tool = t;
        if let Some(gi) = GROUPS.iter().position(|g| g.contains(&t)) {
            self.group_choice[gi] = t;
        }
    }

    pub fn dragging(&self) -> bool {
        !matches!(self.drag, Drag::None)
    }

    /// Stop whatever is in progress (Esc, switching documents).
    pub fn cancel(&mut self, view: Option<&mut View>) {
        if let Some(v) = view {
            if matches!(self.drag, Drag::Paint(_) | Drag::Move { .. }) {
                v.doc.revert();
            }
        }
        self.drag = Drag::None;
        self.crop = None;
    }

    /// Handle the mouse on the canvas. `resp` covers the whole canvas area.
    pub fn handle(&mut self, view: &mut View, resp: &egui::Response, ui: &egui::Ui, s: &Settings, space_held: bool) -> Outcome {
        let mods = ui.input(|i| i.modifiers);
        let pointer = resp.hover_pos().or(resp.interact_pointer_pos());
        self.cursor_doc = pointer.map(|p| view.to_doc(p));
        let tool = if space_held && !matches!(self.drag, Drag::Paint(_)) { Tool::Hand } else { self.tool };

        // middle-button drag always pans
        if resp.dragged_by(egui::PointerButton::Middle) {
            view.pan += resp.drag_delta();
            view.clamp_pan();
            return Outcome::Nothing;
        }

        if resp.drag_started_by(egui::PointerButton::Primary) || (resp.clicked() && !matches!(tool, Tool::Hand)) {
            // start where the button went down, not where the drag was noticed
            let origin = ui.input(|i| i.pointer.press_origin());
            if let Some(p) = origin.or(resp.interact_pointer_pos()) {
                if let Some(o) = self.press(view, tool, p, mods, s) {
                    return o;
                }
            }
        }
        let active = !matches!(self.drag, Drag::None | Drag::Pan { .. });
        if resp.dragged_by(egui::PointerButton::Primary) || (resp.drag_stopped() && active) {
            // every mouse position since the last frame (including the release frame), so fast strokes keep their shape
            let moves: Vec<Pos2> = ui.input(|i| i.events.iter().filter_map(|e| match e {
                egui::Event::PointerMoved(p) => Some(*p),
                _ => None,
            }).collect());
            if matches!(self.drag, Drag::Paint(_) | Drag::Lasso { .. }) && !moves.is_empty() {
                for p in moves {
                    self.drag_to(view, p, mods);
                }
            } else if let Some(p) = resp.interact_pointer_pos() {
                self.drag_to(view, p, mods);
            }
        }
        if resp.drag_stopped() || (resp.clicked() && !matches!(self.drag, Drag::None)) {
            self.release(view, s);
        }
        Outcome::Nothing
    }

    fn press(&mut self, view: &mut View, tool: Tool, p: Pos2, mods: Modifiers, s: &Settings) -> Option<Outcome> {
        let d = view.to_doc(p);
        self.message = None;
        match tool {
            Tool::Hand => self.drag = Drag::Pan { start: p, pan: view.pan },
            Tool::Zoom => {
                view.zoom_step(if mods.alt { -1 } else { 1 }, p);
            }
            Tool::RectSelect | Tool::EllipseSelect => {
                self.drag = Drag::Marquee { a: d, b: d, op: op_from(mods, self.select_op) };
            }
            Tool::Lasso => self.drag = Drag::Lasso { pts: vec![d], op: op_from(mods, self.select_op) },
            Tool::Crop => self.drag = Drag::Crop { a: d, b: d },
            Tool::Eyedropper => {
                let (x, y) = (d.0.floor() as i32, d.1.floor() as i32);
                if view.doc.state.rect().contains(x, y) {
                    let px = lumen_core::io::flat_region(&view.doc.state, Rect::new(x, y, 1, 1));
                    return Some(Outcome::Picked([px[0], px[1], px[2], 255], mods.alt));
                }
            }
            Tool::Brush | Tool::Pencil | Tool::Eraser => {
                let st = &view.doc.state;
                match st.active_layer() {
                    Some(l) if l.text.is_some() => self.message = Some("This is a type layer - choose Layer › Rasterize › Type to paint on it.".into()),
                    Some(l) if !l.can_paint() => self.message = Some("This layer is locked.".into()),
                    Some(l) if !l.visible => self.message = Some("This layer is hidden - show it to paint on it.".into()),
                    _ => {}
                }
                let settings = paint::BrushSettings {
                    size: s.brush_size,
                    hardness: if tool == Tool::Pencil { 1.0 } else { s.brush_hardness },
                    opacity: s.brush_opacity,
                    color: s.fg,
                    background: s.bg,
                    kind: match tool {
                        Tool::Pencil => paint::StrokeKind::Pencil,
                        Tool::Eraser => paint::StrokeKind::Eraser,
                        _ => paint::StrokeKind::Brush,
                    },
                };
                if let Some(mut stroke) = paint::Stroke::begin(&view.doc.state, settings) {
                    // Shift+click: a straight line from the last point painted
                    if mods.shift {
                        if let Some(lp) = self.last_paint {
                            stroke.to(&mut view.doc.state, lp.0, lp.1);
                        }
                    }
                    stroke.to(&mut view.doc.state, d.0, d.1);
                    self.drag = Drag::Paint(Box::new(stroke));
                    self.last_paint = Some(d);
                }
            }
            Tool::Bucket => {
                let (x, y) = (d.0.floor() as i32, d.1.floor() as i32);
                match fill::bucket(&mut view.doc.state, x, y, s.fg, s.tolerance, s.contiguous, s.brush_opacity, s.sample_all) {
                    Ok(true) => view.doc.commit("Paint Bucket"),
                    Ok(false) => {}
                    Err(e) => {
                        view.doc.revert();
                        self.message = Some(e.to_string());
                    }
                }
            }
            Tool::Gradient => self.drag = Drag::Gradient { a: d, b: d },
            Tool::RectShape | Tool::EllipseShape | Tool::Line => self.drag = Drag::Shape { a: d, b: d },
            Tool::Move => {
                match view.doc.state.active_layer() {
                    Some(l) if l.lock_position || l.background => {
                        self.message = Some(if l.background { "The Background can't be moved - make it a normal layer first (Layer › New › Layer from Background).".into() } else { "This layer's position is locked.".into() });
                    }
                    Some(l) => self.drag = Drag::Move { start: d, x: l.x, y: l.y, moved: false },
                    None => {}
                }
            }
            Tool::Type => self.type_click(view, d, s),
        }
        None
    }

    fn drag_to(&mut self, view: &mut View, p: Pos2, mods: Modifiers) {
        let d = view.to_doc(p);
        match &mut self.drag {
            Drag::Pan { start, pan } => {
                view.pan = *pan + (p - *start);
                view.clamp_pan();
            }
            Drag::Marquee { a, b, .. } => *b = constrain(*a, d, mods.shift && self.tool != Tool::Lasso, false),
            Drag::Lasso { pts, .. } => {
                if pts.last().map_or(true, |l| (l.0 - d.0).abs() + (l.1 - d.1).abs() > 0.5 / view.zoom.max(0.01)) {
                    pts.push(d);
                }
            }
            Drag::Crop { b, .. } => *b = d,
            Drag::Paint(stroke) => {
                stroke.to(&mut view.doc.state, d.0, d.1);
                self.last_paint = Some(d);
            }
            Drag::Gradient { a, b } => *b = constrain(*a, d, false, mods.shift),
            Drag::Shape { a, b } => *b = constrain(*a, d, mods.shift && self.tool != Tool::Line, mods.shift && self.tool == Tool::Line),
            Drag::Move { start, x, y, moved } => {
                let (dx, dy) = ((d.0 - start.0).round() as i32, (d.1 - start.1).round() as i32);
                if let Some(l) = view.doc.state.active_layer_mut() {
                    l.x = *x + dx;
                    l.y = *y + dy;
                    *moved = dx != 0 || dy != 0;
                }
            }
            Drag::None => {}
        }
    }

    fn release(&mut self, view: &mut View, s: &Settings) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        let (w, h) = (view.doc.state.w, view.doc.state.h);
        match drag {
            Drag::Marquee { a, b, op } => {
                let r = rect_of(a, b);
                if r.w < 1 || r.h < 1 || (r.w <= 1 && r.h <= 1) {
                    // a click without a drag deselects (Photoshop does the same)
                    if op == SelectOp::Replace && view.doc.state.selection.is_some() {
                        view.doc.deselect();
                    }
                    return;
                }
                let mut m = if self.tool == Tool::EllipseSelect { Mask::ellipse(w, h, r) } else { Mask::rect(w, h, r) };
                if self.feather > 0 {
                    m = m.feathered(self.feather);
                }
                view.doc.select(m, op);
            }
            Drag::Lasso { pts, op } => {
                if pts.len() < 3 {
                    if op == SelectOp::Replace && view.doc.state.selection.is_some() {
                        view.doc.deselect();
                    }
                    return;
                }
                let mut m = Mask::polygon(w, h, &pts);
                if self.feather > 0 {
                    m = m.feathered(self.feather);
                }
                view.doc.select(m, op);
            }
            Drag::Crop { a, b } => {
                let r = rect_of(a, b).intersect(&view.doc.state.rect());
                self.crop = (r.w > 1 && r.h > 1).then_some(r);
            }
            Drag::Paint(stroke) => {
                let touched = stroke.touched();
                let label = match stroke.settings.kind {
                    paint::StrokeKind::Brush => "Brush Tool",
                    paint::StrokeKind::Pencil => "Pencil Tool",
                    paint::StrokeKind::Eraser => "Eraser Tool",
                };
                stroke.finish(&mut view.doc.state);
                if touched {
                    view.doc.commit(label);
                }
            }
            Drag::Gradient { a, b } => {
                if (a.0 - b.0).abs() + (a.1 - b.1).abs() < 1.0 {
                    return;
                }
                let kind = if self.gradient_radial { gradient::GradientKind::Radial } else { gradient::GradientKind::Linear };
                match gradient::gradient(&mut view.doc.state, a, b, s.fg, s.bg, kind, s.brush_opacity, self.gradient_reverse) {
                    Ok(()) => view.doc.commit("Gradient"),
                    Err(e) => {
                        view.doc.revert();
                        self.message = Some(e.to_string());
                    }
                }
            }
            Drag::Shape { a, b } => {
                if (a.0 - b.0).abs() < 1.0 && (a.1 - b.1).abs() < 1.0 {
                    return;
                }
                let kind = match self.tool {
                    Tool::EllipseShape => shapes::ShapeKind::Ellipse,
                    Tool::Line => shapes::ShapeKind::Line,
                    _ => shapes::ShapeKind::Rect,
                };
                let line = kind == shapes::ShapeKind::Line;
                let style = shapes::ShapeStyle {
                    fill: (s.shape_fill && !line).then_some(s.fg),
                    stroke: (s.shape_stroke || line).then_some(if line { s.fg } else { s.bg }),
                    width: s.shape_width,
                };
                // every shape goes on its own new layer, like Photoshop
                let st = &mut view.doc.state;
                let base = match kind {
                    shapes::ShapeKind::Rect => "Rectangle",
                    shapes::ShapeKind::Ellipse => "Ellipse",
                    shapes::ShapeKind::Line => "Line",
                };
                let mut layer = Layer::new(st.unique_name(base));
                shapes::draw(&mut layer, kind, a, b, style);
                let at = (st.active + 1).min(st.layers.len());
                st.layers.insert(at, layer);
                st.active = at;
                view.doc.commit(match kind {
                    shapes::ShapeKind::Rect => "Rectangle Tool",
                    shapes::ShapeKind::Ellipse => "Ellipse Tool",
                    shapes::ShapeKind::Line => "Line Tool",
                });
            }
            Drag::Move { x, y, moved, .. } => {
                if moved {
                    let st = &mut view.doc.state;
                    if let Some(l) = st.active_layer_mut() {
                        // a type layer keeps its position in its text settings
                        if let Some(t) = &mut l.text {
                            t.x += (l.x - x) as f32;
                            t.y += (l.y - y) as f32;
                            text::render(l);
                        }
                    }
                    view.doc.commit("Move");
                }
            }
            Drag::Pan { .. } | Drag::None => {}
        }
    }

    /// Arrow keys with the Move tool nudge the layer (Shift = 10 px).
    pub fn nudge(&mut self, view: &mut View, dx: i32, dy: i32) {
        let st = &mut view.doc.state;
        let Some(l) = st.active_layer_mut() else { return };
        if l.lock_position || l.background {
            return;
        }
        if let Some(t) = &mut l.text {
            t.x += dx as f32;
            t.y += dy as f32;
            text::render(l);
        } else {
            l.x += dx;
            l.y += dy;
        }
        view.doc.commit("Nudge");
    }

    pub fn commit_crop(&mut self, view: &mut View) {
        if let Some(r) = self.crop.take() {
            lumen_core::transform::crop(&mut view.doc.state, r);
            view.doc.commit("Crop");
            view.fit_pending = true;
        }
    }

    // ------------------------------------------------------------------ type tool
    fn type_click(&mut self, view: &mut View, d: (f32, f32), s: &Settings) {
        self.finish_typing(view);
        let st = &mut view.doc.state;
        // click on an existing type layer edits it
        let hit = st.layers.iter().enumerate().rev().find(|(_, l)| {
            l.text.is_some() && l.visible && l.bounds().is_some_and(|b| b.contains(d.0 as i32, d.1 as i32))
        }).map(|(i, _)| i);
        if let Some(i) = hit {
            st.active = i;
            let l = &st.layers[i];
            self.typing = Some(TypeEdit { layer_id: l.id, is_new: false, before: l.text.clone(), focused: false });
            return;
        }
        let t = TextData {
            text: String::new(),
            font: s.font.clone(),
            size: s.font_size,
            color: s.fg,
            x: d.0,
            y: d.1 - s.font_size * 0.8,
            ..TextData::default()
        };
        let mut l = Layer::new("Type");
        l.text = Some(t);
        let id = l.id;
        let at = (st.active + 1).min(st.layers.len());
        st.layers.insert(at, l);
        st.active = at;
        self.typing = Some(TypeEdit { layer_id: id, is_new: true, before: None, focused: false });
    }

    pub fn typing_layer<'a>(&self, view: &'a mut View) -> Option<&'a mut Layer> {
        let id = self.typing.as_ref()?.layer_id;
        view.doc.state.layers.iter_mut().find(|l| l.id == id)
    }

    /// Finish editing type: keep it (one history step), or drop an empty new layer.
    pub fn finish_typing(&mut self, view: &mut View) {
        let Some(edit) = self.typing.take() else { return };
        let st = &mut view.doc.state;
        let Some(i) = st.layers.iter().position(|l| l.id == edit.layer_id) else { return };
        let empty = st.layers[i].text.as_ref().map_or(true, |t| t.text.trim().is_empty());
        if empty && edit.is_new {
            view.doc.revert();
            return;
        }
        let l = &mut st.layers[i];
        if let Some(t) = &l.text {
            let first: String = t.text.lines().next().unwrap_or("").chars().take(30).collect();
            if edit.is_new || l.name == "Type" {
                l.name = if first.trim().is_empty() { "Type".into() } else { first };
            }
        }
        if edit.is_new || l.text != edit.before {
            view.doc.commit("Type Tool");
        }
    }

    pub fn cancel_typing(&mut self, view: &mut View) {
        if self.typing.take().is_some() {
            view.doc.revert();
        }
    }

    // ------------------------------------------------------------------ overlays
    /// Rubber bands, brush cursor, crop shade, gradient line.
    pub fn paint_overlay(&self, view: &View, painter: &egui::Painter, s: &Settings, accent: Color32, hover: Option<Pos2>) {
        let black = EStroke::new(1.0_f32, Color32::BLACK);
        let white = EStroke::new(1.0_f32, Color32::WHITE);
        let scr = |p: (f32, f32)| view.to_screen(p.0, p.1);
        let double_rect = |r: ERect| {
            painter.rect_stroke(r, 0.0, black, egui::StrokeKind::Outside);
            painter.rect_stroke(r, 0.0, white, egui::StrokeKind::Inside);
        };
        match &self.drag {
            Drag::Marquee { a, b, .. } => {
                let r = rect_of(*a, *b);
                let sr = ERect::from_min_max(view.to_screen(r.x as f32, r.y as f32), view.to_screen(r.right() as f32, r.bottom() as f32));
                if self.tool == Tool::EllipseSelect {
                    painter.add(egui::epaint::EllipseShape { center: sr.center(), radius: sr.size() / 2.0, fill: Color32::TRANSPARENT, stroke: black });
                    painter.add(egui::epaint::EllipseShape { center: sr.center(), radius: sr.size() / 2.0 - Vec2::splat(1.0), fill: Color32::TRANSPARENT, stroke: white });
                } else {
                    double_rect(sr);
                }
            }
            Drag::Lasso { pts, .. } => {
                let line: Vec<Pos2> = pts.iter().map(|p| scr(*p)).collect();
                painter.add(egui::Shape::line(line.clone(), EStroke::new(2.0_f32, Color32::BLACK)));
                painter.add(egui::Shape::line(line, white));
            }
            Drag::Gradient { a, b } => {
                painter.line_segment([scr(*a), scr(*b)], EStroke::new(3.0_f32, Color32::BLACK));
                painter.line_segment([scr(*a), scr(*b)], EStroke::new(1.0_f32, Color32::WHITE));
                painter.circle_filled(scr(*a), 4.0, Color32::from_rgb(s.fg[0], s.fg[1], s.fg[2]));
                painter.circle_filled(scr(*b), 4.0, Color32::from_rgb(s.bg[0], s.bg[1], s.bg[2]));
            }
            Drag::Shape { a, b } => {
                let fg = Color32::from_rgb(s.fg[0], s.fg[1], s.fg[2]);
                if self.tool == Tool::Line {
                    painter.line_segment([scr(*a), scr(*b)], EStroke::new((s.shape_width * view.zoom).max(1.0), fg));
                } else {
                    let sr = ERect::from_two_pos(scr(*a), scr(*b));
                    let fill = if s.shape_fill { fg.gamma_multiply(0.6) } else { Color32::TRANSPARENT };
                    if self.tool == Tool::EllipseShape {
                        painter.add(egui::epaint::EllipseShape { center: sr.center(), radius: sr.size() / 2.0, fill, stroke: black });
                    } else {
                        painter.rect(sr, 0.0, fill, black, egui::StrokeKind::Middle);
                    }
                }
            }
            Drag::Crop { a, b } => self.paint_crop(view, painter, rect_of(*a, *b), accent),
            _ => {
                if let (Some(r), Tool::Crop) = (self.crop, self.tool) {
                    self.paint_crop(view, painter, r, accent);
                }
            }
        }
        // the brush outline follows the mouse
        if self.tool.uses_size() {
            if let Some(p) = hover {
                let r = (s.brush_size * view.zoom / 2.0).max(1.5);
                painter.circle_stroke(p, r + 0.5, EStroke::new(1.0_f32, Color32::from_black_alpha(160)));
                painter.circle_stroke(p, r - 0.5, EStroke::new(1.0_f32, Color32::from_white_alpha(200)));
            }
        }
        // the type layer being edited gets a box
        if let Some(edit) = &self.typing {
            if let Some(l) = view.doc.state.layers.iter().find(|l| l.id == edit.layer_id) {
                let b = l.bounds().unwrap_or(Rect::new(l.text.as_ref().map_or(0.0, |t| t.x) as i32,
                    l.text.as_ref().map_or(0.0, |t| t.y) as i32, 4, l.text.as_ref().map_or(20.0, |t| t.size) as i32));
                let sr = ERect::from_min_max(view.to_screen(b.x as f32, b.y as f32), view.to_screen(b.right() as f32, b.bottom() as f32));
                painter.rect_stroke(sr.expand(2.0), 0.0, EStroke::new(1.0_f32, accent), egui::StrokeKind::Outside);
            }
        }
    }

    fn paint_crop(&self, view: &View, painter: &egui::Painter, r: Rect, accent: Color32) {
        let canvas = view.canvas_rect();
        let sr = ERect::from_min_max(view.to_screen(r.x as f32, r.y as f32), view.to_screen(r.right() as f32, r.bottom() as f32));
        let shade = Color32::from_black_alpha(140);
        // darken everything outside the crop
        painter.rect_filled(ERect::from_min_max(canvas.min, Pos2::new(canvas.max.x, sr.min.y)), 0.0, shade);
        painter.rect_filled(ERect::from_min_max(Pos2::new(canvas.min.x, sr.max.y), canvas.max), 0.0, shade);
        painter.rect_filled(ERect::from_min_max(Pos2::new(canvas.min.x, sr.min.y), Pos2::new(sr.min.x, sr.max.y)), 0.0, shade);
        painter.rect_filled(ERect::from_min_max(Pos2::new(sr.max.x, sr.min.y), Pos2::new(canvas.max.x, sr.max.y)), 0.0, shade);
        painter.rect_stroke(sr, 0.0, EStroke::new(1.5_f32, accent), egui::StrokeKind::Outside);
        // rule of thirds
        let thin = EStroke::new(1.0_f32, Color32::from_white_alpha(90));
        for i in 1..3 {
            let x = sr.min.x + sr.width() * i as f32 / 3.0;
            let y = sr.min.y + sr.height() * i as f32 / 3.0;
            painter.line_segment([Pos2::new(x, sr.min.y), Pos2::new(x, sr.max.y)], thin);
            painter.line_segment([Pos2::new(sr.min.x, y), Pos2::new(sr.max.x, y)], thin);
        }
    }

    pub fn cursor_icon(&self, space_held: bool) -> egui::CursorIcon {
        if space_held || self.tool == Tool::Hand {
            return if matches!(self.drag, Drag::Pan { .. }) { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab };
        }
        match self.tool {
            Tool::Move => egui::CursorIcon::Move,
            Tool::Zoom => egui::CursorIcon::ZoomIn,
            Tool::Type => egui::CursorIcon::Text,
            Tool::Brush | Tool::Pencil | Tool::Eraser => egui::CursorIcon::None,
            _ => egui::CursorIcon::Crosshair,
        }
    }
}
