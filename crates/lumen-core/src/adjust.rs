//! Built-in adjustments (Image ▸ Adjustments). More come as plugins. All work on straight RGBA in place.

pub fn invert(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        p[0] = 255 - p[0];
        p[1] = 255 - p[1];
        p[2] = 255 - p[2];
    }
}

pub fn desaturate(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let l = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).round() as u8;
        p[0] = l;
        p[1] = l;
        p[2] = l;
    }
}

/// brightness and contrast -100..=100 (Photoshop-style, not "legacy").
pub fn brightness_contrast(px: &mut [u8], brightness: f32, contrast: f32) {
    let b = brightness.clamp(-100.0, 100.0) / 100.0;
    let c = contrast.clamp(-100.0, 100.0) / 100.0;
    let k = if c >= 0.0 { 1.0 / (1.0 - c * 0.99) } else { 1.0 + c };
    let lut: Vec<u8> = (0..256)
        .map(|v| {
            let mut x = v as f32 / 255.0;
            // brightness bends the curve (keeps black and white), contrast stretches around the middle
            x = if b >= 0.0 { x.powf(1.0 - b * 0.7) } else { x.powf(1.0 + (-b) * 1.5) };
            x = (x - 0.5) * k + 0.5;
            (x.clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect();
    for p in px.chunks_exact_mut(4) {
        p[0] = lut[p[0] as usize];
        p[1] = lut[p[1] as usize];
        p[2] = lut[p[2] as usize];
    }
}

/// hue -180..=180 degrees, saturation and lightness -100..=100.
pub fn hue_saturation(px: &mut [u8], hue: f32, saturation: f32, lightness: f32) {
    let s = saturation.clamp(-100.0, 100.0) / 100.0;
    let l = lightness.clamp(-100.0, 100.0) / 100.0;
    for p in px.chunks_exact_mut(4) {
        let (h, mut sv, v) = crate::color::rgb_to_hsv([p[0], p[1], p[2], 255]);
        sv = if s >= 0.0 { sv + (1.0 - sv) * s * sv.max(0.25) } else { sv * (1.0 + s) };
        let mut c = crate::color::hsv_to_rgb(h + hue, sv.clamp(0.0, 1.0), v, 255);
        if l != 0.0 {
            let target = if l > 0.0 { 255.0 } else { 0.0 };
            for ch in c.iter_mut().take(3) {
                *ch = (*ch as f32 + (target - *ch as f32) * l.abs()).round() as u8;
            }
        }
        p[0] = c[0];
        p[1] = c[1];
        p[2] = c[2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_adjustments() {
        let mut px = vec![10u8, 20, 30, 255];
        invert(&mut px);
        assert_eq!(px, vec![245, 235, 225, 255]);
        desaturate(&mut px);
        assert_eq!(px[0], px[1]);
        let mut g = vec![128u8, 128, 128, 255, 0, 0, 0, 255, 255, 255, 255, 255];
        brightness_contrast(&mut g, 0.0, 50.0);
        assert_eq!(&g[4..8], &[0, 0, 0, 255]);
        assert_eq!(&g[8..12], &[255, 255, 255, 255]);
        let mut red = vec![255u8, 0, 0, 255];
        hue_saturation(&mut red, 120.0, 0.0, 0.0);
        assert_eq!(red, vec![0, 255, 0, 255]);
    }
}
