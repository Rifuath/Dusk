//! Where each picker's items come from, and what choosing one does.
//! Everything goes through the standard CLI tools (nmcli, bluetoothctl, pactl, systemctl).

use dusk_core::sys::{self, nmcli_fields, output, run_ok};
use dusk_core::ui::Glide;
use dusk_core::{Config, Palette, Rgb};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Apps,
    Wifi,
    Bluetooth,
    Audio,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub icon: &'static str,
    pub icon_color: Rgb,
    pub label: String,
    pub detail: String,
    /// Opaque id used by `activate` (ssid, MAC, sink name, command …).
    pub id: String,
    pub active: bool,
    /// Section header rows are not selectable.
    pub header: bool,
    pub extra: String,
    /// Freedesktop icon name or path (apps); drawn instead of `icon` when it resolves.
    pub image: String,
    /// A row with its own slider, 0 to 100: an app that's playing (its share of the main
    /// volume; `id`: its streams), or the notifications (`NOTES`).
    pub level: Option<Glide>,
    /// A Wi-Fi network: how strong it is, 0 to 100, and whether it asks for a password.
    pub signal: (u8, bool),
}

impl Item {
    pub fn new(icon: &'static str, c: Rgb, label: impl Into<String>) -> Item {
        Item { icon, icon_color: c, label: label.into(), detail: String::new(), id: String::new(), active: false, header: false, extra: String::new(), image: String::new(), level: None, signal: (0, false) }
    }
    fn header(label: &str, p: &Palette) -> Item {
        Item { header: true, ..Item::new("", p.overlay1, label) }
    }
}

pub mod ic {
    pub const LOCK: &str = "\u{f033e}";
    pub const APP: &str = "\u{f08c6}";
    pub const TERM: &str = "\u{f018d}";
    pub const BT: &str = "\u{f00af}";
    pub const BT_ON: &str = "\u{f00b1}";
    pub const SPEAKER: &str = "\u{f04c3}";
    pub const HEADPHONES: &str = "\u{f02cb}";
    pub const MIC: &str = "\u{f036c}";
}

pub struct Spec {
    pub title: &'static str,
    /// Row height in px.
    pub row: f64,
    pub filterable: bool,
    pub rows: usize,
    pub width: u16,
    pub placeholder: &'static str,
}

pub fn spec(k: Kind) -> Spec {
    match k {
        Kind::Apps => Spec { title: "Apps", row: 48.0, filterable: true, rows: 8, width: 520, placeholder: "type to filter, or a command" },
        Kind::Wifi => Spec { title: "Wi-Fi", row: 36.0, filterable: true, rows: 8, width: 356, placeholder: "Filter networks…" },
        Kind::Bluetooth => Spec { title: "Bluetooth", row: 36.0, filterable: false, rows: 7, width: 356, placeholder: "" },
        Kind::Audio => Spec { title: "Sound", row: 36.0, filterable: false, rows: 8, width: 356, placeholder: "" },
    }
}

/// Initial (fast) load. Slow work like scanning happens in `refresh`.
pub fn load(k: Kind, p: &Palette) -> Vec<Item> {
    match k {
        Kind::Apps => apps(p),
        Kind::Wifi => wifi(p),
        Kind::Bluetooth => bluetooth(p),
        Kind::Audio => audio(p),
    }
}

/// Background refresh after opening (wifi rescan, bluetooth discovery). Returns new items.
pub fn refresh(k: Kind, p: &Palette) -> Option<Vec<Item>> {
    match k {
        Kind::Wifi => {
            let _ = run_ok("nmcli", &["device", "wifi", "rescan"]);
            std::thread::sleep(std::time::Duration::from_millis(2500));
            Some(wifi(p))
        }
        Kind::Bluetooth => {
            if !bt_powered() {
                return None;
            }
            let _ = run_ok("bluetoothctl", &["--timeout", "6", "scan", "on"]);
            Some(bluetooth(p))
        }
        _ => None,
    }
}

pub fn toggle_state(k: Kind) -> Option<bool> {
    match k {
        Kind::Wifi => Some(output("nmcli", &["radio", "wifi"]).trim() == "enabled"),
        Kind::Bluetooth => Some(bt_powered()),
        _ => None,
    }
}

pub fn set_toggle(k: Kind, on: bool) {
    let v = if on { "on" } else { "off" };
    match k {
        Kind::Wifi => {
            run_ok("nmcli", &["radio", "wifi", v]);
        }
        Kind::Bluetooth => {
            if on {
                // rfkill may block the adapter after boot.
                run_ok("rfkill", &["unblock", "bluetooth"]);
            }
            run_ok("bluetoothctl", &["power", v]);
        }
        _ => {}
    }
}

pub enum Outcome {
    Close,
    /// Keep the picker open and show this status line.
    Status(String),
    /// Ask for a secret for this item, then call `activate_with_secret`.
    NeedPassword,
    Reload,
}

/// What happens when an item is chosen. May block (runs on a worker thread).
pub fn activate(k: Kind, it: &Item, cfg_terminal: &str) -> Outcome {
    match k {
        Kind::Apps if it.extra == "calc" => {
            copy_text(&it.id);
            let _ = run_ok("notify-send", &["-t", "2000", "Copied", &it.id]);
            Outcome::Close
        }
        Kind::Apps => launch(it, cfg_terminal, false),
        Kind::Wifi => {
            if it.active {
                return result(run_ok("nmcli", &["connection", "down", "id", &it.id]), "Disconnected", "Could not disconnect");
            }
            let known = output("nmcli", &["-t", "-f", "NAME", "connection", "show"]);
            if known.lines().any(|l| nmcli_fields(l).first().map(|s| s == &it.id).unwrap_or(false)) {
                return result(run_ok("nmcli", &["connection", "up", "id", &it.id]), "Connected", "Saved network failed — try forgetting it");
            }
            if !it.extra.is_empty() && it.extra != "--" {
                return Outcome::NeedPassword;
            }
            result(run_ok("nmcli", &["device", "wifi", "connect", &it.id]), "Connected", "Could not connect")
        }
        Kind::Bluetooth => {
            if it.active {
                return result(run_ok("bluetoothctl", &["disconnect", &it.id]), "Disconnected", "Could not disconnect");
            }
            if it.extra != "paired" {
                // without this BlueZ pairs but doesn't save the key, so it's gone at the next disconnect
                run_ok("bluetoothctl", &["pairable", "on"]);
                if !run_ok("bluetoothctl", &["--timeout", "20", "pair", &it.id]) {
                    return Outcome::Status("Pairing failed — is the device in pairing mode?".into());
                }
                run_ok("bluetoothctl", &["trust", &it.id]);
            }
            result(run_ok("bluetoothctl", &["--timeout", "15", "connect", &it.id]), "Connected", "Could not connect")
        }
        Kind::Audio => {
            let which = if it.extra == "source" { "set-default-source" } else { "set-default-sink" };
            run_ok("pactl", &[which, &it.id]);
            // you picked this output: everything playing goes there, even apps that chose a device
            if it.extra != "source" {
                dusk_core::volume::follow_default();
            }
            Outcome::Reload
        }
    }
}

/// Put text on the clipboard (xclip stays in the background to serve it).
pub fn copy_text(s: &str) {
    use std::io::Write;
    if let Ok(mut c) = std::process::Command::new("xclip").args(["-selection", "clipboard"]).stdin(std::process::Stdio::piped()).spawn() {
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(s.as_bytes());
        }
        let _ = c.wait();
    }
}

pub fn activate_with_secret(k: Kind, it: &Item, secret: &str) -> Outcome {
    match k {
        Kind::Wifi => {
            let ok = run_ok("nmcli", &["device", "wifi", "connect", &it.id, "password", secret]);
            if !ok {
                // Don't leave a broken profile behind on a wrong password.
                run_ok("nmcli", &["connection", "delete", "id", &it.id]);
            }
            result(ok, "Connected", "Wrong password or network unreachable")
        }
        _ => Outcome::Close,
    }
}

fn result(ok: bool, good: &str, bad: &str) -> Outcome {
    if ok {
        let _ = good;
        Outcome::Close
    } else {
        Outcome::Status(bad.into())
    }
}

/// Audio volume step for the default sink (left/right keys, scroll).
/// Up to 200 %, stopping once at 100 % (see `dusk_core::volume`).
pub fn volume_step(up: bool) {
    dusk_core::volume::step(up, dusk_core::volume::STEP);
}

// ---------------------------------------------------------------- wifi

pub fn wifi(p: &Palette) -> Vec<Item> {
    let raw = output("nmcli", &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "no"]);
    // the networks you've joined before
    let saved: Vec<String> = output("nmcli", &["-t", "-f", "TYPE,NAME", "connection", "show"]).lines().map(nmcli_fields).filter(|f| f.first().is_some_and(|t| t.contains("wireless"))).filter_map(|f| f.get(1).cloned()).collect();
    let mut best: HashMap<String, (bool, u8, String)> = HashMap::new();
    for l in raw.lines() {
        let f = nmcli_fields(l);
        let ssid = f.get(1).cloned().unwrap_or_default();
        if ssid.is_empty() {
            continue;
        }
        let active = f.first().map(|s| s == "*").unwrap_or(false);
        let sig: u8 = f.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        let sec = f.get(3).cloned().unwrap_or_default();
        let e = best.entry(ssid).or_insert((false, 0, sec.clone()));
        e.0 |= active;
        if sig > e.1 {
            e.1 = sig;
            e.2 = sec;
        }
    }
    let mut v: Vec<_> = best.into_iter().collect();
    v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(b.1 .1.cmp(&a.1 .1)));
    v.into_iter()
        .map(|(ssid, (active, sig, sec))| {
            let secured = !sec.is_empty() && sec != "--";
            Item {
                // (drawn, `signal` in its arcs; words say how you get in)
                signal: (sig, secured),
                detail: if active { "connected" } else if saved.contains(&ssid) { "saved" } else if secured { "password" } else { "open" }.into(),
                id: ssid.clone(),
                active,
                extra: sec,
                ..Item::new("", if active { p.green } else { p.sapphire }, ssid)
            }
        })
        .collect()
}

// ---------------------------------------------------------------- bluetooth

pub fn bt_powered() -> bool {
    output("bluetoothctl", &["show"]).lines().any(|l| l.trim() == "Powered: yes")
}

fn bt_list(args: &[&str]) -> Vec<(String, String)> {
    output("bluetoothctl", args)
        .lines()
        .filter_map(|l| {
            let mut s = l.splitn(3, ' ');
            if s.next()? != "Device" {
                return None;
            }
            Some((s.next()?.to_string(), s.next().unwrap_or("").to_string()))
        })
        .collect()
}

pub fn bluetooth(p: &Palette) -> Vec<Item> {
    if !bt_powered() {
        return vec![];
    }
    let connected: Vec<String> = bt_list(&["devices", "Connected"]).into_iter().map(|d| d.0).collect();
    let paired: Vec<String> = bt_list(&["devices", "Paired"]).into_iter().map(|d| d.0).collect();
    let mut all = bt_list(&["devices"]);
    // Hide nameless discoveries (shown as the MAC with dashes).
    all.retain(|(mac, name)| !name.is_empty() && name.replace('-', ":") != *mac);
    all.sort_by_key(|(mac, _)| (!connected.contains(mac), !paired.contains(mac)));
    all.into_iter()
        .map(|(mac, name)| {
            let active = connected.contains(&mac);
            let is_paired = paired.contains(&mac);
            Item {
                icon: if active { ic::BT_ON } else { ic::BT },
                icon_color: if active { p.green } else { p.blue },
                label: name,
                detail: if active {
                    match sys::bt_battery(&mac) {
                        Some(b) => format!("connected · {b} %"),
                        None => "connected".into(),
                    }
                } else if is_paired {
                    "paired".into()
                } else {
                    "new".into()
                },
                id: mac,
                active,
                header: false,
                extra: if is_paired { "paired".into() } else { String::new() },
                image: String::new(),
                level: None,
                signal: (0, false),
            }
        })
        .collect()
}

// ---------------------------------------------------------------- audio

/// The apps that play something, a row each: all streams of an app (a browser has one per tab)
/// share its row.
fn playing(dump: &serde_json::Value, p: &Palette) -> Vec<Item> {
    let mut out: Vec<Item> = vec![];
    for o in dump.as_array().into_iter().flatten() {
        let props = &o["info"]["props"];
        let name = props["application.name"].as_str().or(props["node.name"].as_str()).unwrap_or("");
        // ("Dusk": the sliders' own tone)
        if props["media.class"] != "Stream/Output/Audio" || name.is_empty() || name == "Dusk" {
            continue;
        }
        if let Some(it) = out.iter_mut().find(|i| i.label == name) {
            it.id += &format!(" {}", o["id"]);
            continue;
        }
        let v = o["info"]["params"]["Props"].as_array().into_iter().flatten().find_map(|q| q["volume"].as_f64()).unwrap_or(1.0);
        let prog = props["application.process.binary"].as_str().unwrap_or(name);
        let mut it = Item::new("\u{f075a}", p.overlay2, name);
        it.id = o["id"].to_string();
        it.image = props["application.icon-name"].as_str().map(String::from).or_else(|| dusk_core::icons::desktop_icon(prog)).unwrap_or(prog.into());
        it.level = Some(Glide::at((v.cbrt() * 100.0).clamp(0.0, 100.0)));
        out.push(it);
    }
    out
}

/// Levels on their way to PipeWire, and whether a thread is taking them there.
static APPS: Mutex<(bool, BTreeMap<String, f64>)> = Mutex::new((false, BTreeMap::new()));

/// Set an app's share of the main volume (0 to 100), in the background; the newest wins.
/// It's the stream's second volume: the app only ever sets the first (Firefox does all the
/// time), and WirePlumber remembers it for the app's next stream.
/// shortcut: a stream that began after the popup opened isn't reached, reload the list when that matters
pub fn set_app(streams: &str, pct: f64) {
    let mut apps = APPS.lock().unwrap_or_else(|e| e.into_inner());
    apps.1.insert(streams.into(), pct);
    if std::mem::replace(&mut apps.0, true) {
        return;
    }
    std::thread::spawn(|| loop {
        let next = {
            let mut apps = APPS.lock().unwrap_or_else(|e| e.into_inner());
            let next = apps.1.pop_first();
            apps.0 = next.is_some();
            next
        };
        let Some((streams, pct)) = next else { return };
        // (a cube, like every volume you see in percent)
        let props = format!("{{ volume: {:.6} }}", (pct / 100.0).powi(3));
        for id in streams.split(' ') {
            run_ok("pw-cli", &["set-param", id, "Props", &props]);
        }
    });
}

/// The id of the notifications' row.
pub const NOTES: &str = "notifications";
/// Their new level and when it last moved, until it's kept.
static NOTE_LEVEL: Mutex<Option<(Instant, f64)>> = Mutex::new(None);
/// Not moved for this long (more than a held key's first wait): that's the level you want.
const STILL: Duration = Duration::from_millis(500);

/// Set how loud notifications are (0 to 100): kept, and heard once, when you've stopped.
pub fn set_notes(pct: f64) {
    let mut level = NOTE_LEVEL.lock().unwrap_or_else(|e| e.into_inner());
    if level.replace((Instant::now(), pct)).is_some() {
        return;
    }
    std::thread::spawn(|| loop {
        let mut level = NOTE_LEVEL.lock().unwrap_or_else(|e| e.into_inner());
        let Some((at, pct)) = *level else { return };
        let left = STILL.saturating_sub(at.elapsed());
        if left.is_zero() {
            *level = None;
            return keep_notes(pct);
        }
        drop(level);
        std::thread::sleep(left);
    });
}

fn keep_notes(pct: f64) {
    match Config::change(|c| c.panels.notify_volume = pct.round() as u8) {
        Ok(()) => dusk_core::volume::note_sound(),
        Err(e) => {
            run_ok("notify-send", &["-a", "Sound", "-i", "dialog-error", "Couldn’t save the notification volume", &e.to_string()]);
        }
    }
}

/// Before the program ends: let the last level arrive.
pub fn finish() {
    if let Some((_, pct)) = NOTE_LEVEL.lock().unwrap_or_else(|e| e.into_inner()).take() {
        keep_notes(pct);
    }
    while APPS.lock().unwrap_or_else(|e| e.into_inner()).0 {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

pub fn notes_row(cfg: &dusk_core::config::PanelsConfig, p: &Palette) -> Item {
    Item {
        id: NOTES.into(),
        level: Some(Glide::at(cfg.notify_volume.min(100) as f64)),
        // (switched off in Settings → Sound)
        detail: if cfg.notify_sound { String::new() } else { "off".into() },
        ..Item::new("\u{f009a}", p.overlay2, "Notifications")
    }
}

fn audio(p: &Palette) -> Vec<Item> {
    use dusk_core::sys::ask;
    let dump = ask("pw-dump", &[]);
    let sinks = (ask("pactl", &["get-default-sink"]), ask("pactl", &["-f", "json", "list", "sinks"]));
    let sources = (ask("pactl", &["get-default-source"]), ask("pactl", &["-f", "json", "list", "sources"]));
    let mut out = vec![];
    for (kind, def, json) in [("sink", sinks.0(), sinks.1()), ("source", sources.0(), sources.1())] {
        let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
        let Some(arr) = v.as_array() else { continue };
        let mut rows = vec![];
        for d in arr {
            let name = d["name"].as_str().unwrap_or("").to_string();
            if kind == "source" && name.ends_with(".monitor") {
                continue;
            }
            let desc = d["description"].as_str().unwrap_or(&name).to_string();
            let active = name == def;
            let lower = desc.to_lowercase();
            let icon = if kind == "source" {
                ic::MIC
            } else if lower.contains("headphone") || lower.contains("headset") || lower.contains("buds") {
                ic::HEADPHONES
            } else {
                ic::SPEAKER
            };
            let vol = d["volume"]
                .as_object()
                .and_then(|m| m.values().next())
                .and_then(|c| c["value_percent"].as_str())
                .unwrap_or("")
                .to_string();
            let muted = d["mute"].as_bool().unwrap_or(false);
            rows.push(Item {
                icon,
                icon_color: if active { p.peach } else { p.overlay2 },
                label: desc,
                detail: if muted { "muted".into() } else { vol },
                id: name,
                active,
                header: false,
                extra: kind.into(),
                image: String::new(),
                level: None,
                signal: (0, false),
            });
        }
        if !rows.is_empty() {
            out.push(Item::header(if kind == "sink" { "OUTPUT" } else { "INPUT" }, p));
            out.extend(rows);
        }
    }
    let apps = playing(&serde_json::from_str(&dump()).unwrap_or_default(), p);
    if !apps.is_empty() {
        out.splice(0..0, std::iter::once(Item::header("PLAYING", p)).chain(apps));
    }
    out.insert(0, notes_row(&Config::load().panels, p));
    out
}

// ---------------------------------------------------------------- power

// ---------------------------------------------------------------- apps

fn data_dirs() -> Vec<PathBuf> {
    let home = dusk_core::config::home();
    let mut v = vec![std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"))];
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    v.into_iter().map(|d| d.join("applications")).collect()
}

fn usage_path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".cache"));
    base.join("dusk/launch-counts")
}

pub fn usage() -> HashMap<String, u32> {
    std::fs::read_to_string(usage_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (n, c) = l.split_once('\t')?;
            Some((c.to_string(), n.parse().ok()?))
        })
        .collect()
}

pub fn bump_usage(cmd: &str) {
    let mut u = usage();
    *u.entry(cmd.to_string()).or_insert(0) += 1;
    let p = usage_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let body: String = u.iter().map(|(c, n)| format!("{n}\t{c}\n")).collect();
    let _ = std::fs::write(p, body);
}

/// Your launcher list: starred apps, hidden apps (by their command) and the tab it was on.
/// In `$XDG_STATE_HOME/dusk/launcher`, one per line: "star\tCMD", "hide\tCMD", "tab\tNAME".
#[derive(Default, Debug, PartialEq)]
pub struct Marks {
    pub starred: std::collections::BTreeSet<String>,
    pub hidden: std::collections::BTreeSet<String>,
    pub tab: String,
}

fn marks_path() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/state")).join("dusk/launcher")
}

impl Marks {
    pub fn parse(text: &str) -> Marks {
        let mut m = Marks::default();
        for l in text.lines() {
            match l.split_once('\t') {
                Some(("star", c)) => {
                    m.starred.insert(c.to_string());
                }
                Some(("hide", c)) => {
                    m.hidden.insert(c.to_string());
                }
                Some(("tab", t)) => m.tab = t.to_string(),
                _ => {}
            }
        }
        m
    }
    pub fn text(&self) -> String {
        let mut s = format!("tab\t{}\n", self.tab);
        s.extend(self.starred.iter().map(|c| format!("star\t{c}\n")));
        s.extend(self.hidden.iter().map(|c| format!("hide\t{c}\n")));
        s
    }
    pub fn load() -> Marks {
        Marks::parse(&std::fs::read_to_string(marks_path()).unwrap_or_default())
    }
    pub fn save(&self) {
        let p = marks_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, self.text());
    }
}

fn strip_field_codes(exec: &str) -> String {
    let mut out = String::new();
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            if chars.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn apps(p: &Palette) -> Vec<Item> {
    let mut seen = std::collections::HashSet::new();
    let mut items = vec![];
    for dir in data_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.extension().and_then(|s| s.to_str()) != Some("desktop") {
                continue;
            }
            let id = e.file_name().to_string_lossy().to_string();
            if !seen.insert(id) {
                continue; // earlier dirs (user) win
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let mut in_entry = false;
            let (mut name, mut exec, mut comment, mut icon_name) = (None, None, String::new(), String::new());
            let (mut hidden, mut terminal, mut is_app) = (false, false, false);
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_entry = line == "[Desktop Entry]";
                    continue;
                }
                if !in_entry {
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else { continue };
                match k.trim() {
                    "Name" => name = Some(v.trim().to_string()),
                    "Exec" => exec = Some(strip_field_codes(v.trim())),
                    "GenericName" if comment.is_empty() => comment = v.trim().to_string(),
                    "Icon" => icon_name = v.trim().to_string(),
                    "NoDisplay" | "Hidden" if v.trim() == "true" => hidden = true,
                    "Terminal" => terminal = v.trim() == "true",
                    "Type" => is_app = v.trim() == "Application",
                    _ => {}
                }
            }
            if hidden || !is_app {
                continue;
            }
            let (Some(name), Some(exec)) = (name, exec) else { continue };
            items.push(Item {
                icon: if terminal { ic::TERM } else { ic::APP },
                icon_color: if terminal { p.green } else { p.accent },
                label: name,
                detail: comment,
                id: exec,
                active: false,
                header: false,
                extra: if terminal { "terminal".into() } else { String::new() },
                image: icon_name,
                level: None,
                signal: (0, false),
            });
        }
    }
    let u = usage();
    items.sort_by(|a, b| {
        let ua = u.get(&a.id).copied().unwrap_or(0);
        let ub = u.get(&b.id).copied().unwrap_or(0);
        ub.cmp(&ua).then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
    });
    items
}

/// Start an app; `nvidia` = on the NVIDIA card (`prime-run`, PRIME render offload).
pub fn launch(it: &Item, cfg_terminal: &str, nvidia: bool) -> Outcome {
    bump_usage(&it.id);
    let cmd = if it.extra == "terminal" { format!("{cfg_terminal} -e {}", it.id) } else { it.id.clone() };
    sys::spawn(&if nvidia { format!("prime-run {cmd}") } else { cmd });
    Outcome::Close
}

/// Which characters of `label` (char indices) the query matched, the same way `score` does,
/// to highlight them.
pub fn match_positions(label: &str, q: &str) -> Vec<usize> {
    let (l, q): (Vec<char>, Vec<char>) = (label.to_lowercase().chars().collect(), q.trim().to_lowercase().chars().collect());
    if q.is_empty() || l.len() != label.chars().count() {
        return vec![];
    }
    // a run of the whole query (prefix or word start first), else a subsequence
    let starts: Vec<usize> = (0..l.len().saturating_sub(q.len() - 1)).filter(|&i| l[i..i + q.len()] == q[..]).collect();
    let word = |i: usize| i == 0 || !l[i - 1].is_alphanumeric();
    if let Some(&i) = starts.iter().find(|&&i| word(i)).or(starts.first()) {
        return (i..i + q.len()).collect();
    }
    let mut out = vec![];
    let mut qi = 0;
    for (i, c) in l.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            out.push(i);
            qi += 1;
        }
    }
    if qi == q.len() {
        out
    } else {
        vec![]
    }
}

/// The same for one of Dusk's popups: by its name, one of its other names ("clean"), or a word of
/// what it's for. After an app that fits as well.
pub fn popup_score(p: &dusk_core::groups::Popup, q: &str) -> Option<i32> {
    let q = q.to_lowercase();
    score(p.name, &q)
        .map(|s| s - 20)
        .or_else(|| p.kinds.iter().any(|k| k.starts_with(&q)).then_some(500))
        .or_else(|| (q.len() > 2 && format!("popup {}", p.what).to_lowercase().contains(&q)).then_some(350))
}

/// Fuzzy score: higher is better, None = no match.
pub fn score(label: &str, q: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    let l = label.to_lowercase();
    let q = q.to_lowercase();
    if l.starts_with(&q) {
        return Some(1000 - l.len() as i32);
    }
    if let Some(i) = l.find(&q) {
        // word-start match ranks above mid-word match
        let word = i == 0 || !l.as_bytes()[i - 1].is_ascii_alphanumeric();
        return Some(if word { 800 } else { 600 } - i as i32);
    }
    // subsequence
    let mut it = l.chars().enumerate();
    let mut last = 0usize;
    let mut gaps = 0i32;
    for qc in q.chars() {
        loop {
            let (i, c) = it.next()?;
            if c == qc {
                gaps += (i - last) as i32;
                last = i;
                break;
            }
        }
    }
    Some(300 - gaps)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marks_round_trip() {
        let m = Marks::parse("tab\tstarred\nstar\tfirefox\nhide\tavahi-discover\nstar\tkitty\n");
        assert_eq!(m.tab, "starred");
        assert!(m.starred.contains("firefox") && m.starred.contains("kitty") && m.hidden.contains("avahi-discover"));
        assert_eq!(Marks::parse(&m.text()), m);
    }

    #[test]
    fn highlights() {
        assert_eq!(match_positions("Firefox", "fire"), vec![0, 1, 2, 3]);
        assert_eq!(match_positions("Visual Studio Code", "code"), vec![14, 15, 16, 17]);
        assert_eq!(match_positions("Firefox", "ffx"), vec![0, 4, 6]);
        assert!(match_positions("Firefox", "zz").is_empty());
        assert!(match_positions("Firefox", "").is_empty());
    }

    #[test]
    fn fuzzy() {
        assert!(score("Firefox", "fire").unwrap() > score("Firefox", "fox").unwrap());
        assert!(score("Firefox", "ffx").is_some());
        assert!(score("Firefox", "zz").is_none());
    }
    #[test]
    fn exec_codes() {
        assert_eq!(strip_field_codes("firefox %u"), "firefox");
        assert_eq!(strip_field_codes("app --x=100%% %F"), "app --x=100%");
    }
}

#[cfg(test)]
mod app_volume_tests {
    use super::*;

    #[test]
    fn one_row_per_app_that_plays() {
        let stream = |id: u32, class: &str, app: &str, volume: f64| {
            serde_json::json!({"id": id, "info": {"props": {"media.class": class, "application.name": app}, "params": {"Props": [{"volume": volume}, {"params": []}]}}})
        };
        let dump = serde_json::json!([
            stream(40, "Audio/Sink", "", 1.0),
            stream(60, "Stream/Output/Audio", "Firefox", 0.064),
            stream(61, "Stream/Output/Audio", "Dusk", 1.0),
            stream(62, "Stream/Input/Audio", "Recorder", 1.0),
            stream(63, "Stream/Output/Audio", "mpv", 1.0),
            stream(72, "Stream/Output/Audio", "Firefox", 0.064),
            {"id": 80, "type": "PipeWire:Interface:Client"},
        ]);
        let got: Vec<(String, String, f64)> = playing(&dump, &dusk_core::Config::default().palette()).into_iter().map(|i| (i.label, i.id, i.level.unwrap().to().round())).collect();
        assert_eq!(got, [("Firefox".into(), "60 72".into(), 40.0), ("mpv".into(), "63".into(), 100.0)]);
        assert!(playing(&serde_json::Value::Null, &dusk_core::Config::default().palette()).is_empty());
    }
}
