//! Colour helpers. Layers keep premultiplied RGBA8; the outside world (files, plugins, colour pickers) uses
//! straight (non-premultiplied) RGBA8.

/// x / 255, rounded, for x in 0..=65025.
#[inline(always)]
pub fn div255(x: u32) -> u32 {
    (x + 128 + ((x + 128) >> 8)) >> 8
}

#[inline(always)]
pub fn premultiply(c: [u8; 4]) -> [u8; 4] {
    let a = c[3] as u32;
    if a == 255 {
        return c;
    }
    [div255(c[0] as u32 * a) as u8, div255(c[1] as u32 * a) as u8, div255(c[2] as u32 * a) as u8, c[3]]
}

#[inline(always)]
pub fn unpremultiply(c: [u8; 4]) -> [u8; 4] {
    let a = c[3] as u32;
    match a {
        0 => [0, 0, 0, 0],
        255 => c,
        _ => {
            let f = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255) as u8;
            [f(c[0]), f(c[1]), f(c[2]), c[3]]
        }
    }
}

pub fn premultiply_buf(buf: &mut [u8]) {
    for p in buf.chunks_exact_mut(4) {
        let c = premultiply([p[0], p[1], p[2], p[3]]);
        p.copy_from_slice(&c);
    }
}

pub fn unpremultiply_buf(buf: &mut [u8]) {
    for p in buf.chunks_exact_mut(4) {
        let c = unpremultiply([p[0], p[1], p[2], p[3]]);
        p.copy_from_slice(&c);
    }
}

/// "#rrggbb" / "rrggbb" / "#rrggbbaa" -> RGBA.
pub fn parse_hex(s: &str) -> Option<[u8; 4]> {
    let s = s.trim().trim_start_matches('#');
    if !(s.len() == 6 || s.len() == 8) || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([v(0)?, v(2)?, v(4)?, if s.len() == 8 { v(6)? } else { 255 }])
}

pub fn to_hex(c: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Mix a toward b by t (0 = a, 1 = b).
pub fn mix(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2]), m(a[3], b[3])]
}

/// WCAG relative luminance 0..1.
pub fn luminance(c: [u8; 4]) -> f32 {
    let ch = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

pub fn contrast(a: [u8; 4], b: [u8; 4]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// RGB 0..255 <-> HSV (h 0..360, s and v 0..1).
pub fn rgb_to_hsv(c: [u8; 4]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32, a: u8) -> [u8; 4] {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let f = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [f(r), f(g), f(b), a]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_round_trip() {
        for a in [0u8, 1, 37, 128, 254, 255] {
            for v in [0u8, 1, 100, 200, 255] {
                let p = premultiply([v, v, v, a]);
                assert!(p[0] <= a);
                let u = unpremultiply(p);
                if a >= 128 {
                    assert!((u[0] as i32 - v as i32).abs() <= 1, "a={a} v={v} got {u:?}");
                }
            }
        }
        assert_eq!(div255(255 * 255), 255);
        assert_eq!(div255(0), 0);
    }

    #[test]
    fn hex_and_hsv() {
        assert_eq!(parse_hex("#2680EB"), Some([0x26, 0x80, 0xeb, 255]));
        assert_eq!(parse_hex("nope"), None);
        assert_eq!(to_hex([1, 2, 3, 255]), "#010203");
        for c in [[255u8, 0, 0, 255], [12, 200, 90, 255], [0, 0, 0, 255], [255, 255, 255, 255]] {
            let (h, s, v) = rgb_to_hsv(c);
            let back = hsv_to_rgb(h, s, v, 255);
            for i in 0..3 {
                assert!((back[i] as i32 - c[i] as i32).abs() <= 1);
            }
        }
    }
}
