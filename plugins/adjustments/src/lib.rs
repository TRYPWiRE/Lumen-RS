//! Adjustments Pro for Lumen: Photoshop's colour and tone adjustments. Runs in Lumen's WebAssembly sandbox.

use lumen_pixels::{blur, Buf, Edge};
use lumen_plugin_sdk::{host, Image, Params};

pub const PHOTO_FILTERS: [(&str, [u8; 3]); 18] = [
    ("Warming Filter (85)", [0xec, 0x8a, 0x00]), ("Warming Filter (LBA)", [0xfa, 0x96, 0x00]),
    ("Warming Filter (81)", [0xeb, 0xb1, 0x13]), ("Cooling Filter (80)", [0x00, 0x6d, 0xff]),
    ("Cooling Filter (LBB)", [0x00, 0x5d, 0xff]), ("Cooling Filter (82)", [0x00, 0xb5, 0xff]),
    ("Red", [0xea, 0x1a, 0x1a]), ("Orange", [0xf2, 0x84, 0x17]), ("Yellow", [0xf9, 0xe3, 0x1c]), ("Green", [0x19, 0xc9, 0x19]),
    ("Cyan", [0x1d, 0xcb, 0xea]), ("Blue", [0x1d, 0x35, 0xea]), ("Violet", [0x9b, 0x1d, 0xea]), ("Magenta", [0xe3, 0x18, 0xe3]),
    ("Sepia", [0xac, 0x7a, 0x33]), ("Deep Red", [0xff, 0x00, 0x00]), ("Deep Blue", [0x00, 0x22, 0xcd]), ("Underwater", [0x00, 0xc1, 0xb1]),
];

pub fn run(command: &str, p: &Params, img: &mut Image) -> Result<(), String> {
    let (w, h) = (img.width as usize, img.height as usize);
    let px = &mut *img.pixels;
    let f = |k: &str, d: f32| p.f32(k, d);
    match command {
        "levels" => {
            let lut = levels_lut(f("in_black", 0.0), f("gamma", 1.0), f("in_white", 255.0), f("out_black", 0.0), f("out_white", 255.0));
            let ch = p.choice("channel", 0);
            let luts: [Option<&[u8; 256]>; 3] = std::array::from_fn(|c| (ch == 0 || ch == c + 1).then_some(&lut));
            apply_luts(px, luts);
        }
        "curves" => {
            let pts = |c: usize| curve_points(p, c);
            let master = monotone_curve(&pts(0));
            let own: Vec<[u8; 256]> = (1..=3).map(|c| {
                let t = monotone_curve(&pts(c));
                std::array::from_fn(|i| t[master[i] as usize])
            }).collect();
            apply_luts(px, [Some(&own[0]), Some(&own[1]), Some(&own[2])]);
        }
        "exposure" => {
            let (e, off, g) = (2f32.powf(f("exposure", 0.0)), f("offset", 0.0), 1.0 / f("gamma", 1.0).max(0.01));
            rgb_map(px, |c| c.map(|v| ((v.powf(2.2) * e + off).clamp(0.0, 1.0).powf(1.0 / 2.2)).powf(g)));
        }
        "vibrance" => {
            let (v, s) = (f("vibrance", 0.0) / 100.0, f("saturation", 0.0) / 100.0);
            rgb_map(px, |c| {
                let l = lum(c);
                let sat = max3(c) - min3(c);
                let k = if v > 0.0 { 1.0 + v * (1.0 - sat) } else { 1.0 + v } * (1.0 + s);
                c.map(|x| (l + (x - l) * k).clamp(0.0, 1.0))
            });
        }
        "hue-saturation" => {
            let (hue, sat, light, colorize) = (f("hue", 0.0), f("saturation", 0.0), f("lightness", 0.0), p.bool("colorize", false));
            rgb_map(px, |c| {
                let mut out = if colorize {
                    let l = lum(c);
                    let s = if sat != 0.0 { ((sat + 100.0) / 200.0).max(0.0) } else { 0.25 };
                    let o = hsv_to_rgb(hue.rem_euclid(360.0) / 360.0, s, 1.0);
                    let k = l / lum(o).max(1e-6);
                    o.map(|x| x * k)
                } else {
                    let (h, s, v) = rgb_to_hsv(c);
                    hsv_to_rgb((h + hue / 360.0).rem_euclid(1.0), (s * (1.0 + sat / 100.0)).clamp(0.0, 1.0), v)
                };
                if light > 0.0 {
                    out = out.map(|x| x + (1.0 - x) * light / 100.0);
                } else if light < 0.0 {
                    out = out.map(|x| x * (1.0 + light / 100.0));
                }
                out.map(|x| x.clamp(0.0, 1.0))
            });
        }
        "color-balance" => {
            let tone = p.choice("tone", 1).min(2);
            let shift = [f("cyan_red", 0.0), f("magenta_green", 0.0), f("yellow_blue", 0.0)].map(|v| v / 100.0 * 0.4);
            let preserve = p.bool("preserve", true);
            rgb_map(px, |c| {
                let l = lum(c);
                let wt = match tone {
                    0 => (1.0 - l * 2.5).clamp(0.0, 1.0),
                    1 => (1.0 - (l - 0.5).abs() * 2.2).clamp(0.0, 1.0),
                    _ => ((l - 0.6) * 2.5).clamp(0.0, 1.0),
                };
                let o = [0, 1, 2].map(|i| (c[i] + wt * shift[i]).clamp(0.0, 1.0));
                if preserve { keep_lum(o, l) } else { o }
            });
        }
        "black-white" => {
            let wts = [f("reds", 40.0), f("yellows", 60.0), f("greens", 40.0), f("cyans", 60.0), f("blues", 20.0), f("magentas", 80.0)].map(|v| v / 100.0);
            let tint = p.bool("tint", false).then(|| p.color("tint_color", [225, 211, 179, 255]).map(|v| v as f32 / 255.0));
            rgb_map(px, |c| {
                let mut idx = [0usize, 1, 2];
                idx.sort_by(|a, b| c[*a].total_cmp(&c[*b]));
                let (mn, mid, mx) = (c[idx[0]], c[idx[1]], c[idx[2]]);
                let (prim, second) = (idx[2], idx[1]);
                let wp = [wts[0], wts[2], wts[4]][prim];
                let ws = match prim + second {
                    1 => wts[1], // red + green = yellow
                    3 => wts[3], // green + blue = cyan
                    _ => wts[5], // red + blue = magenta
                };
                let g = (mn + (mid - mn) * ws + (mx - mid) * wp).clamp(0.0, 1.0);
                match tint {
                    Some(t) => [0, 1, 2].map(|i| if g < 0.5 { 2.0 * g * t[i] } else { 1.0 - 2.0 * (1.0 - g) * (1.0 - t[i]) }),
                    None => [g; 3],
                }
            });
        }
        "photo-filter" => {
            let col = PHOTO_FILTERS[p.choice("filter", 0).min(PHOTO_FILTERS.len() - 1)].1.map(|v| v as f32 / 255.0);
            let d = f("density", 25.0) / 100.0;
            let preserve = p.bool("preserve", true);
            rgb_map(px, |c| {
                let o = [0, 1, 2].map(|i| (c[i] * (1.0 - d) + c[i] * col[i] * d * 2.0).clamp(0.0, 1.0));
                if preserve { keep_lum(o, lum(c)) } else { o }
            });
        }
        "gradient-map" => {
            let mut c0 = p.color("start", p.color("_fg", [0, 0, 0, 255])).map(|v| v as f32 / 255.0);
            let mut c1 = p.color("end", p.color("_bg", [255; 4])).map(|v| v as f32 / 255.0);
            if p.bool("reverse", false) {
                std::mem::swap(&mut c0, &mut c1);
            }
            rgb_map(px, |c| {
                let t = lum(c);
                [0, 1, 2].map(|i| c0[i] + (c1[i] - c0[i]) * t)
            });
        }
        "shadows-highlights" => {
            let (sh, hi) = (f("shadows", 35.0) / 100.0, f("highlights", 0.0) / 100.0);
            let mut l = Buf { w, h, c: 1, d: px.chunks_exact(4).map(|q| lum(rgb(q))).collect() };
            blur(&mut l, f("radius", 30.0) / 3.0, Edge::Clamp);
            for (q, lb) in px.chunks_exact_mut(4).zip(&l.d) {
                let (lift, cut) = (sh * (1.0 - lb).powi(2), hi * lb * lb);
                let c = rgb(q).map(|x| (x + lift * (1.0 - x) * 0.9 - cut * x * 0.6).clamp(0.0, 1.0));
                put(q, c);
            }
        }
        "equalize" => equalize(px),
        "auto-tone" => {
            let m = stretch_maps(px, true, 0.001);
            rgb_map(px, |c| [0, 1, 2].map(|i| m[i](c[i])));
        }
        "auto-contrast" => {
            let m = stretch_maps(px, false, 0.001);
            rgb_map(px, |c| c.map(|x| m[0](x)));
        }
        "auto-color" => {
            let means = channel_means(px);
            let gray = (means[0] + means[1] + means[2]) / 3.0;
            rgb_map(px, |c| [0, 1, 2].map(|i| (c[i] * gray / means[i].max(1e-3)).clamp(0.0, 1.0)));
            let m = stretch_maps(px, true, 0.0005);
            rgb_map(px, |c| [0, 1, 2].map(|i| m[i](c[i])));
        }
        other => return Err(format!("Adjustments Pro doesn't have “{other}”.")),
    }
    if host::cancelled() {
        return Err("Cancelled".into());
    }
    host::progress(1.0);
    Ok(())
}

lumen_plugin_sdk::export_plugin!(run);

fn rgb(q: &[u8]) -> [f32; 3] {
    [q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0]
}

fn put(q: &mut [u8], c: [f32; 3]) {
    for i in 0..3 {
        q[i] = (c[i] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    }
}

fn rgb_map(px: &mut [u8], f: impl Fn([f32; 3]) -> [f32; 3]) {
    for q in px.chunks_exact_mut(4) {
        let c = f(rgb(q));
        put(q, c);
    }
}

fn lum(c: [f32; 3]) -> f32 {
    c[0] * 0.299 + c[1] * 0.587 + c[2] * 0.114
}

fn max3(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2])
}

fn min3(c: [f32; 3]) -> f32 {
    c[0].min(c[1]).min(c[2])
}

fn keep_lum(o: [f32; 3], l: f32) -> [f32; 3] {
    let k = l / lum(o).max(1e-6);
    o.map(|x| (x * k).clamp(0.0, 1.0))
}

pub fn rgb_to_hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let (mx, mn) = (max3(c), min3(c));
    let d = mx - mn;
    let h = if d == 0.0 {
        0.0
    } else if mx == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    ((h / 6.0).rem_euclid(1.0), if mx > 0.0 { d / mx } else { 0.0 }, mx)
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let i = ((h * 6.0).floor() as i32).rem_euclid(6);
    let f = h * 6.0 - (h * 6.0).floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - f * s), v * (1.0 - (1.0 - f) * s));
    match i {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

pub fn levels_lut(in_black: f32, gamma: f32, in_white: f32, out_black: f32, out_white: f32) -> [u8; 256] {
    std::array::from_fn(|x| {
        let v = ((x as f32 - in_black) / (in_white - in_black).max(1.0)).clamp(0.0, 1.0).powf(1.0 / gamma.max(0.01));
        (out_black + v * (out_white - out_black) + 0.5).clamp(0.0, 255.0) as u8
    })
}

fn apply_luts(px: &mut [u8], luts: [Option<&[u8; 256]>; 3]) {
    for q in px.chunks_exact_mut(4) {
        for c in 0..3 {
            if let Some(l) = luts[c] {
                q[c] = l[q[c] as usize];
            }
        }
    }
}

/// The points of one curve (0 = RGB, 1-3 = R, G, B) from the "curves" value: {"0": [[x, y], ...], ...}.
fn curve_points(p: &Params, c: usize) -> Vec<(f64, f64)> {
    let v = p.raw("curves").and_then(|v| v.get(c.to_string())).and_then(|v| v.as_array());
    let pts: Vec<(f64, f64)> = v.map(|a| a.iter().filter_map(|q| Some((q.get(0)?.as_f64()?, q.get(1)?.as_f64()?))).collect()).unwrap_or_default();
    if pts.is_empty() { vec![(0.0, 0.0), (255.0, 255.0)] } else { pts }
}

pub use lumen_pixels::monotone_curve;

/// Visible pixels (or all of them if none are).
fn visible(px: &[u8]) -> impl Iterator<Item = &[u8]> {
    let any = px.chunks_exact(4).any(|q| q[3] > 0);
    px.chunks_exact(4).filter(move |q| !any || q[3] > 0)
}

fn equalize(px: &mut [u8]) {
    let mut hist = [0f64; 256];
    for q in visible(px) {
        hist[(lum(rgb(q)) * 255.0) as usize] += 1.0;
    }
    let mut cdf = [0f64; 256];
    let mut acc = 0.0;
    for i in 0..256 {
        acc += hist[i];
        cdf[i] = acc;
    }
    let lo = cdf.iter().copied().find(|v| *v > 0.0).unwrap_or(0.0);
    let span = (cdf[255] - lo).max(1.0);
    rgb_map(px, |c| {
        let l = (lum(c) * 255.0) as usize;
        let target = ((cdf[l] - lo) / span).clamp(0.0, 1.0) as f32;
        let k = target / (l as f32 / 255.0).max(1e-3);
        c.map(|x| (x * k).clamp(0.0, 1.0))
    });
}

fn channel_means(px: &[u8]) -> [f32; 3] {
    let (mut s, mut n) = ([0f64; 3], 0f64);
    for q in visible(px) {
        for i in 0..3 {
            s[i] += q[i] as f64 / 255.0;
        }
        n += 1.0;
    }
    s.map(|v| (v / n.max(1.0)) as f32)
}

type Stretch = Box<dyn Fn(f32) -> f32>;

/// Stretch so the darkest and lightest `clip` fraction map to black and white (per channel, or by luminance).
fn stretch_maps(px: &[u8], per_channel: bool, clip: f64) -> [Stretch; 3] {
    let quant = |hist: &[u64; 256]| {
        let total: u64 = hist.iter().sum();
        let find = |q: f64| {
            let target = (q * total as f64) as u64;
            let mut acc = 0;
            for (i, h) in hist.iter().enumerate() {
                acc += h;
                if acc > target {
                    return i as f32 / 255.0;
                }
            }
            1.0
        };
        (find(clip), find(1.0 - clip))
    };
    let mk = |(lo, hi): (f32, f32)| -> Stretch { Box::new(move |x: f32| ((x - lo) / (hi - lo).max(1e-3)).clamp(0.0, 1.0)) };
    if per_channel {
        let mut hists = [[0u64; 256]; 3];
        for q in visible(px) {
            for i in 0..3 {
                hists[i][q[i] as usize] += 1;
            }
        }
        [mk(quant(&hists[0])), mk(quant(&hists[1])), mk(quant(&hists[2]))]
    } else {
        let mut hist = [0u64; 256];
        for q in visible(px) {
            hist[(lum(rgb(q)) * 255.0) as usize] += 1;
        }
        let r = quant(&hist);
        [mk(r), mk(r), mk(r)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> (Vec<u8>, u32, u32) {
        let (w, h) = (32u32, 16u32);
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.extend_from_slice(&[(40 + x * 5) as u8, (60 + y * 6) as u8, ((x + y) * 3 + 30) as u8, 255]);
            }
        }
        (px, w, h)
    }

    #[test]
    fn every_adjustment_runs() {
        let p = Params::empty().with("exposure", 1.0).with("vibrance", 50).with("hue", 40).with("cyan_red", 60).with("density", 60)
            .with("shadows", 60).with("in_black", 30).with("start", "#203040")
            .with("curves", serde_json::json!({"0": [[0, 0], [128, 180], [255, 255]]}));
        for cmd in ["levels", "curves", "exposure", "vibrance", "hue-saturation", "color-balance", "black-white", "photo-filter",
            "gradient-map", "shadows-highlights", "equalize", "auto-tone", "auto-contrast", "auto-color"] {
            let (mut px, w, h) = picture();
            let before = px.clone();
            run(cmd, &p, &mut Image { width: w, height: h, pixels: &mut px }).unwrap();
            assert!(px != before, "{cmd} changed nothing");
            assert!(px.chunks_exact(4).all(|q| q[3] == 255), "{cmd} touched alpha");
        }
    }

    #[test]
    fn curves_are_smooth_and_monotone() {
        let id = monotone_curve(&[(0.0, 0.0), (255.0, 255.0)]);
        assert!(id.iter().enumerate().all(|(i, v)| *v as usize == i));
        let s = monotone_curve(&[(0.0, 0.0), (64.0, 40.0), (192.0, 215.0), (255.0, 255.0)]);
        assert!(s.windows(2).all(|w| w[1] >= w[0]));
        assert!(s[64] == 40 && s[192] == 215);
        let flat = monotone_curve(&[(100.0, 30.0)]);
        assert!(flat.iter().all(|v| *v == 30));
    }

    #[test]
    fn hsv_round_trip() {
        for c in [[0.2, 0.5, 0.9], [1.0, 0.0, 0.0], [0.3, 0.3, 0.3], [0.9, 0.8, 0.1]] {
            let (h, s, v) = rgb_to_hsv(c);
            let b = hsv_to_rgb(h, s, v);
            for i in 0..3 {
                assert!((c[i] - b[i]).abs() < 1e-4, "{c:?} -> {b:?}");
            }
        }
    }
}
