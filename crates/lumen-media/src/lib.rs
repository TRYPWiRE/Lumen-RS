//! Reading and writing pictures and animations for Lumen's media plugins (Optimisers, converters, Flipbook,
//! Overlay Studio, Video to GIF). Pure Rust, so the same code runs inside the WebAssembly sandbox.

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, ImageFormat, RgbaImage};
use std::io::Cursor;

pub mod gif_out;
pub mod png_out;
pub mod ai;
pub mod inpaint;
pub mod calls;
pub mod tools;
pub mod webp_out;

pub const MIB: u64 = 1024 * 1024;

/// A picture: one frame, or several with how long each shows (milliseconds).
#[derive(Clone)]
pub struct Anim {
    pub frames: Vec<RgbaImage>,
    pub delays: Vec<u32>,
}

impl Anim {
    pub fn still(img: RgbaImage) -> Anim {
        Anim { frames: vec![img], delays: vec![100] }
    }
    pub fn width(&self) -> u32 {
        self.frames.first().map_or(0, |f| f.width())
    }
    pub fn height(&self) -> u32 {
        self.frames.first().map_or(0, |f| f.height())
    }
    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }
    /// Any pixel less than half visible.
    pub fn has_alpha(&self) -> bool {
        self.frames.iter().any(|f| f.pixels().any(|p| p[3] < 128))
    }
    /// Any pixel not fully opaque.
    pub fn any_transparency(&self) -> bool {
        self.frames.iter().any(|f| f.pixels().any(|p| p[3] < 255))
    }
    pub fn total_ms(&self) -> u32 {
        self.delays.iter().sum()
    }
}

/// What kind of file the bytes are, as a lower-case extension ("png", "gif", …).
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    Some(match image::guess_format(bytes).ok()? {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::WebP => "webp",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        _ => return None,
    })
}

/// Most pixels decoded across all frames of one file (about 1.2 GB of RGBA), so huge animations give a clear
/// message instead of running out of memory.
pub const MAX_PIXELS: u64 = 300_000_000;

/// Read a picture; animated GIF, WebP and PNG keep their frames (up to `max_frames`).
pub fn decode(bytes: &[u8], max_frames: usize) -> Result<Anim, String> {
    if bytes.is_empty() {
        return Err("The file is empty.".into());
    }
    let frames = match sniff(bytes) {
        Some("gif") => GifDecoder::new(Cursor::new(bytes)).ok().map(|d| collect(d.into_frames(), max_frames)),
        Some("webp") => WebPDecoder::new(Cursor::new(bytes)).ok().filter(|d| d.has_animation()).map(|d| collect(d.into_frames(), max_frames)),
        Some("png") => PngDecoder::new(Cursor::new(bytes)).ok().filter(|d| d.is_apng().unwrap_or(false))
            .and_then(|d| d.apng().ok()).map(|d| collect(d.into_frames(), max_frames)),
        _ => None,
    };
    if let Some(Ok(a)) = frames {
        if !a.frames.is_empty() {
            return Ok(a);
        }
    }
    // stills: turned the right way up (photos from phones and cameras)
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut dec = reader.into_decoder().map_err(|e| format!("This picture can't be read ({e})."))?;
    let (w, h) = image::ImageDecoder::dimensions(&dec);
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(format!("This picture is too big ({w} × {h})."));
    }
    let orientation = image::ImageDecoder::orientation(&mut dec).unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(dec).map_err(|e| format!("This picture can't be read ({e})."))?;
    img.apply_orientation(orientation);
    Ok(Anim::still(img.to_rgba8()))
}

fn collect(frames: image::Frames<'_>, max: usize) -> Result<Anim, String> {
    let mut a = Anim { frames: Vec::new(), delays: Vec::new() };
    let mut pixels = 0u64;
    for f in frames.take(max.max(1)) {
        let f = match f {
            Ok(f) => f,
            // a damaged frame part-way through: keep what was read (like browsers do)
            Err(_) if !a.frames.is_empty() => break,
            Err(e) => return Err(e.to_string()),
        };
        pixels += f.buffer().width() as u64 * f.buffer().height() as u64;
        if pixels > MAX_PIXELS {
            return Err(format!("This animation is too big to work on (more than {} million pixels across its frames). Trim or shrink it first.", MAX_PIXELS / 1_000_000));
        }
        let (n, d) = f.delay().numer_denom_ms();
        let ms = if d == 0 { 100 } else { n / d };
        // browsers play 0-10 ms frames at 100 ms
        a.delays.push(if ms <= 10 { 100 } else { ms });
        a.frames.push(f.into_buffer());
    }
    Ok(a)
}

fn premul(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        for c in 0..3 {
            p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
        }
    }
}

fn unpremul(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        let a = p[3] as u32;
        if a == 0 {
            p.0 = [0, 0, 0, 0];
        } else if a < 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// High-quality resize (Lanczos), done on premultiplied pixels so see-through edges don't go dark.
pub fn resize(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (w, h) = (w.max(1), h.max(1));
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let mut src = img.clone();
    let opaque = src.pixels().all(|p| p[3] == 255);
    if !opaque {
        premul(&mut src);
    }
    let mut out = image::imageops::resize(&src, w, h, FilterType::Lanczos3);
    if !opaque {
        unpremul(&mut out);
    }
    out
}

/// How to reach an exact output size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// Whole picture, padded with transparency.
    Fit,
    /// Fill and crop.
    Fill,
    /// Squash to the size.
    Stretch,
}

impl Fit {
    pub fn parse(s: &str) -> Fit {
        match s {
            "fill" => Fit::Fill,
            "stretch" => Fit::Stretch,
            _ => Fit::Fit,
        }
    }
}

/// An exact output size (the converters' "Output size").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub w: u32,
    pub h: u32,
    pub fit: Fit,
    pub upscale: bool,
}

impl Spec {
    /// From {"w":…, "h":…, "mode":"fit|fill|stretch", "upscale": bool}; None if missing or not a real size.
    pub fn from_json(v: Option<&serde_json::Value>) -> Option<Spec> {
        let v = v?;
        let w = v.get("w")?.as_u64()? as u32;
        let h = v.get("h")?.as_u64()? as u32;
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            return None;
        }
        let fit = Fit::parse(v.get("mode").and_then(|m| m.as_str()).unwrap_or("fit"));
        Some(Spec { w, h, fit, upscale: v.get("upscale").and_then(|u| u.as_bool()).unwrap_or(true) })
    }
    /// Padding (Fit) adds see-through borders.
    pub fn adds_transparency(&self) -> bool {
        self.fit == Fit::Fit
    }
}

/// `img` at exactly spec's size.
pub fn resize_to_spec(img: &RgbaImage, s: &Spec) -> RgbaImage {
    let (w, h) = img.dimensions();
    if (w, h) == (s.w, s.h) {
        return img.clone();
    }
    let place = |inner: &RgbaImage| {
        let mut canvas = RgbaImage::new(s.w, s.h);
        let (x, y) = ((s.w as i64 - inner.width() as i64) / 2, (s.h as i64 - inner.height() as i64) / 2);
        image::imageops::overlay(&mut canvas, inner, x, y);
        canvas
    };
    if !s.upscale && w <= s.w && h <= s.h && s.fit != Fit::Stretch {
        return place(img);
    }
    match s.fit {
        Fit::Stretch => resize(img, s.w, s.h),
        Fit::Fill => {
            let r = (s.w as f64 / w as f64).max(s.h as f64 / h as f64);
            let scaled = resize(img, ((w as f64 * r).round() as u32).max(1), ((h as f64 * r).round() as u32).max(1));
            let (l, t) = ((scaled.width() - s.w.min(scaled.width())) / 2, (scaled.height() - s.h.min(scaled.height())) / 2);
            image::imageops::crop_imm(&scaled, l, t, s.w, s.h).to_image()
        }
        Fit::Fit => {
            let r = (s.w as f64 / w as f64).min(s.h as f64 / h as f64);
            place(&resize(img, ((w as f64 * r).round() as u32).max(1), ((h as f64 * r).round() as u32).max(1)))
        }
    }
}

/// Fit into a square×square see-through canvas; the content shrinks with `scale` (Discord presets).
pub fn fit_in_square(img: &RgbaImage, square: u32, scale: f64) -> RgbaImage {
    let bx = ((square as f64 * scale) as u32).max(16) as f64;
    let (w, h) = (img.width() as f64, img.height() as f64);
    let r = (bx / w).min(bx / h);
    let small = resize(img, ((w * r) as u32).max(1), ((h * r) as u32).max(1));
    let mut canvas = RgbaImage::new(square, square);
    image::imageops::overlay(&mut canvas, &small, (square as i64 - small.width() as i64) / 2, (square as i64 - small.height() as i64) / 2);
    canvas
}

/// Scale by a factor.
pub fn scale(img: &RgbaImage, k: f64) -> RgbaImage {
    resize(img, ((img.width() as f64 * k) as u32).max(1), ((img.height() as f64 * k) as u32).max(1))
}

/// Flatten onto a colour (for formats without transparency).
pub fn flatten(img: &RgbaImage, bg: [u8; 3]) -> image::RgbImage {
    image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = p[3] as u32;
        image::Rgb([0, 1, 2].map(|c| ((p[c] as u32 * a + bg[c] as u32 * (255 - a) + 127) / 255) as u8))
    })
}

/// Still formats the converters write.
pub fn encode_still(img: &RgbaImage, fmt: &str, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    let err = |e: image::ImageError| e.to_string();
    match fmt {
        "png" => {
            let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Best, image::codecs::png::FilterType::Adaptive);
            image::ImageEncoder::write_image(enc, img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).map_err(err)?;
        }
        "jpg" | "jpeg" => {
            let rgb = flatten(img, [255, 255, 255]);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100)).encode_image(&rgb).map_err(err)?;
        }
        "bmp" => flatten(img, [255, 255, 255]).write_to(&mut out, ImageFormat::Bmp).map_err(err)?,
        "tiff" | "tif" => img.write_to(&mut out, ImageFormat::Tiff).map_err(err)?,
        // quality 100 = lossless, anything less = lossy at that quality
        "webp" if quality >= 100 => return webp_out::encode(&Anim::still(img.clone()), 0),
        "webp" => return webp_out::encode_lossy(&Anim::still(img.clone()), quality as f32, 0),
        "gif" => return gif_out::encode(&Anim::still(img.clone()), &gif_out::Options::default()),
        "ico" => {
            let big = img.width().max(img.height());
            let mut frames = Vec::new();
            for s in [256u32, 128, 64, 48, 32, 16] {
                if s <= big || s == 16 {
                    let sq = fit_in_square(img, s, 1.0);
                    frames.push(image::codecs::ico::IcoFrame::as_png(sq.as_raw(), s, s, image::ExtendedColorType::Rgba8).map_err(err)?);
                }
            }
            image::codecs::ico::IcoEncoder::new(&mut out).encode_images(&frames).map_err(err)?;
        }
        other => return Err(format!("Can't write {other} files.")),
    }
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn anim(n: usize, alpha: bool) -> Anim {
        let frames = (0..n).map(|k| RgbaImage::from_fn(40, 30, |x, y| {
            let on = (x as usize + k * 5) % 40 < 10;
            image::Rgba([if on { 230 } else { 20 }, (y * 8) as u8, 120, if alpha && x < 5 { 0 } else { 255 }])
        })).collect();
        Anim { frames, delays: vec![80; n] }
    }

    #[test]
    fn round_trips_gif_and_webp_animations() {
        let a = anim(6, true);
        let g = gif_out::encode(&a, &gif_out::Options::default()).unwrap();
        let back = decode(&g, 100).unwrap();
        assert_eq!(back.frames.len(), 6);
        assert_eq!(back.delays[0], 80);
        assert_eq!(back.frames[0].get_pixel(1, 1)[3], 0, "transparency kept");
        assert!(back.frames[2].get_pixel(20, 10)[0] > 150 || back.frames[2].get_pixel(20, 10)[0] < 60);
        let l = webp_out::encode_lossy(&a, 80.0, 0).unwrap();
        let back = decode(&l, 100).unwrap();
        assert_eq!(back.total_ms(), a.total_ms(), "lossy animation keeps its timing");
        assert_eq!(back.frames[0].get_pixel(1, 1)[3], 0, "lossy keeps transparency");
        let w = webp_out::encode(&a, 0).unwrap();
        let back = decode(&w, 100).unwrap();
        assert_eq!(back.frames.len(), 6, "animated webp");
        assert_eq!(back.frames[3], a.frames[3], "lossless");
        assert_eq!(back.delays[1], 80);
        // opaque GIFs store only what changed, and still decode to the same frames
        let o = anim(6, false);
        let g = gif_out::encode(&o, &gif_out::Options::default()).unwrap();
        let back = decode(&g, 100).unwrap();
        for (x, y) in [(3, 3), (25, 20), (39, 29)] {
            let (p, q) = (back.frames[5].get_pixel(x, y), o.frames[5].get_pixel(x, y));
            assert!((0..3).all(|c| (p[c] as i32 - q[c] as i32).abs() < 40), "{p:?} vs {q:?}");
        }
    }

    #[test]
    fn stills_and_sizes() {
        let img = anim(1, true).frames.remove(0);
        for f in ["png", "jpg", "bmp", "tiff", "webp", "gif", "ico"] {
            let b = encode_still(&img, f, 80).unwrap();
            let back = decode(&b, 1).unwrap();
            assert!(back.width() >= 16, "{f}");
        }
        let s = Spec { w: 100, h: 100, fit: Fit::Fit, upscale: true };
        let r = resize_to_spec(&img, &s);
        assert_eq!(r.dimensions(), (100, 100));
        assert_eq!(r.get_pixel(50, 2)[3], 0, "padded");
        let f = resize_to_spec(&img, &Spec { fit: Fit::Fill, ..s });
        assert_eq!(f.get_pixel(50, 2)[3], 255, "filled");
        assert_eq!(fit_in_square(&img, 128, 0.5).dimensions(), (128, 128));
    }
}
