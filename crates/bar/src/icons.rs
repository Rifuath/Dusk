//! Nerd Font (v3) glyphs. Needs `ttf-jetbrains-mono-nerd` (or any Nerd Font).

pub const CLOCK: &str = "\u{f0150}";
pub const CPU: &str = "\u{f4bc}";
pub const MEM: &str = "\u{f035b}";
pub const ETHERNET: &str = "\u{f0200}";
pub const WIFI_OFF: &str = "\u{f092e}";
pub const VOL_MUTE: &str = "\u{f0581}";
pub const BT: &str = "\u{f00af}";
pub const BT_CONNECTED: &str = "\u{f00b1}";
pub const BT_OFF: &str = "\u{f00b2}";
pub const POWER: &str = "\u{f0425}";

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
