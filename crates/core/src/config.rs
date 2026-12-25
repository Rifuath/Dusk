//! `~/.config/dusk/config.toml` — every field has a default, so the file is optional.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Colour theme: "manhattan" (slate + mint/pink) or "mocha" (Catppuccin).
    pub theme: String,
    /// How much darker than stock Mocha the backgrounds are (0.3 = 30%).
    pub darken: f64,
    /// Pango font description used by the bar and pickers.
    pub font: String,
    pub terminal: String,
    /// Accent colour name from the Mocha palette (mauve, blue, lavender, pink, peach, …), or a
    /// "#rrggbb" colour.
    pub accent: String,
    /// Take the accent from the wallpaper's colours (Settings keeps `accent` in step).
    pub accent_from_wallpaper: bool,
    /// Remote (your other PCs' screens) is installed, with its key. None: `dusk install` hasn't asked yet.
    pub remote: Option<bool>,
    pub i3: I3Config,
    pub bar: BarConfig,
    pub wallpaper: WallConfig,
    pub lock: LockConfig,
    pub panels: PanelsConfig,
    pub gtk: GtkConfig,
    pub night: NightConfig,
    pub power: PowerConfig,
    pub comfort: ComfortConfig,
    pub touchpad: TouchpadConfig,
    pub mouse: MouseConfig,
    pub localsend: LocalSendConfig,
    pub hotspot: HotspotConfig,
    pub term: TermConfig,
    pub notes: NotesConfig,
    pub keyboard: KeyboardConfig,
    pub displays: DisplaysConfig,
}

/// Keyboard languages: X layout codes ("us", "ara", "mv"); the first is used at login.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardConfig {
    pub layouts: Vec<String>,
}

impl Default for KeyboardConfig {
    fn default() -> Self {
        KeyboardConfig { layouts: vec!["us".into()] }
    }
}

/// Monitors (Settings › Displays, `dusk display`). Monitors not named here are left as they are.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaysConfig {
    pub outputs: Vec<OutputConfig>,
    /// Scale for the whole session in percent (Xft.dpi = 96 × scale / 100); 0 leaves it alone.
    pub scale: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputConfig {
    /// As xrandr names it: "eDP-1", "HDMI-1".
    pub name: String,
    pub on: bool,
    /// "1920x1080"; empty: its preferred one.
    pub mode: String,
    /// "60.00"; empty: the best for the mode.
    pub rate: String,
    /// "right-of eDP-1" (left-of, right-of, above, below, same-as); empty: where xrandr puts it.
    pub place: String,
    pub primary: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        OutputConfig { name: String::new(), on: true, mode: String::new(), rate: String::new(), place: String::new(), primary: false }
    }
}

/// Notes (dusk-notes) and Claude in it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesConfig {
    /// Claude in Notes and the session menu: summaries, questions, dates.
    pub claude: bool,
    /// The `claude` program; empty = find it (PATH, ~/.local/bin).
    pub claude_path: String,
    /// "" (Claude Code's own choice), "opus", "sonnet" or "haiku".
    pub model: String,
    /// Where Super+N shows it: "window" (in the middle), "left" or "right" (a panel down that side).
    pub place: String,
    /// The panel's width, % of the screen.
    pub width: u8,
    /// The background's opacity (0.5–1); the text stays solid. Needs the compositor.
    pub opacity: f64,
}

impl Default for NotesConfig {
    fn default() -> Self {
        NotesConfig { claude: true, claude_path: String::new(), model: String::new(), place: "window".into(), width: 40, opacity: 1.0 }
    }
}

impl NotesConfig {
    /// The `claude` program to run: the one set here, else on PATH, else where its installer
    /// puts it (i3 starts apps without ~/.local/bin on PATH). None: not on this machine.
    pub fn claude_program(&self) -> Option<PathBuf> {
        let set = self.claude_path.trim();
        if !set.is_empty() {
            let p = match set.strip_prefix("~/") {
                Some(r) => home().join(r),
                None => PathBuf::from(set),
            };
            if p.is_file() {
                return Some(p);
            }
            if !set.contains('/') {
                return find_on_path(set);
            }
            return None;
        }
        find_on_path("claude").or_else(|| {
            let h = home();
            [h.join(".local/bin/claude"), h.join(".claude/local/claude"), h.join(".npm-global/bin/claude"), PathBuf::from("/usr/local/bin/claude"), PathBuf::from("/usr/bin/claude")].into_iter().find(|p| p.is_file())
        })
    }

    /// Claude is on and installed.
    pub fn claude_ready(&self) -> bool {
        self.claude && self.claude_program().is_some()
    }
}

fn find_on_path(prog: &str) -> Option<PathBuf> {
    std::env::var("PATH").ok()?.split(':').map(|d| Path::new(d).join(prog)).find(|p| p.is_file())
}

/// The terminal (kitty), the shell inside it, and the dropdown terminal (mod+`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TermConfig {
    /// Background opacity, 0.5–1.0 (below 1 needs the compositor).
    pub opacity: f64,
    /// "zsh" (with Dusk's prompt and tools) or "bash" (left as it is).
    pub shell: String,
    /// Dusk's prompt: folder, git, and nothing else; no filled blocks.
    pub prompt: bool,
    /// "two" lines (the command on its own line) or "one".
    pub layout: String,
    /// fzf: Ctrl+R history, Ctrl+T files, Alt+C folders, Ctrl+Shift+F the scrollback.
    pub fzf: bool,
    /// Grey suggestions from history while typing (→ takes one).
    pub suggest: bool,
    /// Colour commands as they're typed (red when there's no such command).
    pub highlight: bool,
    /// Vim keys on the command line (Esc for normal mode).
    pub vim: bool,
    /// The dropdown terminal: "left", "right" or "top".
    pub drop_side: String,
    /// …and how much of the screen it takes (width for left / right, height for top), %.
    pub drop_size: u8,
}

impl Default for TermConfig {
    fn default() -> Self {
        TermConfig {
            opacity: 0.94,
            shell: "zsh".into(),
            prompt: true,
            layout: "two".into(),
            fzf: true,
            suggest: true,
            highlight: true,
            vim: false,
            drop_side: "left".into(),
            drop_size: 34,
        }
    }
}

/// The hotspot in quick settings (its name and password live in NetworkManager).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HotspotConfig {
    /// How much all devices together may use, up and down, each time it's on, in MB
    /// (1000 = 1 GB). 0 = no limit.
    pub data_limit_mb: u64,
}

/// LocalSend: receive files from phones and PCs nearby (dusk-send), send from a popup.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalSendConfig {
    /// Visible to other devices and accepting offers (each still needs your Accept).
    pub enabled: bool,
    /// The name others see; empty = this machine's hostname.
    pub name: String,
    /// Where received files go, sorted into Pictures, Videos, Music, Documents, …
    pub folder: String,
}

impl Default for LocalSendConfig {
    fn default() -> Self {
        LocalSendConfig { enabled: false, name: String::new(), folder: "~/Downloads".into() }
    }
}

impl LocalSendConfig {
    /// The name others see.
    pub fn alias(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "Dusk".into())
    }

    /// The receive folder with ~ expanded.
    pub fn dir(&self) -> PathBuf {
        let f = if self.folder.trim().is_empty() { "~/Downloads" } else { self.folder.trim() };
        match f.strip_prefix("~/") {
            Some(r) => home().join(r),
            None if f == "~" => home(),
            None => PathBuf::from(f),
        }
    }
}

/// Settings › Comfort: the bar and the popups easier to see, read and hit.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ComfortConfig {
    /// Size of the bar, its popups, notifications and the level popup, in percent (100 … 200). A
    /// popup too tall for the screen stays as large as fits.
    pub size: u16,
    /// Quiet text and the edges of popups and fields stand out more.
    pub contrast: bool,
    /// A click outside doesn't close a popup (Esc, its own key and a click on the bar do).
    pub keep_open: bool,
    /// The bar's labels: "off", "soon" (after half a second) or "now".
    pub labels: String,
    /// Sliders jump instead of gliding, long titles stand still.
    pub less_motion: bool,
}

impl Default for ComfortConfig {
    fn default() -> Self {
        ComfortConfig { size: 100, contrast: false, keep_open: false, labels: "soon".into(), less_motion: false }
    }
}

impl ComfortConfig {
    pub fn scale(&self) -> f64 {
        self.size.clamp(100, 200) as f64 / 100.0
    }
}

/// Touchpad (libinput), applied with xinput at login, on Apply and when one is added.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchpadConfig {
    /// Tap the pad to click.
    pub tap_to_click: bool,
    /// What 2- and 3-finger taps do: "lrm" (2 = right, 3 = middle) or "lmr" (2 = middle, 3 = right).
    pub tap_buttons: String,
    /// Pressing the pad down right-clicks in its bottom right "corner", or with two "fingers"
    /// anywhere (three = middle).
    pub right_click: String,
    /// Ignore the touchpad while typing.
    pub disable_while_typing: bool,
    /// … and for this long after your last letter, in seconds (0.5 … 2; the bar sees to it).
    pub typing_wait: f64,
    /// Content follows your fingers (like a phone).
    pub natural_scroll: bool,
    /// How far two fingers scroll: 0.3 … 1.5 (the driver goes no faster); 1 = normal.
    pub scroll_speed: f64,
    /// Three-finger swipes: left and right change the workspace, up opens the window switcher.
    pub swipes: bool,
    /// Pointer speed, -1.0 (slow) … 1.0 (fast); 0 = libinput default.
    pub speed: f64,
}

impl Default for TouchpadConfig {
    fn default() -> Self {
        TouchpadConfig { tap_to_click: true, tap_buttons: "lrm".into(), right_click: "corner".into(), disable_while_typing: true, typing_wait: 1.0, natural_scroll: false, scroll_speed: 1.0, swipes: true, speed: 0.0 }
    }
}

/// Mice and trackpoints (libinput), applied with xinput at login, on Apply and when one is added.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseConfig {
    pub natural_scroll: bool,
    /// Pointer speed, -1.0 (slow) … 1.0 (fast); 0 = libinput default.
    pub speed: f64,
}

/// Night light: warmer screen colours in the evening (screen gamma, no extra program).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NightConfig {
    /// Turn on by itself between `from` and `to`.
    pub schedule: bool,
    /// "HH:MM", 24-hour.
    pub from: String,
    pub to: String,
    /// Colour temperature when on, in kelvin (6500 = neutral, 3400 = quite warm).
    pub temperature: u32,
}

impl Default for NightConfig {
    fn default() -> Self {
        NightConfig { schedule: false, from: "20:00".into(), to: "07:00".into(), temperature: 4000 }
    }
}

/// Laptop battery behaviour.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerConfig {
    /// Warn at 20 %, 10 % and 5 % while on battery.
    pub battery_alerts: bool,
    /// Switch power saver on by itself at `saver_at` percent (on battery).
    pub saver_auto: bool,
    pub saver_at: u8,
    /// Dim the screen for a few seconds before it locks (any key/mouse cancels).
    pub dim_before_lock: bool,
    /// MSI laptops (msi-ec): Eco mode on battery, back to the mode you had on AC.
    pub eco_on_battery: bool,
}

impl Default for PowerConfig {
    fn default() -> Self {
        PowerConfig { battery_alerts: true, saver_auto: true, saver_at: 20, dim_before_lock: true, eco_on_battery: true }
    }
}

/// Look of regular (GTK) apps like Thunar or Firefox dialogs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GtkConfig {
    /// Icon theme folder name, e.g. "Papirus-Dark". "" = leave unchanged.
    pub icon_theme: String,
    /// Cursor theme folder name, e.g. "Bibata-Modern-Classic". "" = leave unchanged.
    pub cursor_theme: String,
    pub cursor_size: u32,
    /// GTK theme name. Adwaita-dark is built into GTK.
    pub gtk_theme: String,
    pub prefer_dark: bool,
    /// Recolour GTK apps with the dusk theme (a CSS layer in ~/.config/gtk-{3,4}.0/gtk.css).
    pub dusk_colors: bool,
}

impl Default for GtkConfig {
    fn default() -> Self {
        GtkConfig { icon_theme: "Papirus-Dark".into(), cursor_theme: String::new(), cursor_size: 24, gtk_theme: "Adwaita-dark".into(), prefer_dark: true, dusk_colors: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelsConfig {
    /// City for the weather card ("" = guess from your IP).
    pub weather_location: String,
    /// "c" or "f"
    pub units: String,
    /// The Hijri date in the clock panel: "calculated" (Umm al-Qura), or its months start a day
    /// "earlier" or "later", as the moon was announced.
    pub hijri: String,
    /// Run dusk-notify (notification popups).
    pub notifications: bool,
    /// Seconds a normal notification stays up.
    pub notify_timeout: u32,
    /// Show a "now playing" card with controls when music/video starts or the track changes.
    pub media_card: bool,
    /// Show a volume / brightness popup when the media keys are pressed.
    pub osd: bool,
    /// A click for each step of the volume or brightness (keys and sliders).
    pub volume_sound: bool,
    /// Which tone that is: "ratchet", "dial", "watch" or "click".
    pub click_tone: String,
    /// Your own instead: a short sound file (wav, ogg, flac); empty = `click_tone`.
    pub click_sound: String,
    /// A short chime when a notification pops up (falling notes when something's wrong).
    pub notify_sound: bool,
    /// How loud it is, 0 to 100, whatever the main volume (but never louder than that).
    pub notify_volume: u8,
    /// That chime (not the falling notes): a sound file (wav, ogg, flac); empty = Dusk's own.
    pub notify_sound_file: String,
    /// Remember what you copy (dusk-clip) for the clipboard history picker.
    pub clipboard: bool,
    /// Keep notifications for the history picker (mod+g).
    pub notify_history: bool,
    /// Count the time in each app for Your day (mod+Shift+t).
    pub screen_time: bool,
    /// The bar mounts USB drives and SD cards as soon as they're plugged in (and at login).
    pub auto_mount: bool,
    /// `dusk-mounts.service` mounts the other internal disks at startup (never Windows).
    pub mount_internal: bool,
}

impl PanelsConfig {
    /// How many days later than the table the Hijri months start.
    pub fn hijri_shift(&self) -> i64 {
        match self.hijri.as_str() {
            "earlier" => -1,
            "later" => 1,
            _ => 0,
        }
    }
}

impl Default for PanelsConfig {
    fn default() -> Self {
        PanelsConfig { weather_location: String::new(), units: "c".into(), hijri: "calculated".into(), notifications: true, notify_timeout: 6, media_card: true, osd: true, volume_sound: true, click_tone: "ratchet".into(), click_sound: String::new(), notify_sound: true, notify_volume: 100, notify_sound_file: String::new(), clipboard: true, notify_history: true, screen_time: true, auto_mount: true, mount_internal: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct I3Config {
    /// "super", "alt" or "auto" (alt inside a VM).
    pub modkey: String,
    pub gaps: u16,
    pub border: u16,
    /// Run picom (xrender, vsync) so windows don't tear.
    pub compositor: bool,
    /// Round the corners of tiled and floating windows (needs the compositor); a window alone
    /// on its workspace stays square. dusk's own popups are rounded either way.
    pub rounded: bool,
    pub radius: u16,
    /// Darken the windows you're not in by this much, 0–40 % (needs the compositor). The bar,
    /// dusk's popups, notifications and fullscreen windows never dim.
    pub dim_inactive: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LockConfig {
    /// "dusk" (dusk-lock) or "i3lock" (plain i3lock without the ring).
    pub style: String,
    /// Lock automatically after this many idle minutes (0 = never).
    pub idle_minutes: u32,
    /// Show the wallpaper (a little darker) behind the lock screen.
    pub show_wallpaper: bool,
    /// Blur that wallpaper (softly, like frosted glass) instead of showing it sharp.
    pub blur: bool,
    /// A picture just for the lock and login screens; None = the desktop's wallpaper (its
    /// first frame). Worth setting when the desktop has a video or a busy animation.
    pub wallpaper: Option<PathBuf>,
    /// Show what's playing (MPRIS: Spotify, browsers, mpv…) on the lock screen.
    pub show_media: bool,
    /// The login screen: "graphical" (looks like the lock screen) or "text" (on the console).
    pub login: String,
}

impl Default for I3Config {
    fn default() -> Self {
        I3Config { modkey: "auto".into(), gaps: 10, border: 2, compositor: true, rounded: false, radius: 8, dim_inactive: 15 }
    }
}

impl Default for LockConfig {
    fn default() -> Self {
        LockConfig { style: "dusk".into(), idle_minutes: 10, show_wallpaper: true, blur: false, wallpaper: None, show_media: true, login: "graphical".into() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    pub height: u16,
    /// "top" or "bottom"
    pub position: String,
    /// Modules, left → right, in each section. Known modules:
    /// logo, context, launchers, caffeine, media, workspaces, windows, mode,
    /// cpu, mem, disk, theme, volume, brightness, battery, bluetooth, wifi, nakaiy, clock, screenshot, quick, power
    /// A bar on every monitor (each shows its own workspaces); off = primary monitor only.
    pub all_monitors: bool,
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
    /// Buttons of the `launchers` module: [Nerd Font glyph, command].
    pub launchers: Vec<[String; 2]>,
    /// The `context` module (sessions, ~/Context) has taken the launchers' place once; a
    /// config from before it gets it at load, and keeps whatever you choose after.
    pub context_added: bool,
    /// Seconds between cpu/mem/disk refreshes (higher = less power).
    pub sys_interval: u64,
    /// Seconds between wifi/battery/bluetooth/brightness refreshes.
    pub slow_interval: u64,
    /// strftime format for the clock.
    pub clock_format: String,
    /// Glyph of the `logo` module (opens the app launcher).
    pub logo: String,
    /// Background opacity, 0.3–1.0. Below 1 the wallpaper shows through — needs the
    /// compositor; without one the bar stays solid. Modules keep their own colours.
    pub opacity: f64,
    /// The colours; the layout is the same for both (volume / brightness / battery / Bluetooth /
    /// Wi-Fi / quick settings folded into one status pill, CPU / RAM / disk into another, plain
    /// utility icons). "calm": one quiet icon colour, colour only for state. "colourful": each
    /// icon its own colour.
    pub style: String,
}

impl BarConfig {
    /// Put the `context` module where the launchers were (or after the logo).
    pub fn add_context(&mut self) {
        self.context_added = true;
        if [&self.left, &self.center, &self.right].iter().any(|s| s.iter().any(|m| m == "context")) {
            return;
        }
        if let Some(i) = self.left.iter().position(|m| m == "launchers") {
            self.left[i] = "context".into();
        } else {
            let at = self.left.iter().position(|m| m == "logo").map_or(0, |i| i + 1);
            self.left.insert(at, "context".into());
        }
    }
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
            theme: "manhattan".into(),
            darken: 0.0,
            font: "JetBrainsMono Nerd Font 9".into(),
            terminal: "kitty".into(),
            accent: "pink".into(),
            accent_from_wallpaper: false,
            remote: None,
            i3: I3Config::default(),
            bar: BarConfig::default(),
            wallpaper: WallConfig::default(),
            lock: LockConfig::default(),
            panels: PanelsConfig::default(),
            gtk: GtkConfig::default(),
            night: NightConfig::default(),
            power: PowerConfig::default(),
            comfort: ComfortConfig::default(),
            touchpad: TouchpadConfig::default(),
            mouse: MouseConfig::default(),
            localsend: LocalSendConfig::default(),
            hotspot: HotspotConfig::default(),
            notes: NotesConfig::default(),
            keyboard: KeyboardConfig::default(),
            displays: DisplaysConfig::default(),
            term: TermConfig::default(),
        }
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let l = |i: &str, c: &str| [i.to_string(), c.to_string()];
        BarConfig {
            height: 34,
            position: "top".into(),
            all_monitors: true,
            left: v(&["logo", "context", "caffeine", "media"]),
            center: v(&["workspaces", "mode", "cpu", "mem", "disk"]),
            right: v(&["theme", "volume", "brightness", "battery", "bluetooth", "wifi", "clock", "quick", "power"]),
            launchers: vec![
                l("\u{f018d}", "kitty"),
                l("\u{f0239}", "firefox"),
                l("\u{f024b}", "xdg-open ~"),
                l("\u{f09ee}", "kitty -e nvim"),
            ],
            context_added: true,
            sys_interval: 5,
            slow_interval: 20,
            clock_format: "%I:%M %p".into(),
            logo: "\u{f303}".into(),
            opacity: 1.0,
            style: "calm".into(),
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

/// Where the login screen finds your settings, lock picture and profile picture. `dusk
/// greeter` makes it once (owned by you, readable by the greeter), and from then on Settings
/// keeps it up to date on every Apply, without a password. /etc/dusk is the older place.
pub const GREETER_DIR: &str = "/var/lib/dusk/greeter";

/// The login screen's copy of a file ("config.toml", "wallpaper", "faces/<user>"): the kept-up
/// one when there, else /etc/dusk's.
pub fn greeter_file(name: &str) -> PathBuf {
    let new = Path::new(GREETER_DIR).join(name);
    if Path::new(GREETER_DIR).join("config.toml").exists() {
        new
    } else {
        Path::new("/etc/dusk").join(name)
    }
}

/// Bring the login screen's copies up to date with `cfg` (your settings, the lock picture,
/// ~/.face). Does nothing (false) until `dusk greeter` has made the folder.
pub fn sync_greeter(cfg: &Config) -> bool {
    sync_greeter_to(Path::new(GREETER_DIR), cfg, &home())
}

fn sync_greeter_to(dir: &Path, cfg: &Config, home: &Path) -> bool {
    use std::fs;
    let writable = fs::metadata(dir).is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == unsafe { libc::getuid() });
    if !writable {
        return false;
    }
    // write next to it, then rename: the greeter never reads half a file
    let put = |name: &str, bytes: &[u8]| {
        let tmp = dir.join(format!(".{}.new", name.replace('/', "_")));
        let _ = fs::create_dir_all(dir.join(name).parent().unwrap_or(dir));
        fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, dir.join(name))).is_ok()
    };
    // a file only when it changed (which file, its size, its time), so Apply stays quick with
    // a big wallpaper; what it was copied from is noted next to it
    let copy = |src: &Path, name: &str| {
        let Ok(m) = fs::metadata(src) else { return false };
        let stamp = format!("{}\n{}\n{:?}", src.display(), m.len(), m.modified().ok());
        let note = dir.join(format!(".{}.from", name.replace('/', "_")));
        if dir.join(name).exists() && fs::read_to_string(&note).is_ok_and(|s| s == stamp) {
            return true;
        }
        fs::read(src).is_ok_and(|b| put(name, &b)) && fs::write(&note, stamp).is_ok()
    };
    let mut ok = put("config.toml", cfg.to_toml().as_bytes());
    match cfg.lock_wallpaper().filter(|w| w.is_file()) {
        Some(w) => ok &= copy(&w, "wallpaper"),
        None => {
            let _ = fs::remove_file(dir.join("wallpaper"));
        }
    }
    let user = std::env::var("USER").unwrap_or_default();
    if !user.is_empty() && !user.contains('/') {
        let face = [".face", ".face.icon"].iter().map(|f| home.join(f)).find(|f| f.is_file());
        match face {
            Some(f) => ok &= copy(&f, &format!("faces/{user}")),
            None => {
                let _ = fs::remove_file(dir.join("faces").join(&user));
            }
        }
    }
    ok
}

/// "~/x" → your home's x; other paths as they are.
pub fn expand_home(p: &Path) -> PathBuf {
    match p.to_string_lossy().strip_prefix("~/") {
        Some(r) => home().join(r),
        None => p.to_path_buf(),
    }
}

/// Is this a video (the desktop wallpaper can be one; the lock screen can't show it)?
pub fn is_video(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["mp4", "m4v", "webm", "mkv", "mov"].contains(&e.to_lowercase().as_str()))
}

impl Config {
    /// The picture behind the lock and login screens: the lock's own one when set, else the
    /// desktop's wallpaper (not a video). None for a plain background.
    pub fn lock_wallpaper(&self) -> Option<PathBuf> {
        if !self.lock.show_wallpaper {
            return None;
        }
        match &self.lock.wallpaper {
            Some(p) => Some(expand_home(p)),
            None => self.wallpaper.path.as_deref().map(expand_home).filter(|p| !is_video(p)),
        }
    }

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
                    // Configs from before themes existed: move to the new default look
                    // (Manhattan + the reference-style bar), keep everything else.
                    if !s.contains("theme =") {
                        c.theme = "manhattan".into();
                        c.darken = 0.0;
                        if c.accent == "mauve" {
                            c.accent = "pink".into();
                        }
                        let d = BarConfig::default();
                        c.bar.left = d.left;
                        c.bar.center = d.center;
                        c.bar.right = d.right;
                        c.bar.height = d.height;
                        c.bar.clock_format = d.clock_format;
                        c.i3.gaps = c.i3.gaps.max(10);
                    }
                    if !s.contains("context_added") {
                        c.bar.add_context();
                    }
                    // Thunar left the install (0.74.0): its launcher opens your file manager.
                    // shortcut: a launcher that is exactly "thunar" is always swapped; write "thunar ~" to keep Thunar.
                    for l in c.bar.launchers.iter_mut().filter(|l| l[1] == "thunar") {
                        l[1] = "xdg-open ~".into();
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

    /// The colours Dusk draws itself with.
    pub fn palette(&self) -> crate::Palette {
        let p = self.theme_palette();
        if self.comfort.contrast { p.stronger() } else { p }
    }

    /// The theme's own colours, as the terminal and other apps get them.
    pub fn theme_palette(&self) -> crate::Palette {
        crate::Palette::theme(&self.theme, self.darken).with_accent(&self.accent)
    }

    /// How high the bar is on the screen, in pixels.
    pub fn bar_px(&self) -> i32 {
        (self.bar.height as f64 * self.comfort.scale()).round() as i32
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

    /// Change a setting in the file. One with a mistake in it is left alone: it loads as the
    /// defaults, and saving those would lose everything else.
    pub fn change(f: impl FnOnce(&mut Config)) -> std::io::Result<()> {
        if let Some(e) = std::fs::read_to_string(Self::path()).ok().and_then(|s| toml::from_str::<Config>(&s).err()) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("config.toml has a mistake in it: {}", e.message())));
        }
        let mut c = Self::load();
        f(&mut c);
        c.save()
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

#[cfg(test)]
mod greeter_sync_tests {
    use super::*;

    #[test]
    fn the_remote_answer_is_kept() {
        for remote in [None, Some(false), Some(true)] {
            let c: Config = toml::from_str(&Config { remote, accent: "blue".into(), ..Config::default() }.to_toml()).unwrap();
            assert_eq!((c.remote, c.accent.as_str()), (remote, "blue"));
        }
    }

    #[test]
    fn thunar_launcher_becomes_the_file_manager() {
        let p = std::env::temp_dir().join(format!("dusk-thunar-{}.toml", std::process::id()));
        std::fs::write(&p, "theme = \"dusk\"\ncontext_added = true\n[bar]\nlaunchers = [[\"a\", \"thunar\"], [\"b\", \"thunar ~\"], [\"c\", \"kitty\"]]\n").unwrap();
        let l: Vec<String> = Config::load_from(&p).bar.launchers.into_iter().map(|[_, c]| c).collect();
        let _ = std::fs::remove_file(&p);
        assert_eq!(l, ["xdg-open ~", "thunar ~", "kitty"]);
    }

    #[test]
    fn copies_settings_picture_and_face_and_notices_a_new_picture() {
        let t = std::env::temp_dir().join(format!("dusk-greeter-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (dir, home) = (t.join("greeter"), t.join("home"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let (a, b) = (home.join("a.png"), home.join("b.png"));
        std::fs::write(&a, b"AAAA").unwrap();
        std::fs::write(&b, b"BBBB").unwrap(); // same size as a
        std::fs::write(home.join(".face"), b"face").unwrap();
        let mut cfg = Config::default();
        cfg.lock.show_wallpaper = true;
        cfg.lock.blur = true;
        cfg.lock.wallpaper = Some(a.clone());
        assert!(sync_greeter_to(&dir, &cfg, &home));
        assert!(std::fs::read_to_string(dir.join("config.toml")).unwrap().contains("blur = true"));
        assert_eq!(std::fs::read(dir.join("wallpaper")).unwrap(), b"AAAA");
        if let Ok(user) = std::env::var("USER") {
            assert_eq!(std::fs::read(dir.join("faces").join(user)).unwrap(), b"face");
        }
        // another picture of the same size is copied, not mistaken for the old one
        cfg.lock.wallpaper = Some(b);
        assert!(sync_greeter_to(&dir, &cfg, &home));
        assert_eq!(std::fs::read(dir.join("wallpaper")).unwrap(), b"BBBB");
        // no picture: the copy goes
        cfg.lock.show_wallpaper = false;
        assert!(sync_greeter_to(&dir, &cfg, &home));
        assert!(!dir.join("wallpaper").exists());
        let _ = std::fs::remove_dir_all(&t);
    }
}
