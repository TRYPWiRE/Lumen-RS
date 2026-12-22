//! A QuickTime MOV writer for transparent video: each frame is a PNG (full alpha, lossless), which Premiere,
//! After Effects, DaVinci Resolve, Vegas, Final Cut and ffmpeg-based editors read as a transparent clip. The
//! original AAC sound can be copied in untouched. Frames are written to the file as they come (nothing is
//! held in memory); the index goes at the end.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

/// Sound copied across: AAC packets with their durations.
pub struct Sound {
    pub timescale: u32,
    pub channels: u16,
    pub sample_rate: u32,
    /// AudioSpecificConfig (the bytes inside the esds' DecoderSpecificInfo)
    pub asc: Vec<u8>,
    pub packets: Vec<(Vec<u8>, u32)>,
}

pub struct MovWriter {
    out: BufWriter<File>,
    mdat_at: u64,
    pos: u64,
    width: u32,
    height: u32,
    timescale: u32,
    frame_duration: u32,
    sizes: Vec<u32>,
    offsets: Vec<u64>,
}

fn bx(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    v.extend_from_slice(name);
    v.extend_from_slice(body);
    v
}

fn full(name: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![version, (flags >> 16) as u8, (flags >> 8) as u8, flags as u8];
    b.extend_from_slice(body);
    bx(name, &b)
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// QuickTime counted string (for hdlr names).
fn pstr(s: &str) -> Vec<u8> {
    let mut v = vec![s.len() as u8];
    v.extend_from_slice(s.as_bytes());
    v
}

fn tkhd(id: u32, duration: u32, volume: u16, w: u32, h: u32) -> Vec<u8> {
    let mut b = u32s(&[0, 0, id, 0, duration, 0, 0]);
    b.extend_from_slice(&0u16.to_be_bytes()); // layer
    b.extend_from_slice(&0u16.to_be_bytes()); // alternate group
    b.extend_from_slice(&volume.to_be_bytes());
    b.extend_from_slice(&0u16.to_be_bytes());
    b.extend_from_slice(&u32s(&MATRIX));
    b.extend_from_slice(&u32s(&[w << 16, h << 16]));
    full(b"tkhd", 0, 0x0f, &b)
}

fn mdhd(timescale: u32, duration: u32) -> Vec<u8> {
    let mut b = u32s(&[0, 0, timescale, duration]);
    b.extend_from_slice(&0x55c4u16.to_be_bytes()); // "und"
    b.extend_from_slice(&0u16.to_be_bytes());
    full(b"mdhd", 0, 0, &b)
}

fn hdlr(kind: &[u8; 4], sub: &[u8; 4], name: &str) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(kind);
    b.extend_from_slice(sub);
    b.extend_from_slice(&u32s(&[0, 0, 0]));
    b.extend_from_slice(&pstr(name));
    full(b"hdlr", 0, 0, &b)
}

fn dinf() -> Vec<u8> {
    let alis = full(b"alis", 0, 1, &[]);
    let mut dref = u32s(&[1]);
    dref.extend_from_slice(&alis);
    bx(b"dinf", &full(b"dref", 0, 0, &dref))
}

/// stts from per-sample durations (runs of equal durations).
fn stts(durs: &[u32]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in durs {
        match runs.last_mut() {
            Some((n, dd)) if *dd == d => *n += 1,
            _ => runs.push((1, d)),
        }
    }
    let mut b = u32s(&[runs.len() as u32]);
    for (n, d) in runs {
        b.extend_from_slice(&u32s(&[n, d]));
    }
    full(b"stts", 0, 0, &b)
}

/// One sample per chunk: stsc, stsz and co64.
fn chunks(sizes: &[u32], offsets: &[u64]) -> Vec<u8> {
    let stsc = full(b"stsc", 0, 0, &u32s(&[1, 1, 1, 1]));
    let mut z = u32s(&[0, sizes.len() as u32]);
    z.extend_from_slice(&u32s(sizes));
    let stsz = full(b"stsz", 0, 0, &z);
    let mut c = u32s(&[offsets.len() as u32]);
    for o in offsets {
        c.extend_from_slice(&o.to_be_bytes());
    }
    let co64 = full(b"co64", 0, 0, &c);
    cat(&[stsc, stsz, co64])
}

/// MPEG-4 descriptor: tag, one-byte length (all ours are short), body.
fn desc(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    // 4-byte length form, as QuickTime and ffmpeg write it
    let n = body.len() as u32;
    v.extend_from_slice(&[0x80 | ((n >> 21) & 0x7f) as u8, 0x80 | ((n >> 14) & 0x7f) as u8, 0x80 | ((n >> 7) & 0x7f) as u8, (n & 0x7f) as u8]);
    v.extend_from_slice(body);
    v
}

impl MovWriter {
    pub fn create(path: &Path, width: u32, height: u32, fps: f64) -> Result<MovWriter, String> {
        let f = File::create(path).map_err(|e| format!("Couldn't create {}: {e}", path.display()))?;
        let mut out = BufWriter::with_capacity(1 << 20, f);
        let ftyp = bx(b"ftyp", &[b"qt  ".as_slice(), &0x0200u32.to_be_bytes(), b"qt  "].concat());
        let wide = bx(b"wide", &[]);
        let e = |e: std::io::Error| e.to_string();
        out.write_all(&ftyp).map_err(e)?;
        out.write_all(&wide).map_err(e)?;
        let mdat_at = (ftyp.len() + wide.len()) as u64;
        // 64-bit mdat: size 1, then the real size (filled in at the end)
        out.write_all(&1u32.to_be_bytes()).map_err(e)?;
        out.write_all(b"mdat").map_err(e)?;
        out.write_all(&0u64.to_be_bytes()).map_err(e)?;
        let timescale = 90_000;
        let frame_duration = (timescale as f64 / fps.clamp(1.0, 120.0)).round().max(1.0) as u32;
        Ok(MovWriter { out, mdat_at, pos: mdat_at + 16, width, height, timescale, frame_duration, sizes: Vec::new(), offsets: Vec::new() })
    }

    /// Add the next frame (PNG bytes).
    pub fn frame(&mut self, png: &[u8]) -> Result<(), String> {
        self.out.write_all(png).map_err(|e| e.to_string())?;
        self.offsets.push(self.pos);
        self.sizes.push(png.len() as u32);
        self.pos += png.len() as u64;
        Ok(())
    }

    /// Write the sound (if any) and the index. Returns the file's size.
    pub fn finish(mut self, sound: Option<Sound>) -> Result<u64, String> {
        let e = |e: std::io::Error| e.to_string();
        // the sound's packets go at the end of the media data
        let mut a_sizes = Vec::new();
        let mut a_offsets = Vec::new();
        let mut a_durs = Vec::new();
        if let Some(s) = &sound {
            for (data, dur) in &s.packets {
                self.out.write_all(data).map_err(e)?;
                a_offsets.push(self.pos);
                a_sizes.push(data.len() as u32);
                a_durs.push(*dur);
                self.pos += data.len() as u64;
            }
        }
        let mdat_size = self.pos - self.mdat_at;

        let n = self.sizes.len() as u32;
        let v_media_dur = n * self.frame_duration;
        let movie_ts = 1000u32;
        let v_movie_dur = (v_media_dur as u64 * movie_ts as u64 / self.timescale as u64) as u32;
        // video track
        let mut entry = vec![0u8; 6];
        entry.extend_from_slice(&1u16.to_be_bytes()); // data reference
        entry.extend_from_slice(&[0, 0, 0, 0]); // version, revision
        entry.extend_from_slice(b"appl");
        entry.extend_from_slice(&u32s(&[0, 0x200])); // temporal, spatial quality
        entry.extend_from_slice(&(self.width as u16).to_be_bytes());
        entry.extend_from_slice(&(self.height as u16).to_be_bytes());
        entry.extend_from_slice(&u32s(&[0x0048_0000, 0x0048_0000, 0]));
        entry.extend_from_slice(&1u16.to_be_bytes()); // frames per sample
        let mut name = [0u8; 32];
        name[0] = 3;
        name[1..4].copy_from_slice(b"PNG");
        entry.extend_from_slice(&name);
        entry.extend_from_slice(&32u16.to_be_bytes()); // depth: millions of colours + alpha
        entry.extend_from_slice(&(-1i16).to_be_bytes()); // no colour table
        let mut stsd = u32s(&[1]);
        stsd.extend_from_slice(&bx(b"png ", &entry));
        let stbl = bx(b"stbl", &cat(&[full(b"stsd", 0, 0, &stsd), stts(&vec![self.frame_duration; n as usize]), chunks(&self.sizes, &self.offsets)]));
        let vmhd = full(b"vmhd", 0, 1, &[0, 0x40, 0x80, 0, 0x80, 0, 0x80, 0]);
        let minf = bx(b"minf", &cat(&[vmhd, hdlr(b"dhlr", b"alis", "Apple Alias Data Handler"), dinf(), stbl]));
        let mdia = bx(b"mdia", &cat(&[mdhd(self.timescale, v_media_dur), hdlr(b"mhlr", b"vide", "Apple Video Media Handler"), minf]));
        let vtrak = bx(b"trak", &cat(&[tkhd(1, v_movie_dur, 0, self.width, self.height), mdia]));

        let mut traks = vec![vtrak];
        let mut longest = v_movie_dur;
        if let Some(s) = &sound {
            let a_media_dur: u64 = a_durs.iter().map(|d| *d as u64).sum();
            let a_movie_dur = (a_media_dur * movie_ts as u64 / s.timescale.max(1) as u64) as u32;
            longest = longest.max(a_movie_dur);
            // AAC sample entry with its esds
            let mut dcd = vec![0x40, 0x15, 0, 0, 0];
            dcd.extend_from_slice(&u32s(&[0, 0]));
            dcd.extend_from_slice(&desc(5, &s.asc));
            let mut es = vec![0, 0, 0];
            es.extend_from_slice(&desc(4, &dcd));
            es.extend_from_slice(&desc(6, &[2]));
            let esds = full(b"esds", 0, 0, &desc(3, &es));
            let mut a = vec![0u8; 6];
            a.extend_from_slice(&1u16.to_be_bytes());
            a.extend_from_slice(&[0, 0, 0, 0]); // version 0
            a.extend_from_slice(&0u32.to_be_bytes()); // vendor
            a.extend_from_slice(&s.channels.to_be_bytes());
            a.extend_from_slice(&16u16.to_be_bytes());
            a.extend_from_slice(&0u16.to_be_bytes()); // compression id
            a.extend_from_slice(&0u16.to_be_bytes()); // packet size
            a.extend_from_slice(&((s.sample_rate.min(65535)) << 16).to_be_bytes());
            a.extend_from_slice(&esds);
            let mut stsd = u32s(&[1]);
            stsd.extend_from_slice(&bx(b"mp4a", &a));
            let stbl = bx(b"stbl", &cat(&[full(b"stsd", 0, 0, &stsd), stts(&a_durs), chunks(&a_sizes, &a_offsets)]));
            let smhd = full(b"smhd", 0, 0, &[0, 0, 0, 0]);
            let minf = bx(b"minf", &cat(&[smhd, hdlr(b"dhlr", b"alis", "Apple Alias Data Handler"), dinf(), stbl]));
            let mdia = bx(b"mdia", &cat(&[mdhd(s.timescale, a_media_dur as u32), hdlr(b"mhlr", b"soun", "Apple Sound Media Handler"), minf]));
            traks.push(bx(b"trak", &cat(&[tkhd(2, a_movie_dur, 0x0100, 0, 0), mdia])));
        }
        let mut mvhd = u32s(&[0, 0, movie_ts, longest, 0x0001_0000]);
        mvhd.extend_from_slice(&0x0100u16.to_be_bytes());
        mvhd.extend_from_slice(&[0u8; 10]);
        mvhd.extend_from_slice(&u32s(&MATRIX));
        mvhd.extend_from_slice(&u32s(&[0, 0, 0, 0, 0, 0, traks.len() as u32 + 1]));
        let mut moov = vec![full(b"mvhd", 0, 0, &mvhd)];
        moov.extend(traks);
        let moov = bx(b"moov", &cat(&moov));
        self.out.write_all(&moov).map_err(e)?;
        let total = self.pos + moov.len() as u64;
        self.out.seek(SeekFrom::Start(self.mdat_at + 8)).map_err(e)?;
        self.out.write_all(&mdat_size.to_be_bytes()).map_err(e)?;
        self.out.flush().map_err(e)?;
        Ok(total)
    }
}

/// The AudioSpecificConfig inside an MP4 `esds` box (zvidlib's `decoder_config`, header included).
pub fn asc_from_esds(esds: &[u8]) -> Option<Vec<u8>> {
    fn len(b: &[u8], i: &mut usize) -> Option<usize> {
        let mut n = 0usize;
        for _ in 0..4 {
            let v = *b.get(*i)?;
            *i += 1;
            n = (n << 7) | (v & 0x7f) as usize;
            if v & 0x80 == 0 {
                break;
            }
        }
        Some(n)
    }
    // box header (size, "esds"), version and flags
    let mut i = if esds.get(4..8) == Some(b"esds") { 12 } else { 4 };
    if *esds.get(i)? != 3 {
        return None;
    }
    i += 1;
    len(esds, &mut i)?;
    i += 2; // ES_ID
    let flags = *esds.get(i)?;
    i += 1;
    if flags & 0x80 != 0 {
        i += 2;
    }
    if flags & 0x40 != 0 {
        i += 1 + *esds.get(i)? as usize;
    }
    if flags & 0x20 != 0 {
        i += 2;
    }
    if *esds.get(i)? != 4 {
        return None;
    }
    i += 1;
    len(esds, &mut i)?;
    i += 13;
    if *esds.get(i)? != 5 {
        return None;
    }
    i += 1;
    let n = len(esds, &mut i)?;
    esds.get(i..i + n).map(<[u8]>::to_vec)
}
