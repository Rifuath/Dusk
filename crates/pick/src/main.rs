//! dusk-pick — small popup pickers.
//!
//!   dusk-pick apps | wifi | bluetooth | audio | power | calendar | clock | screenshot | quick
//!             | emoji | clip | windows | color | keys | notes | drop | send [FILE…] | tray | vault | updates | packages
//!             [--x N] [--y N] [--up] [--mode screen|area|5|10]
//!
//! Each picker is a short-lived process: it opens, you choose, it exits. Nothing stays
//! resident, so pickers cost zero power when closed.

mod calc;
mod calendar;
mod confirm;
mod color;
mod drop;
mod clip;
mod clipdata;
mod emoji;
mod emojidata;
mod keyparse;
mod keys;
mod list;
mod lsend;
mod notes;
mod packages;
mod panels;
mod power;
mod hotspot;
mod qr;
mod question;
mod quick;
mod shot;
mod sources;
mod secret;
mod switch;
mod vault;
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

const USAGE: &str = "usage: dusk-pick <apps|wifi|bluetooth|audio|power|calendar|clock|screenshot|quick|emoji|clip|windows|color|keys|notes|drop|confirm|send|tray|vault|updates|packages> [--x N] [--y N] [--up] [--mode screen|area|5|10|color]";

fn main() {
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
    // a background job's question: stays up whatever other popups open or close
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
        // search, install, uninstall; what's installing in the background
        "packages" | "pkg" | "install" => packages::run(xc, &cfg, &args),
        // waiting updates and the Arch news
        "updates" | "update" => updates::run(xc, &cfg, &args),
        // the password vault (Bitwarden, through rbw)
        "vault" | "passwords" | "pass" => vault::run(xc, &cfg, &args),
        "emoji" => emoji::run(xc, &cfg),
        "clip" | "clipboard" => clip::run(xc, &cfg),
        "windows" | "switch" => switch::run(xc, &cfg),
        "keys" | "shortcuts" | "help" => keys::run(xc, &cfg),
        "notes" | "notifications" | "history" => notes::run(xc, &cfg),
        _ => {
            eprintln!("{USAGE}");
            Ok(())
        }
    }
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
