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
