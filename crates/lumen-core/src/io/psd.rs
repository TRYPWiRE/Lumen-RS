//! Photoshop PSD files: layers (pixels, names, visibility, opacity, fill, blend modes, transparency lock),
//! 8- and 16-bit RGB or greyscale, raw or RLE data, layer masks (baked in) and groups (flattened into the
//! layer list). Every read is bounds-checked, so a damaged or hostile file gives an error, never a crash.

use crate::blend::BlendMode;
use crate::composite::flatten;
use crate::document::DocState;
use crate::geom::Rect;
use crate::layer::Layer;
use crate::raster::Raster;
use crate::{check_size, Error, Result, MAX_PIXELS};

// ============================================================================ reading
struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

fn bad(what: &str) -> Error {
    Error::Format(format!("This PSD file is damaged ({what})."))
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.p.checked_add(n).ok_or_else(|| bad("size"))?;
        if end > self.b.len() {
            return Err(bad("it ends early"));
        }
        let s = &self.b[self.p..end];
        self.p = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let s = self.take(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }
    fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32> {
        let s = self.take(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }
    fn sub(&mut self, n: usize) -> Result<Reader<'a>> {
        Ok(Reader { b: self.take(n)?, p: 0 })
    }
    fn left(&self) -> usize {
        self.b.len() - self.p
    }
}

struct Record {
    rect: Rect,
    channels: Vec<(i16, u32)>,
    blend: BlendMode,
    opacity: u8,
    flags: u8,
    name: String,
    fill: Option<u8>,
    section: u32, // 0 normal, 1/2 group start, 3 group end
    mask: Option<(Rect, u8)>,
}

/// PackBits decode into exactly `out.len()` bytes.
fn unpack_bits(src: &[u8], out: &mut [u8]) -> Result<()> {
    let (mut i, mut o) = (0usize, 0usize);
    while o < out.len() {
        let Some(&n) = src.get(i) else { return Err(bad("short RLE row")) };
        i += 1;
        let n = n as i8;
        if n >= 0 {
            let len = n as usize + 1;
            let s = src.get(i..i + len).ok_or_else(|| bad("RLE literal"))?;
            let end = (o + len).min(out.len());
            out[o..end].copy_from_slice(&s[..end - o]);
            i += len;
            o = end;
        } else if n != -128 {
            let len = (1 - n as isize) as usize;
            let &v = src.get(i).ok_or_else(|| bad("RLE run"))?;
            i += 1;
            let end = (o + len).min(out.len());
            out[o..end].fill(v);
            o = end;
        }
    }
    Ok(())
}

/// Read one channel of w x h pixels (8 or 16 bit) to 8-bit values.
fn read_channel(r: &mut Reader, w: usize, h: usize, depth: u16, compression: Option<u16>, row_counts_big: bool) -> Result<Vec<u8>> {
    let bpc = if depth == 16 { 2 } else { 1 };
    let row_bytes = w * bpc;
    let comp = match compression {
        Some(c) => c,
        None => r.u16()?,
    };
    let mut raw = vec![0u8; row_bytes * h];
    match comp {
        0 => {
            let n = raw.len();
            raw.copy_from_slice(r.take(n)?)
        }
        1 => {
            let mut counts = Vec::with_capacity(h);
            for _ in 0..h {
                counts.push(if row_counts_big { r.u32()? as usize } else { r.u16()? as usize });
            }
            for (y, &c) in counts.iter().enumerate() {
                unpack_bits(r.take(c)?, &mut raw[y * row_bytes..(y + 1) * row_bytes])?;
            }
        }
        _ => return Err(Error::Format("This PSD uses ZIP compression, which Lumen can't read yet. Re-save it with \
                                       “Maximize compatibility” or as 8-bit.".into())),
    }
    Ok(if bpc == 2 { raw.chunks_exact(2).map(|p| p[0]).collect() } else { raw })
}

pub fn read(bytes: &[u8]) -> Result<DocState> {
    let mut r = Reader { b: bytes, p: 0 };
    if r.take(4)? != b"8BPS" {
        return Err(bad("not a PSD"));
    }
    let version = r.u16()?;
    if version != 1 {
        return Err(Error::Format("Large Document Format (PSB) files aren't supported yet.".into()));
    }
    r.skip(6)?;
    let nchan = r.u16()? as usize;
    let h = r.u32()?;
    let w = r.u32()?;
    let depth = r.u16()?;
    let mode = r.u16()?;
    check_size(w, h)?;
    if depth != 8 && depth != 16 {
        return Err(Error::Format(format!("{depth}-bit PSD files aren't supported yet.")));
    }
    if mode != 3 && mode != 1 {
        return Err(Error::Format("Only RGB and greyscale PSD files can be opened (not CMYK, Lab or indexed).".into()));
    }
    let gray = mode == 1;
    let cm = r.u32()? as usize;
    r.skip(cm)?;
    let ir = r.u32()? as usize;
    r.skip(ir)?;
    let lm_len = r.u32()? as usize;
    let mut lm = r.sub(lm_len)?;
    let mut layers: Vec<Layer> = Vec::new();
    let mut merged_alpha = false;
    if lm_len > 4 {
        let li_len = lm.u32()? as usize;
        if li_len > 0 {
            let mut li = lm.sub(li_len.min(lm.left()))?;
            let count = li.i16()?;
            merged_alpha = count < 0;
            let count = count.unsigned_abs() as usize;
            if count > 10_000 {
                return Err(bad("too many layers"));
            }
            let mut recs = Vec::with_capacity(count);
            for _ in 0..count {
                recs.push(read_record(&mut li)?);
            }
            for rec in recs {
                let mut planes: Vec<(i16, Vec<u8>)> = Vec::new();
                let (lw, lh) = (rec.rect.w.max(0) as usize, rec.rect.h.max(0) as usize);
                // a layer may hang over the canvas edge, but not absurdly (guards against RLE "bombs")
                let limit = (MAX_PIXELS).min(4 * w as u64 * h as u64 + 1_000_000);
                if (lw as u64) * (lh as u64) > limit {
                    return Err(bad("layer too big"));
                }
                for &(id, len) in &rec.channels {
                    let mut c = li.sub(len as usize)?;
                    let (cw, ch) = if id == -2 {
                        rec.mask.map(|(m, _)| (m.w.max(0) as usize, m.h.max(0) as usize)).unwrap_or((0, 0))
                    } else {
                        (lw, lh)
                    };
                    if cw == 0 || ch == 0 || len < 2 {
                        continue;
                    }
                    if let Ok(data) = read_channel(&mut c, cw, ch, depth, None, false) {
                        planes.push((id, data));
                    }
                }
                if rec.section == 3 || rec.section == 1 || rec.section == 2 {
                    continue; // group start / end markers carry no pixels
                }
                layers.push(build_layer(rec, &planes, gray));
            }
        }
    }
    let mut state = DocState::new(w as i32, h as i32, None);
    if layers.is_empty() {
        // no layer data: use the flattened image
        let n = w as usize * h as usize;
        let comp = r.u16()?;
        let mut chans: Vec<Vec<u8>> = Vec::new();
        if comp == 1 {
            let rows = h as usize * nchan;
            let mut counts = Vec::with_capacity(rows);
            for _ in 0..rows {
                counts.push(r.u16()? as usize);
            }
            for c in 0..nchan.min(5) {
                let mut plane = vec![0u8; n * if depth == 16 { 2 } else { 1 }];
                let rb = w as usize * if depth == 16 { 2 } else { 1 };
                for y in 0..h as usize {
                    unpack_bits(r.take(counts[c * h as usize + y])?, &mut plane[y * rb..(y + 1) * rb])?;
                }
                chans.push(if depth == 16 { plane.chunks_exact(2).map(|p| p[0]).collect() } else { plane });
            }
        } else {
            for _ in 0..nchan.min(5) {
                let mut sub = Reader { b: &r.b[r.p..], p: 0 };
                let plane = read_channel(&mut sub, w as usize, h as usize, depth, Some(0), false)?;
                r.p += sub.p;
                chans.push(plane);
            }
        }
        let mut px = vec![255u8; n * 4];
        for i in 0..n {
            if gray {
                let v = chans.first().map_or(0, |c| c[i]);
                px[i * 4..i * 4 + 3].fill(v);
                if merged_alpha || nchan >= 2 {
                    if let Some(a) = chans.get(1) {
                        if merged_alpha {
                            px[i * 4 + 3] = a[i];
                        }
                    }
                }
            } else {
                for c in 0..3 {
                    px[i * 4 + c] = chans.get(c).map_or(0, |p| p[i]);
                }
                if merged_alpha {
                    if let Some(a) = chans.get(3) {
                        px[i * 4 + 3] = a[i];
                    }
                }
            }
        }
        let opaque = px.chunks_exact(4).all(|p| p[3] == 255);
        let mut l = if opaque { Layer::background(0, 0, [255; 4]) } else { Layer::new("Layer 0") };
        l.raster = Raster::from_straight(&px, w as i32, h as i32, 0, 0);
        state.layers = vec![l];
    } else {
        // a bottom layer covering the canvas without its own transparency is Photoshop's Background
        let canvas = state.rect();
        if let Some(first) = layers.first_mut() {
            if first.name == "Background" && first.bounds().map_or(false, |b| b == canvas)
                && first.read_doc(canvas).chunks_exact(4).all(|p| p[3] == 255) {
                first.background = true;
                first.lock_alpha = false;
            }
        }
        state.active = layers.len() - 1;
        state.layers = layers;
    }
    Ok(state)
}

fn read_record(r: &mut Reader) -> Result<Record> {
    let top = r.i32()?;
    let left = r.i32()?;
    let bottom = r.i32()?;
    let right = r.i32()?;
    let rect = Rect::from_points(left, top, right, bottom);
    let n = r.u16()? as usize;
    if n > 56 {
        return Err(bad("channel count"));
    }
    let mut channels = Vec::with_capacity(n);
    for _ in 0..n {
        channels.push((r.i16()?, r.u32()?));
    }
    if r.take(4)? != b"8BIM" {
        return Err(bad("blend signature"));
    }
    let key = r.take(4)?;
    let blend = BlendMode::from_psd_key(key);
    let opacity = r.u8()?;
    let _clip = r.u8()?;
    let flags = r.u8()?;
    r.skip(1)?;
    let extra = r.u32()? as usize;
    let mut x = r.sub(extra)?;
    let mlen = x.u32()? as usize;
    let mut mask = None;
    {
        let mut m = x.sub(mlen)?;
        if mlen >= 18 {
            let t = m.i32()?;
            let l = m.i32()?;
            let b = m.i32()?;
            let rr = m.i32()?;
            let default = m.u8()?;
            mask = Some((Rect::from_points(l, t, rr, b), default));
        }
    }
    let br = x.u32()? as usize;
    x.skip(br)?;
    let nlen = x.u8()? as usize;
    let raw_name = x.take(nlen)?;
    let mut name: String = raw_name.iter().map(|&c| c as char).collect();
    let pad = (4 - (nlen + 1) % 4) % 4;
    x.skip(pad.min(x.left()))?;
    let mut fill = None;
    let mut section = 0;
    while x.left() >= 12 {
        let sig = x.take(4)?;
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        let key: [u8; 4] = x.take(4)?.try_into().unwrap();
        let len = x.u32()? as usize;
        let mut d = x.sub(len.min(x.left()))?;
        match &key {
            b"luni" if len >= 4 => {
                let n = d.u32()? as usize;
                let mut u = Vec::with_capacity(n.min(1024));
                for _ in 0..n.min(1024) {
                    match d.u16() {
                        Ok(v) => u.push(v),
                        Err(_) => break,
                    }
                }
                let s = String::from_utf16_lossy(&u).trim_end_matches('\0').to_string();
                if !s.is_empty() {
                    name = s;
                }
            }
            b"iOpa" if len >= 1 => fill = Some(d.u8()?),
            b"lsct" | b"lsdk" if len >= 4 => section = d.u32()?,
            _ => {}
        }
        if len % 2 == 1 && x.left() > 0 && sig == b"8BIM" {
            // some writers pad odd lengths
        }
    }
    Ok(Record { rect, channels, blend, opacity, flags, name, fill, section, mask })
}

fn build_layer(rec: Record, planes: &[(i16, Vec<u8>)], gray: bool) -> Layer {
    let mut l = Layer::new(if rec.name.is_empty() { "Layer".to_string() } else { rec.name.chars().take(100).collect() });
    l.blend = rec.blend;
    l.opacity = rec.opacity as f32 / 255.0;
    l.fill = rec.fill.map_or(1.0, |f| f as f32 / 255.0);
    l.visible = rec.flags & 2 == 0;
    l.lock_alpha = rec.flags & 1 != 0;
    let r = rec.rect;
    if r.is_empty() {
        return l;
    }
    let n = (r.w * r.h) as usize;
    let get = |id: i16| planes.iter().find(|(i, _)| *i == id).map(|(_, d)| d);
    let mut px = vec![0u8; n * 4];
    let alpha = get(-1);
    for i in 0..n {
        if gray {
            let v = get(0).map_or(0, |p| p[i]);
            px[i * 4..i * 4 + 3].fill(v);
        } else {
            for c in 0..3 {
                px[i * 4 + c] = get(c as i16).map_or(0, |p| p[i]);
            }
        }
        px[i * 4 + 3] = alpha.map_or(255, |a| a[i]);
    }
    if let (Some((mr, default)), Some(m)) = (rec.mask, get(-2)) {
        for i in 0..n {
            let (x, y) = (r.x + i as i32 % r.w, r.y + i as i32 / r.w);
            let mv = if mr.contains(x, y) { m[((y - mr.y) * mr.w + (x - mr.x)) as usize] } else { default };
            px[i * 4 + 3] = (px[i * 4 + 3] as u32 * mv as u32 / 255) as u8;
        }
    }
    l.raster = Raster::from_straight(&px, r.w, r.h, r.x, r.y);
    l
}

// ============================================================================ writing
fn pack_bits(row: &[u8], out: &mut Vec<u8>) {
    let n = row.len();
    let mut i = 0;
    while i < n {
        // run of the same byte?
        let mut run = 1;
        while i + run < n && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((1i32 - run as i32) as i8 as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        // literal run until the next 3-byte repeat
        let start = i;
        let mut len = 0;
        while i < n && len < 128 {
            if i + 2 < n && row[i] == row[i + 1] && row[i] == row[i + 2] {
                break;
            }
            i += 1;
            len += 1;
        }
        out.push((len - 1) as u8);
        out.extend_from_slice(&row[start..start + len]);
    }
}

/// One channel, RLE compressed, with its compression tag.
fn channel_rle(plane: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut counts = Vec::with_capacity(h * 2);
    let mut data = Vec::new();
    for y in 0..h {
        let before = data.len();
        pack_bits(&plane[y * w..(y + 1) * w], &mut data);
        counts.extend_from_slice(&((data.len() - before) as u16).to_be_bytes());
    }
    let mut out = Vec::with_capacity(2 + counts.len() + data.len());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&counts);
    out.extend_from_slice(&data);
    out
}

fn pascal(name: &str) -> Vec<u8> {
    let bytes: Vec<u8> = name.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).take(255).collect();
    let mut v = vec![bytes.len() as u8];
    v.extend_from_slice(&bytes);
    while v.len() % 4 != 0 {
        v.push(0);
    }
    v
}

pub fn write(state: &DocState) -> Vec<u8> {
    let (w, h) = (state.w as usize, state.h as usize);
    let flat = flatten(state);
    let has_alpha = flat.chunks_exact(4).any(|p| p[3] != 255);
    let mut out = Vec::new();
    out.extend_from_slice(b"8BPS");
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&(if has_alpha { 4u16 } else { 3 }).to_be_bytes());
    out.extend_from_slice(&(h as u32).to_be_bytes());
    out.extend_from_slice(&(w as u32).to_be_bytes());
    out.extend_from_slice(&8u16.to_be_bytes());
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // colour mode data
    out.extend_from_slice(&0u32.to_be_bytes()); // image resources

    // ---- layer records + channel data
    let mut records = Vec::new();
    let mut chan_data = Vec::new();
    for l in &state.layers {
        let b = l.bounds().unwrap_or_default();
        let px = if b.is_empty() { Vec::new() } else { l.read_doc(b) };
        let (lw, lh) = (b.w.max(0) as usize, b.h.max(0) as usize);
        let mut ids: Vec<i16> = vec![-1, 0, 1, 2];
        if l.background {
            ids = vec![0, 1, 2];
        }
        let mut lens = Vec::new();
        for &id in &ids {
            let data = if lw == 0 || lh == 0 {
                0u16.to_be_bytes().to_vec()
            } else {
                let ci = if id < 0 { 3 } else { id as usize };
                let plane: Vec<u8> = px.chunks_exact(4).map(|p| p[ci]).collect();
                channel_rle(&plane, lw, lh)
            };
            lens.push((id, data.len() as u32));
            chan_data.extend_from_slice(&data);
        }
        let (t, le, bo, ri) = if b.is_empty() { (0, 0, 0, 0) } else { (b.y, b.x, b.bottom(), b.right()) };
        for v in [t, le, bo, ri] {
            records.extend_from_slice(&v.to_be_bytes());
        }
        records.extend_from_slice(&(ids.len() as u16).to_be_bytes());
        for (id, len) in lens {
            records.extend_from_slice(&id.to_be_bytes());
            records.extend_from_slice(&len.to_be_bytes());
        }
        records.extend_from_slice(b"8BIM");
        records.extend_from_slice(l.blend.psd_key());
        records.push((l.opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
        records.push(0);
        let mut flags = 0u8;
        if l.lock_alpha {
            flags |= 1;
        }
        if !l.visible {
            flags |= 2;
        }
        flags |= 8; // bit 4 below is meaningful
        records.push(flags);
        records.push(0);
        let mut extra = Vec::new();
        extra.extend_from_slice(&0u32.to_be_bytes()); // mask
        extra.extend_from_slice(&0u32.to_be_bytes()); // blending ranges
        extra.extend_from_slice(&pascal(&l.name));
        // unicode name
        let u: Vec<u16> = l.name.encode_utf16().collect();
        let mut luni = Vec::new();
        luni.extend_from_slice(&(u.len() as u32).to_be_bytes());
        for c in &u {
            luni.extend_from_slice(&c.to_be_bytes());
        }
        if luni.len() % 2 == 1 {
            luni.push(0);
        }
        extra.extend_from_slice(b"8BIMluni");
        extra.extend_from_slice(&(luni.len() as u32).to_be_bytes());
        extra.extend_from_slice(&luni);
        extra.extend_from_slice(b"8BIMiOpa");
        extra.extend_from_slice(&4u32.to_be_bytes());
        extra.extend_from_slice(&[(l.fill.clamp(0.0, 1.0) * 255.0).round() as u8, 0, 0, 0]);
        records.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        records.extend_from_slice(&extra);
    }
    let mut layer_info = Vec::new();
    let count = state.layers.len() as i16;
    layer_info.extend_from_slice(&(if has_alpha { -count } else { count }).to_be_bytes());
    layer_info.extend_from_slice(&records);
    layer_info.extend_from_slice(&chan_data);
    if layer_info.len() % 2 == 1 {
        layer_info.push(0);
    }
    let mut lm = Vec::new();
    lm.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
    lm.extend_from_slice(&layer_info);
    lm.extend_from_slice(&0u32.to_be_bytes()); // global mask
    out.extend_from_slice(&(lm.len() as u32).to_be_bytes());
    out.extend_from_slice(&lm);

    // ---- flattened image (RLE, planar), for programs that don't read layers
    let nch = if has_alpha { 4 } else { 3 };
    let mut counts = Vec::new();
    let mut data = Vec::new();
    for c in 0..nch {
        let plane: Vec<u8> = flat.chunks_exact(4).map(|p| p[c]).collect();
        for y in 0..h {
            let before = data.len();
            pack_bits(&plane[y * w..(y + 1) * w], &mut data);
            counts.extend_from_slice(&((data.len() - before) as u16).to_be_bytes());
        }
    }
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&counts);
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packbits_round_trip() {
        let rows: Vec<Vec<u8>> = vec![
            vec![1, 1, 1, 1, 2, 3, 4, 4, 4, 5],
            (0..300).map(|i| (i % 7) as u8).collect(),
            vec![9; 500],
            vec![],
            vec![7],
        ];
        for row in rows {
            let mut enc = Vec::new();
            pack_bits(&row, &mut enc);
            let mut dec = vec![0u8; row.len()];
            unpack_bits(&enc, &mut dec).unwrap();
            assert_eq!(dec, row);
        }
    }

    #[test]
    fn layers_survive_a_round_trip() {
        let mut s = DocState::new(50, 40, Some([255, 255, 255, 255]));
        let mut l = Layer::new("Ünïcode layer");
        l.raster.fill(Rect::new(5, 6, 20, 10), [10, 20, 200, 180]);
        l.blend = BlendMode::Screen;
        l.opacity = 0.5;
        l.fill = 0.75;
        l.x = -3;
        s.layers.push(l);
        let mut hidden = Layer::new("hidden");
        hidden.visible = false;
        hidden.raster.fill(Rect::new(0, 0, 5, 5), [0, 0, 0, 255]);
        s.layers.push(hidden);
        s.layers.push(Layer::new("empty"));
        let bytes = write(&s);
        let back = read(&bytes).unwrap();
        assert_eq!(back.layers.len(), 4);
        assert!(back.layers[0].background);
        let l = &back.layers[1];
        assert_eq!(l.name, "Ünïcode layer");
        assert_eq!(l.blend, BlendMode::Screen);
        assert!((l.opacity - 0.5).abs() < 0.01 && (l.fill - 0.75).abs() < 0.01);
        assert_eq!(l.bounds(), Some(Rect::new(2, 6, 20, 10)));
        assert_eq!(l.pixel(10, 10), [10, 20, 200, 180]);
        assert!(!back.layers[2].visible);
        assert_eq!(flatten(&back), flatten(&s));
    }

    #[test]
    fn damaged_files_are_errors_not_crashes() {
        let mut s = DocState::new(30, 30, Some([1, 2, 3, 255]));
        let mut l = Layer::new("x");
        l.raster.fill(Rect::new(0, 0, 30, 30), [5, 5, 5, 255]);
        s.layers.push(l);
        let good = write(&s);
        for cut in [10, 30, 60, good.len() / 2, good.len() - 5] {
            let _ = read(&good[..cut]); // must not panic
        }
        let mut evil = good.clone();
        for i in (26..evil.len()).step_by(37) {
            evil[i] ^= 0xFF;
        }
        let _ = read(&evil);
    }
}
