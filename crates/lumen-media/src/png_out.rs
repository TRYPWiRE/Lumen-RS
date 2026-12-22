//! Small PNGs: a 2-256 colour palette with per-colour transparency (like pngquant), for the Image Optimiser.

use color_quant::NeuQuant;

/// Palette PNG of `img` with up to `colors` colours (alpha included in the palette).
pub fn indexed(img: &image::RgbaImage, colors: usize, dither: bool) -> Result<Vec<u8>, String> {
    let colors = colors.clamp(2, 256);
    let n = img.len() / 4;
    let step = (n / 250_000).max(1);
    let sample: Vec<u8> = img.as_raw().chunks_exact(4).step_by(step).flat_map(|p| {
        // fully clear pixels all become one colour so they don't waste palette entries
        if p[3] == 0 { [0, 0, 0, 0] } else { [p[0], p[1], p[2], p[3]] }
    }).collect();
    // a fully clear entry is always kept when any pixel is fully clear (sampling could miss a few)
    let clear = img.pixels().any(|p| p[3] == 0);
    let learn = if clear { colors - 1 } else { colors };
    let nq = NeuQuant::new(10, learn.max(4), &sample);
    let map = nq.color_map_rgba();
    let mut pal: Vec<[u8; 4]> = map.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).take(learn).collect();
    if clear {
        pal.retain(|p| p[3] != 0);
        pal.truncate(colors - 1);
        pal.push([0, 0, 0, 0]);
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px = img.as_raw();
    let mut idx = vec![0u8; w * h];
    let mut cache = std::collections::HashMap::<u32, u8>::new();
    let mut nearest = |c: [i32; 4]| -> u8 {
        let c = c.map(|v| v.clamp(0, 255));
        let key = ((c[0] as u32 >> 2) << 18) | ((c[1] as u32 >> 2) << 12) | ((c[2] as u32 >> 2) << 6) | (c[3] as u32 >> 2);
        *cache.entry(key).or_insert_with(|| {
            let mut best = (i64::MAX, 0u8);
            for (i, p) in pal.iter().enumerate() {
                let d: i64 = (0..4).map(|k| (p[k] as i64 - c[k] as i64).pow(2) * if k == 3 { 3 } else { 1 }).sum();
                if d < best.0 {
                    best = (d, i as u8);
                }
            }
            best.1
        })
    };
    let mut err = vec![[0f32; 4]; (w + 2) * 2];
    for y in 0..h {
        if dither {
            let (cur, next) = err.split_at_mut(w + 2);
            cur.copy_from_slice(next);
            next.iter_mut().for_each(|e| *e = [0.0; 4]);
        }
        for x in 0..w {
            let i = (y * w + x) * 4;
            let mut c = [px[i] as f32, px[i + 1] as f32, px[i + 2] as f32, px[i + 3] as f32];
            if px[i + 3] == 0 {
                c = [0.0; 4];
            } else if dither {
                for k in 0..3 {
                    c[k] += err[x + 1][k];
                }
            }
            let k = if px[i + 3] == 0 && clear { (pal.len() - 1) as u8 } else { nearest(c.map(|v| v.round() as i32)) };
            idx[y * w + x] = k;
            if dither && px[i + 3] > 0 {
                let p = pal[k as usize];
                let e = [0, 1, 2].map(|j| (c[j] - p[j] as f32).clamp(-48.0, 48.0));
                let (cur, next) = err.split_at_mut(w + 2);
                for j in 0..3 {
                    cur[x + 2][j] += e[j] * 7.0 / 16.0;
                    next[x][j] += e[j] * 3.0 / 16.0;
                    next[x + 1][j] += e[j] * 5.0 / 16.0;
                    next[x + 2][j] += e[j] / 16.0;
                }
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, h as u32);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Best);
        enc.set_palette(pal.iter().flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<u8>>());
        let trns: Vec<u8> = pal.iter().map(|p| p[3]).collect();
        if trns.iter().any(|a| *a < 255) {
            enc.set_trns(trns);
        }
        let mut wr = enc.write_header().map_err(|e| e.to_string())?;
        wr.write_image_data(&idx).map_err(|e| e.to_string())?;
    }
    Ok(out)
}
