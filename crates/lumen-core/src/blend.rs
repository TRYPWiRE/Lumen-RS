//! The 27 Photoshop blend modes, working on premultiplied RGBA8.

use crate::color::div255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Dissolve,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    LinearDodge,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

use BlendMode::*;

/// In menu order; `None` marks a separator.
pub const MENU: &[Option<BlendMode>] = &[
    Some(Normal), Some(Dissolve), None,
    Some(Darken), Some(Multiply), Some(ColorBurn), Some(LinearBurn), Some(DarkerColor), None,
    Some(Lighten), Some(Screen), Some(ColorDodge), Some(LinearDodge), Some(LighterColor), None,
    Some(Overlay), Some(SoftLight), Some(HardLight), Some(VividLight), Some(LinearLight), Some(PinLight), Some(HardMix), None,
    Some(Difference), Some(Exclusion), Some(Subtract), Some(Divide), None,
    Some(Hue), Some(Saturation), Some(Color), Some(Luminosity),
];

impl BlendMode {
    pub fn all() -> impl Iterator<Item = BlendMode> {
        MENU.iter().flatten().copied()
    }

    /// By menu name ("Multiply", "Linear Dodge (Add)", …), ignoring case; also "Linear Dodge".
    pub fn from_label(name: &str) -> Option<BlendMode> {
        let n = name.trim().to_ascii_lowercase();
        BlendMode::all().find(|b| b.label().to_ascii_lowercase() == n || b.label().to_ascii_lowercase().split(" (").next() == Some(n.as_str()))
    }

    pub fn label(self) -> &'static str {
        match self {
            Normal => "Normal",
            Dissolve => "Dissolve",
            Darken => "Darken",
            Multiply => "Multiply",
            ColorBurn => "Color Burn",
            LinearBurn => "Linear Burn",
            DarkerColor => "Darker Color",
            Lighten => "Lighten",
            Screen => "Screen",
            ColorDodge => "Color Dodge",
            LinearDodge => "Linear Dodge (Add)",
            LighterColor => "Lighter Color",
            Overlay => "Overlay",
            SoftLight => "Soft Light",
            HardLight => "Hard Light",
            VividLight => "Vivid Light",
            LinearLight => "Linear Light",
            PinLight => "Pin Light",
            HardMix => "Hard Mix",
            Difference => "Difference",
            Exclusion => "Exclusion",
            Subtract => "Subtract",
            Divide => "Divide",
            Hue => "Hue",
            Saturation => "Saturation",
            Color => "Color",
            Luminosity => "Luminosity",
        }
    }

    /// Photoshop's 4-character key, used in PSD files.
    pub fn psd_key(self) -> &'static [u8; 4] {
        match self {
            Normal => b"norm",
            Dissolve => b"diss",
            Darken => b"dark",
            Multiply => b"mul ",
            ColorBurn => b"idiv",
            LinearBurn => b"lbrn",
            DarkerColor => b"dkCl",
            Lighten => b"lite",
            Screen => b"scrn",
            ColorDodge => b"div ",
            LinearDodge => b"lddg",
            LighterColor => b"lgCl",
            Overlay => b"over",
            SoftLight => b"sLit",
            HardLight => b"hLit",
            VividLight => b"vLit",
            LinearLight => b"lLit",
            PinLight => b"pLit",
            HardMix => b"hMix",
            Difference => b"diff",
            Exclusion => b"smud",
            Subtract => b"fsub",
            Divide => b"fdiv",
            Hue => b"hue ",
            Saturation => b"sat ",
            Color => b"colr",
            Luminosity => b"lum ",
        }
    }

    pub fn from_psd_key(k: &[u8]) -> BlendMode {
        BlendMode::all().find(|m| m.psd_key() == k).unwrap_or(Normal)
    }
}

// ---------------------------------------------------------------------------------------------- maths
#[inline(always)]
fn sep(mode: BlendMode, b: f32, s: f32) -> f32 {
    match mode {
        Multiply => b * s,
        Screen => b + s - b * s,
        Overlay => hard_light(s, b),
        Darken => b.min(s),
        Lighten => b.max(s),
        ColorDodge => {
            if b == 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }
        ColorBurn => {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }
        HardLight => hard_light(b, s),
        SoftLight => {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }
        Difference => (b - s).abs(),
        Exclusion => b + s - 2.0 * b * s,
        LinearBurn => (b + s - 1.0).max(0.0),
        LinearDodge => (b + s).min(1.0),
        VividLight => {
            if s <= 0.5 {
                sep(ColorBurn, b, 2.0 * s)
            } else {
                sep(ColorDodge, b, 2.0 * s - 1.0)
            }
        }
        LinearLight => (b + 2.0 * s - 1.0).clamp(0.0, 1.0),
        PinLight => {
            if s <= 0.5 {
                b.min(2.0 * s)
            } else {
                b.max(2.0 * s - 1.0)
            }
        }
        HardMix => {
            if b + s >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        Subtract => (b - s).max(0.0),
        Divide => {
            if s <= 0.0 {
                if b > 0.0 { 1.0 } else { 0.0 }
            } else {
                (b / s).min(1.0)
            }
        }
        _ => s,
    }
}

#[inline(always)]
fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        b * 2.0 * s
    } else {
        let s2 = 2.0 * s - 1.0;
        b + s2 - b * s2
    }
}

#[inline(always)]
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut o = c;
    if n < 0.0 {
        for v in &mut o {
            *v = l + (*v - l) * l / (l - n).max(1e-6);
        }
    }
    if x > 1.0 {
        for v in &mut o {
            *v = l + (*v - l) * (1.0 - l) / (x - l).max(1e-6);
        }
    }
    o
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    if mx <= mn {
        return [0.0; 3];
    }
    let mut o = [0.0; 3];
    for i in 0..3 {
        o[i] = if c[i] == mx {
            s
        } else if c[i] == mn {
            0.0
        } else {
            (c[i] - mn) * s / (mx - mn)
        };
    }
    o
}

#[inline(always)]
fn non_sep(mode: BlendMode, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    match mode {
        Hue => set_lum(set_sat(s, sat(b)), lum(b)),
        Saturation => set_lum(set_sat(b, sat(s)), lum(b)),
        Color => set_lum(s, lum(b)),
        Luminosity => set_lum(b, lum(s)),
        DarkerColor => {
            if s[0] + s[1] + s[2] < b[0] + b[1] + b[2] { s } else { b }
        }
        LighterColor => {
            if s[0] + s[1] + s[2] > b[0] + b[1] + b[2] { s } else { b }
        }
        _ => s,
    }
}

#[inline(always)]
fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h
}

/// Blend a run of premultiplied source pixels onto premultiplied destination pixels.
/// `opacity` is 0..=255. `x`, `y` are the document position of the first pixel (for Dissolve's pattern).
pub fn blend_span(mode: BlendMode, dst: &mut [u8], src: &[u8], opacity: u32, x: i32, y: i32, seed: u32) {
    debug_assert_eq!(dst.len(), src.len());
    if opacity == 0 {
        return;
    }
    match mode {
        Normal => {
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                let sa = s[3] as u32;
                if sa == 0 {
                    continue;
                }
                if sa == 255 && opacity == 255 {
                    d.copy_from_slice(s);
                    continue;
                }
                let k = 255 - div255(sa * opacity);
                for i in 0..4 {
                    d[i] = (div255(s[i] as u32 * opacity) + div255(d[i] as u32 * k)).min(255) as u8;
                }
            }
        }
        Dissolve => {
            for (n, (d, s)) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)).enumerate() {
                let a = div255(s[3] as u32 * opacity);
                if a == 0 {
                    continue;
                }
                if hash(x + n as i32, y, seed) % 255 < a {
                    // shows the source pixel at full strength
                    let sa = s[3] as u32;
                    for i in 0..3 {
                        d[i] = ((s[i] as u32 * 255 + sa / 2) / sa.max(1)).min(255) as u8;
                    }
                    d[3] = 255;
                }
            }
        }
        _ => {
            let nonsep = matches!(mode, Hue | Saturation | Color | Luminosity | DarkerColor | LighterColor);
            let op = opacity as f32 / 255.0;
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                if s[3] == 0 {
                    continue;
                }
                let sa = s[3] as f32 / 255.0 * op;
                let da = d[3] as f32 / 255.0;
                // straight colours
                let sinv = 255.0 * s[3] as f32;
                let sc = [s[0] as f32 / sinv * 255.0, s[1] as f32 / sinv * 255.0, s[2] as f32 / sinv * 255.0];
                let sc = [sc[0].min(1.0), sc[1].min(1.0), sc[2].min(1.0)];
                let (bc, dpre) = if d[3] == 0 {
                    ([0.0f32; 3], [0.0f32; 3])
                } else {
                    let dinv = 255.0 * d[3] as f32;
                    (
                        [(d[0] as f32 / dinv * 255.0).min(1.0), (d[1] as f32 / dinv * 255.0).min(1.0),
                         (d[2] as f32 / dinv * 255.0).min(1.0)],
                        [d[0] as f32 / 255.0, d[1] as f32 / 255.0, d[2] as f32 / 255.0],
                    )
                };
                let mixed = if nonsep {
                    non_sep(mode, bc, sc)
                } else {
                    [sep(mode, bc[0], sc[0]), sep(mode, bc[1], sc[1]), sep(mode, bc[2], sc[2])]
                };
                let ra = sa + da - sa * da;
                for i in 0..3 {
                    // W3C compositing: (1 - αb)·Cs·αs + (1 - αs)·Cb·αb + αs·αb·B(Cb, Cs)   (premultiplied out)
                    let c = (1.0 - da) * sc[i] * sa + (1.0 - sa) * dpre[i] + sa * da * mixed[i];
                    d[i] = (c * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
                d[3] = (ra * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                for i in 0..3 {
                    d[i] = d[i].min(d[3]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(mode: BlendMode, b: [u8; 4], s: [u8; 4]) -> [u8; 4] {
        let mut d = b;
        blend_span(mode, &mut d, &s, 255, 0, 0, 1);
        d
    }

    #[test]
    fn modes_on_opaque_pixels() {
        let b = [200, 100, 50, 255];
        let s = [100, 200, 128, 255];
        assert_eq!(one(Normal, b, s), s);
        assert_eq!(one(Multiply, b, s), [78, 78, 25, 255]);
        assert_eq!(one(Screen, b, s), [222, 222, 153, 255]);
        assert_eq!(one(Darken, b, s), [100, 100, 50, 255]);
        assert_eq!(one(Lighten, b, s), [200, 200, 128, 255]);
        assert_eq!(one(Difference, b, s), [100, 100, 78, 255]);
        assert_eq!(one(Subtract, b, s), [100, 0, 0, 255]);
        assert_eq!(one(LinearDodge, b, s), [255, 255, 178, 255]);
        let l = one(Luminosity, [255, 0, 0, 255], [128, 128, 128, 255]);
        assert!(l[0] > l[1] && l[1] == l[2], "keeps red's hue, takes grey's brightness: {l:?}");
        for m in BlendMode::all() {
            let r = one(m, b, s);
            assert_eq!(r[3], 255, "{m:?}");
            assert_eq!(BlendMode::from_psd_key(m.psd_key()), m);
        }
        assert_eq!(BlendMode::all().count(), 27);
    }

    #[test]
    fn normal_with_opacity_and_transparency() {
        let mut d = [0u8, 0, 0, 0];
        blend_span(Normal, &mut d, &[255, 0, 0, 255], 128, 0, 0, 0);
        assert_eq!(d, [128, 0, 0, 128]);
        // a blend mode over transparency behaves like Normal
        let mut d = [0u8, 0, 0, 0];
        blend_span(Multiply, &mut d, &[100, 50, 25, 255], 255, 0, 0, 0);
        assert_eq!(d, [100, 50, 25, 255]);
        // half-transparent premultiplied source
        let mut d = [0u8, 0, 255, 255];
        blend_span(Normal, &mut d, &[128, 0, 0, 128], 255, 0, 0, 0);
        assert_eq!(d, [128, 0, 127, 255]);
    }
}
