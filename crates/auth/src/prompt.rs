//! The password popup: what's asking and for what, the command it wants to run, your password,
//! Cancel and Allow. It grabs the keyboard while open, so nothing else sees what you type. It
//! opens in the middle of the screen, with everything but the bar dimmed behind it.
//!
//!   ⏎ allow · Esc cancel · Ctrl+U clear

use crate::helper::Outcome;
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{Config, Rgb};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 440.0;
const H: f64 = 300.0;
const PAD: f64 = 20.0;
const BTN_W: f64 = 104.0;
const BTN_H: f64 = 34.0;

const G_SHIELD: &str = "\u{f099d}";
const G_LOCK: &str = "\u{f033e}";

/// What the popup asks. Used for admin rights (polkit) and for unlocking the password
/// vault (pinentry).
pub struct Request {
    /// "Admin rights needed", "Unlock Bitwarden".
    pub title: String,
    /// The program asking ("artcraft-launcher"), shown after the title.
    pub app: Option<String>,
    /// A sentence or two under the title.
    pub message: String,
    /// The box under it: the command (mono) or an account.
    pub detail: String,
    /// The label over the field ("Password for rifey", "Master password").
    pub label: String,
    /// The action button ("Allow", "Unlock").
    pub ok: String,
    pub icon: &'static str,
    /// Admin prompts are peach (they change the system); everything else uses the accent.
    pub admin: bool,
    /// Shown in red from the start (a retry: "Wrong password").
    pub error: Option<String>,
}

/// The shield, for admin rights.
pub const SHIELD: &str = G_SHIELD;

#[derive(PartialEq)]
enum Status {
    Idle,
    Checking,
    Wrong(u32, Option<String>),
    Broken(String),
}

fn cancel_btn() -> (f64, f64, f64, f64) {
    (W - PAD - BTN_W * 2.0 - 8.0, H - PAD - BTN_H, BTN_W, BTN_H)
}

fn allow_btn() -> (f64, f64, f64, f64) {
    (W - PAD - BTN_W, H - PAD - BTN_H, BTN_W, BTN_H)
}

fn inside(r: (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// Split `text` into at most `n` lines that fit `width`; the last one is cut with "…".
fn wrap(cr: &cairo::Context, f: &Font, text: &str, width: f64, n: usize) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let try_ = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if f.measure(cr, &try_).0 <= width || cur.is_empty() {
            cur = try_;
        } else {
            lines.push(std::mem::replace(&mut cur, word.to_string()));
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.len() > n {
        let rest = lines[n - 1..].join(" ");
        lines.truncate(n - 1);
        lines.push(rest);
    }
    lines
}

/// Ask until `check` accepts what was typed (returns it), or until you cancel or the caller
/// does (None).
pub fn ask(req: &Request, cancelled: &AtomicBool, check: &mut dyn FnMut(&str) -> Outcome) -> Res<Option<String>> {
    let cfg = Config::load();
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let bold = font.bold();
    let big = bold.sized(1.15);
    let small = font.sized(0.9);
    let icon = font.sized(1.8);
    let mono = Font::new(&format!("{} {}", cfg.font_parts().0, (cfg.font_parts().1 * 0.95).round()));

    // other Dusk popups (Packages) let go of the keyboard while this is up
    let _open = dusk_core::sys::prompt_open();
    let xc = Arc::new(Xc::connect()?);
    let mon = xc.primary_monitor();
    // everything else goes dark (other popups too), the bar stays; then the popup on top
    let dim = crate::backdrop::open(&xc, &cfg).unwrap_or_default();
    // in the middle of the screen
    let rect = Rect {
        x: mon.x + ((mon.w as f64 - W) / 2.0) as i16,
        y: mon.y + ((mon.h as f64 - H) / 2.0) as i16,
        w: W as u16,
        h: H as u16,
    };
    let (win, gc) = xc.popup(rect, "dusk auth")?;
    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel::<Event>();
    {
        let xc = xc.clone();
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(e).is_err() {
                    break;
                }
            }
        });
    }

    let mut pass = String::new();
    let mut status = match &req.error {
        Some(e) => Status::Broken(e.clone()),
        None => Status::Idle,
    };
    let mut caps = false;
    let mut hover: Option<bool> = None;
    let draw = |pass: &str, status: &Status, caps: bool, hover: Option<bool>| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            x::panel_bg(&cr, W, H, p.base, p.surface1);
            let tone = if req.admin { p.peach } else { p.accent };
            x::set(&cr, tone.mix(p.base, 0.45));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
            cr.stroke()?;

            // ---- shield, title, polkit's sentence
            let (ix, iy) = (PAD + 24.0, PAD + 24.0);
            x::set(&cr, tone.mix(p.base, 0.8));
            cr.arc(ix, iy, 24.0, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            icon.draw_centered(&cr, req.icon, ix, iy, tone);
            let tx = PAD + 62.0;
            let tw = big.draw(&cr, &req.title, tx, PAD + 12.0, p.text);
            if let Some(app) = &req.app {
                small.draw_clipped(&cr, &format!("· {app}"), tx + tw + 8.0, PAD + 12.0, W - PAD - tx - tw - 8.0, p.overlay1);
            }
            let msg = if req.message.trim().is_empty() { "An app wants to make changes to the system." } else { req.message.trim() };
            for (i, l) in wrap(&cr, &small, msg, W - tx - PAD, 2).iter().enumerate() {
                small.draw_clipped(&cr, l, tx, PAD + 34.0 + i as f64 * 16.0, W - tx - PAD, p.subtext0);
            }

            // ---- the command (pkexec), or the action's id
            let by = 96.0;
            fill_rounded(&cr, PAD, by, W - PAD * 2.0, 36.0, 10.0, p.mantle);
            mono.draw_clipped(&cr, &req.detail, PAD + 12.0, by + 18.0, W - PAD * 2.0 - 24.0, if req.detail.starts_with("$ ") { p.text } else { p.subtext1 });

            // ---- password
            small.draw(&cr, &req.label, PAD + 2.0, 152.0, p.subtext1);
            let (py, ph) = (164.0, 40.0);
            let edge = match status {
                Status::Wrong(..) | Status::Broken(_) => p.red,
                Status::Checking => p.yellow,
                Status::Idle if !pass.is_empty() => p.accent,
                Status::Idle => p.surface2,
            };
            fill_rounded(&cr, PAD, py, W - PAD * 2.0, ph, ph / 2.0, p.mantle);
            x::set(&cr, edge);
            cr.set_line_width(1.5);
            x::rounded(&cr, PAD + 0.75, py + 0.75, W - PAD * 2.0 - 1.5, ph - 1.5, ph / 2.0 - 0.75);
            cr.stroke()?;
            let cy = py + ph / 2.0;
            font.sized(1.15).draw_centered(&cr, G_LOCK, PAD + 22.0, cy, if pass.is_empty() { p.overlay1 } else { edge });
            let dx = PAD + 42.0;
            let n = pass.chars().count();
            if n == 0 {
                font.draw(&cr, if *status == Status::Checking { "Checking…" } else { "Password" }, dx, cy, p.overlay0);
            } else {
                // calm dots, capped (the exact length isn't shown past the cap)
                x::set(&cr, p.text);
                for i in 0..n.min(((W - PAD - 16.0 - dx) / 13.0) as usize) {
                    cr.arc(dx + 4.0 + i as f64 * 13.0, cy, 3.6, 0.0, std::f64::consts::TAU);
                    cr.fill()?;
                }
            }

            // ---- what happened
            let note: Option<(String, Rgb)> = match status {
                Status::Wrong(_, Some(m)) => Some((m.clone(), p.red)),
                Status::Wrong(1, None) => Some(("Wrong password, try again".into(), p.red)),
                Status::Wrong(k, None) => Some((format!("Wrong password ({k} tries)"), p.red)),
                Status::Broken(m) => Some((m.clone(), p.red)),
                Status::Checking => Some(("Checking…".into(), p.yellow)),
                Status::Idle if caps => Some(("Caps Lock is on".into(), p.peach)),
                Status::Idle => None,
            };
            if let Some((m, c)) = note {
                small.draw_clipped(&cr, &m, PAD + 4.0, py + ph + 16.0, W - PAD * 2.0 - BTN_W * 2.0, c);
            }

            // ---- buttons
            for (allow, r, label) in [(false, cancel_btn(), "Cancel"), (true, allow_btn(), req.ok.as_str())] {
                let hot = hover == Some(allow);
                let (bg, fg) = match (allow, pass.is_empty()) {
                    (true, false) => (if hot { p.accent.mix(p.text, 0.15) } else { p.accent }, p.crust),
                    (true, true) => (p.surface0, p.overlay1),
                    (false, _) => (if hot { p.surface1 } else { p.surface0 }, p.text),
                };
                fill_rounded(&cr, r.0, r.1, r.2, r.3, 10.0, bg);
                let f = if allow { &bold } else { &font };
                let (lw, _) = f.measure(&cr, label);
                f.draw(&cr, label, r.0 + (r.2 - lw) / 2.0, r.1 + r.3 / 2.0, fg);
            }
            small.draw(&cr, &format!("⏎ {} · Esc cancel", req.ok.to_lowercase()), PAD + 2.0, H - PAD - BTN_H / 2.0, p.overlay0);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(&pass, &status, caps, hover)?;
    let mut ok = false;
    let mut grabbed = xc.try_grab(win).unwrap_or(false);
    loop {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        let ev = match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => {
                // another popup held the keyboard when this opened: keep asking for it
                if !grabbed {
                    grabbed = xc.try_grab(win).unwrap_or(false);
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let mut submit = false;
        match ev {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                caps = e.state.contains(KeyButMask::LOCK);
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                match k {
                    Key::Escape => break,
                    Key::Char('c' | '[') if ctrl => break,
                    Key::Enter => submit = true,
                    Key::Backspace => {
                        pass.pop();
                    }
                    Key::Char('u') if ctrl => pass.clear(),
                    Key::Char(c) if !ctrl && pass.len() < 512 => {
                        pass.push(c);
                        if matches!(status, Status::Wrong(..) | Status::Broken(_)) && pass.chars().count() == 1 {
                            // keep the count of tries, drop the red
                            status = match status {
                                Status::Wrong(k, _) => Status::Wrong(k, None),
                                s => s,
                            };
                        }
                    }
                    _ => {}
                }
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if e.detail == 1 && inside(cancel_btn(), x, y) {
                    break;
                }
                if e.detail == 1 && inside(allow_btn(), x, y) {
                    submit = true;
                }
            }
            Event::MotionNotify(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                hover = if inside(allow_btn(), x, y) {
                    Some(true)
                } else if inside(cancel_btn(), x, y) {
                    Some(false)
                } else {
                    None
                };
            }
            _ => continue,
        }
        if submit && !pass.is_empty() {
            let tries = match status {
                Status::Wrong(k, _) => k,
                _ => 0,
            };
            status = Status::Checking;
            draw("", &status, caps, hover)?;
            let outcome = check(&pass);
            match outcome {
                Outcome::Ok => {
                    ok = true;
                    break;
                }
                Outcome::Wrong(m) => status = Status::Wrong(tries + 1, m),
                Outcome::Broken(m) => status = Status::Broken(format!("Couldn't check it: {m}")),
            }
            pass.clear();
            // events that arrived while checking (keys typed in the wait) are dropped
            while rx.try_recv().is_ok() {}
        }
        draw(&pass, &status, caps, hover)?;
    }
    let _ = xc.conn.destroy_window(win);
    crate::backdrop::close(&xc, &dim);
    if ok {
        return Ok(Some(pass));
    }
    pass.clear();
    Ok(None)
}
