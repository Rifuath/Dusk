//! Nerd Font (v3) glyphs. Needs `ttf-jetbrains-mono-nerd` (or any Nerd Font).

pub const CPU: &str = "\u{f0128}";
pub const MEM: &str = "\u{f035b}";
pub const ETHERNET: &str = "\u{f0200}";
pub use dusk_core::glyphs::{app, battery, WIFI, WIFI_OFF};
pub const VOL_MUTE: &str = "\u{f0581}";
pub const BT: &str = "\u{f00af}";
pub const BT_CONNECTED: &str = "\u{f00b1}";
pub const BT_OFF: &str = "\u{f00b2}";
pub const POWER: &str = "\u{f0425}";
pub const SCREENSHOT: &str = "\u{f0e51}"; // monitor-screenshot
pub const EYEDROPPER: &str = "\u{f020a}";
pub const QUICK: &str = "\u{f062e}";

pub fn volume(v: u8) -> &'static str {
    match v {
        0 => "\u{f0581}",
        1..=33 => "\u{f057f}",
        34..=66 => "\u{f0580}",
        _ => "\u{f057e}",
    }
}

pub const CLOCK: &str = "\u{f0954}";
pub const NAKAIY: &str = "\u{f0ae2}"; // star-four-points
pub const KEYBOARD: &str = "\u{f030c}";
pub const DISK: &str = "\u{f02ca}";
pub const SUN: &str = "\u{f00e0}";
pub const PALETTE: &str = "\u{f03d8}";
pub const COFFEE: &str = "\u{f0176}";
pub const COFFEE_OFF: &str = "\u{f06ca}";
pub const PREV: &str = "\u{f04ae}";
pub const NEXT: &str = "\u{f04ad}";
pub const PLAY: &str = "\u{f040a}";
pub const PAUSE: &str = "\u{f03e4}";
pub const RESIZE: &str = "\u{f0a4a}";
/// Apps running in the background (the tray): stacked layers.
/// Updates waiting: a package.
/// A package installing: a box with a down arrow.
pub const PKG_JOB: &str = "\u{f03d6}";
pub const UPDATES: &str = "\u{f03d7}";
pub const TRAY: &str = "\u{f0328}";
pub const USB: &str = "\u{f129e}"; // usb-flash-drive
pub const PHONE: &str = "\u{f011c}"; // cellphone
pub const CAMERA: &str = "\u{f0100}"; // camera

/// What the context pill says while something runs.
pub const TIMER: &str = "\u{f051b}";
pub const BELL: &str = "\u{f009a}";
pub const BELL_OFF: &str = "\u{f009b}";
/// Nearly full.
pub const ALERT: &str = dusk_core::ui::G_ALERT;
pub const SCHOOL: &str = "\u{f0474}";
pub const SHELF: &str = "\u{f0120}";
pub const SEND: &str = "\u{f048a}";

/// Normal: no session running.
pub const NORMAL: &str = "\u{f02dc}";
