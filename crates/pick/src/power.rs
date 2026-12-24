//! Power menu: who's logged in and for how long, then five big tiles (Lock, Suspend, Log out,
//! Restart, Shut down).
//!
//!   h l / ← → / Tab   move            1–5          that tile
//!   Enter / Space     choose          Esc / q      close (or cancel a confirm)
//! Log out, Restart and Shut down ask first: the tile turns into "Restart?" and a second
//! press does it; moving away or Esc cancels. The mouse works too (hover, click twice).

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, Kit, EDGE, FOOT, TOP};
use dusk_core::x::{self, Key, Keymap, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};

const W: f64 = 480.0;
const TILE_Y: f64 = TOP;
const TILE_H: f64 = 96.0;
const TGAP: f64 = 8.0;
const H: f64 = TILE_Y + TILE_H + 16.0 + FOOT;

const KEYS: &[ui::Keys] = &[
    ("Move", &[("h/l", "left, right"), ("j/k", "right, left"), ("Tab", "next"), ("g/G", "first, last")]),
    ("Power", &[("⏎", "do it"), ("1", "lock"), ("2", "suspend"), ("3", "log out"), ("4", "restart"), ("5", "shut down")]),
    ("Anywhere", ui::ANYWHERE),
];

struct Action {
    icon: &'static str,
    label: &'static str,
    /// What choosing it does, for the key line.
    does: &'static str,
    /// What the confirm asks ("Restart?").
    ask: &'static str,
    cmd: &'static str,
    confirm: bool,
}

// Locking goes through logind → xss-lock → your configured locker (dusk-lock or i3lock), so
// suspend locks too, without racing.
const ACTIONS: [Action; 5] = [
    Action { icon: "\u{f033e}", label: "Lock", does: "Lock the screen", ask: "", cmd: "loginctl lock-session", confirm: false },
    Action { icon: "\u{f04b2}", label: "Suspend", does: "Sleep, and lock", ask: "", cmd: "systemctl suspend", confirm: false },
    Action { icon: "\u{f0343}", label: "Log out", does: "Close everything, back to the login", ask: "Log out?", cmd: "i3-msg exit", confirm: true },
    Action { icon: "\u{f0709}", label: "Restart", does: "Close everything and restart", ask: "Restart?", cmd: "systemctl reboot", confirm: true },
    Action { icon: "\u{f0425}", label: "Shut down", does: "Close everything and turn off", ask: "Shut down?", cmd: "systemctl poweroff", confirm: true },
];

fn colour(p: &Palette, i: usize) -> Rgb {
    [p.lavender, p.blue, p.yellow, p.peach, p.red][i]
}

fn tile_w() -> f64 {
    (W - EDGE * 2.0 - TGAP * 4.0) / 5.0
}

fn tile_at(x: f64, y: f64) -> Option<usize> {
    if !(TILE_Y..TILE_Y + TILE_H).contains(&y) || x < EDGE {
        return None;
    }
    let i = ((x - EDGE) / (tile_w() + TGAP)) as usize;
    let inside = (x - EDGE) - i as f64 * (tile_w() + TGAP) <= tile_w();
    (i < 5 && inside).then_some(i)
}

/// Your name for the header: the passwd "real name" when set, else the login name.
fn user_name() -> String {
    let user = std::env::var("USER").unwrap_or_default();
    let real = std::fs::read_to_string("/etc/passwd").ok().and_then(|pw| {
        pw.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.first() == Some(&user.as_str())).then(|| f.get(4).and_then(|g| g.split(',').next()).unwrap_or("").trim().to_string())
        })
    });
    match real {
        Some(r) if !r.is_empty() => r,
        _ => {
            let mut c = user.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_else(|| "You".into())
        }
    }
}

/// "up 3 h 12 min" from /proc/uptime.
fn uptime() -> String {
    let secs = std::fs::read_to_string("/proc/uptime").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(0.0) as u64;
    let (d, h, m) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60);
    match (d, h) {
        (0, 0) => format!("up {m} min"),
        (0, _) => format!("up {h} h {m} min"),
        _ => format!("up {d} d {h} h"),
    }
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let p = &k.p;
    let rect = place(&xc, cfg, args, W as u16, H as u16);
    let (win, gc) = xc.popup(rect, "dusk power")?;
    let keymap = Keymap::load(&xc)?;
    let name = user_name();
    let mut sub = uptime();
    if let Some(b) = sys::battery() {
        sub += &format!(" · battery {} %{}", b.percent, if b.charging { ", charging" } else { "" });
    }

    // a package still installing in the background stops with the session: say so
    let busy = dusk_pkg::busy().map(|j| j.title());
    let mut sel = 0usize;
    // a tile waiting for its second press
    let mut armed: Option<usize> = None;

    let draw = |sel: usize, armed: Option<usize>| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            k.frame(&cr, W, H);
            k.letter(&cr, (40.0, 38.0, 20.0), &name, p.accent, p.base);
            k.head_text(&cr, W, &name, &sub, "");
            let tw = tile_w();
            for (i, a) in ACTIONS.iter().enumerate() {
                let ask = armed == Some(i);
                let r = (EDGE + i as f64 * (tw + TGAP), TILE_Y, tw, TILE_H);
                k.tile(&cr, r, a.icon, if ask { a.ask } else { a.label }, &(i + 1).to_string(), colour(p, i), i == sel, ask);
            }

            // what will happen, and the keys
            let verb = ACTIONS[sel].label.to_lowercase();
            match (armed, &busy) {
                // logging out / restarting / shutting down ends the background install
                (Some(i), Some(b)) if i >= 2 => k.foot(&cr, W, H, &format!("{b} is still running: it stops"), p.peach, &[("⏎", "anyway"), ("Esc", "cancel")]),
                (Some(i), _) => k.foot(&cr, W, H, &format!("Press again to {verb}"), colour(p, i), &[("⏎", &verb), ("Esc", "cancel")]),
                (None, Some(b)) if sel >= 2 => k.foot(&cr, W, H, &format!("{b} is still running"), p.peach, &[("⏎", "do it"), ("?", "all keys")]),
                _ => k.foot(&cr, W, H, ACTIONS[sel].does, colour(p, sel), &[("⏎", "do it"), ("1-5", "pick"), ("?", "all keys")]),
            }
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    // choose tile i: the confirm ones need a second press
    let press = |i: usize, armed: &mut Option<usize>| -> Option<&'static str> {
        if ACTIONS[i].confirm && *armed != Some(i) {
            *armed = Some(i);
            None
        } else {
            Some(ACTIONS[i].cmd)
        }
    };

    draw(sel, armed)?;
    let mut run_cmd = None;
    loop {
        let Some(ev) = k.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        let before = (sel, armed);
        match ev {
            Event::Expose(_) => draw(sel, armed)?,
            Event::KeyPress(e) => match keymap.lookup(e.detail, e.state) {
                (Key::Escape | Key::Char('q'), _) if armed.is_some() => armed = None,
                (Key::Escape | Key::Char('q'), _) => break,
                (Key::Char('c' | '['), true) => break,
                (Key::Char('?'), _) => k.open_help(&xc, win, "Power", KEYS)?,
                (Key::Left | Key::Char('h') | Key::Char('k') | Key::Up, _) => sel = (sel + 4) % 5,
                (Key::Right | Key::Char('l') | Key::Char('j') | Key::Down | Key::Tab, _) => sel = (sel + 1) % 5,
                (Key::Home | Key::Char('g'), _) => sel = 0,
                (Key::End | Key::Char('G'), _) => sel = 4,
                (Key::Enter | Key::Char(' '), _) => {
                    if let Some(c) = press(sel, &mut armed) {
                        run_cmd = Some(c);
                        break;
                    }
                }
                (Key::Char(d @ '1'..='5'), _) => {
                    sel = d as usize - '1' as usize;
                    if let Some(c) = press(sel, &mut armed) {
                        run_cmd = Some(c);
                        break;
                    }
                }
                _ => {}
            },
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes
                }
                if e.detail == 1 {
                    if let Some(i) = tile_at(x, y) {
                        sel = i;
                        if let Some(c) = press(i, &mut armed) {
                            run_cmd = Some(c);
                            break;
                        }
                    }
                } else if e.detail == 3 {
                    armed = None;
                }
            }
            Event::MotionNotify(e) => {
                if let Some(i) = tile_at(e.event_x as f64, e.event_y as f64) {
                    sel = i;
                }
            }
            _ => {}
        }
        // moving off a tile that asked cancels it
        if armed.is_some() && armed != Some(sel) {
            armed = None;
        }
        if (sel, armed) != before {
            draw(sel, armed)?;
        }
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if let Some(c) = run_cmd {
        sys::spawn(c);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_are_found() {
        let tw = tile_w();
        assert_eq!(tile_at(EDGE + 1.0, TILE_Y + 10.0), Some(0));
        assert_eq!(tile_at(EDGE + 4.0 * (tw + TGAP) + tw - 1.0, TILE_Y + 10.0), Some(4));
        assert_eq!(tile_at(EDGE + tw + TGAP / 2.0, TILE_Y + 10.0), None); // the gap
        assert_eq!(tile_at(EDGE + 1.0, TILE_Y - 2.0), None);
    }
}
