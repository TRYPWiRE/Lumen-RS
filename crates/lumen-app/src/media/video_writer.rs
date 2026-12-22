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
    /// frames filled afresh (the rest reused the frame before: a still shot)
    #[allow(dead_code)]
    pub filled: usize,
    /// frames that took real background from the frames around them
    pub borrowed: usize,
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

/// The sound track of a video file, if it has one, and the file to read its packets from.
pub fn sound_track(input: &Path) -> Result<Option<(zvidlib::Track, FileSource)>, String> {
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
    Ok(tracks.into_iter().find(|t| t.kind == TrackKind::Audio).map(|t| (t, source)))
}

/// An H.264 MP4 being written frame by frame, with the original's sound copied across at the end.
pub struct Mp4Out {
    pub w: u32,
    pub h: u32,
    dims: zvidlib::VideoDimensions,
    limits: Limits,
    encoder: Box<dyn zvidlib::VideoEncoder>,
    muxer: Mp4Muxer<MemorySink>,
    sound: Option<(zvidlib::Track, FileSource)>,
    /// None: no sound in the original; Some(false): it couldn't be copied
    sound_ok: Option<bool>,
}

impl Mp4Out {
    pub fn new(input: &Path, info: &super::video_reader::Info, keep_sound: bool) -> Result<Mp4Out, String> {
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
        let encoder = factory.create(&enc_config, &limits).map_err(|e| format!("The video encoder couldn't start: {e}"))?;
        // the sound, copied as it is (AAC, Opus or FLAC)
        let mut sound = None;
        let mut sound_ok = None;
        if keep_sound {
            if let Some((t, source)) = sound_track(input)? {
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
        let muxer = pollster::block_on(Mp4Muxer::new(MemorySink::new(), tracks, max_samples)).map_err(|e| e.to_string())?;
        Ok(Mp4Out { w, h, dims, limits, encoder, muxer, sound, sound_ok })
    }

    /// Add frame `n` (any size at least w × h; extra is cropped).
    pub fn frame(&mut self, n: usize, img: &RgbaImage) -> Result<(), String> {
        let (w, h) = (self.w, self.h);
        let even = if img.dimensions() == (w, h) { img.clone() } else { image::imageops::crop_imm(img, 0, 0, w, h).to_image() };
        let vf = zvidlib::VideoFrame::new(self.dims, media::PixelFormat::Rgba8, media::ColorRange::Limited,
            vec![media::Plane { data: even.into_raw(), stride: w as usize * 4 }], &self.limits).map_err(|e| e.to_string())?;
        let src = FrameSource::Cpu(CpuFrameSource { frame: &vf, orientation: Orientation::TopLeft });
        for s in pollster::block_on(self.encoder.encode(FrameIndex(n as u64), src)).map_err(|e| format!("Encoding frame {}: {e}", n + 1))? {
            pollster::block_on(self.muxer.write_sample(0, s)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Finish, copy the sound and save. Returns the size and whether the sound came across.
    pub fn finish(mut self, output: &Path) -> Result<(usize, Option<bool>), String> {
        for s in pollster::block_on(self.encoder.finish()).map_err(|e| e.to_string())? {
            pollster::block_on(self.muxer.write_sample(0, s)).map_err(|e| e.to_string())?;
        }
        if let Some((t, source)) = &self.sound {
            for (k, s) in t.samples.iter().enumerate() {
                let mut data = vec![0u8; s.size as usize];
                pollster::block_on(t.read_sample_into(source, k, &mut data)).map_err(|e| e.to_string())?;
                let sample = EncodedSample { data, dts: s.dts as i64, pts: s.pts, duration: s.duration, is_sync: s.is_sync, dependency: s.dependency };
                pollster::block_on(self.muxer.write_sample(1, sample)).map_err(|e| format!("Copying the sound: {e}"))?;
            }
        }
        let bytes = pollster::block_on(self.muxer.finish()).map_err(|e| e.to_string())?.into_inner();
        lumen_core::io::write_atomic(output, &bytes).map_err(|e| format!("Couldn't save {}: {e}", output.display()))?;
        Ok((bytes.len(), self.sound_ok))
    }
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
    let mut mp4 = Mp4Out::new(input, &info, keep_sound)?;
    let (w, h) = (mp4.w, mp4.h);
    let fps = info.fps.clamp(1.0, 120.0);

    // grow the marks a little: soft edges, shadows and the codec's smudge around a watermark go too, so no
    // faint outline is left behind
    let grow = ((w.min(h) as f32 / 240.0).round() as u32).clamp(2, 6);
    let mask = &lumen_media::ai::morph(mask, grow, true);
    let (ring, hole) = ring_and_hole(mask);
    let token = CancellationToken::new();

    // Frames are read a little ahead: when the camera moves, what's hidden under the watermark in one frame is
    // in plain view in the frames around it, and that real background is used first.
    let frame_bytes = (info.width as usize * info.height as usize * 4).max(1);
    let window = ((600_000_000 / (2 * frame_bytes)).min(fps.round() as usize)).clamp(4, 30);
    let mut frames: std::collections::VecDeque<(usize, RgbaImage)> = std::collections::VecDeque::new();
    // where the scene is in each frame (camera tracking: sum of frame-to-frame movement), and how well each
    // step lined up
    let mut pos: Vec<(f32, f32)> = Vec::with_capacity(info.frames);
    let mut step_cost: Vec<f32> = Vec::with_capacity(info.frames);
    let mut last_step = (0i32, 0i32);
    let mut decoded = 0usize;
    let mut decode = |frames: &mut std::collections::VecDeque<(usize, RgbaImage)>, pos: &mut Vec<(f32, f32)>, step_cost: &mut Vec<f32>,
                      decoded: &mut usize| -> Result<(), String> {
        let f = reader.get_step(FrameIndex(*decoded as u64), &token).map_err(|e| format!("Frame {}: {e}", *decoded + 1))?;
        let img = to_rgba(&f, 0)?;
        match frames.back() {
            Some((_, last)) => {
                let (d, c) = lumen_media::inpaint::align(last, &img, mask, last_step, true).unwrap_or(((0.0, 0.0), f32::MAX));
                let p = *pos.last().unwrap();
                pos.push((p.0 + d.0, p.1 + d.1));
                step_cost.push(c);
                last_step = (d.0.round() as i32, d.1.round() as i32);
            }
            None => {
                pos.push((0.0, 0.0));
                step_cost.push(0.0);
            }
        }
        frames.push_back((*decoded, img));
        *decoded += 1;
        Ok(())
    };

    let mut prev: Option<(RgbaImage, RgbaImage)> = None; // (original, cleaned)
    let mut state: Option<lumen_media::inpaint::Fill> = None;
    let mut filled = 0;
    let mut borrowed_frames = 0;
    for n in 0..info.frames {
        if cancelled() {
            return Err("Cancelled".into());
        }
        while decoded < info.frames && decoded <= n + window {
            decode(&mut frames, &mut pos, &mut step_cost, &mut decoded)?;
        }
        while frames.front().is_some_and(|(i, _)| *i + window < n) {
            frames.pop_front();
        }
        let frame = frames.iter().find(|(i, _)| *i == n).map(|(_, f)| f.clone()).ok_or("A frame went missing.")?;
        let change = prev.as_ref().map_or(f32::MAX, |(po, _)| ring_change(&frame, po, &ring));
        let cleaned = match &prev {
            // exactly the same surroundings (a still shot): reuse the last fill
            Some((_, pc)) if change < 1.0 => {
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
                // 1. the real background, from nearby frames where the camera has moved it into view
                let mut out = frame.clone();
                let mut todo = mask.clone();
                let mut left = hole.len();
                // how well frames line up here normally (a moving subject or a cut lines up worse)
                let base = step_cost[n].min(*step_cost.get(n + 1).unwrap_or(&f32::MAX)).min(20.0);
                let limit = (base * 2.0 + 2.0).max(5.0);
                let mut used_any = false;
                for d in 1..=window {
                    for k in [n.checked_sub(d), Some(n + d)].into_iter().flatten() {
                        if left == 0 || k >= decoded {
                            continue;
                        }
                        let Some((_, src)) = frames.iter().find(|(i, _)| *i == k) else { continue };
                        let guess = (pos[k].0 - pos[n].0, pos[k].1 - pos[n].1);
                        if guess.0.abs() < 1.0 && guess.1.abs() < 1.0 {
                            continue; // the camera hasn't moved: nothing new is in view
                        }
                        let Some((shift, cost)) = lumen_media::inpaint::align(&frame, src, mask, (guess.0.round() as i32, guess.1.round() as i32), false) else { continue };
                        if cost > limit {
                            continue;
                        }
                        let got = lumen_media::inpaint::borrow(&mut out, &mut todo, src, mask, shift);
                        if got > 0 {
                            used_any = true;
                            left = left.saturating_sub(got);
                        }
                    }
                }
                if used_any {
                    borrowed_frames += 1;
                }
                // 2. whatever never comes into view: rebuilt from the picture's own texture (or LaMa)
                if left > 0 {
                    match (fill, lama) {
                        (Fill::Effective, Some(model)) => {
                            for b in lumen_media::ai::lama_boxes(&todo) {
                                let (x, m) = lumen_media::ai::lama_input(&out, &todo, b);
                                let (_, res) = super::ai_runtime::run(model, vec![(vec![1, 3, 512, 512], x), (vec![1, 1, 512, 512], m)])?;
                                lumen_media::ai::lama_apply(&mut out, &todo, b, &res);
                            }
                        }
                        _ => {
                            // following on from the last frame (moved with the camera) keeps it steady;
                            // a new shot starts afresh
                            let (o, st) = match (&state, &prev) {
                                (Some(st), Some(_)) if change < 30.0 && !used_any => {
                                    let p = if n > 0 { (pos[n].0 - pos[n - 1].0, pos[n].1 - pos[n - 1].1) } else { (0.0, 0.0) };
                                    let (o, st) = st.next(&out, &todo, (p.0.round() as i32, p.1.round() as i32));
                                    (o, Some(st))
                                }
                                _ => lumen_media::inpaint::Fill::new(&out, &todo),
                            };
                            state = st;
                            out = o;
                        }
                    }
                } else {
                    state = None;
                }
                out
            }
        };
        mp4.frame(n, &cleaned)?;
        prev = Some((frame, cleaned));
        progress((n + 1) as f32 / info.frames as f32 * 0.95);
    }
    let (bytes, sound_ok) = mp4.finish(output)?;
    progress(1.0);
    Ok(Report { frames: info.frames, filled, borrowed: borrowed_frames, sound: sound_ok, bytes })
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

    /// Manual check: LUMEN_WM_IN, LUMEN_WM_MASK (png), LUMEN_WM_OUT.
    #[test]
    #[ignore]
    fn manual_video_clean() {
        let (Ok(i), Ok(m), Ok(o)) = (std::env::var("LUMEN_WM_IN"), std::env::var("LUMEN_WM_MASK"), std::env::var("LUMEN_WM_OUT")) else { return };
        let mask = image::open(m).unwrap().to_luma8();
        let t = std::time::Instant::now();
        let r = remove_from_video(Path::new(&i), Path::new(&o), &mask, Fill::Fast, true, &|| false, &|_| {}, None).unwrap();
        eprintln!("{} frames, {} filled, {:.1}s", r.frames, r.filled, t.elapsed().as_secs_f32());
    }
}
