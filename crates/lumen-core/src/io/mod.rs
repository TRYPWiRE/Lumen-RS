//! Opening and saving pictures. Everything is decoded by memory-safe Rust code, sizes are checked before
//! anything big is allocated, and files are written to a temporary name first so a failed save never
//! damages the original.

pub mod psd;

use std::io::Cursor;
use std::path::Path;

use image::{ImageDecoder, ImageEncoder, ImageReader, Limits};

use crate::composite::flatten;
use crate::document::DocState;
use crate::geom::Rect;
use crate::layer::Layer;
use crate::{check_size, Error, Result, MAX_SIDE};

/// Biggest file Lumen reads.
pub const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Psd,
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
    Tiff,
    Ico,
}

impl Format {
    pub const ALL: [Format; 8] = [Format::Psd, Format::Png, Format::Jpeg, Format::Webp, Format::Gif, Format::Bmp,
                                  Format::Tiff, Format::Ico];

    pub fn from_path(p: &Path) -> Option<Format> {
        let ext = p.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "psd" => Format::Psd,
            "png" => Format::Png,
            "jpg" | "jpeg" | "jpe" | "jfif" => Format::Jpeg,
            "webp" => Format::Webp,
            "gif" => Format::Gif,
            "bmp" | "dib" => Format::Bmp,
            "tif" | "tiff" => Format::Tiff,
            "ico" => Format::Ico,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Psd => "Photoshop (PSD)",
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
            Format::Webp => "WebP (lossless)",
            Format::Gif => "GIF",
            Format::Bmp => "BMP",
            Format::Tiff => "TIFF",
            Format::Ico => "Icon (ICO)",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Psd => "psd",
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Webp => "webp",
            Format::Gif => "gif",
            Format::Bmp => "bmp",
            Format::Tiff => "tif",
            Format::Ico => "ico",
        }
    }

    pub fn layered(self) -> bool {
        self == Format::Psd
    }

    pub fn has_alpha(self) -> bool {
        !matches!(self, Format::Jpeg | Format::Bmp)
    }
}

pub const OPEN_EXTENSIONS: &[&str] = &["psd", "png", "jpg", "jpeg", "jpe", "jfif", "webp", "gif", "bmp", "dib", "tif", "tiff", "ico"];

fn read_limited(path: &Path) -> Result<Vec<u8>> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_FILE {
        return Err(Error::Format("That file is larger than 2 GB.".into()));
    }
    Ok(std::fs::read(path)?)
}

/// Open a picture file. Returns the document state and the format it was in.
pub fn open(path: &Path) -> Result<(DocState, Format)> {
    let bytes = read_limited(path)?;
    open_bytes(&bytes, Format::from_path(path))
}

pub fn open_bytes(bytes: &[u8], hint: Option<Format>) -> Result<(DocState, Format)> {
    if bytes.starts_with(b"8BPS") {
        return Ok((psd::read(bytes)?, Format::Psd));
    }
    let (w, h, px, fmt) = decode(bytes, hint)?;
    let opaque = px.chunks_exact(4).all(|p| p[3] == 255);
    let mut s = DocState::new(w as i32, h as i32, None);
    let mut l = if opaque { Layer::background(0, 0, [255; 4]) } else { Layer::new("Layer 0") };
    l.raster = crate::raster::Raster::from_straight(&px, w as i32, h as i32, 0, 0);
    s.layers = vec![l];
    Ok((s, fmt))
}

/// Decode any supported flat image to straight RGBA8, checking its size before allocating.
pub fn decode(bytes: &[u8], hint: Option<Format>) -> Result<(u32, u32, Vec<u8>, Format)> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(Error::Io)?;
    let fmt = match reader.format() {
        Some(image::ImageFormat::Png) => Format::Png,
        Some(image::ImageFormat::Jpeg) => Format::Jpeg,
        Some(image::ImageFormat::WebP) => Format::Webp,
        Some(image::ImageFormat::Gif) => Format::Gif,
        Some(image::ImageFormat::Bmp) => Format::Bmp,
        Some(image::ImageFormat::Tiff) => Format::Tiff,
        Some(image::ImageFormat::Ico) => Format::Ico,
        _ => match hint {
            Some(Format::Ico) => {
                reader.set_format(image::ImageFormat::Ico);
                Format::Ico
            }
            _ => return Err(Error::Format("Lumen can't open this kind of file.".into())),
        },
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(3 * 1024 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|e| Error::Format(format!("The picture couldn't be read: {e}")))?;
    let (w, h) = decoder.dimensions();
    check_size(w, h)?;
    let img = image::DynamicImage::from_decoder(decoder).map_err(|e| Error::Format(format!("The picture couldn't be read: {e}")))?;
    Ok((w, h, img.into_rgba8().into_raw(), fmt))
}

#[derive(Clone, Copy, Debug)]
pub struct SaveOptions {
    /// JPEG quality 1..=100
    pub quality: u8,
    /// What see-through pixels become in formats without transparency.
    pub matte: [u8; 4],
}

impl Default for SaveOptions {
    fn default() -> Self {
        SaveOptions { quality: 92, matte: [255, 255, 255, 255] }
    }
}

/// Encode the document in `fmt`.
pub fn encode(state: &DocState, fmt: Format, opts: SaveOptions) -> Result<Vec<u8>> {
    if fmt == Format::Psd {
        return Ok(psd::write(state));
    }
    let (w, h) = (state.w as u32, state.h as u32);
    let mut px = flatten(state);
    let enc_err = |e: image::ImageError| Error::Format(format!("Couldn't save: {e}"));
    let mut out = Vec::new();
    match fmt {
        Format::Png => {
            image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Default,
                                                             image::codecs::png::FilterType::Adaptive)
                .write_image(&px, w, h, image::ExtendedColorType::Rgba8).map_err(enc_err)?;
        }
        Format::Jpeg | Format::Bmp => {
            let rgb = over_matte(&px, opts.matte);
            if fmt == Format::Jpeg {
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, opts.quality.clamp(1, 100))
                    .write_image(&rgb, w, h, image::ExtendedColorType::Rgb8).map_err(enc_err)?;
            } else {
                image::codecs::bmp::BmpEncoder::new(&mut out).write_image(&rgb, w, h, image::ExtendedColorType::Rgb8).map_err(enc_err)?;
            }
        }
        Format::Webp => {
            image::codecs::webp::WebPEncoder::new_lossless(&mut out)
                .write_image(&px, w, h, image::ExtendedColorType::Rgba8).map_err(enc_err)?;
        }
        Format::Tiff => {
            let mut c = Cursor::new(Vec::new());
            image::codecs::tiff::TiffEncoder::new(&mut c).write_image(&px, w, h, image::ExtendedColorType::Rgba8).map_err(enc_err)?;
            out = c.into_inner();
        }
        Format::Gif => {
            let mut e = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10);
            let frame = image::Frame::new(image::RgbaImage::from_raw(w, h, px).expect("size"));
            e.encode_frame(frame).map_err(enc_err)?;
        }
        Format::Ico => {
            let (nw, nh) = if w > 256 || h > 256 {
                let k = 256.0 / w.max(h) as f32;
                (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))
            } else {
                (w, h)
            };
            if (nw, nh) != (w, h) {
                crate::color::premultiply_buf(&mut px);
                px = crate::transform::resize_premul(&px, w, h, nw, nh, crate::transform::Resample::Lanczos);
                crate::color::unpremultiply_buf(&mut px);
            }
            image::codecs::ico::IcoEncoder::new(&mut out).write_image(&px, nw, nh, image::ExtendedColorType::Rgba8).map_err(enc_err)?;
        }
        Format::Psd => unreachable!(),
    }
    Ok(out)
}

fn over_matte(px: &[u8], matte: [u8; 4]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(px.len() / 4 * 3);
    for p in px.chunks_exact(4) {
        let a = p[3] as u32;
        for c in 0..3 {
            rgb.push(((p[c] as u32 * a + matte[c] as u32 * (255 - a) + 127) / 255) as u8);
        }
    }
    rgb
}

/// Save safely: write next to the target, then replace it in one step.
pub fn save(state: &DocState, path: &Path, fmt: Format, opts: SaveOptions) -> Result<()> {
    let bytes = encode(state, fmt, opts)?;
    write_atomic(path, &bytes)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("image");
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        // Windows can refuse to replace a file another program has open
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::Io(e));
    }
    Ok(())
}

/// Flattened pixels of a document region (used by Copy Merged and plugins).
/// Straight RGBA; only the tiles under `r` are composited, so sampling one pixel is cheap on any size picture.
pub fn flat_region(state: &DocState, r: Rect) -> Vec<u8> {
    let mut out = crate::composite::flatten_region_premul(state, r);
    crate::color::unpremultiply_buf(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_round_trips() {
        let mut s = DocState::new(30, 20, Some([10, 200, 30, 255]));
        let mut l = Layer::new("top");
        l.raster.fill(Rect::new(5, 5, 10, 5), [200, 0, 0, 255]);
        s.layers.push(l);
        let flat = flatten(&s);
        for fmt in Format::ALL {
            let bytes = encode(&s, fmt, SaveOptions::default()).unwrap();
            let (back, f2) = open_bytes(&bytes, Some(fmt)).unwrap();
            assert_eq!(f2, fmt);
            assert_eq!((back.w, back.h), (30, 20), "{fmt:?}");
            let region = flat_region(&s, Rect::new(3, 4, 12, 9));
            for y in 0..9 {
                let a = (((4 + y) * 30 + 3) * 4) as usize;
                assert_eq!(&region[(y * 12 * 4) as usize..((y + 1) * 12 * 4) as usize], &flat[a..a + 48]);
            }
            let got = flatten(&back);
            let tol = if matches!(fmt, Format::Jpeg | Format::Gif) { 40 } else { 0 };
            let diff = got.iter().zip(&flat).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
            assert!(diff <= tol, "{fmt:?} differs by {diff}");
        }
    }

    #[test]
    fn rejects_junk_and_bombs() {
        assert!(open_bytes(b"not a picture at all", None).is_err());
        // a PNG header claiming 100000 x 100000 pixels
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR");
        png.extend_from_slice(&100000u32.to_be_bytes());
        png.extend_from_slice(&100000u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        assert!(open_bytes(&png, None).is_err());
    }
}
