//! Screen colour through the X gamma ramps (RandR): night light, dimming, power saver.
//! No daemon and no extra program: the ramps stay set on the X server until changed.
//!
//! State files in ~/.cache/dusk:
//!   night   "on 0" / "off 1" — a manual switch from quick settings, with the schedule
//!           state at the time it was made. It's dropped when the schedule flips next, so
//!           "off" at 21:00 lasts until morning and the schedule takes over again.
//!   saver   "on" (switched by you), "auto" (switched by low battery), "off" (you turned
//!           the automatic one off; cleared when the charger goes in).

use crate::config::NightConfig;
use crate::sys;
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;

/// RGB multipliers for a colour temperature (Tanner Helland's fit of the blackbody curve).
pub fn temp_rgb(kelvin: u32) -> (f64, f64, f64) {
    let t = (kelvin.clamp(1000, 6500) as f64) / 100.0;
    let r = if t <= 66.0 { 255.0 } else { 329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2) };
    let g = if t <= 66.0 { 99.470_802_586_1 * t.ln() - 161.119_568_166_1 } else { 288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2) };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    let n = |v: f64| (v / 255.0).clamp(0.0, 1.0);
    (n(r), n(g), n(b))
}

/// Set every CRTC's gamma ramp to `kelvin` (6500 = neutral) at `level` brightness (0–1).
pub fn set(kelvin: u32, level: f64) -> Result<(), Box<dyn std::error::Error>> {
    let (conn, n) = x11rb::connect(None)?;
    let root = conn.setup().roots[n].root;
    let (mr, mg, mb) = if kelvin >= 6500 { (1.0, 1.0, 1.0) } else { temp_rgb(kelvin) };
    let level = level.clamp(0.05, 1.0);
    let res = conn.randr_get_screen_resources_current(root)?.reply()?;
    for crtc in res.crtcs {
        let size = conn.randr_get_crtc_gamma_size(crtc)?.reply()?.size as usize;
        if size < 2 {
            continue;
        }
        let ramp = |m: f64| -> Vec<u16> { (0..size).map(|i| ((i as f64 / (size - 1) as f64) * m * level * 65535.0).round() as u16).collect() };
        conn.randr_set_crtc_gamma(crtc, &ramp(mr), &ramp(mg), &ramp(mb))?;
    }
    conn.flush()?;
    Ok(())
}

fn minutes(hhmm: &str) -> Option<u32> {
    let (h, m) = hhmm.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Is `now` (minutes since midnight) inside from..to? Handles windows across midnight.
pub fn in_window(now: u32, from: &str, to: &str) -> bool {
    let (Some(f), Some(t)) = (minutes(from), minutes(to)) else { return false };
    if f == t {
        false
    } else if f < t {
        now >= f && now < t
    } else {
        now >= f || now < t
    }
}

fn now_minutes() -> u32 {
    use chrono::Timelike;
    let n = chrono::Local::now();
    n.hour() * 60 + n.minute()
}

fn schedule_on(c: &NightConfig) -> bool {
    c.schedule && in_window(now_minutes(), &c.from, &c.to)
}

fn night_file() -> std::path::PathBuf {
    sys::cache_dir().join("night")
}

/// Should the night light be on right now (schedule + your manual switch)?
pub fn night_wanted(c: &NightConfig) -> bool {
    let sched = schedule_on(c);
    let manual = std::fs::read_to_string(night_file()).ok().and_then(|s| {
        let mut it = s.split_whitespace();
        let on = it.next()? == "on";
        let at = it.next()? == "1";
        Some((on, at))
    });
    match manual {
        Some((on, at)) if at == sched => on,
        _ => sched,
    }
}

/// Switch the night light by hand (quick settings) and apply it now.
pub fn set_night(c: &NightConfig, on: bool) {
    let _ = std::fs::create_dir_all(sys::cache_dir());
    let _ = std::fs::write(night_file(), format!("{} {}", if on { "on" } else { "off" }, schedule_on(c) as u8));
    let _ = set(if on { c.temperature } else { 6500 }, 1.0);
}

/// The temperature the screen should have right now.
pub fn current_temp(c: &NightConfig) -> u32 {
    if night_wanted(c) {
        c.temperature
    } else {
        6500
    }
}

// ---------------------------------------------------------------- power saver

pub fn saver_file() -> std::path::PathBuf {
    sys::cache_dir().join("saver")
}

/// "on", "auto", "off" or "" (never touched).
pub fn saver_state() -> String {
    std::fs::read_to_string(saver_file()).map(|s| s.trim().to_string()).unwrap_or_default()
}

pub fn saver_on() -> bool {
    matches!(saver_state().as_str(), "on" | "auto")
}

pub fn set_saver(state: &str) {
    let _ = std::fs::create_dir_all(sys::cache_dir());
    if state.is_empty() {
        let _ = std::fs::remove_file(saver_file());
    } else {
        let _ = std::fs::write(saver_file(), state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows() {
        assert!(in_window(21 * 60, "20:00", "07:00"));
        assert!(in_window(3 * 60, "20:00", "07:00"));
        assert!(!in_window(12 * 60, "20:00", "07:00"));
        assert!(in_window(9 * 60, "08:00", "17:30"));
        assert!(!in_window(18 * 60, "08:00", "17:30"));
        assert!(!in_window(0, "bad", "07:00"));
    }

    #[test]
    fn warm_is_red_heavy() {
        let (r, g, b) = temp_rgb(4000);
        assert!(r > g && g > b && r > 0.99);
        let (r, g, b) = temp_rgb(6500);
        assert!(r > 0.95 && g > 0.9 && b > 0.9);
    }
}
