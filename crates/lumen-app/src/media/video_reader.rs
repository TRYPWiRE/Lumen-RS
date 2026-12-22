//! Reading frames from videos (MP4, MOV, M4V, WebM, MKV with H.264, HEVC, VP8, VP9 or AV1). Frames are exact:
//! asking for frame n gives frame n, even in streams full of B-frames. Windows' own decoders are used when
//! they can be (fast, often in hardware), and pure-Rust ones otherwise.
//!
//! The reader lives on its own thread; the window sends it requests and gets frames back.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use image::RgbaImage;
use zvidlib::io::FileSource;
use zvidlib::{
    derive_codec_string, media, native_av1_video_decoder_factory, native_h264_video_decoder_factory, native_hevc_video_decoder_factory,
    native_vp8_video_decoder_factory, native_vp9_video_decoder_factory, CancellationToken, CodecProfile, Error, ExactFrameReader, FrameIndex,
    HardwarePreference, Limits, Mp4Demuxer, Mp4DemuxerOptions, TrackKind, TrackSampleProvider, VideoDecoderConfig, VideoDecoderFactory,
    VideoFrame, WebmDemuxer, WebmDemuxerOptions,
};

/// What a video is.
#[derive(Clone, Debug)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    pub duration: f64,
    pub fps: f64,
    pub codec: String,
    /// Each frame's start time, seconds (presentation order).
    pub times: Arc<Vec<f64>>,
}

impl Info {
    /// The frame showing at `t` seconds.
    pub fn frame_at(&self, t: f64) -> usize {
        match self.times.binary_search_by(|x| x.total_cmp(&t)) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => i - 1,
        }
        .min(self.frames.saturating_sub(1))
    }
}

pub enum Request {
    /// One frame, scaled so its longest side is at most `max_side` (0 = full size).
    Frame { index: usize, max_side: u32, tag: u64 },
    /// Frames from `start` for `length` seconds at `fps`, `width` wide (0 = full width).
    Clip { start: f64, length: f64, fps: f64, width: u32, tag: u64 },
}

pub enum Reply {
    Opened(Result<Info, String>),
    Frame { tag: u64, index: usize, image: Result<RgbaImage, String> },
    Clip { tag: u64, frames: Result<(Vec<RgbaImage>, u32), String> },
    Progress { tag: u64, done: f32 },
}

pub struct VideoReader {
    tx: Sender<Request>,
    pub rx: Receiver<Reply>,
    pub cancel: Arc<AtomicBool>,
}

/// Most pixels in one clip (about 600 MB of frames).
pub const MAX_CLIP_PIXELS: u64 = 150_000_000;

impl VideoReader {
    pub fn open(path: PathBuf, ctx: egui::Context) -> VideoReader {
        let (tx, rx_req) = channel::<Request>();
        let (tx_rep, rx) = channel::<Reply>();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            let send = |r: Reply| {
                let _ = tx_rep.send(r);
                ctx.request_repaint();
            };
            let opened = std::panic::catch_unwind(|| open(&path)).unwrap_or_else(|_| Err("This video couldn't be read.".into()));
            let (mut reader, info) = match opened {
                Ok((r, i)) => {
                    send(Reply::Opened(Ok(i.clone())));
                    (r, i)
                }
                Err(e) => return send(Reply::Opened(Err(e))),
            };
            let token = CancellationToken::new();
            while let Ok(mut req) = rx_req.recv() {
                // only the newest frame request matters while scrubbing
                if let Request::Frame { .. } = req {
                    while let Ok(next) = rx_req.try_recv() {
                        req = next;
                    }
                }
                c2.store(false, Ordering::Relaxed);
                match req {
                    Request::Frame { index, max_side, tag } => {
                        let image = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let f = reader.get(FrameIndex(index as u64), &token).map_err(|e| e.to_string())?;
                            to_rgba(&f, max_side)
                        })).unwrap_or_else(|_| Err("That frame couldn't be read.".into()));
                        send(Reply::Frame { tag, index, image });
                    }
                    Request::Clip { start, length, fps, width, tag } => {
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            clip(&mut reader, &info, start, length, fps, width, &token, &c2, &|d| send(Reply::Progress { tag, done: d }))
                        })).unwrap_or_else(|_| Err("The video couldn't be read.".into()));
                        send(Reply::Clip { tag, frames: r });
                    }
                }
            }
        });
        VideoReader { tx, rx, cancel }
    }

    pub fn send(&self, r: Request) {
        let _ = self.tx.send(r);
    }
}

pub fn open(path: &std::path::Path) -> Result<(ExactFrameReader, Info), String> {
    let nice = |e: Error| format!("This video can't be read ({e}).");
    let source = FileSource::open(path).map_err(nice)?;
    let mut head = [0u8; 12];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let _ = f.read(&mut head);
    }
    let tracks = if &head[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        pollster::block_on(WebmDemuxer::open(&source, WebmDemuxerOptions::default())).map_err(nice)?.tracks
    } else {
        pollster::block_on(Mp4Demuxer::open(&source, Mp4DemuxerOptions::default())).map_err(nice)?.tracks
    };
    let track = tracks.into_iter().find(|t| t.kind == TrackKind::Video).ok_or("This file has no video in it.")?;
    let derived = derive_codec_string(track.codec, &track.decoder_config).map_err(nice)?;
    let dims = track.dimensions.ok_or("The video's size is missing.")?;
    let factory: Box<dyn VideoDecoderFactory> = match track.codec {
        media::Codec::H264 => Box::new(native_h264_video_decoder_factory()),
        media::Codec::Hevc => Box::new(native_hevc_video_decoder_factory()),
        media::Codec::Vp8 => Box::new(native_vp8_video_decoder_factory()),
        media::Codec::Vp9 => Box::new(native_vp9_video_decoder_factory()),
        media::Codec::Av1 => Box::new(native_av1_video_decoder_factory()),
        c => return Err(format!("Videos in {c:?} can't be read yet - H.264, HEVC, VP8, VP9 and AV1 can.")),
    };
    let profile = if track.codec == media::Codec::Av1 { CodecProfile::Av1Main } else { derived.profile };
    let config = VideoDecoderConfig {
        codec: track.codec,
        profile,
        coded_dimensions: dims,
        output_format: media::PixelFormat::Rgba8,
        color_range: track.color_range.unwrap_or(media::ColorRange::Limited),
        hardware: HardwarePreference::Prefer,
        configuration: track.decoder_config.clone(),
    };
    let ts = track.timescale.max(1) as f64;
    let mut times: Vec<f64> = track.presentation_order.iter().map(|&i| track.samples[i].pts as f64 / ts).collect();
    let first = times.first().copied().unwrap_or(0.0);
    for t in &mut times {
        *t -= first;
    }
    let frames = times.len();
    if frames == 0 {
        return Err("This video has no frames.".into());
    }
    let last_len = track.presentation_order.last().map(|&i| track.samples[i].duration as f64 / ts).unwrap_or(0.0);
    let duration = (times.last().copied().unwrap_or(0.0) + last_len).max(track.duration as f64 / ts).max(0.001);
    let info = Info {
        width: dims.width,
        height: dims.height,
        frames,
        duration,
        fps: if duration > 0.0 { frames as f64 / duration } else { 30.0 },
        codec: format!("{:?}", track.codec).replace("Hevc", "HEVC").replace("Vp", "VP").replace("Av1", "AV1"),
        times: Arc::new(times),
    };
    let limits = Limits::default();
    let provider = TrackSampleProvider::new(track, source).map_err(nice)?;
    let reader = ExactFrameReader::from_provider(factory.as_ref(), config, Box::new(provider), limits).map_err(nice)?;
    Ok((reader, info))
}

pub fn to_rgba(f: &VideoFrame, max_side: u32) -> Result<RgbaImage, String> {
    let (w, h) = (f.dimensions.width, f.dimensions.height);
    let p = f.planes.first().ok_or("Empty frame.")?;
    let mut img = RgbaImage::new(w, h);
    let row = w as usize * 4;
    for y in 0..h as usize {
        let src = p.data.get(y * p.stride..y * p.stride + row).ok_or("Short frame.")?;
        img.as_mut()[y * row..(y + 1) * row].copy_from_slice(src);
    }
    let big = w.max(h);
    Ok(if max_side > 0 && big > max_side {
        let k = max_side as f64 / big as f64;
        image::imageops::resize(&img, ((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1), image::imageops::FilterType::Triangle)
    } else {
        img
    })
}

#[allow(clippy::too_many_arguments)]
fn clip(reader: &mut ExactFrameReader, info: &Info, start: f64, length: f64, fps: f64, width: u32, token: &CancellationToken,
        cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<(Vec<RgbaImage>, u32), String> {
    let fps = fps.clamp(1.0, 60.0);
    let n = ((length * fps).round() as usize).max(1);
    let w = if width == 0 { info.width } else { width.min(info.width.max(1) * 2) };
    let h = ((info.height as f64 * w as f64 / info.width.max(1) as f64).round() as u32).max(1);
    if n as u64 * w as u64 * h as u64 > MAX_CLIP_PIXELS {
        return Err("That's too much video for one GIF - make it shorter, smaller or fewer frames per second.".into());
    }
    let mut out = Vec::with_capacity(n);
    let mut last: Option<(usize, RgbaImage)> = None;
    for k in 0..n {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let t = start + k as f64 / fps;
        if t >= info.duration {
            break;
        }
        let i = info.frame_at(t);
        let img = match &last {
            Some((j, img)) if *j == i => img.clone(),
            _ => {
                let f = reader.get_step(FrameIndex(i as u64), token).map_err(|e| e.to_string())?;
                let full = to_rgba(&f, 0)?;
                let img = if full.width() != w { lumen_media::resize(&full, w, h) } else { full };
                last = Some((i, img.clone()));
                img
            }
        };
        out.push(img);
        progress(k as f32 / n as f32);
    }
    if out.is_empty() {
        return Err("The start is past the end of the video.".into());
    }
    Ok((out, (1000.0 / fps).round() as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs ffmpeg to make the test clip; skipped without it.
    #[test]
    fn reads_exact_frames_and_clips() {
        let dir = std::env::temp_dir().join("lumen-video-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("clip.mp4");
        let made = std::process::Command::new("ffmpeg").args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30", "-t", "2",
            "-c:v", "libx264", "-profile:v", "high", "-bf", "3", "-pix_fmt", "yuv420p"]).arg(&path).status().map(|s| s.success()).unwrap_or(false);
        if !made {
            eprintln!("ffmpeg not found - skipped");
            return;
        }
        let (mut r, info) = open(&path).unwrap();
        assert_eq!((info.width, info.height, info.frames), (320, 180, 60));
        assert!((info.duration - 2.0).abs() < 0.05 && (info.fps - 30.0).abs() < 0.5);
        assert_eq!(info.frame_at(1.0), 30);
        let token = CancellationToken::new();
        let f = to_rgba(&r.get(FrameIndex(45), &token).unwrap(), 100).unwrap();
        assert_eq!(f.width(), 100);
        let (frames, delay) = clip(&mut r, &info, 0.5, 1.0, 10.0, 160, &token, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!((frames.len(), frames[0].width(), frames[0].height(), delay), (10, 160, 90, 100));
    }
}
