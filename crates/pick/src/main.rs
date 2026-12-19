//! dusk-pick — small popup pickers.
//!
//!   dusk-pick apps | wifi | bluetooth | audio | power | calendar | clock | screenshot | quick
//!             | emoji | clip | windows | color | keys | notes | drop | send [FILE…] | tray | vault | updates | packages | ctx | now | day | shelf
//!             [--x N] [--y N] [--up] [--mode screen|area|5|10]
//!
//! Each picker is a short-lived process: it opens, you choose, it exits. Nothing stays
//! resident, so pickers cost zero power when closed.

mod calc;
mod calendar;
mod confirm;
mod ctx;
mod day;
mod color;
mod drop;
mod clip;
mod clipdata;
mod emoji;
mod files;
mod emojidata;
mod keyparse;
mod keys;
mod list;
mod lsend;
mod notes;
mod now;
mod packages;
mod panels;
mod power;
mod hotspot;
mod qr;
mod question;
mod quick;
mod shelf;
mod shot;
mod sources;
mod secret;
mod switch;
mod vault;
mod zenity;
mod monitor;
mod storage;
mod tray;
mod updates;

use dusk_core::x::{Rect, Res, Xc};
use dusk_core::Config;

pub struct Args {
    pub kind: String,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub up: bool,
    /// screenshot: skip the panel and capture right away.
    pub mode: Option<String>,
    /// confirm: what it asks, the action button, its icon, and the command it runs.
    pub title: Option<String>,
    pub text: Option<String>,
    pub ok: Option<String>,
    pub icon: Option<String>,
    pub cmd: Option<String>,
    /// send: files to offer (anything that isn't a flag).
    pub files: Vec<String>,
    /// question: the "no" button, choices (separated by \u{1f}) and which is the default
    /// (1-based), or a text field.
    pub no: Option<String>,
    pub choices: Option<String>,
    pub default: Option<usize>,
    pub input: bool,
}

fn parse_args() -> Option<Args> {
    let mut it = std::env::args().skip(1);
    let kind = it.next()?;
    let mut a = Args { kind, x: None, y: None, up: false, mode: None, title: None, text: None, ok: None, icon: None, cmd: None, files: vec![], no: None, choices: None, default: None, input: false };
    while let Some(s) = it.next() {
        match s.as_str() {
            "--x" => a.x = it.next().and_then(|v| v.parse().ok()),
            "--y" => a.y = it.next().and_then(|v| v.parse().ok()),
            "--up" => a.up = true,
            "--mode" => a.mode = it.next(),
            "--title" => a.title = it.next(),
            "--text" => a.text = it.next(),
            "--ok" => a.ok = it.next(),
            "--icon" => a.icon = it.next(),
            "--cmd" => a.cmd = it.next(),
            "--no" => a.no = it.next(),
            "--choices" => a.choices = it.next(),
            "--default" => a.default = it.next().and_then(|v| v.parse().ok()),
            "--input" => a.input = true,
            f if !f.starts_with("--") => a.files.push(f.to_string()),
            _ => {}
        }
    }
    Some(a)
}

const USAGE: &str = "usage: dusk-pick <apps|wifi|bluetooth|audio|power|calendar|clock|screenshot|quick|emoji|clip|windows|color|keys|notes|drop|confirm|send|tray|vault|updates|packages|ctx|now|day|shelf> [--x N] [--y N] [--up] [--mode screen|area|5|10|color]";

fn main() {
    // zenity's own options (apps call `zenity …`, which runs `dusk-pick zenity …`), and
    // `dusk-pick files …` for the picker with the same options
    let raw: Vec<String> = std::env::args().collect();
    let as_zenity = raw.first().is_some_and(|a0| a0.rsplit('/').next() == Some("zenity"));
    if as_zenity {
        std::process::exit(zenity::run(&raw[1..]));
    }
    match raw.get(1).map(String::as_str) {
        Some("zenity") => std::process::exit(zenity::run(&raw[2..])),
        Some("files") => {
            let mut a = vec!["--file-selection".to_string()];
            a.extend(raw[2..].iter().cloned());
            std::process::exit(zenity::run(&a));
        }
        _ => {}
    }
    let Some(args) = parse_args() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    if let Err(e) = run(args) {
        eprintln!("dusk-pick: {e}");
        std::process::exit(1);
    }
}

fn run(args: Args) -> Res<()> {
    // not a popup: just shows or hides the dropdown terminal
    if args.kind == "drop" || args.kind == "dropdown" {
        return drop::run(&Config::load());
    }
    // not a popup either: holds a copied password on the clipboard for a while, then clears it
    if args.kind == "clipserve" {
        return secret::serve();
    }
    // not a popup: close the focused window (mod+q) without the app seeing a lone Alt tap
    if args.kind == "close" {
        return close_window(args.cmd.as_deref());
    }
    // a background job's question: stays up whatever other popups open or close
    // contexts without the menu: start / end a session, the login check
    if matches!(args.kind.as_str(), "ctx" | "context" | "contexts") && args.mode.is_some() {
        return ctx::headless(&args);
    }
    // "Keep on the shelf" in the file manager: no popup
    if args.kind == "shelf" && !args.files.is_empty() {
        return shelf::keep_and_tell(&args.files);
    }
    // the buttons of a timer's notification
    if args.kind == "now" && args.mode.is_some() {
        return now::headless(&args);
    }
    if args.kind == "question" {
        return question::run(Xc::connect()?, &Config::load(), &args);
    }
    // Only one picker at a time: a second invocation closes the first (toggle behaviour).
    if single_instance_toggle(&args.kind) {
        return Ok(());
    }
    let cfg = Config::load();
    let xc = Xc::connect()?;
    match args.kind.as_str() {
        "calendar" | "cal" | "date" => calendar::run(xc, &cfg, &args),
        "clock" => panels::run(xc, &cfg, &args),
        "screenshot" | "shot" => shot::run(xc, &cfg, &args),
        "quick" | "qs" | "control" => quick::run(xc, &cfg, &args, None),
        // the bar's Wi-Fi / Bluetooth icons: quick settings, opened on that page
        "wifi" => quick::run(xc, &cfg, &args, Some("wifi")),
        "bluetooth" | "bt" => quick::run(xc, &cfg, &args, Some("bluetooth")),
        "color" | "colour" | "picker" | "eyedropper" => color::run(xc, &cfg),
        "apps" | "launcher" | "run" => list::run(xc, &cfg, &args, sources::Kind::Apps),
        "audio" | "sound" => list::run(xc, &cfg, &args, sources::Kind::Audio),
        "power" => power::run(xc, &cfg, &args),
        "confirm" => confirm::run(xc, &cfg, &args),
        "send" | "localsend" => lsend::run(xc, &cfg, &args),
        // the apps running in the background, with their menus
        "tray" | "background" => tray::run(xc, &cfg, &args),
        // files you're carrying somewhere
        "shelf" => {
            drop(xc);
            shelf::run(&cfg, &args)
        }
        // screen time
        "day" => day::run(xc, &cfg, &args),
        // timers, reminders and what's running (the bar's context pill while something is)
        "now" | "timer" => now::run(xc, &cfg, &args),
        // search, install, uninstall; what's installing in the background; "updates" opens it
        // on the waiting updates and the Arch news
        "packages" | "pkg" | "install" | "updates" | "update" => packages::run(xc, &cfg, &args),
        // CPU, memory, GPU, network: graphs and the apps using them (the bar's CPU pill)
        "monitor" | "system" | "top" | "sys" => monitor::run(xc, &cfg, &args),
        // what takes the space, what can go, the biggest files (the bar's disk icon)
        "storage" | "disk" | "clean" | "cleaner" => storage::run(xc, &cfg, &args),
        // the password vault (Bitwarden, through rbw)
        "vault" | "passwords" | "pass" => vault::run(xc, &cfg, &args),
        "emoji" => emoji::run(xc, &cfg),
        "clip" | "clipboard" => clip::run(xc, &cfg),
        "windows" | "switch" => switch::run(xc, &cfg),
        "keys" | "shortcuts" | "help" => keys::run(xc, &cfg),
        "notes" | "notifications" | "history" => notes::run(xc, &cfg),
        "ctx" | "context" | "contexts" => ctx::run(xc, &cfg, &args),
        _ => {
            eprintln!("{USAGE}");
            Ok(())
        }
    }
}

/// Close the focused window (i3's `kill`, the polite close) without the app opening its menu
/// bar, and with the keyboard on another window afterwards.
///
/// With Alt as the i3 modifier, apps only ever see Alt go down and up (i3 takes the q), which
/// many (Firefox, Windows-style apps) read as "open the menu bar"; the menu then pops up as the
/// window goes, and holds the keyboard. So first wait for the q to come up (while it's held, i3
/// has the whole keyboard and the app would get nothing), then:
/// - Alt still held: tap Ctrl, so the app sees Alt+Ctrl rather than a lone Alt;
/// - Alt already let go: the app has opened its menu; Esc closes it.
///
/// `which`: i3 criteria for the window (default: the focused one), e.g. `[class="foo"]`.
fn close_window(which: Option<&str>) -> Res<()> {
    use dusk_core::x::x11rb::connection::Connection as _;
    use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
    use dusk_core::x::x11rb::protocol::xproto::{KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
    use dusk_core::x::x11rb::protocol::xtest::ConnectionExt as _;
    use std::time::{Duration, Instant};
    // which key i3 really uses (the setting can say "auto")
    let alt_mod = std::fs::read_to_string(dusk_core::config::config_dir().join("i3/config")).is_ok_and(|c| c.lines().any(|l| l.trim() == "set $mod Mod1"));
    let xc = Xc::connect().ok();
    if let Some(xc) = &xc {
        let setup = xc.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = xc.conn.get_keyboard_mapping(min, max - min + 1).ok().and_then(|c| c.reply().ok());
        let code_of = |sym: u32| -> Option<u8> {
            let m = map.as_ref()?;
            let per = m.keysyms_per_keycode as usize;
            m.keysyms.chunks(per).position(|c| c.first() == Some(&sym)).map(|i| min + i as u8)
        };
        let mods: Vec<u8> = xc.conn.get_modifier_mapping().ok().and_then(|c| c.reply().ok()).map(|r| r.keycodes.into_iter().filter(|c| *c != 0).collect()).unwrap_or_default();
        let keys = || xc.conn.query_keymap().ok().and_then(|c| c.reply().ok()).map(|r| r.keys);
        let down = |k: &[u8; 32], code: u8| k[code as usize / 8] & (1 << (code % 8)) != 0;
        // the shortcut's own key up (at most ~0.6 s)
        let t0 = Instant::now();
        while let Some(k) = keys() {
            let other = (min..=max).any(|c| down(&k, c) && !mods.contains(&c));
            if !other || t0.elapsed() > Duration::from_millis(600) {
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        let alts: Vec<u8> = [0xffe9u32, 0xffea, 0xffe7].iter().filter_map(|s| code_of(*s)).collect();
        let alt_held = keys().is_some_and(|k| alts.iter().any(|c| down(&k, *c)));
        let tap = if alt_held {
            code_of(0xffe3) // Control_L
        } else if alt_mod {
            code_of(0xff1b) // Escape: closes the menu the lone Alt opened
        } else {
            None
        };
        if let Some(code) = tap {
            let _ = xc.conn.xtest_fake_input(KEY_PRESS_EVENT, code, 0, xc.root, 0, 0, 0);
            let _ = xc.conn.xtest_fake_input(KEY_RELEASE_EVENT, code, 0, xc.root, 0, 0, 0);
            let _ = xc.conn.flush();
            // let the app see it before its window goes
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    let cmd = match which {
        Some(c) if c.trim_start().starts_with('[') => format!("{} kill", c.trim()),
        _ => "kill".to_string(),
    };
    let mut i3 = dusk_core::i3::I3::connect()?;
    // the last window on its workspace: take the keyboard away while it's still showing, or
    // an app that only hides (to the tray) never hears it lost the focus and goes on reacting
    // to keys, even with nothing on screen (a lone Alt opens its menu)
    if let (Some(xc), Ok(tree)) = (&xc, i3.tree()) {
        if which.is_none() && windows_on_focused_workspace(&tree) <= 1 {
            if let Some(bar) = bar_window(&tree) {
                use dusk_core::x::x11rb::protocol::xproto::InputFocus;
                let _ = xc.conn.set_input_focus(InputFocus::POINTER_ROOT, bar, dusk_core::x::x11rb::CURRENT_TIME);
                let _ = xc.conn.flush();
                std::thread::sleep(Duration::from_millis(60));
            }
        }
    }
    i3.command(&cmd)?;
    // the keyboard goes to another window on this workspace (an app that only hides itself
    // can leave nothing focused)
    std::thread::sleep(Duration::from_millis(200));
    if let Ok(tree) = i3.tree() {
        if focused_is_bare_workspace(&tree) {
            let _ = i3.command("[workspace=\"__focused__\"] focus");
        }
    }
    Ok(())
}

fn kids(n: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
    n.get("nodes").and_then(|v| v.as_array()).into_iter().flatten().chain(n.get("floating_nodes").and_then(|v| v.as_array()).into_iter().flatten())
}

/// How many windows the workspace with the focus has.
fn windows_on_focused_workspace(tree: &serde_json::Value) -> usize {
    fn count(n: &serde_json::Value) -> usize {
        n.get("window").and_then(|w| w.as_u64()).is_some() as usize + kids(n).map(count).sum::<usize>()
    }
    fn has_focus(n: &serde_json::Value) -> bool {
        n.get("focused").and_then(|f| f.as_bool()) == Some(true) || kids(n).any(has_focus)
    }
    fn ws(n: &serde_json::Value) -> Option<&serde_json::Value> {
        if n.get("type").and_then(|t| t.as_str()) == Some("workspace") && has_focus(n) {
            return Some(n);
        }
        kids(n).find_map(ws)
    }
    ws(tree).map(count).unwrap_or(0)
}

/// Dusk's bar window (somewhere harmless to put the keyboard: it ignores keys).
fn bar_window(tree: &serde_json::Value) -> Option<u32> {
    fn find(n: &serde_json::Value) -> Option<u32> {
        let class = n.get("window_properties").and_then(|p| p.get("class")).and_then(|c| c.as_str()).unwrap_or("");
        if class.eq_ignore_ascii_case("dusk-bar") {
            return n.get("window").and_then(|w| w.as_u64()).map(|w| w as u32);
        }
        kids(n).find_map(find)
    }
    find(tree)
}

/// The focus is on a workspace itself (no window), though it has windows.
fn focused_is_bare_workspace(tree: &serde_json::Value) -> bool {
    fn find(n: &serde_json::Value) -> Option<&serde_json::Value> {
        if n.get("focused").and_then(|f| f.as_bool()) == Some(true) {
            return Some(n);
        }
        n.get("nodes").and_then(|v| v.as_array()).into_iter().flatten().chain(n.get("floating_nodes").and_then(|v| v.as_array()).into_iter().flatten()).find_map(find)
    }
    fn has_window(n: &serde_json::Value) -> bool {
        n.get("window").and_then(|w| w.as_u64()).is_some() || n.get("nodes").and_then(|v| v.as_array()).into_iter().flatten().chain(n.get("floating_nodes").and_then(|v| v.as_array()).into_iter().flatten()).any(has_window)
    }
    find(tree).is_some_and(|n| n.get("type").and_then(|t| t.as_str()) == Some("workspace") && has_window(n))
}

/// Place a w×h popup centred on `--x`, just under (or above, with `--up`) `--y`.
pub fn place(xc: &Xc, args: &Args, w: u16, h: u16) -> Rect {
    let mon = xc.primary_monitor();
    let cx = args.x.unwrap_or(mon.x as i32 + mon.w as i32 / 2);
    let mut y = args.y.unwrap_or(mon.y as i32 + mon.h as i32 / 5);
    if args.up {
        y -= h as i32;
    }
    let min_x = mon.x as i32 + 6;
    let max_x = mon.x as i32 + mon.w as i32 - w as i32 - 6;
    let x = (cx - w as i32 / 2).clamp(min_x, max_x.max(min_x));
    Rect { x: x as i16, y: y as i16, w, h }
}

/// Closes any open picker. Returns true if it was the same kind (so this call just toggles it off).
fn single_instance_toggle(kind: &str) -> bool {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let pidfile = std::path::Path::new(&dir).join("dusk-pick.pid");
    if let Ok(s) = std::fs::read_to_string(&pidfile) {
        let mut parts = s.split_whitespace();
        let pid = parts.next().and_then(|p| p.parse::<u32>().ok());
        let old_kind = parts.next().unwrap_or("").to_string();
        if let Some(pid) = pid {
            let alive = std::fs::read_to_string(format!("/proc/{pid}/comm"))
                .map(|c| c.trim() == "dusk-pick")
                .unwrap_or(false);
            // a picker opened over its popup by Print (`Xc::global_key`): the popup stays, and keeps the file
            if alive && pid == std::os::unix::process::parent_id() {
                return false;
            }
            if alive && pid != std::process::id() {
                let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
                let _ = std::fs::remove_file(&pidfile);
                if old_kind == kind {
                    return true;
                }
            }
        }
    }
    let _ = std::fs::write(&pidfile, format!("{} {kind}", std::process::id()));
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_workspace_focus_is_noticed() {
        let ws = |focused: bool, win: bool| serde_json::json!({"nodes":[{"type":"output","nodes":[{"type":"workspace","focused":focused,"nodes":[{"type":"con","window": if win { serde_json::json!(42) } else { serde_json::Value::Null },"focused":false,"nodes":[]}]}]}]});
        assert!(focused_is_bare_workspace(&ws(true, true)));
        assert!(!focused_is_bare_workspace(&ws(true, false))); // empty workspace: nothing to focus
        assert!(!focused_is_bare_workspace(&ws(false, true))); // a window has focus
    }

    #[test]
    fn last_window_and_bar_are_found() {
        let t = serde_json::json!({"nodes":[{"type":"output","nodes":[
            {"type":"dockarea","nodes":[{"type":"con","window":99,"window_properties":{"class":"dusk-bar"},"nodes":[]}]},
            {"type":"workspace","nodes":[{"type":"con","window":7,"focused":true,"nodes":[]}]},
            {"type":"workspace","nodes":[{"type":"con","window":8,"nodes":[]},{"type":"con","window":9,"nodes":[]}]}]}]});
        assert_eq!(windows_on_focused_workspace(&t), 1);
        assert_eq!(bar_window(&t), Some(99));
    }
}
