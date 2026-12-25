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
mod quick;
mod shelf;
mod shot;
mod sky;
mod sources;
mod secret;
mod switch;
mod vault;
mod zenity;
mod monitor;
mod storage;
mod tray;
mod updates;

use dusk_core::x::{fit, units, Rect, Res, Xc};
use dusk_core::{groups, Config};

#[derive(Default)]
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
}

fn parse_args() -> Option<Args> {
    let mut it = std::env::args().skip(1);
    let mut a = Args { kind: it.next()?, ..Default::default() };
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

fn run(mut args: Args) -> Res<()> {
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
    // Storage's search has eight threads: each would keep the memory it's done with to itself.
    // SAFETY: only sets how many pools there are, before any thread starts.
    unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
    // Only one picker at a time: a second invocation closes the first (toggle behaviour).
    if single_instance_toggle(&args.kind) {
        return Ok(());
    }
    let done = loop {
        let done = popup(&args);
        // one opened from another goes on in this program, and takes its place once it's drawn
        let Some(kind) = groups::next().filter(|_| done.is_ok()) else { break done };
        groups::write_pidfile(kind);
        // (the switcher is there to stay: no Alt to let go of)
        args = Args { kind: kind.into(), mode: (kind == "windows").then(|| "stay".into()), ..Default::default() };
    };
    // closed right after moving a slider: its tone still plays to the end
    // and a brightness or an app's volume on its way arrives
    dusk_core::light::finish();
    sources::finish();
    dusk_core::pulse::finish();
    done
}

/// Show a popup until it closes.
fn popup(args: &Args) -> Res<()> {
    groups::set_open(groups::find(&args.kind));
    let cfg = Config::load();
    dusk_core::x::comfort(&cfg);
    let xc = Xc::connect()?;
    match args.kind.as_str() {
        "calendar" | "cal" | "date" => calendar::run(xc, &cfg, args),
        "clock" => panels::run(xc, &cfg, args),
        "screenshot" | "shot" => shot::run(xc, &cfg, args),
        "quick" | "qs" | "control" => quick::run(xc, &cfg, args, None),
        // the bar's Wi-Fi / Bluetooth icons: quick settings, opened on that page
        "wifi" => quick::run(xc, &cfg, args, Some("wifi")),
        "bluetooth" | "bt" => quick::run(xc, &cfg, args, Some("bluetooth")),
        "color" | "colour" | "picker" | "eyedropper" => color::run(xc, &cfg),
        "apps" | "launcher" | "run" => list::run(xc, &cfg, args, sources::Kind::Apps),
        "audio" | "sound" => list::run(xc, &cfg, args, sources::Kind::Audio),
        "power" => power::run(xc, &cfg, args),
        "confirm" => confirm::run(xc, &cfg, args),
        "send" | "localsend" => lsend::run(xc, &cfg, args),
        // the apps running in the background, with their menus
        "tray" | "background" => tray::run(xc, &cfg, args),
        // files you're carrying somewhere
        "shelf" => {
            drop(xc);
            shelf::run(&cfg, args)
        }
        // screen time
        "day" => day::run(xc, &cfg, args),
        // timers, reminders and what's running (the bar's context pill while something is)
        "now" | "timer" => now::run(xc, &cfg, args),
        // search, install, uninstall; what's installing in the background; "updates" opens it
        // on the waiting updates and the Arch news
        "packages" | "pkg" | "install" | "updates" | "update" => packages::run(xc, &cfg, args),
        // CPU, memory, GPU, network: graphs and the apps using them (the bar's CPU pill)
        "monitor" | "system" | "top" | "sys" => monitor::run(xc, &cfg, args),
        // what takes the space, what can go, the biggest files (the bar's disk icon)
        "storage" | "disk" | "clean" | "cleaner" => storage::run(xc, &cfg, args),
        // the password vault (Bitwarden, through rbw)
        "vault" | "passwords" | "pass" => vault::run(xc, &cfg, args),
        "emoji" => emoji::run(xc, &cfg, args),
        "clip" | "clipboard" => clip::run(xc, &cfg, args),
        "windows" | "switch" => switch::run(xc, &cfg, args),
        "keys" | "shortcuts" | "help" => keys::run(xc, &cfg, args),
        "notes" | "notifications" | "history" => notes::run(xc, &cfg, args),
        "ctx" | "context" | "contexts" => ctx::run(xc, &cfg, args),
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

/// Where a w×h popup goes. A grouped one (`groups`) has one spot, by key or by click: at its part
/// of the bar, or in the middle for the launcher and its neighbours. One that stands alone is
/// centred on `--x`, just under (or above, with `--up`) `--y` (pixels). In units.
pub fn place(xc: &Xc, cfg: &Config, args: &Args, w: u16, h: u16) -> Rect {
    let group = groups::find(&args.kind).map(|(g, _)| g);
    let on = || if group == Some(groups::START) { xc.pointer_monitor() } else { xc.primary_monitor() };
    let mon = on();
    // under the bar, with its line
    let under = Rect { h: mon.h.saturating_sub(units(cfg.bar_px()).ceil() as u16), ..mon };
    fit(under, w as f64 + 12.0, h as f64 + 12.0 + group.map_or(0.0, groups::line));
    let mon = on();
    if let Some(g) = group {
        return spot(g, xc.bar_groups()[g], mon, cfg, w, h);
    }
    let cx = args.x.map_or(mon.x as i32 + mon.w as i32 / 2, |x| units(x) as i32);
    let mut y = args.y.map_or(mon.y as i32 + mon.h as i32 / 5, |y| units(y) as i32);
    if args.up {
        y -= h as i32;
    }
    let min_x = mon.x as i32 + 6;
    let max_x = mon.x as i32 + mon.w as i32 - w as i32 - 6;
    let x = (cx - w as i32 / 2).clamp(min_x, max_x.max(min_x));
    // a tall popup on a small screen: its key line stays in sight
    let y = y.min((mon.y as i32 + mon.h as i32 - h as i32 - 6).max(mon.y as i32));
    Rect { x: x as i16, y: y as i16, w, h }
}

/// The spot of group `g`, whose pill has its middle at `pill` on the bar: at the edge of the screen
/// when it's near one, else under it. The popups of one group share their left edge (or right,
/// at the right), so going from one to the next moves nothing sideways.
fn spot(g: usize, pill: Option<i32>, mon: Rect, cfg: &Config, w: u16, h: u16) -> Rect {
    let (mx, my, mw, mh, w32, h32) = (mon.x as i32, mon.y as i32, mon.w as i32, mon.h as i32, w as i32, h as i32);
    let gap = (cfg.i3.gaps as i32).max(6);
    let bar = units(cfg.bar_px()).ceil() as i32 + gap;
    let (left, right) = (mx + gap, mx + mw - gap - w32);
    let pill = pill.unwrap_or(match g {
        groups::TODAY => mx,
        groups::COMPUTER => mx + mw / 2,
        _ => mx + mw,
    });
    let x = match (pill - mx) * 3 / mw.max(1) {
        _ if g == groups::START => mx + (mw - w32) / 2,
        0 => left,
        // System is 600 wide: it's the one in the middle of its pill
        1 => (pill - 300).min(right).max(left),
        _ => right,
    };
    // its line is above it
    let line = groups::line(g) as i32;
    let y = if g == groups::START {
        my + mh / 5
    } else if cfg.bar.position == "bottom" {
        my + mh - bar - h32 - line
    } else {
        my + bar
    };
    // a tall popup on a small screen: its key line stays in sight
    let y = y.min(my + mh - h32 - line - 6).max(my) + line;
    Rect { x: x as i16, y: y as i16, w, h }
}

/// Closes any open picker. Returns true if it was the same kind (so this call just toggles it off).
fn single_instance_toggle(kind: &str) -> bool {
    if let Some((pid, old)) = groups::showing() {
        // a picker opened over its popup by Print (`Xc::global_key`): the popup stays, and keeps the file
        if pid == std::os::unix::process::parent_id() {
            return false;
        }
        if pid != std::process::id() {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
            let _ = std::fs::remove_file(groups::pidfile());
            if old == kind {
                return true;
            }
        }
    }
    groups::write_pidfile(kind);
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
    fn each_group_has_its_spot() {
        let mut cfg = Config::default();
        (cfg.bar.height, cfg.i3.gaps) = (35, 5);
        let mon = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let at = |g, pill, cfg: &Config, w, h| {
            let r = spot(g, pill, mon, cfg, w, h);
            (r.x, r.y)
        };
        use groups::{COMPUTER, CONTROLS, START, TIME, TODAY};
        // whether the bar said where its pills are or not
        for (today, sys, status, clock) in [(None, None, None, None), (Some(133), Some(960), Some(1500), Some(1790))] {
            assert_eq!(at(TODAY, today, &cfg, 460, 364), (6, 77));
            assert_eq!(at(COMPUTER, sys, &cfg, 600, 644), (660, 77));
            assert_eq!(at(COMPUTER, sys, &cfg, 780, 620), (660, 77)); // Storage: the same left edge
            assert_eq!(at(CONTROLS, status, &cfg, 356, 776), (1558, 41)); // no line
            assert_eq!(at(TIME, clock, &cfg, 780, 520), (1134, 77));
        }
        assert_eq!(at(START, Some(20), &cfg, 520, 400), (700, 252));
        // the system pill moved to the right of the bar: its popups go with it
        assert_eq!(at(COMPUTER, Some(1500), &cfg, 600, 644).0, 1314);
        cfg.bar.position = "bottom".into();
        assert_eq!(at(TODAY, None, &cfg, 460, 364), (6, 1080 - 41 - 364));
        // taller than what's left: it stays on the screen
        assert_eq!(at(START, None, &cfg, 900, 918).1, 156);
    }

    /// Settings › Comfort at 130 %, in a process of its own (the size is for the whole program).
    /// DUSK_LARGER_PICS=dir also draws the launcher and the clock.
    #[test]
    fn larger_popups() {
        if std::env::var_os("DUSK_LARGER").is_none() {
            let me = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "tests::larger_popups"]).env("DUSK_LARGER", "1").output().unwrap();
            assert!(me.status.success(), "{}", String::from_utf8_lossy(&me.stdout));
            return;
        }
        let mut cfg = Config::default();
        (cfg.bar.height, cfg.i3.gaps, cfg.comfort.size) = (35, 5, 130);
        dusk_core::x::comfort(&cfg);
        let mon = Rect { x: 0, y: 0, w: 1476, h: 830 };
        // under the 46 pixels of the bar, its line between them
        let r = spot(groups::TODAY, None, mon, &cfg, 460, 364);
        assert_eq!((r.x, r.y), (6, 36 + 6 + 36));
        assert_eq!(spot(groups::TIME, None, mon, &cfg, 384, 600).x, 1476 - 6 - 384);
        let pics = std::env::var("DUSK_LARGER_PICS").ok();
        if let Some(d) = &pics {
            std::env::set_var("DUSK_LAUNCHER_PNG", d);
            crate::list::launcher_tests::pictures();
        }
        // the clock is too tall for that: as large as fits
        fit(Rect { h: 830 - 36, ..mon }, 384.0, 879.0 + groups::LINE);
        assert!(dusk_core::x::scale() > 1.1 && dusk_core::x::px(879.0 + groups::LINE) + 46 <= 1080);
        if let Some(d) = &pics {
            std::env::set_var("DUSK_CLOCK_PNG", format!("{d}/clock.png"));
            crate::panels::tests::picture();
        }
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
