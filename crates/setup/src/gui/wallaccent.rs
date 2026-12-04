//! An accent colour from a wallpaper: the most common vivid hue, made light enough to read on
//! the dark backgrounds. Plain std, so it's easy to test.

/// (hue 0..360, saturation, value) of an RGB pixel.
fn hsv([r, g, b]: [u8; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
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

/// HSL (h in degrees, s and l 0..1) to RGB.
fn hsl(h: f64, s: f64, l: f64) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let f = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [f(r), f(g), f(b)]
}

const BINS: usize = 36;

/// The accent for these pixels, or None when there's no clear colour (grey, black, white).
pub fn pick(pixels: impl Iterator<Item = [u8; 3]>) -> Option<[u8; 3]> {
    let mut weight = [0.0f64; BINS];
    let mut sat = [0.0f64; BINS];
    let (mut hx, mut hy) = ([0.0f64; BINS], [0.0f64; BINS]);
    let mut n = 0usize;
    for p in pixels {
        n += 1;
        let (h, s, v) = hsv(p);
        if s < 0.22 || v < 0.18 {
            continue;
        }
        let w = s * v;
        let b = ((h / 360.0 * BINS as f64) as usize).min(BINS - 1);
        weight[b] += w;
        sat[b] += s * w;
        hx[b] += h.to_radians().cos() * w;
        hy[b] += h.to_radians().sin() * w;
    }
    if n == 0 {
        return None;
    }
    // neighbouring hues count half, so a spread-out colour still wins
    let score = |i: usize| weight[(i + BINS - 1) % BINS] * 0.5 + weight[i] + weight[(i + 1) % BINS] * 0.5;
    let best = (0..BINS).max_by(|&a, &b| score(a).total_cmp(&score(b)))?;
    // too little colour overall: a grey wallpaper
    if score(best) / n as f64 * 2.0 < 0.04 {
        return None;
    }
    let near = [(best + BINS - 1) % BINS, best, (best + 1) % BINS];
    let (x, y): (f64, f64) = near.iter().fold((0.0, 0.0), |(x, y), &i| (x + hx[i], y + hy[i]));
    let w: f64 = near.iter().map(|&i| weight[i]).sum();
    let s = near.iter().map(|&i| sat[i]).sum::<f64>() / w;
    let h = y.atan2(x).to_degrees().rem_euclid(360.0);
    Some(hsl(h, s.clamp(0.45, 0.85), 0.72))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hue_of(c: [u8; 3]) -> f64 {
        hsv(c).0
    }

    #[test]
    fn solid_colours() {
        let red = pick(std::iter::repeat_n([200, 30, 40], 100)).unwrap();
        assert!(hue_of(red) < 10.0 || hue_of(red) > 350.0, "{red:?}");
        let blue = pick(std::iter::repeat_n([30, 60, 220], 100)).unwrap();
        assert!((hue_of(blue) - 228.0).abs() < 8.0, "{blue:?}");
    }

    #[test]
    fn grey_has_none() {
        assert_eq!(pick(std::iter::repeat_n([120, 120, 125], 100)), None);
        assert_eq!(pick((0..=255u8).map(|v| [v, v, v])), None);
        assert_eq!(pick(std::iter::empty()), None);
    }

    #[test]
    fn colour_wins_over_grey() {
        // mostly dark grey with a teal area
        let px = (0..1000).map(|i| if i % 5 == 0 { [40, 190, 180] } else { [35, 35, 38] });
        let c = pick(px).unwrap();
        assert!((hue_of(c) - 176.0).abs() < 10.0, "{c:?}");
    }

    #[test]
    fn readable() {
        // a very dark colour comes out light
        let c = pick(std::iter::repeat_n([90, 0, 60], 50)).unwrap();
        let (_, _, v) = hsv(c);
        assert!(v > 0.75, "{c:?}");
    }
}
