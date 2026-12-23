//! Every menu command, its shortcut, and the menu bar.

use egui::{Key, KeyboardShortcut, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    New, Open, Close, CloseAll, Save, SaveAs, Export, Quit,
    Undo, Redo, Cut, Copy, CopyMerged, Paste, PasteInPlace, Clear, FillFg, FillBg,
    Invert, Desaturate, HueSat, ImageSize, CanvasSize, Rot180, Rot90, Rot270, FlipH, FlipV, CropSel, Trim,
    NewLayer, NewLayerQuick, LayerFromBg, BgFromLayer, ViaCopy, ViaCut, DupLayer, DelLayer, RenameLayer, LayerProps,
    Rasterize, SelectPixels, Front, Forward, Backward, Back, SelAbove, SelBelow, MergeDown, MergeVisible, Flatten,
    SelAll, Deselect, Reselect, SelInverse, Feather, Grow, Shrink,
    LastFilter, Plugins,
    ZoomIn, ZoomOut, Fit, Actual, TogglePanels,
    NewTheme, ImportTheme, ExportTheme, DeleteTheme,
    CheckUpdates, Shortcuts, About,
    SwapColors, DefaultColors, BrushSmaller, BrushBigger,
}

/// Every action (for tests).
#[cfg(debug_assertions)]
pub const ALL: &[Act] = &[
    Act::New, Act::Open, Act::Close, Act::CloseAll, Act::Save, Act::SaveAs, Act::Export, Act::Quit,
    Act::Undo, Act::Redo, Act::Cut, Act::Copy, Act::CopyMerged, Act::Paste, Act::PasteInPlace, Act::Clear, Act::FillFg, Act::FillBg,
    Act::Invert, Act::Desaturate, Act::HueSat, Act::ImageSize, Act::CanvasSize, Act::Rot180, Act::Rot90, Act::Rot270, Act::FlipH, Act::FlipV, Act::CropSel, Act::Trim,
    Act::NewLayer, Act::NewLayerQuick, Act::LayerFromBg, Act::BgFromLayer, Act::ViaCopy, Act::ViaCut, Act::DupLayer, Act::DelLayer, Act::RenameLayer, Act::LayerProps,
    Act::Rasterize, Act::SelectPixels, Act::Front, Act::Forward, Act::Backward, Act::Back, Act::SelAbove, Act::SelBelow, Act::MergeDown, Act::MergeVisible, Act::Flatten,
    Act::SelAll, Act::Deselect, Act::Reselect, Act::SelInverse, Act::Feather, Act::Grow, Act::Shrink,
    Act::LastFilter, Act::Plugins,
    Act::ZoomIn, Act::ZoomOut, Act::Fit, Act::Actual, Act::TogglePanels,
    Act::NewTheme, Act::ImportTheme, Act::ExportTheme, Act::DeleteTheme,
    Act::CheckUpdates, Act::Shortcuts, Act::About,
    Act::SwapColors, Act::DefaultColors, Act::BrushSmaller, Act::BrushBigger,
];

const CMD: Modifiers = Modifiers::COMMAND;
const fn m(alt: bool, shift: bool, cmd: bool) -> Modifiers {
    Modifiers { alt, ctrl: false, shift, mac_cmd: false, command: cmd }
}

/// Keyboard shortcuts (Photoshop's, as in the old Lumen). More specific ones are listed first.
pub fn shortcuts() -> Vec<(Act, KeyboardShortcut)> {
    let k = |mods: Modifiers, key: Key| KeyboardShortcut::new(mods, key);
    let s = m(false, true, true); // Shift+Ctrl
    let a = m(true, false, true); // Alt+Ctrl
    let as_ = m(true, true, true); // Alt+Shift+Ctrl
    let mut v = vec![
        (Act::Export, k(as_, Key::W)),
        (Act::NewLayerQuick, k(as_, Key::N)),
        (Act::Redo, k(s, Key::Z)),
        (Act::SaveAs, k(s, Key::S)),
        (Act::CopyMerged, k(s, Key::C)),
        (Act::PasteInPlace, k(s, Key::V)),
        (Act::NewLayer, k(s, Key::N)),
        (Act::ViaCut, k(s, Key::J)),
        (Act::Front, k(s, Key::CloseBracket)),
        (Act::Back, k(s, Key::OpenBracket)),
        (Act::MergeVisible, k(s, Key::E)),
        (Act::SelInverse, k(s, Key::I)),
        (Act::Reselect, k(s, Key::D)),
        (Act::Feather, k(m(false, true, false), Key::F6)),
        (Act::CloseAll, k(a, Key::W)),
        (Act::ImageSize, k(a, Key::I)),
        (Act::CanvasSize, k(a, Key::C)),
        (Act::LastFilter, k(a, Key::F)),
        (Act::Plugins, k(a, Key::X)),
        (Act::SelAbove, k(m(true, false, false), Key::CloseBracket)),
        (Act::SelBelow, k(m(true, false, false), Key::OpenBracket)),
        (Act::New, k(CMD, Key::N)),
        (Act::Open, k(CMD, Key::O)),
        (Act::Close, k(CMD, Key::W)),
        (Act::Save, k(CMD, Key::S)),
        (Act::Quit, k(CMD, Key::Q)),
        (Act::Undo, k(CMD, Key::Z)),
        (Act::Redo, k(CMD, Key::Y)),
        (Act::Cut, k(CMD, Key::X)),
        (Act::Copy, k(CMD, Key::C)),
        (Act::Paste, k(CMD, Key::V)),
        (Act::Invert, k(CMD, Key::I)),
        (Act::HueSat, k(CMD, Key::U)),
        (Act::Desaturate, k(s, Key::U)),
        (Act::ViaCopy, k(CMD, Key::J)),
        (Act::Forward, k(CMD, Key::CloseBracket)),
        (Act::Backward, k(CMD, Key::OpenBracket)),
        (Act::MergeDown, k(CMD, Key::E)),
        (Act::SelAll, k(CMD, Key::A)),
        (Act::Deselect, k(CMD, Key::D)),
        (Act::ZoomIn, k(CMD, Key::Equals)),
        (Act::ZoomIn, k(CMD, Key::Plus)),
        (Act::ZoomOut, k(CMD, Key::Minus)),
        (Act::Fit, k(CMD, Key::Num0)),
        (Act::Actual, k(CMD, Key::Num1)),
        (Act::FillBg, k(CMD, Key::Backspace)),
        (Act::FillFg, k(m(true, false, false), Key::Backspace)),
        (Act::Clear, k(Modifiers::NONE, Key::Delete)),
        (Act::Clear, k(Modifiers::NONE, Key::Backspace)),
        (Act::Shortcuts, k(Modifiers::NONE, Key::F1)),
        (Act::TogglePanels, k(Modifiers::NONE, Key::Tab)),
        (Act::SwapColors, k(Modifiers::NONE, Key::X)),
        (Act::DefaultColors, k(Modifiers::NONE, Key::D)),
        (Act::BrushSmaller, k(Modifiers::NONE, Key::OpenBracket)),
        (Act::BrushBigger, k(Modifiers::NONE, Key::CloseBracket)),
    ];
    // most modifiers first, so Shift+Ctrl+Z isn't taken by Ctrl+Z
    v.sort_by_key(|(_, s)| {
        let mm = s.modifiers;
        std::cmp::Reverse(mm.alt as u8 + mm.shift as u8 + (mm.command || mm.ctrl) as u8)
    });
    v
}

pub fn label(a: Act) -> &'static str {
    match a {
        Act::New => "New…", Act::Open => "Open…", Act::Close => "Close", Act::CloseAll => "Close All",
        Act::Save => "Save", Act::SaveAs => "Save As…", Act::Export => "Export As…", Act::Quit => "Exit",
        Act::Undo => "Undo", Act::Redo => "Redo", Act::Cut => "Cut", Act::Copy => "Copy",
        Act::CopyMerged => "Copy Merged", Act::Paste => "Paste", Act::PasteInPlace => "Paste in Place", Act::Clear => "Clear",
        Act::FillFg => "Fill with Foreground Color", Act::FillBg => "Fill with Background Color",
        Act::Invert => "Invert", Act::Desaturate => "Desaturate", Act::HueSat => "Hue/Saturation…",
        Act::ImageSize => "Image Size…", Act::CanvasSize => "Canvas Size…", Act::Rot180 => "180°",
        Act::Rot90 => "90° Clockwise", Act::Rot270 => "90° Counter Clockwise", Act::FlipH => "Flip Canvas Horizontal",
        Act::FlipV => "Flip Canvas Vertical", Act::CropSel => "Crop to Selection", Act::Trim => "Trim Transparent Pixels",
        Act::NewLayer => "Layer…", Act::NewLayerQuick => "New Layer", Act::LayerFromBg => "Layer from Background",
        Act::BgFromLayer => "Background from Layer", Act::ViaCopy => "Layer via Copy", Act::ViaCut => "Layer via Cut",
        Act::DupLayer => "Duplicate Layer", Act::DelLayer => "Delete Layer", Act::RenameLayer => "Rename Layer…",
        Act::LayerProps => "Layer Properties…", Act::Rasterize => "Type", Act::SelectPixels => "Select Layer Pixels",
        Act::Front => "Bring to Front", Act::Forward => "Bring Forward", Act::Backward => "Send Backward",
        Act::Back => "Send to Back", Act::SelAbove => "Select Layer Above", Act::SelBelow => "Select Layer Below",
        Act::MergeDown => "Merge Down", Act::MergeVisible => "Merge Visible", Act::Flatten => "Flatten Image",
        Act::SelAll => "All", Act::Deselect => "Deselect", Act::Reselect => "Reselect", Act::SelInverse => "Inverse",
        Act::Feather => "Feather…", Act::Grow => "Expand…", Act::Shrink => "Contract…",
        Act::LastFilter => "Last Filter", Act::Plugins => "Plugins…",
        Act::ZoomIn => "Zoom In", Act::ZoomOut => "Zoom Out", Act::Fit => "Fit on Screen", Act::Actual => "100%",
        Act::TogglePanels => "Show Panels",
        Act::NewTheme => "New Theme…", Act::ImportTheme => "Import Theme…", Act::ExportTheme => "Export Current Theme…",
        Act::DeleteTheme => "Delete Current Theme",
        Act::CheckUpdates => "Check for Updates…", Act::Shortcuts => "Keyboard Shortcuts", Act::About => "About Lumen",
        Act::SwapColors => "Swap Colors", Act::DefaultColors => "Default Colors",
        Act::BrushSmaller => "Smaller Brush", Act::BrushBigger => "Bigger Brush",
    }
}

/// "Ctrl+Shift+Z" style text for a menu.
pub fn shortcut_text(ctx: &egui::Context, a: Act) -> String {
    let t = shortcuts().into_iter().rev().find(|(x, _)| *x == a).map(|(_, s)| ctx.format_shortcut(&s)).unwrap_or_default();
    // egui spells some keys out; show the symbols people know
    t.replace("CloseBracket", "]").replace("OpenBracket", "[").replace("Equals", "=").replace("Plus", "+")
        .replace("Minus", "-").replace("Num0", "0").replace("Num1", "1")
}

/// Name for the shortcuts list (menu labels can be ambiguous out of context).
pub fn long_label(a: Act) -> &'static str {
    match a {
        Act::NewLayer => "New Layer…",
        Act::NewLayerQuick => "New Layer (no dialog)",
        Act::SelAll => "Select All",
        Act::SelInverse => "Inverse Selection",
        Act::Reselect => "Reselect",
        Act::New => "New Picture…",
        Act::Clear => "Clear Selection",
        Act::Plugins => "Plugins Window",
        Act::Feather => "Feather Selection…",
        _ => label(a),
    }
}

/// Acts that are plain keys and must not fire while typing or when other modifiers are held.
pub fn is_plain(s: &KeyboardShortcut) -> bool {
    s.modifiers.is_none()
}

/// "Ctrl+L", "Alt+Shift+Ctrl+B"… → a shortcut (Ctrl is Cmd on a Mac).
pub fn parse_shortcut(text: &str) -> Option<KeyboardShortcut> {
    let (mut ctrl, mut shift, mut alt) = (false, false, false);
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" | "control" => ctrl = true,
            "shift" => shift = true,
            "alt" | "option" => alt = true,
            _ => key = Key::from_name(part),
        }
    }
    let mut m = Modifiers::NONE;
    if ctrl {
        m = m.plus(Modifiers::COMMAND);
    }
    if shift {
        m = m.plus(Modifiers::SHIFT);
    }
    if alt {
        m = m.plus(Modifiers::ALT);
    }
    Some(KeyboardShortcut::new(m, key?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_actions_share_a_shortcut() {
        let list = shortcuts();
        for (i, (a, k)) in list.iter().enumerate() {
            for (b, k2) in &list[i + 1..] {
                assert!(k != k2, "{a:?} and {b:?} both use the same shortcut");
            }
        }
    }
}
