//! The tones for each step of the volume and the brightness, made here: gears (a few ringing
//! metal modes and a burst of noise per hit) and a click (only noise). `at` (0–2, where on the
//! slider) raises the pitch a little, so going up sounds like going up.

use std::f64::consts::TAU;

pub const RATE: u32 = 48_000;

/// The tones Settings offers: (config value, name).
pub const ALL: [(&str, &str); 4] = [("ratchet", "Ratchet"), ("dial", "Dial"), ("watch", "Watch"), ("click", "Click")];

/// The volume at which a tone plays at full scale. Louder volumes turn it down to match, so
/// it's always as loud as here; under it, it can only follow the volume down.
const LEVEL: f64 = 63.0;
/// How hard the tone is pressed against its peak. A plain click is one thin spike that laptop
/// speakers all but swallow; pressed, it's ~7 dB louder at the same peak.
const DENSE: f64 = 3.0;
/// The same for the click, which has to stay dry.
const DENSE_CLICK: f64 = 1.2;

/// One step of the tone `name` ("ratchet" when it isn't one of `ALL`).
pub fn tick(name: &str, at: f64) -> Vec<f32> {
    let p = 0.94 + 0.12 * at.clamp(0.0, 2.0);
    let v = match name {
        // a heavy knob: soft, low, round
        "dial" => hit(46.0, &[(190.0 * p, 0.9, 11.0), (620.0 * p, 0.7, 7.5), (1480.0 * p, 0.45, 4.0), (2900.0 * p, 0.15, 2.0)], (0.25, 1.0)),
        // small gears in a case: a tiny double tick with some body
        "watch" => {
            let tick = hit(30.0, &[(3300.0 * p, 0.6, 2.6), (4950.0 * p, 0.4, 1.8), (980.0 * p, 0.55, 9.0)], (0.5, 0.7));
            let body = hit(40.0, &[(760.0 * p, 0.5, 12.0)], (0.0, 1.0));
            let v = add(tick.clone(), &tick, 11.0, 0.5);
            add(v, &body, 11.0, 0.4)
        }
        // a mouse wheel's notch: bright, and gone in 5 ms. Each level has its own noise, so no two
        // steps in a row are alike
        "click" => {
            let mut seed = (0x2545_f491 ^ ((at * 1000.0) as u32).wrapping_mul(0x9e37_79b9)) | 1;
            let p = 0.98 + 0.04 * at.clamp(0.0, 2.0) + 0.03 * white(&mut seed);
            let bands = [(9300.0, 11.0, 1.0, 1.0), (7050.0, 11.0, 1.1, 0.55), (3000.0, 9.0, 2.0, 0.36), (1400.0, 2.0, 2.5, 0.16)];
            bands.iter().fold(vec![], |v, (hz, q, decay, amp)| add(v, &knock(&mut seed, hz * p, *q, *decay), 0.0, *amp))
        }
        // a steel tooth, then the catch dropping in behind it
        _ => {
            let tooth = hit(34.0, &[(2350.0 * p, 0.9, 5.0), (3720.0 * p, 0.6, 3.6), (5900.0 * p, 0.35, 2.2), (310.0 * p, 0.35, 7.0)], (0.8, 1.2));
            let pawl = hit(26.0, &[(1850.0 * p, 0.8, 4.5), (3100.0 * p, 0.4, 3.0)], (0.5, 1.0));
            add(tooth, &pawl, 8.0, 0.55)
        }
    };
    let top = v.iter().fold(1e-9, |m: f64, x| m.max(x.abs()));
    let dense = if name == "click" { DENSE_CLICK } else { DENSE };
    v.iter().map(|x| (0.95 * (dense * x / top).tanh() / dense.tanh()) as f32).collect()
}

/// How much to turn a tone down (0–1) so it's equally loud at any volume `pct`. (Volumes are
/// cubic: 50 % is an eighth of the signal.)
pub fn gain(pct: f64) -> f64 {
    gain_to(LEVEL, pct)
}

/// The same for a sound that should be as loud as the volume `level` makes it. (It's never
/// turned up: under `level` it follows the volume down.)
pub fn gain_to(level: f64, pct: f64) -> f64 {
    (level / pct.max(1.0)).powi(3).min(1.0)
}

/// `ms` of decaying `modes` (Hz, strength, decay in ms) with a burst of noise (strength, decay).
fn hit(ms: f64, modes: &[(f64, f64, f64)], (noise, fade): (f64, f64)) -> Vec<f64> {
    let n = (RATE as f64 * ms / 1000.0) as usize;
    let mut seed = 0x2545_f491_u32;
    let mut low = 0.0;
    (0..n)
        .map(|i| {
            let t = i as f64 / RATE as f64 * 1000.0; // ms
            let ring: f64 = modes.iter().map(|(hz, amp, decay)| amp * (-t / decay).exp() * (TAU * hz * t / 1000.0).sin()).sum();
            let white = white(&mut seed);
            low += 0.55 * (white - low);
            let end = ((n - i) as f64 / (0.004 * RATE as f64)).min(1.0);
            (ring + noise * (-t / fade).exp() * (white - low)) * (1.0 - (-t / 0.3).exp()) * end
        })
        .collect()
}

/// 14 ms of noise in a band around `hz` (narrower with a higher `q`), decaying in `decay` ms.
fn knock(seed: &mut u32, hz: f64, q: f64, decay: f64) -> Vec<f64> {
    let n = (RATE as f64 * 0.014) as usize;
    let w = TAU * hz / RATE as f64;
    let width = w.sin() / (2.0 * q);
    let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
    let v: Vec<f64> = (0..n)
        .map(|i| {
            let t = i as f64 / RATE as f64 * 1000.0; // ms
            let x = white(seed) * (-t / decay).exp() * (1.0 - (-t / 0.35).exp());
            // a band-pass biquad
            let y = (width * (x - x2) + 2.0 * w.cos() * y1 - (1.0 - width) * y2) / (1.0 + width);
            (x2, x1, y2, y1) = (x1, x, y1, y);
            let end = ((n - i) as f64 / (0.003 * RATE as f64)).min(1.0);
            y * (0.5 - 0.5 * (TAU / 2.0 * end).cos())
        })
        .collect();
    let top = v.iter().fold(1e-9, |m: f64, x| m.max(x.abs()));
    v.iter().map(|x| x / top).collect()
}

/// White noise from -1 to 1 (xorshift: the same from the same seed).
fn white(seed: &mut u32) -> f64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed as f64 / u32::MAX as f64 * 2.0 - 1.0
}

/// `b` on top of `a`, from `ms` on.
fn add(mut a: Vec<f64>, b: &[f64], ms: f64, amp: f64) -> Vec<f64> {
    let from = (RATE as f64 * ms / 1000.0) as usize;
    a.resize(a.len().max(from + b.len()), 0.0);
    b.iter().enumerate().for_each(|(i, x)| a[from + i] += x * amp);
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_loud_at_any_volume() {
        // what comes out of the speaker: the tone's gain times the volume's own (cubic)
        let out = |pct: f64| gain(pct) * (pct / 100.0).powi(3);
        for pct in [LEVEL, 70.0, 75.0, 100.0, 105.0, 200.0] {
            assert!((out(pct) / out(LEVEL) - 1.0).abs() < 1e-9, "{pct} %");
        }
        // below, it's as loud as it can be, and never made louder than full scale
        assert_eq!(gain(20.0), 1.0);
        assert_eq!(gain(0.0), 1.0);
        assert!(out(20.0) < out(LEVEL));
    }

    #[test]
    fn notifications_have_their_own_level() {
        let out = |level: f64, pct: f64| gain_to(level, pct) * (pct / 100.0).powi(3);
        for pct in [200.0, 100.0, 60.0] {
            assert!((out(60.0, pct) / 0.6f64.powi(3) - 1.0).abs() < 1e-9, "60 % with the volume at {pct} %");
        }
        // never louder than the volume you have, and 0 is silent
        assert_eq!(gain_to(60.0, 30.0), 1.0);
        assert_eq!(gain_to(100.0, 100.0), 1.0);
        assert_eq!(gain_to(0.0, 200.0), 0.0);
    }

    #[test]
    fn short_and_clean() {
        for (name, _) in ALL {
            for at in [0.0, 0.5, 1.0, 2.0] {
                let v = tick(name, at);
                assert!(v.len() < RATE as usize / 15, "{name} is short");
                let top = v.iter().fold(0f32, |m, x| m.max(x.abs()));
                assert!((top - 0.95).abs() < 0.001, "{name} peaks at {top}");
                assert!(v[0].abs() < 0.1 && v[v.len() - 1].abs() < 0.05, "{name} starts and ends quietly");
            }
        }
        assert_ne!(tick("ratchet", 0.5), tick("dial", 0.5));
        assert_ne!(tick("ratchet", 0.5), tick("click", 0.5));
        assert_eq!(tick("", 0.5), tick("ratchet", 0.5));
    }
}
