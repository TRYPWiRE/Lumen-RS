//! Watermark removal for short videos: every frame is cleaned with the same mask, encoded as H.264 (Windows'
//! own encoder, often in hardware, or pure Rust) into an MP4, and the original sound is copied across untouched.
//!
//! To avoid flicker, a frame whose surroundings of the watermark haven't changed reuses the previous frame's
//! fill instead of being filled again (which also makes still shots much faster).

use std::path::Path;

use image::{GrayImage, RgbaImage};
use zvidlib::io::{FileSource, MemorySink};
use zvidlib::mp4::{Mp4Muxer, Mp4TrackConfig, Mp4TrackFormat};
use zvidlib::{
    media, CancellationToken, CodecProfile, CpuFrameSource, EncodedSample, EncoderConfig, FrameIndex, FrameSource,
    HardwarePreference, Limits, Mp4Demuxer, Mp4DemuxerOptions, Orientation, TrackKind, VideoEncoderConfig,
    VideoEncoderFactory, WebmDemuxer, WebmDemuxerOptions,
};

use super::video_reader::{open, to_rgba};

/// Longest video the Watermark Remover takes.
pub const MAX_SECONDS: f64 = 30.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Fill {
    Fast,
    Effective,
}

/// What happened, for the message afterwards.
pub struct Report {
    pub frames: usize,
    pub filled: usize,
    pub sound: Option<bool>,
    pub bytes: usize,
}

/// Mean colour change around the hole (a ring just outside it) between two frames.
fn ring_change(a: &RgbaImage, b: &RgbaImage, ring: &[u32]) -> f32 {
    if ring.is_empty() {
        return f32::MAX;
    }
    let (pa, pb) = (a.as_raw(), b.as_raw());
    let mut s = 0u64;
    for &i in ring {
        let i = i as usize * 4;
        for c in 0..3 {
            s += (pa[i + c] as i32 - pb[i + c] as i32).unsigned_abs() as u64;
        }
    }
    s as f32 / (ring.len() * 3) as f32
}

/// Pixels in a band 3-10 px outside the hole (sampled), and the hole's pixels.
fn ring_and_hole(mask: &GrayImage) -> (Vec<u32>, Vec<u32>) {
    let near = lumen_media::ai::morph(mask, 3, true);
    let far = lumen_media::ai::morph(mask, 10, true);
    let mut ring = Vec::new();
    let mut hole = Vec::new();
    for (i, ((m, n), f)) in mask.pixels().zip(near.pixels()).zip(far.pixels()).enumerate() {
        if m[0] > 127 {
            hole.push(i as u32);
        } else if f[0] > 127 && n[0] <= 127 && i % 3 == 0 {
            ring.push(i as u32);
        }
    }
    (ring, hole)
}

/// Clean every frame of `input` where `mask` is marked and write an MP4 to `output`.
#[allow(clippy::too_many_arguments)]
pub fn remove_from_video(input: &Path, output: &Path, mask: &GrayImage, fill: Fill, keep_sound: bool, cancelled: &dyn Fn() -> bool,
                         progress: &dyn Fn(f32), lama: Option<&Path>) -> Result<Report, String> {
    let (mut reader, info) = open(input)?;
    if info.duration > MAX_SECONDS + 0.5 {
        return Err(format!("This video is {:.0} seconds long - the Watermark Remover takes videos up to {MAX_SECONDS:.0} seconds.", info.duration));
    }
    if mask.dimensions() != (info.width, info.height) {
        return Err("The marks don't match the video's size - open the video again.".into());
    }
    // H.264 needs even sizes: drop a last odd row/column
    let (w, h) = (info.width & !1, info.height & !1);
    let limits = Limits::default();
    let dims = zvidlib::VideoDimensions::new(w, h, &limits).map_err(|e| e.to_string())?;
    let fps = info.fps.clamp(1.0, 120.0);
    let timescale = 90_000u32;
    let frame_duration = (timescale as f64 / fps).round().max(1.0) as u32;
    // quality: at least the original's bit rate, and enough for the size
    let src_bytes = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0) as f64;
    let src_rate = src_bytes * 8.0 / info.duration.max(0.1);
    let floor = w as f64 * h as f64 * fps * 0.12;
    let bitrate = (src_rate * 1.1).max(floor).clamp(1_000_000.0, 40_000_000.0) as u32;
    let keyframe = fps.round().max(1.0) as u32;
    let mut config_bytes = bitrate.to_be_bytes().to_vec();
    config_bytes.extend_from_slice(&keyframe.to_be_bytes());
    let enc_config = VideoEncoderConfig {
        codec: media::Codec::H264,
        profile: CodecProfile::H264Main,
        coded_dimensions: dims,
        input_format: media::PixelFormat::Rgba8,
        color_range: media::ColorRange::Limited,
        hardware: HardwarePreference::Prefer,
        timescale,
        frame_duration,
        configuration: config_bytes,
        color_description: None,
    };
    let factory = zvidlib::native_h264_video_encoder_factory();
    let mut encoder = factory.create(&enc_config, &limits).map_err(|e| format!("The video encoder couldn't start: {e}"))?;

    // the sound, copied as it is (AAC, Opus or FLAC)
    let mut sound: Option<(zvidlib::Track, FileSource)> = None;
    let mut sound_ok = None;
    if keep_sound {
        let source = FileSource::open(input).map_err(|e| e.to_string())?;
        let mut head = [0u8; 4];
        {
            use std::io::Read;
            let _ = std::fs::File::open(input).and_then(|mut f| f.read(&mut head));
        }
        let tracks = if head == [0x1A, 0x45, 0xDF, 0xA3] {
            pollster::block_on(WebmDemuxer::open(&source, WebmDemuxerOptions::default())).map(|d| d.tracks)
        } else {
            pollster::block_on(Mp4Demuxer::open(&source, Mp4DemuxerOptions::default())).map(|d| d.tracks)
        }.map_err(|e| e.to_string())?;
        if let Some(t) = tracks.into_iter().find(|t| t.kind == TrackKind::Audio) {
            let copyable = matches!(t.codec, media::Codec::Aac | media::Codec::Opus | media::Codec::Flac);
            sound_ok = Some(copyable);
            if copyable {
                sound = Some((t, source));
            }
        }
    }
    let mut tracks = vec![Mp4TrackConfig { encoder: encoder.config().clone(), format: Mp4TrackFormat::Video(dims) }];
    if let Some((t, _)) = &sound {
        tracks.push(Mp4TrackConfig {
            encoder: EncoderConfig { codec: t.codec, timescale: t.timescale, decoder_config: t.decoder_config.clone() },
            format: Mp4TrackFormat::Audio { channels: t.channels.unwrap_or(2) },
        });
    }
    let max_samples = (info.frames + 64).max(sound.as_ref().map_or(0, |(t, _)| t.samples.len() + 64));
    let mut muxer = pollster::block_on(Mp4Muxer::new(MemorySink::new(), tracks, max_samples)).map_err(|e| e.to_string())?;

    let (ring, hole) = ring_and_hole(mask);
    let token = CancellationToken::new();
    let mut prev: Option<(RgbaImage, RgbaImage)> = None; // (original, cleaned)
    let mut filled = 0;
    for n in 0..info.frames {
        if cancelled() {
            return Err("Cancelled".into());
        }
        let f = reader.get_step(FrameIndex(n as u64), &token).map_err(|e| format!("Frame {}: {e}", n + 1))?;
        let frame = to_rgba(&f, 0)?;
        // same surroundings as last time: reuse that fill (no flicker, and quick)
        let cleaned = match &prev {
            Some((po, pc)) if ring_change(&frame, po, &ring) < 2.5 => {
                let mut c = frame.clone();
                let (src, dst) = (pc.as_raw(), c.as_mut());
                for &i in &hole {
                    let i = i as usize * 4;
                    dst[i..i + 3].copy_from_slice(&src[i..i + 3]);
                }
                c
            }
            _ => {
                filled += 1;
                match (fill, lama) {
                    (Fill::Effective, Some(model)) => {
                        let mut out = frame.clone();
                        for b in lumen_media::ai::lama_boxes(mask) {
                            let (x, m) = lumen_media::ai::lama_input(&out, mask, b);
                            let (_, res) = super::ai_runtime::run(model, vec![(vec![1, 3, 512, 512], x), (vec![1, 1, 512, 512], m)])?;
                            lumen_media::ai::lama_apply(&mut out, mask, b, &res);
                        }
                        out
                    }
                    _ => lumen_media::ai::fill_fast(&frame, mask),
                }
            }
        };
        let even = if (cleaned.width(), cleaned.height()) == (w, h) { cleaned.clone() } else { image::imageops::crop_imm(&cleaned, 0, 0, w, h).to_image() };
        let vf = zvidlib::VideoFrame::new(dims, media::PixelFormat::Rgba8, media::ColorRange::Limited,
            vec![media::Plane { data: even.into_raw(), stride: w as usize * 4 }], &limits).map_err(|e| e.to_string())?;
        let src = FrameSource::Cpu(CpuFrameSource { frame: &vf, orientation: Orientation::TopLeft });
        for s in pollster::block_on(encoder.encode(FrameIndex(n as u64), src)).map_err(|e| format!("Encoding frame {}: {e}", n + 1))? {
            pollster::block_on(muxer.write_sample(0, s)).map_err(|e| e.to_string())?;
        }
        prev = Some((frame, cleaned));
        progress((n + 1) as f32 / info.frames as f32 * 0.95);
    }
    for s in pollster::block_on(encoder.finish()).map_err(|e| e.to_string())? {
        pollster::block_on(muxer.write_sample(0, s)).map_err(|e| e.to_string())?;
    }
    if let Some((t, source)) = &sound {
        for (k, s) in t.samples.iter().enumerate() {
            let mut data = vec![0u8; s.size as usize];
            pollster::block_on(t.read_sample_into(source, k, &mut data)).map_err(|e| e.to_string())?;
            let sample = EncodedSample { data, dts: s.dts as i64, pts: s.pts, duration: s.duration, is_sync: s.is_sync, dependency: s.dependency };
            pollster::block_on(muxer.write_sample(1, sample)).map_err(|e| format!("Copying the sound: {e}"))?;
        }
    }
    let bytes = pollster::block_on(muxer.finish()).map_err(|e| e.to_string())?.into_inner();
    lumen_core::io::write_atomic(output, &bytes).map_err(|e| format!("Couldn't save {}: {e}", output.display()))?;
    progress(1.0);
    Ok(Report { frames: info.frames, filled, sound: sound_ok.map(|ok| ok && keep_sound), bytes: bytes.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs ffmpeg to make the clip; skipped without it.
    #[test]
    fn cleans_a_video_and_keeps_its_sound() {
        let dir = std::env::temp_dir().join("lumen-wm-video");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("in.mp4");
        let made = std::process::Command::new("ffmpeg").args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25",
            "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "2", "-vf", "drawbox=x=200:y=140:w=100:h=25:color=white:t=fill",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"]).arg(&src).status().map(|s| s.success()).unwrap_or(false);
        if !made {
            eprintln!("ffmpeg not found - skipped");
            return;
        }
        let mut mask = GrayImage::new(320, 180);
        for y in 138..167 {
            for x in 198..302 {
                mask.put_pixel(x, y, image::Luma([255]));
            }
        }
        let out = dir.join("out.mp4");
        let r = remove_from_video(&src, &out, &mask, Fill::Fast, true, &|| false, &|_| {}, None).unwrap();
        assert_eq!(r.frames, 50);
        assert_eq!(r.sound, Some(true));
        let (mut rd, info) = open(&out).unwrap();
        assert_eq!((info.width, info.height, info.frames), (320, 180, 50));
        let f = to_rgba(&rd.get(FrameIndex(25), &CancellationToken::new()).unwrap(), 0).unwrap();
        // the white box is gone
        let p = f.get_pixel(250, 152);
        assert!(p[0] < 235 || p[1] < 235 || p[2] < 235, "still white: {p:?}");
    }
}
