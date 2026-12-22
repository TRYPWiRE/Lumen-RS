//! Background removal for short videos: the AI finds the subject in every frame, the edges are snapped to the
//! picture's real outlines, and the result is kept steady from frame to frame (no shimmering edges). Saved as a
//! transparent MOV for video editors (with the original sound), transparent animated WebP or GIF, a folder of
//! PNG frames, or an MP4 on a solid colour (a green screen for apps without transparency).

use std::path::{Path, PathBuf};

use image::{GrayImage, RgbaImage};
use lumen_media::ai::SegSpec;
use zvidlib::{CancellationToken, FrameIndex};

use super::mov_writer::{self, MovWriter};
use super::video_reader::{open, to_rgba};
use super::video_writer::{sound_track, Mp4Out, MAX_SECONDS};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    /// QuickTime with PNG frames: transparent, lossless, with sound
    Mov,
    /// animated WebP: transparent, small (web, Discord)
    WebP,
    /// GIF: transparent (hard edges), small
    Gif,
    /// a folder of numbered PNGs
    Frames,
    /// H.264 MP4 on a solid colour, with sound
    Mp4([u8; 3]),
}

pub struct Settings {
    pub spec: SegSpec,
    pub hardness: f32,
    pub shrink: i32,
    /// Brush marks that apply to every frame: 255 always keep, 0 always remove, anything else: the AI decides.
    pub marks: Option<GrayImage>,
    pub keep_sound: bool,
}

pub struct Report {
    pub frames: usize,
    pub bytes: u64,
    /// None: no sound to keep (or not wanted); Some(false): it couldn't be copied into this format
    pub sound: Option<bool>,
    /// For animations: the size and frame rate they were made at.
    pub note: Option<String>,
}

/// Neutral value in the marks layer: the AI decides.
pub const MARK_NONE: u8 = 128;

/// One frame's cut-out mask from the model's answer, steadied against the last frame's.
pub struct Matte {
    spec: SegSpec,
    prev: Option<(Vec<f32>, Vec<f32>)>, // (smoothed answer, small grey picture)
    /// the answer's range, smoothed over time (stretching each frame on its own makes edges pump)
    range: Option<(f32, f32)>,
}

impl Matte {
    pub fn new(spec: SegSpec) -> Matte {
        Matte { spec, prev: None, range: None }
    }

    /// `pred` is the model's raw answer for `img`.
    pub fn next(&mut self, img: &RgbaImage, pred: &[f32]) -> GrayImage {
        let s = self.spec.size;
        let mut prob = lumen_media::ai::seg_prob(pred, self.spec, false);
        // stretch to the full range like the picture tool does, but with a range that changes slowly
        let (lo, hi) = prob.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        let (lo, hi) = match self.range {
            Some((l, h)) => (l * 0.8 + lo * 0.2, h * 0.8 + hi * 0.2),
            None => (lo, hi),
        };
        self.range = Some((lo, hi));
        let spread = (hi - lo).max(0.05);
        for v in prob.iter_mut() {
            // then firm it up: an unsure body becomes solid and faint halos go, the outline stays soft
            let t = (((*v - lo) / spread - 0.15) / 0.35).clamp(0.0, 1.0);
            *v = t * t * (3.0 - 2.0 * t);
        }
        let small = image::imageops::resize(img, s, s, image::imageops::FilterType::Triangle);
        let grey: Vec<f32> = small.pixels().map(|p| p[0] as f32 * 0.299 + p[1] as f32 * 0.587 + p[2] as f32 * 0.114).collect();
        // where the picture hasn't changed, lean on the last answer (steady edges); where it moves, follow the
        // new answer at once
        if let Some((pp, pg)) = &self.prev {
            for i in 0..prob.len().min(pp.len()) {
                let change = (grey[i] - pg[i]).abs();
                let keep = 0.6 * (1.0 - change / 12.0).clamp(0.0, 1.0);
                prob[i] = prob[i] * (1.0 - keep) + pp[i] * keep;
            }
        }
        let m = lumen_media::ai::seg_refine(img, &prob, self.spec);
        self.prev = Some((prob, grey));
        m
    }
}

/// Apply the brush marks (always keep / always remove) to a mask.
pub fn apply_marks(mask: &mut GrayImage, marks: Option<&GrayImage>) {
    let Some(marks) = marks.filter(|m| m.dimensions() == mask.dimensions()) else { return };
    for (m, k) in mask.pixels_mut().zip(marks.pixels()) {
        match k[0] {
            255 => m[0] = 255,
            0 => m[0] = 0,
            _ => {}
        }
    }
}

fn png_fast(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Default, image::codecs::png::FilterType::Adaptive);
    image::ImageEncoder::write_image(enc, img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Animated outputs are made smaller and at a lower frame rate (GIF and WebP get very large otherwise).
fn anim_plan(format: Format, w: u32, h: u32, fps: f64) -> (u32, u32, usize) {
    let (side, max_fps) = match format {
        Format::Gif => (480.0, 15.0),
        _ => (640.0, 24.0),
    };
    let k = (side / w.max(h) as f32).min(1.0);
    let step = (fps / max_fps).round().max(1.0) as usize;
    (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1), step)
}

/// Cut the subject out of every frame of `input` and save it to `output` (a folder for [`Format::Frames`]).
pub fn cutout_video(input: &Path, output: &Path, format: Format, model: &Path, set: &Settings, cancelled: &dyn Fn() -> bool,
                    progress: &dyn Fn(f32)) -> Result<Report, String> {
    let (mut reader, info) = open(input)?;
    if info.duration > MAX_SECONDS + 0.5 {
        return Err(format!("This video is {:.0} seconds long - the Background Remover takes videos up to {MAX_SECONDS:.0} seconds.", info.duration));
    }
    if let Some(m) = &set.marks {
        if m.dimensions() != (info.width, info.height) {
            return Err("The brush marks don't match the video's size - open the video again.".into());
        }
    }
    let fps = info.fps.clamp(1.0, 120.0);
    let s = set.spec.size as i64;
    let token = CancellationToken::new();
    let mut matte = Matte::new(set.spec);

    // the outputs
    let mut mov = None;
    let mut mp4 = None;
    let mut anim = lumen_media::Anim { frames: Vec::new(), delays: Vec::new() };
    let (aw, ah, step) = anim_plan(format, info.width, info.height, fps);
    let mut sound_note = None;
    match format {
        Format::Mov => mov = Some(MovWriter::create(output, info.width, info.height, fps)?),
        Format::Mp4(_) => {
            let m = Mp4Out::new(input, &info, set.keep_sound)?;
            mp4 = Some(m);
        }
        Format::Frames => std::fs::create_dir_all(output).map_err(|e| format!("Couldn't make the folder {}: {e}", output.display()))?,
        Format::WebP | Format::Gif => {}
    }
    let mut written = 0u64;
    for n in 0..info.frames {
        if cancelled() {
            if matches!(format, Format::Mov) {
                let _ = std::fs::remove_file(output);
            }
            return Err("Cancelled".into());
        }
        let animated = matches!(format, Format::WebP | Format::Gif);
        if animated && n % step != 0 {
            continue;
        }
        let f = reader.get_step(FrameIndex(n as u64), &token).map_err(|e| format!("Frame {}: {e}", n + 1))?;
        let img = to_rgba(&f, 0)?;
        let (_, pred) = super::ai_runtime::run(model, vec![(vec![1, 3, s, s], lumen_media::ai::seg_input(&img, set.spec))])?;
        let mut mask = matte.next(&img, &pred);
        apply_marks(&mut mask, set.marks.as_ref());
        let mut cut = lumen_media::ai::cutout(&img, &mask, set.hardness, set.shrink);
        // fully see-through pixels carry no colour: much smaller files
        for p in cut.pixels_mut() {
            if p[3] == 0 {
                p.0 = [0; 4];
            }
        }
        match format {
            Format::Mov => mov.as_mut().unwrap().frame(&png_fast(&cut)?)?,
            Format::Frames => {
                let png = png_fast(&cut)?;
                let p = output.join(format!("frame_{:05}.png", n + 1));
                std::fs::write(&p, &png).map_err(|e| format!("Couldn't save {}: {e}", p.display()))?;
                written += png.len() as u64;
            }
            Format::Mp4(c) => {
                let mut flat = RgbaImage::new(cut.width(), cut.height());
                for (o, p) in flat.pixels_mut().zip(cut.pixels()) {
                    let a = p[3] as u32;
                    for k in 0..3 {
                        o[k] = ((p[k] as u32 * a + c[k] as u32 * (255 - a) + 127) / 255) as u8;
                    }
                    o[3] = 255;
                }
                mp4.as_mut().unwrap().frame(n, &flat)?;
            }
            Format::WebP | Format::Gif => {
                let small = if (aw, ah) == cut.dimensions() { cut } else { lumen_media::resize(&cut, aw, ah) };
                anim.frames.push(small);
                // each kept frame shows for as long as the frames it stands for
                let t0 = info.times.get(n).copied().unwrap_or(n as f64 / fps);
                let t1 = info.times.get(n + step).copied().unwrap_or(t0 + step as f64 / fps);
                anim.delays.push((((t1 - t0) * 1000.0).round() as u32).clamp(20, 1000));
            }
        }
        progress((n + 1) as f32 / info.frames as f32 * 0.96);
    }

    let mut sound = None;
    let bytes = match format {
        Format::Mov => {
            let mut packets = None;
            if set.keep_sound {
                if let Some((t, source)) = sound_track(input)? {
                    let asc = (t.codec == zvidlib::media::Codec::Aac).then(|| mov_writer::asc_from_esds(&t.decoder_config)).flatten();
                    match asc {
                        Some(asc) => {
                            let mut list = Vec::with_capacity(t.samples.len());
                            for (k, smp) in t.samples.iter().enumerate() {
                                let mut data = vec![0u8; smp.size as usize];
                                pollster::block_on(t.read_sample_into(&source, k, &mut data)).map_err(|e| e.to_string())?;
                                list.push((data, smp.duration));
                            }
                            packets = Some(mov_writer::Sound {
                                timescale: t.timescale, channels: t.channels.unwrap_or(2), sample_rate: t.sample_rate.unwrap_or(t.timescale),
                                asc, packets: list,
                            });
                            sound = Some(true);
                        }
                        None => {
                            sound = Some(false);
                            sound_note = Some("its sound isn't AAC, so it couldn't be copied into the MOV");
                        }
                    }
                }
            }
            mov.take().unwrap().finish(packets)?
        }
        Format::Mp4(_) => {
            let (b, s) = mp4.take().unwrap().finish(output)?;
            sound = s;
            b as u64
        }
        Format::Frames => written,
        Format::WebP | Format::Gif => {
            progress(0.97);
            let data = if format == Format::Gif {
                let mut o = lumen_media::gif_out::Options::default();
                o.transparent = Some(true);
                o.dither = true;
                lumen_media::gif_out::encode(&anim, &o)?
            } else {
                lumen_media::webp_out::encode_lossy(&anim, 82.0, 0)?
            };
            lumen_core::io::write_atomic(output, &data).map_err(|e| format!("Couldn't save {}: {e}", output.display()))?;
            data.len() as u64
        }
    };
    progress(1.0);
    let note = match format {
        Format::WebP | Format::Gif => Some(format!("{aw} × {ah}, {:.0} frames a second", fps / step as f64)),
        _ => sound_note.map(str::to_string),
    };
    Ok(Report { frames: if matches!(format, Format::WebP | Format::Gif) { anim.frames.len() } else { info.frames }, bytes, sound, note })
}

/// Where a "folder of frames" goes: next to the video, named after it.
pub fn frames_folder(video: &Path) -> PathBuf {
    let stem = video.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "video".into());
    super::unique_path(&video.with_file_name(format!("{stem}-cutout-frames")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs ffmpeg and the AI engine (LUMEN_ORT_LIB) with u2netp (LUMEN_U2NETP); skipped without them.
    #[test]
    fn cuts_a_video_out_into_a_transparent_mov() {
        let (Ok(lib), Ok(model)) = (std::env::var("LUMEN_ORT_LIB"), std::env::var("LUMEN_U2NETP")) else {
            eprintln!("no AI engine - skipped");
            return;
        };
        let _ = lib;
        super::super::ai_runtime::ensure_runtime(&std::sync::atomic::AtomicBool::new(false), &|_| {}).unwrap();
        let dir = std::env::temp_dir().join("lumen-bg-video");
        let _ = std::fs::create_dir_all(&dir);
        let src = std::env::var("LUMEN_BG_IN").map(PathBuf::from).unwrap_or_else(|_| dir.join("in.mp4"));
        if !src.exists() {
            let ok = std::process::Command::new("ffmpeg").args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=c=0x4060a0:s=320x240:r=25",
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "2",
                "-vf", "drawbox=x='40+t*60':y=60:w=120:h=140:color=0xe0a040:t=fill", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
                .arg(&src).status().map(|s| s.success()).unwrap_or(false);
            if !ok {
                eprintln!("ffmpeg not found - skipped");
                return;
            }
        }
        let set = Settings { spec: lumen_media::ai::SEG_U2NET, hardness: 50.0, shrink: 0, marks: None, keep_sound: true };
        let out = std::env::var("LUMEN_BG_OUT").map(PathBuf::from).unwrap_or_else(|_| dir.join("out.mov"));
        let t = std::time::Instant::now();
        let r = cutout_video(&src, &out, Format::Mov, Path::new(&model), &set, &|| false, &|_| {}).unwrap();
        eprintln!("{} frames, {} bytes, sound {:?}, {:.1}s", r.frames, r.bytes, r.sound, t.elapsed().as_secs_f32());
        assert!(r.bytes > 1000);
        for (fmt, name) in [(Format::WebP, "out.webp"), (Format::Gif, "out.gif"), (Format::Mp4([0, 255, 0]), "out.mp4")] {
            let r = cutout_video(&src, &dir.join(name), fmt, Path::new(&model), &set, &|| false, &|_| {}).unwrap();
            eprintln!("{name}: {} frames, {} bytes, {:?}", r.frames, r.bytes, r.note);
        }
    }
}
