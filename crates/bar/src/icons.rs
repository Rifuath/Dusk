//! Nerd Font (v3) glyphs. Needs `ttf-jetbrains-mono-nerd` (or any Nerd Font).

pub const CPU: &str = "\u{f0128}";
pub const MEM: &str = "\u{f035b}";
pub const ETHERNET: &str = "\u{f0200}";
pub const WIFI_OFF: &str = "\u{f092e}";
pub const VOL_MUTE: &str = "\u{f0581}";
pub const BT: &str = "\u{f00af}";
pub const BT_CONNECTED: &str = "\u{f00b1}";
pub const BT_OFF: &str = "\u{f00b2}";
pub const POWER: &str = "\u{f0425}";
pub const SCREENSHOT: &str = "\u{f0e51}"; // monitor-screenshot
pub const EYEDROPPER: &str = "\u{f020a}";
pub const QUICK: &str = "\u{f062e}";

pub fn wifi(signal: u8) -> &'static str {
    match signal {
        0..=25 => "\u{f091f}",
        26..=50 => "\u{f0922}",
        51..=75 => "\u{f0925}",
        _ => "\u{f0928}",
    }
}

pub fn volume(v: u8) -> &'static str {
    match v {
        0 => "\u{f0581}",
        1..=33 => "\u{f057f}",
        34..=66 => "\u{f0580}",
        _ => "\u{f057e}",
    }
}

pub fn battery(p: u8, charging: bool) -> &'static str {
    if charging {
        return "\u{f0084}";
    }
    const LEVELS: [&str; 10] = [
        "\u{f007a}", "\u{f007b}", "\u{f007c}", "\u{f007d}", "\u{f007e}",
        "\u{f007f}", "\u{f0080}", "\u{f0081}", "\u{f0082}", "\u{f0079}",
    ];
    LEVELS[((p as usize).saturating_sub(1) / 10).min(9)]
}

pub const CLOCK: &str = "\u{f0954}";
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

/// Icon + colour for a window class in the taskbar.
pub fn app(class: &str, p: &dusk_core::Palette) -> (&'static str, dusk_core::Rgb) {
    let c = class.to_lowercase();
    let has = |k: &str| c.contains(k);
    if has("firefox") || has("librewolf") || has("zen") {
        ("\u{f0239}", p.peach)
    } else if has("chrom") || has("brave") || has("vivaldi") {
        ("\u{f02af}", p.blue)
    } else if has("kitty") || has("alacritty") || has("term") || has("foot") || has("wezterm") {
        ("\u{f018d}", p.green)
    } else if has("code") || has("codium") {
        ("\u{f0a1e}", p.sapphire)
    } else if has("discord") || has("vesktop") || has("webcord") {
        ("\u{f066f}", p.lavender)
    } else if has("spotify") {
        ("\u{f04c7}", p.green)
    } else if has("thunar") || has("nautilus") || has("pcmanfm") || has("nemo") || has("dolphin") || has("files") {
        ("\u{f024b}", p.yellow)
    } else if has("telegram") {
        ("\u{f0501}", p.sky)
    } else if has("steam") {
        ("\u{f04d3}", p.blue)
    } else if has("obs") {
        ("\u{f044b}", p.red)
    } else if has("gimp") || has("inkscape") || has("krita") {
        ("\u{f03d8}", p.pink)
    } else if has("mpv") || has("vlc") || has("celluloid") {
        ("\u{f040a}", p.peach)
    } else if has("libreoffice") || has("soffice") {
        ("\u{f0219}", p.blue)
    } else if has("dusk") {
        ("\u{f0493}", p.accent)
    } else if has("obsidian") || has("notes") {
        ("\u{f082e}", p.mauve)
    } else {
        ("\u{f08c6}", p.subtext0)
    }
}
