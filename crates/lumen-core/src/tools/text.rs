//! Type layers: finding fonts on the computer and drawing text.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};

use crate::geom::Rect;
use crate::layer::{Layer, TextData};
use crate::raster::Raster;

/// Lumen's own font, always available (Ubuntu Light, Ubuntu Font Licence).
pub static BUILTIN_FONT: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/Ubuntu-Light.ttf"));
pub const BUILTIN_NAME: &str = "Lumen Sans";

#[derive(Clone, Debug)]
pub struct FontFace {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub path: Option<PathBuf>,
    pub index: u32,
}

static FACES: OnceLock<Vec<FontFace>> = OnceLock::new();
static LOADED: OnceLock<Mutex<HashMap<String, FontArc>>> = OnceLock::new();

fn font_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        v.push(windir.join("Fonts"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(local).join("Microsoft").join("Windows").join("Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        v.push("/System/Library/Fonts".into());
        v.push("/Library/Fonts".into());
    } else {
        v.push("/usr/share/fonts".into());
        v.push("/usr/local/share/fonts".into());
    }
    if let Some(home) = std::env::var_os("HOME") {
        v.push(PathBuf::from(home).join(".fonts"));
    }
    v
}

fn scan(dir: &PathBuf, out: &mut Vec<FontFace>, depth: u32) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && depth < 3 {
            scan(&p, out, depth + 1);
            continue;
        }
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
            continue;
        }
        // read just enough to get the names; skip anything huge or broken
        let Ok(meta) = e.metadata() else { continue };
        if meta.len() > 60 * 1024 * 1024 {
            continue;
        }
        let Ok(bytes) = std::fs::read(&p) else { continue };
        let n = ttf_parser::fonts_in_collection(&bytes).unwrap_or(1);
        for index in 0..n.min(16) {
            if let Ok(face) = ttf_parser::Face::parse(&bytes, index) {
                let family = name(&face, 16).or_else(|| name(&face, 1));
                if let Some(family) = family {
                    out.push(FontFace { family, bold: face.is_bold(), italic: face.is_italic(), path: Some(p.clone()), index });
                }
            }
        }
    }
}

fn name(face: &ttf_parser::Face, id: u16) -> Option<String> {
    face.names().into_iter().filter(|n| n.name_id == id).find_map(|n| n.to_string()).filter(|s| !s.trim().is_empty())
}

/// Every font face found (scanned once, on first use).
pub fn faces() -> &'static [FontFace] {
    FACES.get_or_init(|| {
        let mut v = vec![FontFace { family: BUILTIN_NAME.into(), bold: false, italic: false, path: None, index: 0 }];
        for d in font_dirs() {
            scan(&d, &mut v, 0);
        }
        v
    })
}

/// Family names, sorted, without duplicates.
pub fn families() -> Vec<String> {
    let mut v: Vec<String> = faces().iter().map(|f| f.family.clone()).collect();
    v.sort_by_key(|s| s.to_lowercase());
    v.dedup();
    v
}

fn load(face: &FontFace) -> Option<FontArc> {
    let key = format!("{:?}#{}", face.path, face.index);
    let cache = LOADED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(f) = cache.lock().ok()?.get(&key) {
        return Some(f.clone());
    }
    let font = match &face.path {
        None => FontArc::try_from_slice(BUILTIN_FONT).ok()?,
        Some(p) => {
            let bytes = std::fs::read(p).ok()?;
            let f = ab_glyph::FontVec::try_from_vec_and_index(bytes, face.index).ok()?;
            FontArc::new(f)
        }
    };
    cache.lock().ok()?.insert(key, font.clone());
    Some(font)
}

/// The best face for a family and style; (font, needs fake bold).
fn pick(family: &str, bold: bool, italic: bool) -> (FontArc, bool) {
    let all = faces();
    let same: Vec<&FontFace> = all.iter().filter(|f| f.family.eq_ignore_ascii_case(family)).collect();
    let best = same.iter().find(|f| f.bold == bold && f.italic == italic)
        .or_else(|| same.iter().find(|f| f.bold == bold))
        .or_else(|| same.iter().find(|f| !f.bold && !f.italic))
        .or_else(|| same.first());
    if let Some(f) = best {
        if let Some(font) = load(f) {
            return (font, bold && !f.bold);
        }
    }
    (FontArc::try_from_slice(BUILTIN_FONT).expect("built-in font"), bold)
}

/// Draw a type layer's text into its pixels (replacing them).
pub fn render(layer: &mut Layer) {
    let Some(t) = layer.text.clone() else { return };
    layer.raster = render_raster(&t);
    layer.x = 0;
    layer.y = 0;
}

/// Size of the text block in pixels.
pub fn measure(t: &TextData) -> (f32, f32) {
    let (font, _) = pick(&t.font, t.bold, t.italic);
    let sf = font.as_scaled(PxScale::from(t.size.max(1.0)));
    let lines: Vec<&str> = t.text.split('\n').collect();
    let w = lines.iter().map(|l| line_width(&sf, l)).fold(0.0, f32::max);
    let lh = (sf.ascent() - sf.descent() + sf.line_gap()) * t.line_spacing.max(0.5) / 1.2;
    (w, lh * lines.len() as f32)
}

fn line_width<F: Font, S: ScaleFont<F>>(sf: &S, line: &str) -> f32 {
    let mut w = 0.0;
    let mut prev = None;
    for ch in line.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            w += sf.kern(p, id);
        }
        w += sf.h_advance(id);
        prev = Some(id);
    }
    w
}

pub fn render_raster(t: &TextData) -> Raster {
    let (font, fake_bold) = pick(&t.font, t.bold, t.italic);
    let size = t.size.clamp(1.0, 2000.0);
    let sf = font.as_scaled(PxScale::from(size));
    let lh = (sf.ascent() - sf.descent() + sf.line_gap()) * t.line_spacing.max(0.5) / 1.2;
    let lines: Vec<&str> = t.text.split('\n').collect();
    let widths: Vec<f32> = lines.iter().map(|l| line_width(&sf, l)).collect();
    let block_w = widths.iter().cloned().fold(0.0, f32::max);
    let pad = (size * 0.5).ceil() as i32 + 2;
    let area = Rect::new(t.x.floor() as i32 - pad, t.y.floor() as i32 - pad,
                         block_w.ceil() as i32 + 2 * pad, (lh * lines.len() as f32).ceil() as i32 + 2 * pad);
    let mut raster = Raster::new();
    if area.area() > 200_000_000 || t.text.is_empty() {
        return raster;
    }
    let mut cov = vec![0f32; area.area() as usize];
    let passes: &[f32] = if fake_bold { &[0.0, 0.5, 1.0] } else { &[0.0] };
    let bold_px = (size / 28.0).max(0.6);
    for (li, line) in lines.iter().enumerate() {
        let x0 = t.x + match t.align {
            1 => (block_w - widths[li]) / 2.0,
            2 => block_w - widths[li],
            _ => 0.0,
        };
        let base = t.y + sf.ascent() + li as f32 * lh;
        for &pass in passes {
            let mut x = x0 + pass * bold_px;
            let mut prev = None;
            for ch in line.chars() {
                let id = sf.glyph_id(ch);
                if let Some(p) = prev {
                    x += sf.kern(p, id);
                }
                let g = id.with_scale_and_position(PxScale::from(size), ab_glyph::point(x, base));
                if let Some(o) = font.outline_glyph(g) {
                    let bb = o.px_bounds();
                    o.draw(|gx, gy, c| {
                        let px = bb.min.x as i32 + gx as i32 - area.x;
                        let py = bb.min.y as i32 + gy as i32 - area.y;
                        if px >= 0 && py >= 0 && px < area.w && py < area.h {
                            let i = (py * area.w + px) as usize;
                            cov[i] = cov[i].max(c.min(1.0));
                        }
                    });
                }
                x += sf.h_advance(id);
                prev = Some(id);
            }
        }
    }
    let mut px = vec![0u8; cov.len() * 4];
    for (p, &c) in px.chunks_exact_mut(4).zip(&cov) {
        if c > 0.0 {
            p[0] = t.color[0];
            p[1] = t.color[1];
            p[2] = t.color[2];
            p[3] = (c * t.color[3] as f32).round() as u8;
        }
    }
    raster.write_straight(area, &px);
    raster
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_font_draws_text() {
        let t = TextData { text: "Hello\nLumen".into(), font: BUILTIN_NAME.into(), size: 40.0, x: 10.0, y: 10.0, ..Default::default() };
        let r = render_raster(&t);
        let b = r.bounds().expect("some pixels");
        assert!(b.x >= 8 && b.y >= 8, "{b:?}");
        let (w, h) = measure(&t);
        assert!(w > 60.0 && h > 80.0, "{w} {h}");
        assert!(b.w as f32 <= w + 4.0 && b.h as f32 <= h + 4.0);
        let mut l = Layer::new("T");
        l.text = Some(t);
        render(&mut l);
        assert!(l.raster.tile_count() > 0);
    }
}
