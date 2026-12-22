//! The work behind Lumen's media plugins: Image Optimiser, GIF Optimiser, WebP to GIF, Batch Converter,
//! WebP Flipbook, Overlay Studio and Video to GIF. Each takes file bytes and settings and returns file bytes.

use crate::{decode, encode_still, fit_in_square, gif_out, png_out, resize, resize_to_spec, scale, webp_out, Anim, Spec};
use image::RgbaImage;

/// Progress (0..1) and "has the user cancelled?", from the plugin host.
pub struct Ctx<'a> {
    pub progress: &'a dyn Fn(f32),
    pub cancelled: &'a dyn Fn() -> bool,
}

impl Ctx<'_> {
    pub fn quiet() -> Ctx<'static> {
        Ctx { progress: &|_| {}, cancelled: &|| false }
    }
    fn check(&self) -> Result<(), String> {
        if (self.cancelled)() { Err("Cancelled".into()) } else { Ok(()) }
    }
    pub fn check_pub(&self) -> Result<(), String> {
        self.check()
    }
}

/// Discord limits.
pub const DISCORD_EMOJI: (u64, u32) = (256 * 1024, 128);
pub const DISCORD_STICKER: (u64, u32) = (512 * 1024, 320);
/// Most frames the GIF tools read from one file.
pub const MAX_FRAMES: usize = 1500;

/// One optimiser result.
pub struct Optimised {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub level: u32,
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    /// False when even the strongest compression is over the target size.
    pub met: bool,
}

/// Settings shared by both optimisers.
#[derive(Clone, Copy)]
pub struct OptSettings {
    /// 1..=100: higher = smaller.
    pub level: u32,
    /// Discord preset: fit into a square of this size (overrides `spec`).
    pub square: Option<u32>,
    pub spec: Option<Spec>,
}

// ------------------------------------------------------------------------------------------------- Image Optimiser
/// Re-encode a still: see-through pictures stay PNG (a colour palette at higher levels), solid ones become JPEG
/// whose quality drops with the level. The picture also shrinks with the level unless an exact size is set.
pub fn optimise_image(src: &RgbaImage, had_alpha: bool, s: OptSettings) -> Result<Optimised, String> {
    let level = s.level.clamp(1, 100);
    let spec = if s.square.is_some() { None } else { s.spec };
    let src = match &spec {
        Some(sp) => resize_to_spec(src, sp),
        None => src.clone(),
    };
    let needs_alpha = (had_alpha && src.pixels().any(|p| p[3] < 255)) || s.square.is_some() || spec.is_some_and(|sp| sp.adds_transparency());
    let k = if spec.is_some() { 1.0 } else { (1.0 - level as f64 / 100.0 * 0.7).max(0.15) };
    let out = match s.square {
        Some(sq) => fit_in_square(&src, sq, k),
        None => scale(&src, k),
    };
    let (bytes, ext) = if needs_alpha {
        let full = encode_still(&out, "png", 0)?;
        // stronger levels also try a colour palette (much smaller) and keep whichever is smaller
        let bytes = if level >= 30 {
            let colors = (256.0 - (level as f64 - 30.0) / 70.0 * 224.0).round() as usize;
            match png_out::indexed(&out, colors, true) {
                Ok(p) if p.len() < full.len() => p,
                _ => full,
            }
        } else {
            full
        };
        (bytes, "png")
    } else {
        let q = (95.0 - level as f64 / 100.0 * 90.0).round().max(5.0) as u8;
        (encode_still(&out, "jpg", q)?, "jpg")
    };
    Ok(Optimised { bytes, ext, level, width: out.width(), height: out.height(), frames: 1, met: true })
}

// --------------------------------------------------------------------------------------------------- GIF Optimiser
/// Re-encode a GIF: fewer colours, smaller frames and (above 60%) fewer frames as the level rises; timing is kept.
pub fn optimise_gif(a: &Anim, s: OptSettings, ctx: &Ctx) -> Result<Optimised, String> {
    let level = s.level.clamp(1, 100);
    let spec = if s.square.is_some() { None } else { s.spec };
    let needs_alpha = a.has_alpha() || s.square.is_some() || spec.is_some_and(|sp| sp.adds_transparency());
    let colors = ((256.0 - level as f64 / 100.0 * 248.0) as usize).max(8);
    let k = if spec.is_some() { 1.0 } else { (1.0 - level as f64 / 100.0 * 0.7).max(0.15) };
    let keep = if level > 95 { 4 } else if level > 80 { 3 } else if level > 60 { 2 } else { 1 };
    let mut out = Anim { frames: Vec::new(), delays: Vec::new() };
    let n = a.frames.len();
    for (i, f) in a.frames.iter().enumerate() {
        if i % keep != 0 {
            continue;
        }
        ctx.check()?;
        let f = match &spec {
            Some(sp) => resize_to_spec(f, sp),
            None => f.clone(),
        };
        let f = match s.square {
            Some(sq) => fit_in_square(&f, sq, k),
            None => scale(&f, k),
        };
        out.frames.push(f);
        // the frames dropped after this one add their time to it
        out.delays.push(a.delays[i..(i + keep).min(n)].iter().sum());
        (ctx.progress)(0.5 * i as f32 / n as f32);
    }
    if out.frames.is_empty() {
        return Err("No frames left after optimising.".into());
    }
    ctx.check()?;
    let bytes = gif_out::encode(&out, &gif_out::Options { colors, dither: true, transparent: Some(needs_alpha), loops: 0, lossy: (4 + level / 8) as u8 })?;
    Ok(Optimised { bytes, ext: "gif", level, width: out.width(), height: out.height(), frames: out.frames.len(), met: true })
}

/// The gentlest level whose result fits in `target` bytes (binary search over 1..=100). If nothing fits, the
/// strongest result with `met = false`.
pub fn fit_target(target: u64, ctx: &Ctx, mut make: impl FnMut(u32) -> Result<Optimised, String>) -> Result<Optimised, String> {
    let (mut lo, mut hi) = (1u32, 100u32);
    let mut best: Option<Optimised> = None;
    let mut tries = 0;
    // most results at the gentlest level already fit: try it first
    let first = make(lo)?;
    if first.bytes.len() as u64 <= target {
        return Ok(first);
    }
    let strongest = make(hi)?;
    if strongest.bytes.len() as u64 > target {
        return Ok(Optimised { met: false, ..strongest });
    }
    best = best.or(Some(strongest));
    while hi - lo > 1 {
        ctx.check()?;
        let mid = (lo + hi) / 2;
        let r = make(mid)?;
        tries += 1;
        (ctx.progress)((tries as f32 / 7.0).min(0.95));
        if r.bytes.len() as u64 <= target {
            hi = mid;
            best = Some(r);
        } else {
            lo = mid;
        }
    }
    Ok(best.expect("strongest fits"))
}

// ----------------------------------------------------------------------------------------------------- WebP to GIF
/// 10-100 % of frames kept → keep every Nth.
pub fn keep_every(frames_pct: u32) -> usize {
    if frames_pct >= 100 { 1 } else { (100.0 / frames_pct.max(1) as f64).round().max(1.0) as usize }
}

/// A WebP (animated or still) as a GIF: quality sets the colours and dithering, `frames_pct` thins the animation
/// (timing kept) and `width` rescales keeping the shape.
pub fn webp_to_gif(a: &Anim, quality: u32, frames_pct: u32, width: Option<u32>, ctx: &Ctx) -> Result<Vec<u8>, String> {
    let keep = keep_every(frames_pct);
    let colors = (8.0 + quality.min(100) as f64 / 100.0 * 248.0).round() as usize;
    let mut out = Anim { frames: Vec::new(), delays: Vec::new() };
    let n = a.frames.len();
    for (i, f) in a.frames.iter().enumerate() {
        if i % keep != 0 {
            continue;
        }
        ctx.check()?;
        let f = match width {
            Some(w) if w > 0 => {
                let h = ((f.height() as f64 * w as f64 / f.width() as f64).round() as u32).max(1);
                resize(f, w.min(8192), h.min(8192))
            }
            _ => f.clone(),
        };
        out.frames.push(f);
        out.delays.push(a.delays[i..(i + keep).min(n)].iter().sum());
        (ctx.progress)(0.5 * i as f32 / n as f32);
    }
    if out.frames.is_empty() {
        return Err("No frames left after applying the Frames setting.".into());
    }
    gif_out::encode(&out, &gif_out::Options { colors, dither: quality >= 35, transparent: Some(a.has_alpha()), loops: 0, lossy: (3 + (100 - quality.min(100)) / 6) as u8 })
}

// ------------------------------------------------------------------------------------------------- Batch Converter
pub const OUTPUT_FORMATS: [(&str, &str); 7] =
    [("png", "PNG"), ("jpg", "JPG / JPEG"), ("webp", "WEBP"), ("gif", "GIF"), ("bmp", "BMP"), ("tiff", "TIFF"), ("ico", "ICO")];

/// Convert one picture. Animations stay animated as GIF or WebP when `keep_animation` is on; other formats
/// take the first frame. The size is applied while writing.
pub fn convert(a: &Anim, fmt: &str, quality: u8, spec: Option<Spec>, keep_animation: bool, ctx: &Ctx) -> Result<Vec<u8>, String> {
    if !OUTPUT_FORMATS.iter().any(|(e, _)| *e == fmt) {
        return Err(format!("Can't write {fmt} files."));
    }
    let sized = |f: &RgbaImage| match &spec {
        Some(s) => resize_to_spec(f, s),
        None => f.clone(),
    };
    if keep_animation && a.animated() && (fmt == "gif" || fmt == "webp") {
        let mut out = Anim { frames: Vec::with_capacity(a.frames.len()), delays: a.delays.clone() };
        for (i, f) in a.frames.iter().enumerate() {
            ctx.check()?;
            out.frames.push(sized(f));
            (ctx.progress)(0.5 * i as f32 / a.frames.len() as f32);
        }
        return match fmt {
            "gif" => gif_out::encode(&out, &gif_out::Options::default()),
            _ if quality >= 100 => webp_out::encode(&out, 0),
            _ => webp_out::encode_lossy(&out, quality as f32, 0),
        };
    }
    let first = a.frames.first().ok_or("The picture has no frames.")?;
    encode_still(&sized(first), fmt, quality)
}

// --------------------------------------------------------------------------------------------------- WebP Flipbook
/// Mean colour change between neighbouring columns (x) or rows (y) of a ≤900 px copy: sheet seams are spikes.
fn boundary_profile(img: &RgbaImage, along_x: bool) -> Vec<f32> {
    let k = (900.0 / img.width().max(img.height()) as f64).min(1.0);
    let small = if k < 1.0 {
        image::imageops::resize(img, ((img.width() as f64 * k) as u32).max(2), ((img.height() as f64 * k) as u32).max(2), image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let (w, h) = small.dimensions();
    let px = |x: u32, y: u32| small.get_pixel(x, y);
    let diff = |a: &image::Rgba<u8>, b: &image::Rgba<u8>| (0..3).map(|c| (a[c] as f32 - b[c] as f32).abs()).sum::<f32>() / 3.0;
    if along_x {
        (0..w.saturating_sub(1)).map(|x| (0..h).map(|y| diff(px(x + 1, y), px(x, y))).sum::<f32>() / h as f32).collect()
    } else {
        (0..h.saturating_sub(1)).map(|y| (0..w).map(|x| diff(px(x, y + 1), px(x, y))).sum::<f32>() / w as f32).collect()
    }
}

fn percentile(v: &[f32], p: f64) -> f32 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let i = ((s.len() - 1) as f64 * p / 100.0).round() as usize;
    s[i.min(s.len() - 1)]
}

/// A strong, evenly spaced split (common 2-8 column sheets).
fn strong_split(profile: &[f32], length: u32) -> u32 {
    if profile.len() < 4 {
        return 1;
    }
    let length = length as f64;
    let median = percentile(profile, 50.0) + 1e-6;
    let thr = percentile(profile, 97.0).max(median * 2.2);
    let peaks: Vec<(f32, f64)> = (1..profile.len() - 1)
        .filter(|&i| profile[i] >= profile[i - 1] && profile[i] >= profile[i + 1] && profile[i] >= thr)
        .map(|i| (profile[i], (i + 1) as f64 / profile.len() as f64 * length))
        .collect();
    let tol = 0.012 * length;
    let (mut best_cols, mut best_explained) = (1u32, 0usize);
    for cols in 2..=8u32 {
        let seams: Vec<f64> = (1..cols).map(|k| length * k as f64 / cols as f64).collect();
        if !seams.iter().all(|e| peaks.iter().any(|(_, p)| (p - e).abs() <= tol)) {
            continue;
        }
        let explained = peaks.iter().filter(|(_, p)| seams.iter().any(|e| (p - e).abs() <= tol)).count();
        if explained > best_explained {
            best_cols = cols;
            best_explained = explained;
        }
    }
    if best_cols > 1 {
        return best_cols;
    }
    let mut best_val = 0.0;
    for (v, pos) in &peaks {
        for cols in 2..=8u32 {
            let cell = length / cols as f64;
            let expected = cell * (pos / cell).round();
            if (pos - expected).abs() / length < 0.012 && *v > best_val {
                best_val = *v;
                best_cols = cols;
            }
        }
    }
    best_cols
}

/// The strongest repeating period (autocorrelation), in original pixels.
fn repeating_period(profile: &[f32], length: u32) -> Option<u32> {
    if profile.len() < 8 {
        return None;
    }
    let mean = profile.iter().sum::<f32>() / profile.len() as f32;
    let v: Vec<f64> = profile.iter().map(|x| (x - mean) as f64).collect();
    let corr = |lag: usize| -> f64 { (0..v.len() - lag).map(|i| v[i] * v[i + lag]).sum() };
    let scale = profile.len() as f64 / length as f64;
    let (mut best_rows, mut best) = (None, f64::MIN);
    for rows in 1..=(24.min(length / 24)) {
        if length % rows != 0 {
            continue;
        }
        let tile = length as f64 / rows as f64;
        if tile < 24.0 {
            continue;
        }
        let period = (tile * scale).round() as usize;
        if period < 2 || period >= v.len() {
            continue;
        }
        let mut score = corr(period);
        score *= match rows {
            1 => 0.45,
            2 => 0.75,
            _ => 1.0,
        };
        if tile < 48.0 {
            score *= 0.5;
        }
        if score > best {
            best = score;
            best_rows = Some(rows);
        }
    }
    match best_rows {
        None | Some(1) => None,
        Some(r) => Some(length / r),
    }
}

/// (columns, rows) of a sprite sheet; 1 × 1 if it doesn't look like one.
pub fn detect_grid(img: &RgbaImage) -> (u32, u32) {
    let (w, h) = img.dimensions();
    let cols = strong_split(&boundary_profile(img, true), w);
    let rows = repeating_period(&boundary_profile(img, false), h).map_or(1, |p| ((h as f64 / p as f64).round() as u32).max(1));
    let (cols, rows) = (cols.clamp(1, 12), rows.clamp(1, 24));
    if w / cols < 32 || h / rows < 32 { (1, 1) } else { (cols, rows) }
}

/// Cut a sheet into frames, row by row (`by_rows`) or column by column.
pub fn slice_sheet(img: &RgbaImage, cols: u32, rows: u32, by_rows: bool) -> Result<Vec<RgbaImage>, String> {
    if cols == 0 || rows == 0 || cols > 64 || rows > 64 {
        return Err("Rows and columns must be between 1 and 64.".into());
    }
    let (w, h) = img.dimensions();
    let (fw, fh) = (w / cols, h / rows);
    if fw == 0 || fh == 0 {
        return Err("The grid has more cells than the picture has pixels.".into());
    }
    if fw * cols != w || fh * rows != h {
        return Err(format!("The grid ({cols} × {rows}) doesn't divide the picture exactly ({w} × {h})."));
    }
    let cells: Vec<(u32, u32)> = if by_rows {
        (0..rows).flat_map(|r| (0..cols).map(move |c| (r, c))).collect()
    } else {
        (0..cols).flat_map(|c| (0..rows).map(move |r| (r, c))).collect()
    };
    Ok(cells.into_iter().map(|(r, c)| image::imageops::crop_imm(img, c * fw, r * fh, fw, fh).to_image()).collect())
}

// --------------------------------------------------------------------------------------------------- Overlay Studio
/// The nine snap positions: (x, y) of the forefront's top-left for a background and forefront size.
pub fn snap(pos: usize, bg: (u32, u32), fg: (u32, u32)) -> (i64, i64) {
    let (bw, bh, fw, fh) = (bg.0 as i64, bg.1 as i64, fg.0 as i64, fg.1 as i64);
    let x = [0, (bw - fw) / 2, bw - fw][pos % 3];
    let y = [0, (bh - fh) / 2, bh - fh][(pos / 3).min(2)];
    (x, y)
}

/// Frame index of an animation at time `t` ms (it loops).
fn index_at(a: &Anim, t: u64) -> usize {
    if !a.animated() {
        return 0;
    }
    let total = a.total_ms().max(1) as u64;
    let t = t % total;
    let mut acc = 0u64;
    for (i, d) in a.delays.iter().enumerate() {
        acc += *d as u64;
        if t < acc {
            return i;
        }
    }
    a.frames.len() - 1
}

/// Most frames an Overlay Studio result may have.
pub const MAX_OUTPUT_FRAMES: usize = 600;

/// The forefront placed on the background at (x, y), scaled and faded. Animated layers keep moving: the result
/// has a frame wherever either animation changes, over the longer of the two.
pub fn compose(bg: &Anim, fg: Option<&Anim>, x: i64, y: i64, k: f64, opacity: f64, animate: bool, ctx: &Ctx) -> Result<Anim, String> {
    let moving: Vec<&Anim> = std::iter::once(bg).chain(fg).filter(|a| a.animated()).collect();
    let timeline: Vec<(u64, u32)> = if animate && !moving.is_empty() {
        let total = moving.iter().map(|a| a.total_ms() as u64).max().unwrap_or(100).max(1);
        let mut starts = std::collections::BTreeSet::new();
        starts.insert(0u64);
        for a in &moving {
            let mut base = 0u64;
            let len = a.total_ms().max(1) as u64;
            while base < total {
                let mut acc = base;
                for d in &a.delays {
                    if acc < total {
                        starts.insert(acc);
                    }
                    acc += *d as u64;
                }
                base += len;
            }
        }
        let starts: Vec<u64> = starts.into_iter().take(MAX_OUTPUT_FRAMES).collect();
        let mut tl: Vec<(u64, u32)> = Vec::new();
        for (i, s) in starts.iter().enumerate() {
            let e = starts.get(i + 1).copied().unwrap_or(total);
            let d = (e - s) as u32;
            match tl.last_mut() {
                // slivers (under 20 ms, GIF's shortest delay) join the frame before, so the timing stays exact
                Some(last) if d < 20 => last.1 += d,
                _ => tl.push((*s, d)),
            }
        }
        tl
    } else {
        vec![(0, 100)]
    };
    let k = k.clamp(0.01, 20.0);
    let opacity = opacity.clamp(0.0, 1.0);
    let mut cache: Vec<Option<RgbaImage>> = vec![None; fg.map_or(0, |f| f.frames.len())];
    let mut out = Anim { frames: Vec::with_capacity(timeline.len()), delays: Vec::with_capacity(timeline.len()) };
    for (n, (start, d)) in timeline.iter().enumerate() {
        ctx.check()?;
        let mut base = bg.frames[index_at(bg, *start)].clone();
        if let Some(f) = fg {
            let i = index_at(f, *start);
            if cache[i].is_none() {
                let src = &f.frames[i];
                let mut s = resize(src, ((src.width() as f64 * k).round() as u32).max(1), ((src.height() as f64 * k).round() as u32).max(1));
                if opacity < 1.0 {
                    for p in s.pixels_mut() {
                        p[3] = (p[3] as f64 * opacity).round() as u8;
                    }
                }
                cache[i] = Some(s);
            }
            image::imageops::overlay(&mut base, cache[i].as_ref().unwrap(), x, y);
        }
        out.frames.push(base);
        out.delays.push((*d).max(20));
        (ctx.progress)(0.6 * n as f32 / timeline.len() as f32);
    }
    Ok(out)
}

/// Write an animation (or still) as "gif", "webp" or "png" (first frame).
pub fn write_anim(a: &Anim, fmt: &str) -> Result<Vec<u8>, String> {
    match fmt {
        "gif" => gif_out::encode(a, &gif_out::Options::default()),
        "webp" => webp_out::encode_lossy(a, 90.0, 0),
        "webp-lossless" => webp_out::encode(a, 0),
        "png" => encode_still(&a.frames[0], "png", 0),
        other => Err(format!("Can't write {other} files.")),
    }
}

/// Read a file for the GIF tools (with the frame and pixel limits).
pub fn read(bytes: &[u8]) -> Result<Anim, String> {
    decode(bytes, MAX_FRAMES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 255 / w) as u8, (y * 255 / h) as u8, ((x * y) % 255) as u8, 255]))
    }

    fn anim(n: usize, w: u32, h: u32) -> Anim {
        Anim {
            frames: (0..n).map(|k| RgbaImage::from_fn(w, h, |x, y| image::Rgba([((x + k as u32 * 7) % 255) as u8, (y * 3 % 255) as u8, 90, 255]))).collect(),
            delays: vec![50; n],
        }
    }

    #[test]
    fn image_optimiser_shrinks_and_picks_formats() {
        let p = photo(600, 400);
        let a = optimise_image(&p, false, OptSettings { level: 40, square: None, spec: None }).unwrap();
        assert_eq!(a.ext, "jpg");
        assert!(a.width < 600);
        let mut clear = p.clone();
        for y in 0..400 {
            for x in 0..60 {
                clear.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
            }
        }
        let b = optimise_image(&clear, true, OptSettings { level: 80, square: None, spec: None }).unwrap();
        assert_eq!(b.ext, "png");
        assert_eq!(decode(&b.bytes, 1).unwrap().frames[0].get_pixel(0, 0)[3], 0);
        let e = optimise_image(&p, false, OptSettings { level: 10, square: Some(128), spec: None }).unwrap();
        assert_eq!((e.width, e.height, e.ext), (128, 128, "png"));
        let s = optimise_image(&p, false, OptSettings { level: 90, square: None, spec: Some(Spec { w: 300, h: 300, fit: crate::Fit::Fill, upscale: true }) }).unwrap();
        assert_eq!((s.width, s.height, s.ext), (300, 300, "jpg"));
    }

    #[test]
    fn target_sizes_are_met_with_the_gentlest_level() {
        let p = photo(800, 600);
        let ctx = Ctx::quiet();
        let r = fit_target(40_000, &ctx, |l| optimise_image(&p, false, OptSettings { level: l, square: None, spec: None })).unwrap();
        assert!(r.met && r.bytes.len() <= 40_000);
        let gentler = optimise_image(&p, false, OptSettings { level: r.level - 1, square: None, spec: None }).unwrap();
        assert!(gentler.bytes.len() > 40_000, "level {} is the gentlest that fits", r.level);
        let impossible = fit_target(10, &ctx, |l| optimise_image(&p, false, OptSettings { level: l, square: None, spec: None })).unwrap();
        assert!(!impossible.met && impossible.level == 100);
    }

    #[test]
    fn gif_optimiser_keeps_timing_and_meets_discord_limits() {
        let a = anim(24, 300, 200);
        let ctx = Ctx::quiet();
        let r = optimise_gif(&a, OptSettings { level: 85, square: None, spec: None }, &ctx).unwrap();
        let back = decode(&r.bytes, 100).unwrap();
        assert_eq!(back.frames.len(), 8, "every 3rd frame at 85%");
        assert_eq!(back.total_ms(), a.total_ms(), "timing kept");
        let (limit, size) = DISCORD_EMOJI;
        let e = fit_target(limit, &ctx, |l| optimise_gif(&a, OptSettings { level: l, square: Some(size), spec: None }, &ctx)).unwrap();
        assert!(e.met && e.bytes.len() as u64 <= limit);
        assert_eq!((e.width, e.height), (128, 128));
    }

    #[test]
    fn converter_and_webp_to_gif() {
        let a = anim(5, 64, 48);
        let ctx = Ctx::quiet();
        for (f, _) in OUTPUT_FORMATS {
            let b = convert(&a, f, 90, Some(Spec { w: 32, h: 32, fit: crate::Fit::Fit, upscale: true }), true, &ctx).unwrap();
            let back = decode(&b, 100).unwrap();
            if f == "gif" || f == "webp" {
                assert_eq!(back.frames.len(), 5, "{f} stays animated");
            }
            if f != "ico" {
                assert_eq!(back.width(), 32, "{f}");
            }
        }
        assert!(convert(&a, "exe", 90, None, true, &ctx).is_err());
        let g = webp_to_gif(&a, 80, 50, Some(32), &ctx).unwrap();
        let back = decode(&g, 100).unwrap();
        assert_eq!((back.frames.len(), back.width(), back.height()), (3, 32, 24));
        assert_eq!(back.total_ms(), 250);
    }

    #[test]
    fn flipbook_grids_are_found_and_sliced() {
        // a 4 × 2 sheet of distinct cells
        let sheet = RgbaImage::from_fn(400, 200, |x, y| {
            let cell = (x / 100) + (y / 100) * 4;
            let inside = (x % 100) > 20 && (x % 100) < 80 && (y % 100) > 20 && (y % 100) < 80;
            if inside { image::Rgba([250, 250, 250, 255]) } else { image::Rgba([(cell * 30) as u8, 200 - (cell * 20) as u8, (cell * 50 % 255) as u8, 255]) }
        });
        assert_eq!(detect_grid(&sheet).0, 4);
        let frames = slice_sheet(&sheet, 4, 2, true).unwrap();
        assert_eq!(frames.len(), 8);
        assert_eq!(frames[5].get_pixel(50, 50), sheet.get_pixel(150, 150));
        assert!(slice_sheet(&sheet, 3, 2, true).is_err());
        assert_eq!(detect_grid(&photo(300, 200)), (1, 1));
    }

    #[test]
    fn overlay_keeps_both_animations_moving() {
        let bg = anim(4, 100, 80); // 200 ms
        let mut fg = anim(3, 20, 20);
        fg.delays = vec![30, 30, 30]; // 90 ms
        let ctx = Ctx::quiet();
        let out = compose(&bg, Some(&fg), 10, 10, 1.0, 0.5, true, &ctx).unwrap();
        assert_eq!(out.total_ms(), 200);
        assert!(out.frames.len() > 4);
        let still = compose(&bg, Some(&fg), 0, 0, 2.0, 1.0, false, &ctx).unwrap();
        assert_eq!(still.frames.len(), 1);
        assert_eq!(snap(8, (100, 80), (20, 20)), (80, 60));
        assert_eq!(snap(4, (100, 80), (20, 20)), (40, 30));
    }
}
