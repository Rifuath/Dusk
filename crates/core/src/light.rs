//! The laptop screen's brightness: read from the kernel, set through logind (what
//! `brightnessctl` does too) over one open D-Bus connection, so a slider can set it for every
//! frame. `brightnessctl` is used when logind doesn't answer.

use crate::sys;
use crate::ui::{Glide, FRAME};
use std::path::PathBuf;
use std::sync::Mutex;
use zbus::blocking::Connection;

static BUS: Mutex<Option<Connection>> = Mutex::new(None);
/// The fade that's under way.
static FADE: Mutex<Option<Glide>> = Mutex::new(None);

/// The first backlight and its highest value.
fn device() -> Option<(PathBuf, f64)> {
    let dir = std::fs::read_dir("/sys/class/backlight").ok()?;
    dir.flatten().map(|e| e.path()).find_map(|p| Some((number(p.join("max_brightness")).filter(|m| *m > 0.0)?, p))).map(|(m, p)| (p, m))
}

fn number(p: PathBuf) -> Option<f64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// In percent; None on machines without a backlight.
pub fn get() -> Option<f64> {
    let (dir, max) = device()?;
    Some(number(dir.join("brightness"))? / max * 100.0)
}

/// The backlight's own number for `pct`. Never 0: that looks like a dead screen.
fn raw(pct: f64, max: f64) -> u32 {
    (pct / 100.0 * max).round().clamp(1.0, max) as u32
}

/// Where it is, or is fading to.
pub fn goal() -> Option<f64> {
    match *FADE.lock().unwrap_or_else(|e| e.into_inner()) {
        Some(f) => Some(f.to()),
        None => get(),
    }
}

/// Go to `pct` in a few small steps instead of one jump, in the background.
pub fn fade(pct: f64) {
    let mut fade = FADE.lock().unwrap_or_else(|e| e.into_inner());
    let running = fade.is_some();
    let Some(mut f) = fade.or_else(|| get().map(Glide::at)) else { return };
    f.go(pct);
    *fade = Some(f);
    if running {
        return;
    }
    std::thread::spawn(|| loop {
        {
            // (held while it's set, so `set` can't come in between with a newer value)
            let mut fade = FADE.lock().unwrap_or_else(|e| e.into_inner());
            let Some(f) = *fade else { return };
            write(f.now());
            if !f.moving() {
                *fade = None;
                return;
            }
        }
        std::thread::sleep(FRAME);
    });
}

/// Before the program ends: let a fade arrive.
pub fn finish() {
    while FADE.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        std::thread::sleep(FRAME);
    }
}

/// Be at `pct` now (the mouse is dragging); ends a fade.
pub fn set(pct: f64) -> bool {
    let mut fade = FADE.lock().unwrap_or_else(|e| e.into_inner());
    *fade = None;
    write(pct)
}

fn write(pct: f64) -> bool {
    let Some((dir, max)) = device() else { return false };
    let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let v = raw(pct, max);
    logind(&name, v).is_some() || sys::run_ok("brightnessctl", &["-q", "-d", &name, "set", &v.to_string()])
}

fn logind(name: &str, v: u32) -> Option<()> {
    let mut bus = BUS.lock().unwrap_or_else(|e| e.into_inner());
    if bus.is_none() {
        // our own socket: see sys::bus_socket
        let s = sys::bus_socket(true).ok()?;
        *bus = zbus::blocking::connection::Builder::async_io_unix_stream(s).build().ok();
    }
    let r = bus.as_ref()?.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1/session/auto", Some("org.freedesktop.login1.Session"), "SetBrightness", &("backlight", name, v));
    if r.is_err() {
        *bus = None; // connect again next time
    }
    r.ok().map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn never_black() {
        assert_eq!(super::raw(0.0, 120_000.0), 1);
        assert_eq!(super::raw(-3.0, 120_000.0), 1);
        assert_eq!(super::raw(6.0, 120_000.0), 7200);
        assert_eq!(super::raw(130.0, 120_000.0), 120_000);
    }
}
