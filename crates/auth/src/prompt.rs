//! The password popup: what's asking and for what, the command it wants to run, your password,
//! Cancel and Allow. It grabs the keyboard while open, so nothing else sees what you type. It
//! opens in the middle of the screen, with everything but the bar dimmed behind it.
//!
//!   ⏎ allow · Esc cancel · Ctrl+U clear

use crate::helper::Outcome;
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{BtnKind, FieldState, Kit, BTN, EDGE, FOOT, G_ALERT};
use dusk_core::x::{self, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{Config, Rgb};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 440.0;
/// With one line of why; a second one makes it taller.
const H: f64 = 320.0;
const LINE: f64 = 17.0;
const BTN_W: f64 = 104.0;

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

fn cancel_btn(h: f64) -> (f64, f64, f64, f64) {
    (W - EDGE - BTN_W * 2.0 - 8.0, h - FOOT - 16.0 - BTN, BTN_W, BTN)
}

fn allow_btn(h: f64) -> (f64, f64, f64, f64) {
    (W - EDGE - BTN_W, h - FOOT - 16.0 - BTN, BTN_W, BTN)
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

/// The popup as a picture.
#[allow(clippy::too_many_arguments)]
fn render(k: &Kit, req: &Request, why: &[String], h: f64, pass: &str, status: &Status, caps: bool, hover: Option<bool>) -> Res<cairo::ImageSurface> {
    let p = &k.p;
    let surf = x::new_surface(W as u16, h as u16);
    let cr = cairo::Context::new(&surf)?;
    let tone = if req.admin { p.peach } else { p.accent };
    k.frame_in(&cr, W, h, if req.admin { tone } else { p.lavender }.mix(p.base, 0.35));

    // ---- what, who and why
    k.head(&cr, W, req.icon, tone, &req.title, why.first().map(String::as_str).unwrap_or(""), "");
    if let Some(app) = &req.app {
        let tx = 72.0 + k.t.measure(&cr, &req.title).0 + 10.0;
        k.s.draw_clipped(&cr, app, tx, 29.0, W - EDGE - tx, k.quiet);
    }
    for (i, l) in why.iter().enumerate().skip(1) {
        k.s.draw_clipped(&cr, l, 72.0, 49.0 + i as f64 * LINE, W - 72.0 - EDGE, k.quiet);
    }
    let y = h - H;

    // ---- the command (pkexec), or the action's id
    k.card(&cr, EDGE, y + 76.0, W - EDGE * 2.0, 40.0);
    k.f.draw_clipped(&cr, &req.detail, EDGE + 12.0, y + 96.0, W - EDGE * 2.0 - 24.0, p.text);

    // ---- password
    k.s.draw(&cr, &req.label, EDGE, y + 140.0, p.subtext0);
    let st = match status {
        Status::Wrong(..) | Status::Broken(_) => FieldState::Wrong,
        Status::Checking => FieldState::Checking,
        Status::Idle => FieldState::Typing,
    };
    k.field_box(&cr, EDGE, y + 154.0, W - EDGE * 2.0, G_LOCK, st);
    let (tx, cy) = (EDGE + 38.0, y + 172.0);
    if *status == Status::Checking {
        k.f.draw(&cr, "Checking…", tx, cy, p.subtext0);
    } else {
        // calm dots, capped (the exact length isn't shown past the cap)
        let end = k.dots(&cr, tx, cy, pass.chars().count(), W - EDGE * 2.0 - 38.0 - 24.0);
        k.caret(&cr, end + 1.0, cy);
    }

    // ---- what happened (and Caps Lock, a likely reason for a wrong password)
    let and_caps = if caps { " · Caps Lock is on" } else { "" };
    let note: Option<(String, Rgb)> = match status {
        Status::Wrong(_, Some(m)) => Some((format!("{m}{and_caps}"), p.red)),
        Status::Wrong(1, None) => Some((format!("Wrong password, try again{and_caps}"), p.red)),
        Status::Wrong(k, None) => Some((format!("Wrong password, {k} tries so far{and_caps}"), p.red)),
        Status::Broken(m) => Some((m.clone(), p.red)),
        Status::Idle if caps => Some(("Caps Lock is on".into(), p.peach)),
        _ => None,
    };
    if let Some((m, c)) = note {
        k.f.draw_centered(&cr, G_ALERT, EDGE + 6.0, y + 208.0, c);
        k.s.draw_clipped(&cr, &m, EDGE + 18.0, y + 208.0, W - EDGE * 2.0 - 18.0, c);
    }

    k.btn(&cr, cancel_btn(h), "Cancel", BtnKind::Plain, hover == Some(false), false);
    let ready = !pass.is_empty() && *status != Status::Checking;
    k.btn(&cr, allow_btn(h), &req.ok, if ready { BtnKind::Main } else { BtnKind::Off }, ready && hover == Some(true), false);
    let ok = req.ok.to_lowercase();
    k.foot(&cr, W, h, if req.admin { "Forgotten as soon as it's used" } else { "" }, p.subtext0, &[("⏎", &ok), ("Esc", "cancel")]);
    drop(cr);
    Ok(surf)
}

/// Ask until `check` accepts what was typed (returns it), or until you cancel or the caller
/// does (None).
pub fn ask(req: &Request, cancelled: &AtomicBool, check: &mut dyn FnMut(&str) -> Outcome) -> Res<Option<String>> {
    let cfg = Config::load();
    x::comfort(&cfg);
    let k = Kit::new(&cfg);
    let msg = if req.message.trim().is_empty() { "An app wants to change your system." } else { req.message.trim() };
    let why = {
        let s = x::new_surface(4, 4);
        wrap(&cairo::Context::new(&s)?, &k.s, msg, W - 72.0 - EDGE, 2)
    };
    let more = (why.len().max(1) - 1) as f64 * LINE;
    let h = H + more;

    // other Dusk popups (Packages) let go of the keyboard while this is up
    let _open = dusk_core::sys::prompt_open();
    let xc = Arc::new(Xc::connect()?);
    let mon = xc.room(W, h);
    // everything else goes dark (other popups too), the bar stays; then the popup on top
    let dim = crate::backdrop::open(&xc, &cfg).unwrap_or_default();
    // in the middle of the screen
    let rect = Rect {
        x: mon.x + ((mon.w as f64 - W) / 2.0) as i16,
        y: mon.y + ((mon.h as f64 - h) / 2.0) as i16,
        w: W as u16,
        h: h as u16,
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
    // Caps Lock goes off when its key is let go, so hear about that too
    let events = EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION | EventMask::STRUCTURE_NOTIFY;
    xc.conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().event_mask(events))?;
    let mut caps = xc.caps_lock();
    let mut hover: Option<bool> = None;
    let draw = |pass: &str, status: &Status, caps: bool, hover: Option<bool>| -> Res<()> {
        let surf = render(&k, req, &why, h, pass, status, caps, hover)?;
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
        // another popup held the keyboard when this opened: keep asking for it, moving mouse or not
        if !grabbed {
            grabbed = xc.try_grab(win).unwrap_or(false);
        }
        let ev = match rx.recv_timeout(Duration::from_millis(if grabbed { 150 } else { 10 })) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let mut submit = false;
        // a click on a key of the key line presses it
        let Some(ev) = xc.mine(ev) else { continue };
        match k.clicks(&keymap, ev) {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                caps = xc.caps_lock();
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
            Event::KeyRelease(_) => {
                let now = xc.caps_lock();
                if now == caps {
                    continue;
                }
                caps = now;
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if e.detail == 1 && inside(cancel_btn(h), x, y) {
                    break;
                }
                if e.detail == 1 && inside(allow_btn(h), x, y) {
                    submit = true;
                }
            }
            Event::MotionNotify(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                hover = if inside(allow_btn(h), x, y) {
                    Some(true)
                } else if inside(cancel_btn(h), x, y) {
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
            caps = xc.caps_lock();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// DUSK_AUTH_PNG=dir cargo test -p dusk-auth pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_AUTH_PNG") else { return };
        let k = Kit::new(&Config::load());
        let req = Request {
            title: "Admin rights needed".into(),
            app: Some("kitty".into()),
            message: "A command wants to change your system".into(),
            detail: "$ pacman -Syu".into(),
            label: "Password for archy".into(),
            ok: "Allow".into(),
            icon: SHIELD,
            admin: true,
            error: None,
        };
        let one = vec![req.message.clone()];
        let two = vec!["Authentication is needed to run a program as".to_string(), "another user on this computer".to_string()];
        let save = |s: cairo::ImageSurface, n: &str| s.write_to_png(&mut std::fs::File::create(format!("{out}/{n}.png")).unwrap()).unwrap();
        save(render(&k, &req, &one, H, "example1", &Status::Idle, true, None).unwrap(), "1-admin");
        save(render(&k, &req, &two, H + LINE, "", &Status::Wrong(2, None), true, None).unwrap(), "2-wrong");
        let vault = Request { title: "Unlock Bitwarden".into(), app: None, detail: "alex@example.com".into(), label: "Master password".into(), ok: "Unlock".into(), icon: G_LOCK, admin: false, ..req };
        save(render(&k, &vault, &["Your passwords are locked".to_string()], H, "", &Status::Checking, false, None).unwrap(), "3-vault");
    }
}
