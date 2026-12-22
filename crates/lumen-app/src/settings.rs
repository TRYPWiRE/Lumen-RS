//! Settings kept between runs (in %APPDATA%\Lumen\settings-rs.json). A damaged file just falls back to defaults.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// %APPDATA%\Lumen on Windows (shared with the old Python Lumen, so themes carry over), ~/.local/share/Lumen elsewhere.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LUMEN_DATA_DIR") {
        return PathBuf::from(d);
    }
    dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("Lumen")
}

pub fn plugins_dir() -> PathBuf {
    data_dir().join("plugins")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub recent: Vec<PathBuf>,
    pub check_updates: bool,
    pub auto_update_plugins: bool,
    pub fg: [u8; 4],
    pub bg: [u8; 4],
    pub swatches: Vec<[u8; 4]>,
    pub brush_size: f32,
    pub brush_hardness: f32,
    pub brush_opacity: f32,
    pub tolerance: u8,
    pub contiguous: bool,
    pub sample_all: bool,
    pub shape_fill: bool,
    pub shape_stroke: bool,
    pub shape_width: f32,
    pub font: String,
    pub font_size: f32,
    pub jpeg_quality: u8,
    pub show_panels: bool,
    pub last_dir: Option<PathBuf>,
    pub new_width: i32,
    pub new_height: i32,
    pub new_background: usize,
    pub skipped_update: String,
    /// The 1.0 redesign was shown (users still on the old default move to Xbox Dark once).
    pub redesign_seen: bool,
}

pub fn default_swatches() -> Vec<[u8; 4]> {
    [
        "#000000", "#404040", "#808080", "#c0c0c0", "#ffffff", "#ff0000", "#ff8000", "#ffff00", "#80ff00", "#00ff00",
        "#00ff80", "#00ffff", "#0080ff", "#0000ff", "#8000ff", "#ff00ff", "#ff0080", "#800000", "#804000", "#808000",
        "#008000", "#008080", "#000080", "#800080", "#f4c7a1", "#c68b59", "#8d5524", "#ffd1dc", "#aec6cf", "#77dd77",
    ]
    .iter()
    .filter_map(|h| lumen_core::color::parse_hex(h))
    .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "xbox-dark".into(),
            recent: Vec::new(),
            check_updates: true,
            auto_update_plugins: true,
            fg: [0, 0, 0, 255],
            bg: [255, 255, 255, 255],
            swatches: default_swatches(),
            brush_size: 20.0,
            brush_hardness: 0.8,
            brush_opacity: 1.0,
            tolerance: 32,
            contiguous: true,
            sample_all: false,
            shape_fill: true,
            shape_stroke: false,
            shape_width: 4.0,
            font: lumen_core::tools::text::BUILTIN_NAME.into(),
            font_size: 48.0,
            jpeg_quality: 92,
            show_panels: true,
            last_dir: None,
            new_width: 1920,
            new_height: 1080,
            new_background: 0,
            skipped_update: String::new(),
            redesign_seen: false,
        }
    }
}

impl Settings {
    fn path() -> PathBuf {
        data_dir().join("settings-rs.json")
    }

    pub fn load() -> Settings {
        let mut s: Settings = std::fs::read(Self::path()).ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // keep values sane whatever is in the file
        s.brush_size = s.brush_size.clamp(1.0, 5000.0);
        s.brush_hardness = s.brush_hardness.clamp(0.0, 1.0);
        s.brush_opacity = s.brush_opacity.clamp(0.01, 1.0);
        s.shape_width = s.shape_width.clamp(0.5, 500.0);
        s.font_size = s.font_size.clamp(1.0, 2000.0);
        s.jpeg_quality = s.jpeg_quality.clamp(1, 100);
        s.new_width = s.new_width.clamp(1, lumen_core::MAX_SIDE as i32);
        s.new_height = s.new_height.clamp(1, lumen_core::MAX_SIDE as i32);
        s.recent.truncate(12);
        s.swatches.truncate(200);
        s
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::create_dir_all(data_dir());
            let _ = lumen_core::io::write_atomic(&Self::path(), &json);
        }
    }

    pub fn add_recent(&mut self, p: PathBuf) {
        self.recent.retain(|r| r != &p);
        self.recent.insert(0, p);
        self.recent.truncate(12);
    }
}
