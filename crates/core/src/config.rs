//! `~/.config/dusk/config.toml` — every field has a default, so the file is optional.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// How much darker than stock Mocha the backgrounds are (0.3 = 30%).
    pub darken: f64,
    /// Pango font description used by the bar and pickers.
    pub font: String,
    pub terminal: String,
    /// Accent colour name from the Mocha palette (mauve, blue, lavender, pink, peach, …).
    pub accent: String,
    pub i3: I3Config,
    pub bar: BarConfig,
    pub wallpaper: WallConfig,
    pub lock: LockConfig,
    pub panels: PanelsConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelsConfig {
    /// City for the weather card ("" = guess from your IP).
    pub weather_location: String,
    /// "c" or "f"
    pub units: String,
    /// Run dusk-notify (notification popups).
    pub notifications: bool,
    /// Seconds a normal notification stays up.
    pub notify_timeout: u32,
    /// Dashboard app buttons: [icon, command].
    pub apps: Vec<[String; 2]>,
    /// Dashboard folder shortcuts (relative to home).
    pub folders: Vec<String>,
}

impl Default for PanelsConfig {
    fn default() -> Self {
        let a = |i: &str, c: &str| [i.to_string(), c.to_string()];
        PanelsConfig {
            weather_location: String::new(),
            units: "c".into(),
            notifications: true,
            notify_timeout: 6,
            apps: vec![
                a("\u{f0239}", "firefox"),
                a("\u{f018d}", "kitty"),
                a("\u{f024b}", "thunar"),
                a("\u{f0a1e}", "code"),
                a("\u{f0349}", "dusk-pick apps"),
                a("\u{f0493}", "dusk"),
                a("\u{f04c7}", "spotify"),
                a("\u{f066f}", "discord"),
            ],
            folders: ["Downloads", "Documents", "Pictures", "Videos", "Projects", ""].map(String::from).to_vec(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct I3Config {
    /// "super", "alt" or "auto" (alt inside a VM).
    pub modkey: String,
    pub gaps: u16,
    pub border: u16,
    /// Round window corners (runs picom, the lightweight compositor).
    pub rounded: bool,
    pub radius: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LockConfig {
    /// "dusk" (dusk-lock) or "i3lock" (plain i3lock without the ring).
    pub style: String,
    /// Lock automatically after this many idle minutes (0 = never).
    pub idle_minutes: u32,
    /// Show a dimmed, blurred wallpaper behind the lock screen.
    pub show_wallpaper: bool,
}

impl Default for I3Config {
    fn default() -> Self {
        I3Config { modkey: "auto".into(), gaps: 6, border: 2, rounded: true, radius: 10 }
    }
}

impl Default for LockConfig {
    fn default() -> Self {
        LockConfig { style: "dusk".into(), idle_minutes: 10, show_wallpaper: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    pub height: u16,
    /// "top" or "bottom"
    pub position: String,
    /// Modules on the right, in order. Known: cpu, mem, bluetooth, volume, wifi, battery, power
    pub right: Vec<String>,
    /// Seconds between cpu/mem refreshes (higher = less power).
    pub sys_interval: u64,
    /// Seconds between wifi/battery refreshes.
    pub slow_interval: u64,
    /// strftime format for the clock.
    pub clock_format: String,
    /// Icons of the windows on the current workspace, in the middle of the bar.
    pub window_icons: bool,
    /// Glyph on the leftmost pill (opens the dashboard).
    pub logo: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WallConfig {
    /// A .gif (animated), or any static image path handled as a solid colour fallback.
    pub path: Option<PathBuf>,
    /// Upper bound on animation frame rate.
    pub max_fps: u32,
    /// Show only the first frame while running on battery.
    pub pause_on_battery: bool,
    /// Stop animating while the visible workspace has windows on it.
    pub pause_when_covered: bool,
    /// Max memory (MiB) for pre-scaled frames. Above this, frames are scaled by the X server each tick.
    pub budget_mb: u32,
    /// "cover" (fill, crop) or "contain" (fit, letterbox).
    pub mode: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            darken: 0.30,
            font: "JetBrainsMono Nerd Font 9".into(),
            terminal: "kitty".into(),
            accent: "mauve".into(),
            i3: I3Config::default(),
            bar: BarConfig::default(),
            wallpaper: WallConfig::default(),
            lock: LockConfig::default(),
            panels: PanelsConfig::default(),
        }
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        BarConfig {
            height: 28,
            position: "top".into(),
            right: ["volume", "wifi", "bluetooth", "battery", "clock", "power"]
                .map(String::from)
                .to_vec(),
            sys_interval: 5,
            slow_interval: 20,
            clock_format: "%a %d %b  %H:%M".into(),
            window_icons: true,
            logo: "\u{f303}".into(),
        }
    }
}

impl Default for WallConfig {
    fn default() -> Self {
        WallConfig {
            path: None,
            max_fps: 15,
            pause_on_battery: true,
            pause_when_covered: true,
            budget_mb: 192,
            mode: "cover".into(),
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        config_dir().join("dusk/config.toml")
    }

    /// Load the user config, falling back to defaults (and printing why) on any error.
    pub fn load() -> Config {
        Self::load_from(Self::path())
    }

    /// Load from an explicit path (the greeter reads /etc/dusk/config.toml).
    pub fn load_from(p: impl AsRef<std::path::Path>) -> Config {
        let p = p.as_ref();
        match std::fs::read_to_string(p) {
            Ok(s) => match toml::from_str::<Config>(&s) {
                Ok(mut c) => {
                    // Configs from before the island bar: the clock was fixed in the centre,
                    // now it's a module — add it so it doesn't disappear.
                    if !s.contains("window_icons") && !c.bar.right.iter().any(|m| m == "clock") {
                        let at = c.bar.right.iter().position(|m| m == "power").unwrap_or(c.bar.right.len());
                        c.bar.right.insert(at, "clock".into());
                    }
                    c
                }
                Err(e) => {
                    eprintln!("dusk: {} is invalid, using defaults: {e}", p.display());
                    Config::default()
                }
            },
            Err(_) => Config::default(),
        }
    }

    pub fn palette(&self) -> crate::Palette {
        crate::Palette::mocha(self.darken).with_accent(&self.accent)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }

    /// Write to ~/.config/dusk/config.toml.
    pub fn save(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let body = format!("# dusk settings — edit with the Dusk Settings app (run `dusk`), or by hand.\n\n{}", self.to_toml());
        std::fs::write(p, body)
    }

    /// "JetBrainsMono Nerd Font 9" → ("JetBrainsMono Nerd Font", 9.0)
    pub fn font_parts(&self) -> (String, f64) {
        let f = self.font.trim();
        match f.rsplit_once(' ') {
            Some((fam, size)) if size.parse::<f64>().is_ok() => (fam.to_string(), size.parse().unwrap()),
            _ => (f.to_string(), 9.0),
        }
    }

    pub fn set_font(&mut self, family: &str, size: f64) {
        self.font = format!("{} {}", family.trim(), (size * 2.0).round() / 2.0);
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into())
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
}
