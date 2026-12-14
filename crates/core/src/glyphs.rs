//! Nerd Font (v3) glyphs shared by the bar and the lock screen, so both show the same icons.

pub const WIFI_OFF: &str = "\u{f092e}";

/// Wi-Fi by signal strength (0–100).
pub fn wifi(signal: u8) -> &'static str {
    match signal {
        0..=25 => "\u{f091f}",
        26..=50 => "\u{f0922}",
        51..=75 => "\u{f0925}",
        _ => "\u{f0928}",
    }
}

/// The battery by charge, or the charging one.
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

/// Icon + colour for a window class (the bar, Your day).
pub fn app(class: &str, p: &crate::Palette) -> (&'static str, crate::Rgb) {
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
    } else if has("dusk-notes") {
        ("\u{f082e}", p.mauve)
    } else if has("dusk") {
        ("\u{f0493}", p.accent)
    } else if has("obsidian") || has("notes") {
        ("\u{f082e}", p.mauve)
    } else {
        ("\u{f08c6}", p.subtext0)
    }
}
