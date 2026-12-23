//! Themes: the 13 built-in looks plus the user's own (.lumentheme files, the same format the Python Lumen used),
//! all made from a background, text and accent colour.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use egui::{Color32, Stroke, Visuals};
use lumen_core::color;
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "lumen-theme";
pub const FILE_EXT: &str = "lumentheme";

pub const KEYS: &[&str] = &[
    "window", "header", "pasteboard", "border", "separator", "input", "input_border", "button", "button_hover", "hover",
    "pressed", "scrollbar", "slider", "selection", "alt_row", "tooltip", "text", "text_dim", "text_strong",
    "text_disabled", "icon", "accent", "accent_hover", "accent_text",
];

const DEFAULT: &[(&str, &str)] = &[
    ("window", "#323232"), ("header", "#282828"), ("pasteboard", "#1f1f1f"), ("border", "#1a1a1a"),
    ("separator", "#444444"), ("input", "#232323"), ("input_border", "#3c3c3c"), ("button", "#4a4a4a"),
    ("button_hover", "#585858"), ("hover", "#404040"), ("pressed", "#1c1c1c"), ("scrollbar", "#4b4b4b"),
    ("slider", "#e6e6e6"), ("selection", "#4a4a4a"), ("alt_row", "#353535"), ("tooltip", "#484848"),
    ("text", "#d4d4d4"), ("text_dim", "#8f8f8f"), ("text_strong", "#ffffff"), ("text_disabled", "#6a6a6a"),
    ("icon", "#c9c9c9"), ("accent", "#2680eb"), ("accent_hover", "#378ef0"), ("accent_text", "#ffffff"),
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Theme {
    #[serde(default = "format")]
    pub format: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub description: String,
    pub colors: BTreeMap<String, String>,
}

fn format() -> String {
    FORMAT.into()
}

fn hex(c: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn mix(a: &str, b: &str, t: f32) -> String {
    let (a, b) = (color::parse_hex(a).unwrap_or([0, 0, 0, 255]), color::parse_hex(b).unwrap_or([0, 0, 0, 255]));
    hex(color::mix(a, b, t))
}

fn lum(c: &str) -> f32 {
    color::luminance(color::parse_hex(c).unwrap_or([0, 0, 0, 255]))
}

fn contrast(a: &str, b: &str) -> f32 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

pub fn is_dark(c: &str) -> bool {
    lum(c) < 0.2
}

/// A complete, balanced set of colours from a background, a text and an accent colour.
pub fn generate(base: &str, text: &str, accent: &str) -> BTreeMap<String, String> {
    let norm = |s: &str, d: &str| color::parse_hex(s).map(hex).unwrap_or_else(|| d.to_string());
    let (base, text, accent) = (norm(base, "#323232"), norm(text, "#d4d4d4"), norm(accent, "#2680eb"));
    let (base, text, accent) = (base.as_str(), text.as_str(), accent.as_str());
    let acc_text = if contrast(accent, "#ffffff") >= contrast(accent, "#111111") { "#ffffff" } else { "#111111" };
    let mut c: Vec<(&str, String)> = vec![
        ("accent", accent.into()), ("accent_hover", mix(accent, "#ffffff", 0.1)), ("accent_text", acc_text.into()),
        ("text", text.into()), ("window", base.into()),
    ];
    if is_dark(base) {
        let b = color::parse_hex(base).unwrap_or([0, 0, 0, 255]);
        let lightness = (b[0].max(b[1]).max(b[2]) as u32 + b[0].min(b[1]).min(b[2]) as u32) / 2;
        let vd = lightness < 22;
        c.extend([
            ("header", mix(base, "#000000", 0.2)),
            ("pasteboard", mix(base, "#000000", 0.38)),
            ("border", if vd { mix(base, text, 0.1) } else { mix(base, "#000000", 0.48) }),
            ("separator", mix(base, text, if vd { 0.16 } else { 0.11 })),
            ("input", if vd { mix(base, text, 0.04) } else { mix(base, "#000000", 0.3) }),
            ("input_border", mix(base, text, if vd { 0.16 } else { 0.06 })),
            ("button", mix(base, text, 0.15)),
            ("button_hover", mix(base, text, 0.24)),
            ("hover", mix(base, text, 0.08)),
            ("pressed", if vd { mix(base, text, 0.05) } else { mix(base, "#000000", 0.44) }),
            ("scrollbar", mix(base, text, 0.16)),
            ("slider", mix(text, "#ffffff", 0.4)),
            ("selection", mix(&mix(base, text, 0.15), accent, 0.12)),
            ("alt_row", mix(base, text, 0.02)),
            ("tooltip", mix(base, text, 0.13)),
            ("text_dim", mix(text, base, 0.42)),
            ("text_strong", mix(text, "#ffffff", 0.8)),
            ("text_disabled", mix(text, base, 0.64)),
            ("icon", mix(text, base, 0.07)),
        ]);
    } else {
        c.extend([
            ("header", mix(base, "#000000", 0.07)),
            ("pasteboard", mix(base, "#000000", 0.2)),
            ("border", mix(base, "#000000", 0.3)),
            ("separator", mix(base, "#000000", 0.18)),
            ("input", mix(base, "#ffffff", 0.6)),
            ("input_border", mix(base, "#000000", 0.22)),
            ("button", mix(base, "#ffffff", 0.4)),
            ("button_hover", mix(base, "#ffffff", 0.7)),
            ("hover", mix(base, "#000000", 0.08)),
            ("pressed", mix(base, "#000000", 0.17)),
            ("scrollbar", mix(base, "#000000", 0.26)),
            ("slider", mix(text, base, 0.25)),
            ("selection", mix(accent, base, 0.72)),
            ("alt_row", mix(base, "#000000", 0.03)),
            ("tooltip", mix(base, "#ffffff", 0.75)),
            ("text_dim", mix(text, base, 0.45)),
            ("text_strong", mix(text, "#000000", 0.6)),
            ("text_disabled", mix(text, base, 0.6)),
            ("icon", mix(text, base, 0.12)),
        ]);
    }
    c.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// Fill in anything missing or invalid (a theme from an older or newer Lumen).
pub fn complete(colors: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = DEFAULT.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    for k in KEYS {
        if let Some(c) = colors.get(*k).and_then(|v| color::parse_hex(v)) {
            out.insert(k.to_string(), hex(c));
        }
    }
    out
}

type Spec = (&'static str, &'static str, &'static str, Option<(&'static str, &'static str, &'static str)>, &'static [(&'static str, &'static str)]);

const PRESETS: &[Spec] = &[
    ("xbox-dark", "Xbox Dark", "Lumen's look: deep charcoal with Xbox green, easy on the eyes.", Some(("#1c1c1c", "#f2f2f2", "#107c10")),
     &[("window", "#1c1c1c"), ("header", "#141414"), ("pasteboard", "#0d0d0d"), ("border", "#0b0b0b"), ("separator", "#2c2c2c"),
       ("input", "#262626"), ("input_border", "#333333"), ("button", "#2d2d2d"), ("button_hover", "#3a3a3a"), ("hover", "#262626"),
       ("pressed", "#202020"), ("scrollbar", "#3a3a3a"), ("slider", "#e8e8e8"), ("selection", "#1d3a1d"), ("alt_row", "#232323"),
       ("tooltip", "#2b2b2b"), ("text", "#f2f2f2"), ("text_dim", "#a3a3a3"), ("text_strong", "#ffffff"), ("text_disabled", "#5f5f5f"),
       ("icon", "#e6e6e6"), ("accent", "#107c10"), ("accent_hover", "#1a961a"), ("accent_text", "#ffffff")]),
    ("xbox-light", "Xbox Light", "Clean and bright: soft grey, white cards and Xbox green.", Some(("#f3f3f3", "#1a1a1a", "#107c10")),
     &[("window", "#f3f3f3"), ("header", "#ffffff"), ("pasteboard", "#e2e2e2"), ("border", "#d8d8d8"), ("separator", "#e1e1e1"),
       ("input", "#ffffff"), ("input_border", "#d0d0d0"), ("button", "#ffffff"), ("button_hover", "#f0f0f0"), ("hover", "#e9e9e9"),
       ("pressed", "#e0e0e0"), ("scrollbar", "#c4c4c4"), ("slider", "#3a3a3a"), ("selection", "#d6ecd6"), ("alt_row", "#fafafa"),
       ("tooltip", "#ffffff"), ("text", "#1a1a1a"), ("text_dim", "#616161"), ("text_strong", "#000000"), ("text_disabled", "#a6a6a6"),
       ("icon", "#2b2b2b"), ("accent", "#107c10"), ("accent_hover", "#0e6b0e"), ("accent_text", "#ffffff")]),
    ("lumen-dark", "Lumen Dark", "The classic dark grey workspace.", None, &[]),
    ("graphite", "Graphite", "A softer, medium-dark grey.", Some(("#535353", "#e3e3e3", "#2680eb")),
     &[("pasteboard", "#282828"), ("header", "#454545"), ("border", "#2b2b2b"), ("input", "#454545")]),
    ("silver", "Silver", "Light grey panels with dark text.", Some(("#b8b8b8", "#1d1d1d", "#1473e6")),
     &[("pasteboard", "#8f8f8f"), ("input", "#d6d6d6")]),
    ("daylight", "Daylight", "Bright and airy, for well-lit rooms.", Some(("#f0f0f0", "#2c2c2c", "#1473e6")),
     &[("pasteboard", "#d4d4d4"), ("input", "#ffffff")]),
    ("midnight", "Midnight", "Deep navy blues with a sky-blue accent.", Some(("#15233a", "#d6e2f0", "#4fb3ff")),
     &[("pasteboard", "#0b1424"), ("accent_text", "#06121f")]),
    ("oled", "OLED Black", "True black - easy on the eyes at night.", Some(("#0a0a0a", "#d0d0d0", "#2680eb")),
     &[("pasteboard", "#000000"), ("header", "#000000"), ("pressed", "#000000"), ("input", "#141414")]),
    ("frost", "Frost", "Cool arctic slate with icy blue highlights.", Some(("#2e3440", "#e5e9f0", "#88c0d0")),
     &[("pasteboard", "#242933"), ("accent_text", "#1d222b")]),
    ("nightshade", "Nightshade", "Dusky purple with a lavender glow.", Some(("#282a36", "#f8f8f2", "#bd93f9")),
     &[("pasteboard", "#1e1f29"), ("accent_text", "#1e1f29")]),
    ("synthwave", "Synthwave", "Neon pink on a dark violet night.", Some(("#1d1532", "#f2e9ff", "#ff4fd8")),
     &[("pasteboard", "#120c22")]),
    ("ember", "Ember", "Warm charcoal with a glowing orange accent.", Some(("#2b2420", "#eadfd6", "#ff7a2f")), &[]),
    ("forest", "Forest", "Deep greens with a fresh mint accent.", Some(("#1f2a24", "#dbe7df", "#3ecf8e")),
     &[("accent_text", "#08261a")]),
    ("sakura", "Sakura", "Soft blossom pink, light and calm.", Some(("#f6eef1", "#3a2a31", "#d94f84")),
     &[("pasteboard", "#e2d3d9"), ("input", "#ffffff")]),
    ("high-contrast", "High Contrast", "Maximum legibility: black, white and yellow.", Some(("#000000", "#ffffff", "#ffd400")),
     &[("border", "#9a9a9a"), ("separator", "#bdbdbd"), ("input_border", "#d0d0d0"), ("text_dim", "#d6d6d6"),
       ("selection", "#1f4fd8"), ("hover", "#2b2b2b"), ("pressed", "#3a3a3a"), ("button", "#1a1a1a"),
       ("button_hover", "#333333"), ("text_disabled", "#9a9a9a"), ("icon", "#ffffff"), ("accent_text", "#000000")]),
];

impl Theme {
    pub fn presets() -> Vec<Theme> {
        PRESETS.iter().map(|(id, name, desc, gen, over)| {
            let mut colors = match gen {
                Some((b, t, a)) => generate(b, t, a),
                None => BTreeMap::new(),
            };
            for (k, v) in over.iter() {
                colors.insert(k.to_string(), v.to_string());
            }
            Theme { format: FORMAT.into(), id: id.to_string(), name: name.to_string(), author: "Lumen".into(),
                    source: "preset".into(), description: desc.to_string(), colors: complete(&colors) }
        }).collect()
    }

    pub fn default_theme() -> Theme {
        Theme::presets().remove(0)
    }

    pub fn c(&self, key: &str) -> Color32 {
        let v = self.colors.get(key).and_then(|v| color::parse_hex(v)).unwrap_or([255, 0, 255, 255]);
        Color32::from_rgb(v[0], v[1], v[2])
    }

    pub fn dark(&self) -> bool {
        is_dark(self.colors.get("window").map(String::as_str).unwrap_or("#323232"))
    }

    pub fn is_preset(&self) -> bool {
        self.source == "preset"
    }

    pub fn load(path: &Path) -> Result<Theme, String> {
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        if meta.len() > 256 * 1024 {
            return Err("That file is too big to be a theme.".into());
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut t: Theme = serde_json::from_str(&text).map_err(|e| format!("The theme file is damaged ({e})."))?;
        if t.format != FORMAT {
            return Err("This isn't a Lumen theme file.".into());
        }
        t.colors = complete(&t.colors);
        t.name = t.name.trim().chars().take(60).collect();
        if t.name.is_empty() {
            t.name = "Untitled Theme".into();
        }
        t.id = clean_id(&t.id).unwrap_or_else(|| clean_id(&t.name).unwrap_or_else(|| "theme".into()));
        t.source = "user".into();
        Ok(t)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        lumen_core::io::write_atomic(path, &json).map_err(|e| e.to_string())
    }

    /// The egui look for this theme.
    pub fn visuals(&self) -> Visuals {
        let mut v = if self.dark() { Visuals::dark() } else { Visuals::light() };
        let c = |k: &str| self.c(k);
        v.panel_fill = c("window");
        v.window_fill = c("window");
        v.window_stroke = Stroke::new(1.0_f32, c("border"));
        v.extreme_bg_color = c("input");
        v.faint_bg_color = c("alt_row");
        v.code_bg_color = c("input");
        v.hyperlink_color = c("accent");
        v.selection.bg_fill = c("accent");
        v.selection.stroke = Stroke::new(1.0_f32, c("accent_text"));
        v.override_text_color = None;
        v.warn_fg_color = if self.dark() { Color32::from_rgb(255, 200, 80) } else { Color32::from_rgb(170, 110, 0) };
        v.error_fg_color = if self.dark() { Color32::from_rgb(255, 110, 100) } else { Color32::from_rgb(190, 30, 30) };
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = c("window");
        w.noninteractive.weak_bg_fill = c("window");
        w.noninteractive.bg_stroke = Stroke::new(1.0_f32, c("separator"));
        w.noninteractive.fg_stroke = Stroke::new(1.0_f32, c("text"));
        w.inactive.bg_fill = c("button");
        w.inactive.weak_bg_fill = c("button");
        w.inactive.bg_stroke = Stroke::new(1.0_f32, c("input_border"));
        w.inactive.fg_stroke = Stroke::new(1.0_f32, c("text"));
        w.hovered.bg_fill = c("button_hover");
        w.hovered.weak_bg_fill = c("button_hover");
        w.hovered.bg_stroke = Stroke::new(1.0_f32, c("accent"));
        w.hovered.fg_stroke = Stroke::new(1.5_f32, c("text_strong"));
        w.active.bg_fill = c("pressed");
        w.active.weak_bg_fill = c("pressed");
        w.active.bg_stroke = Stroke::new(1.0_f32, c("accent"));
        w.active.fg_stroke = Stroke::new(2.0_f32, c("text_strong"));
        w.open.bg_fill = c("hover");
        w.open.weak_bg_fill = c("hover");
        w.open.fg_stroke = Stroke::new(1.0_f32, c("text_strong"));
        // the modern look: soft rounded corners, no hard outlines on buttons, gentle shadows
        let r = egui::CornerRadius::same(6);
        for s in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            s.corner_radius = r;
        }
        w.inactive.bg_stroke = Stroke::new(1.0_f32, if self.dark() { c("button") } else { c("input_border") });
        w.hovered.bg_stroke = Stroke::new(1.0_f32, c("accent"));
        w.hovered.expansion = 0.0;
        w.active.expansion = 0.0;
        v.window_corner_radius = egui::CornerRadius::same(12);
        v.menu_corner_radius = egui::CornerRadius::same(10);
        let shadow = if self.dark() { Color32::from_black_alpha(140) } else { Color32::from_black_alpha(40) };
        v.window_shadow = egui::Shadow { offset: [0, 10], blur: 32, spread: 0, color: shadow };
        v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: shadow };
        v.window_stroke = Stroke::new(1.0_f32, if self.dark() { c("separator") } else { c("border") });
        v.window_fill = if self.dark() { mix_c(c("window"), Color32::WHITE, 0.03) } else { c("header") };
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;
        v.indent_has_left_vline = false;
        v.selection.stroke = Stroke::new(1.0_f32, c("accent_text"));
        v
    }

    /// Spacing and sizes for the modern look (applied with the visuals).
    pub fn apply_style(&self, ctx: &egui::Context) {
        // Lumen's theme decides everything, whatever Windows' light/dark setting is: egui keeps a dark and a
        // light style and follows the system between them, so both get this theme and the choice is pinned
        let visuals = self.visuals();
        ctx.set_theme(if self.dark() { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
        ctx.all_styles_mut(|s| {
            s.visuals = visuals.clone();
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.button_padding = egui::vec2(12.0, 5.0);
            s.spacing.interact_size.y = 26.0;
            s.spacing.slider_width = 150.0;
            s.spacing.slider_rail_height = 4.0;
            s.spacing.menu_margin = egui::Margin::same(8);
            s.spacing.window_margin = egui::Margin::same(14);
            s.spacing.combo_height = 320.0;
            s.spacing.scroll = egui::style::ScrollStyle::thin();
            use egui::{FontFamily, FontId, TextStyle};
            s.text_styles = [
                (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
                (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
                (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
                (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
            ].into();
        });
    }
}

fn mix_c(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Segoe UI Variable / Segoe UI on Windows (the Xbox app's font), loaded from Windows itself.
pub fn install_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\SegUIVar.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else { return };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
    if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        f.insert(0, "segoe".into());
    }
    ctx.set_fonts(fonts);
}

pub fn clean_id(s: &str) -> Option<String> {
    let id: String = s.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let id = id.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    (!id.is_empty()).then(|| id.chars().take(48).collect())
}

pub fn user_dir() -> PathBuf {
    crate::settings::data_dir().join("themes")
}

/// The user's imported/saved themes.
pub fn user_themes() -> Vec<Theme> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(user_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == FILE_EXT) {
                if let Ok(t) = Theme::load(&p) {
                    out.push(t);
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

pub fn all_themes() -> Vec<Theme> {
    let mut v = Theme::presets();
    v.extend(user_themes());
    v
}

/// Copy a theme file into My Themes. Returns the imported theme.
pub fn import(path: &Path) -> Result<Theme, String> {
    let mut t = Theme::load(path)?;
    if Theme::presets().iter().any(|p| p.id == t.id) {
        t.id = format!("{}-copy", t.id);
    }
    let dir = user_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    t.save(&dir.join(format!("{}.{FILE_EXT}", t.id)))?;
    Ok(t)
}

pub fn delete(id: &str) -> Result<(), String> {
    let id = clean_id(id).ok_or("bad id")?;
    std::fs::remove_file(user_dir().join(format!("{id}.{FILE_EXT}"))).map_err(|e| e.to_string())
}

/// Save a custom theme made in the theme editor.
pub fn save_custom(name: &str, base: &str, text: &str, accent: &str) -> Result<Theme, String> {
    let id = clean_id(name).ok_or("Please give the theme a name.")?;
    let t = Theme { format: FORMAT.into(), id: id.clone(), name: name.trim().chars().take(60).collect(), author: String::new(),
                    source: "user".into(), description: String::new(), colors: complete(&generate(base, text, accent)) };
    let dir = user_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    t.save(&dir.join(format!("{id}.{FILE_EXT}")))?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    /// Every symbol in Lumen's interface must exist in the bundled fonts, or it shows as an empty box.
    #[test]
    fn every_ui_symbol_has_a_glyph() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let used = "°·×—“”•…↔−⏭⏮⏸▶◀○⚙✔✖➕⟳⬇📄🗑🗙›";
        let missing: String = ctx.fonts(|f| used.chars().filter(|c| !f.has_glyph(&egui::FontId::proportional(14.0), *c)).collect());
        eprintln!("missing: {missing:?}");
        assert!(missing.is_empty(), "these symbols have no glyph: {missing}");
    }

    use super::*;

    #[test]
    fn presets_are_complete_and_readable() {
        let p = Theme::presets();
        assert_eq!(p.len(), 15);
        for t in &p {
            assert_eq!(t.colors.len(), KEYS.len(), "{}", t.name);
            assert!(contrast(&t.colors["window"], &t.colors["text"]) > 4.5, "{} text contrast", t.name);
        }
        assert!(p[0].dark() && !p[1].dark() && !p[5].dark());
    }

    #[test]
    fn file_round_trip() {
        let dir = std::env::temp_dir().join(format!("lumen-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.lumentheme");
        let mut t = Theme::presets()[6].clone();
        t.colors.remove("hover");
        t.colors.insert("accent".into(), "not a colour".into());
        t.save(&f).unwrap();
        let back = Theme::load(&f).unwrap();
        assert_eq!(back.colors.len(), KEYS.len());
        assert!(color::parse_hex(&back.colors["accent"]).is_some());
        std::fs::write(&f, b"{\"format\":\"other\",\"colors\":{}}").unwrap();
        assert!(Theme::load(&f).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
