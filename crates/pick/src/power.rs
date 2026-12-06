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
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};

const W: f64 = 480.0;
const H: f64 = 212.0;
const PAD: f64 = 16.0;
const HEAD: f64 = 44.0;
const TILE_Y: f64 = PAD + HEAD + 14.0;
const TILE_H: f64 = 96.0;
const TGAP: f64 = 8.0;

struct Action {
    icon: &'static str,
    label: &'static str,
    /// What the confirm asks ("Restart?").
    ask: &'static str,
    cmd: &'static str,
    confirm: bool,
}

// Locking goes through logind → xss-lock → your configured locker (dusk-lock or i3lock), so
// suspend locks too, without racing.
const ACTIONS: [Action; 5] = [
    Action { icon: "\u{f033e}", label: "Lock", ask: "", cmd: "loginctl lock-session", confirm: false },
    Action { icon: "\u{f04b2}", label: "Suspend", ask: "", cmd: "systemctl suspend", confirm: false },
    Action { icon: "\u{f0343}", label: "Log out", ask: "Log out?", cmd: "i3-msg exit", confirm: true },
    Action { icon: "\u{f0709}", label: "Restart", ask: "Restart?", cmd: "systemctl reboot", confirm: true },
    Action { icon: "\u{f0425}", label: "Shut down", ask: "Shut down?", cmd: "systemctl poweroff", confirm: true },
];

fn colour(p: &Palette, i: usize) -> Rgb {
    [p.lavender, p.blue, p.yellow, p.peach, p.red][i]
}

fn tile_w() -> f64 {
    (W - PAD * 2.0 - TGAP * 4.0) / 5.0
}

fn tile_at(x: f64, y: f64) -> Option<usize> {
    if !(TILE_Y..TILE_Y + TILE_H).contains(&y) || x < PAD {
        return None;
    }
    let i = ((x - PAD) / (tile_w() + TGAP)) as usize;
    let inside = (x - PAD) - i as f64 * (tile_w() + TGAP) <= tile_w();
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
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let bold = font.bold();
    let small = font.sized(0.85);
    let big_icon = font.sized(1.9);
    let rect = place(&xc, args, W as u16, H as u16);
    let (win, gc) = xc.popup(rect, "dusk power")?;
    let keymap = Keymap::load(&xc)?;
    let name = user_name();
    let mut sub = uptime();
    if let Some(b) = sys::battery() {
        sub += &format!(" · battery {}%{}", b.percent, if b.charging { ", charging" } else { "" });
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
            x::panel_bg(&cr, W, H, p.base, p.surface1);
            x::set(&cr, p.lavender.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
            cr.stroke()?;

            // header: avatar, name, uptime · battery
            let (ax, ay, ar) = (PAD + 20.0, PAD + HEAD / 2.0, 20.0);
            x::set(&cr, p.accent);
            cr.arc(ax, ay, ar, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            bold.sized(1.25).draw_centered(&cr, &initial, ax, ay, p.crust);
            bold.draw(&cr, &name, ax + ar + 12.0, ay - 9.0, p.text);
            small.draw(&cr, &sub, ax + ar + 12.0, ay + 10.0, p.overlay1);
            // close hint, top right
            let (kw, _) = small.measure(&cr, "Esc");
            let (cw, _) = small.measure(&cr, "close");
            let kx = W - PAD - cw - 6.0 - kw - 10.0;
            fill_rounded(&cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
            small.draw(&cr, "Esc", kx + 5.0, ay, p.subtext1);
            small.draw(&cr, "close", kx + kw + 16.0, ay, p.overlay1);

            // tiles
            let tw = tile_w();
            for (i, a) in ACTIONS.iter().enumerate() {
                let tx = PAD + i as f64 * (tw + TGAP);
                let c = colour(&p, i);
                let on = i == sel;
                let ask = armed == Some(i);
                let bg = if ask { c.mix(p.base, 0.55) } else if on { p.surface0 } else { p.mantle };
                fill_rounded(&cr, tx, TILE_Y, tw, TILE_H, 14.0, bg);
                if on && !ask {
                    x::set(&cr, c.mix(p.base, 0.35));
                    cr.set_line_width(1.5);
                    x::rounded(&cr, tx + 0.75, TILE_Y + 0.75, tw - 1.5, TILE_H - 1.5, 14.0);
                    cr.stroke()?;
                }
                // icon in a soft circle of its colour
                let (icx, icy) = (tx + tw / 2.0, TILE_Y + 38.0);
                x::set(&cr, if ask { p.crust.mix(c, 0.25) } else { c.mix(bg, if on { 0.78 } else { 0.85 }) });
                cr.arc(icx, icy, 22.0, 0.0, std::f64::consts::TAU);
                cr.fill()?;
                big_icon.draw_centered(&cr, a.icon, icx, icy, if ask { c } else if on { c } else { c.mix(p.overlay2, 0.35) });
                let label = if ask { a.ask } else { a.label };
                let lf = if on || ask { &bold } else { &font };
                let (lw, _) = lf.measure(&cr, label);
                lf.draw(&cr, label, tx + (tw - lw) / 2.0, TILE_Y + 76.0, if ask { p.crust } else if on { p.text } else { p.subtext0 });
                // number key, top right of the tile
                let n = (i + 1).to_string();
                small.draw(&cr, &n, tx + tw - 14.0, TILE_Y + 12.0, if ask { p.crust.mix(c, 0.4) } else { p.overlay0 });
            }

            // what the keys do now
            let fy = H - PAD / 2.0 - 8.0;
            let (line, c) = match (armed, &busy) {
                // logging out / restarting / shutting down ends the background install
                (Some(i), Some(b)) if i >= 2 => (format!("{b} is still running: it stops · ⏎ again anyway"), p.peach),
                (Some(i), _) => (format!("⏎ again to {} · Esc cancel", ACTIONS[i].label.to_lowercase()), colour(&p, i)),
                (None, Some(b)) => (format!("{b} is running in the background"), p.overlay1),
                (None, None) => ("h / l move · ⏎ choose · 1–5 pick".to_string(), p.overlay0),
            };
            let (lw, _) = small.measure(&cr, &line);
            small.draw_clipped(&cr, &line, ((W - lw) / 2.0).max(PAD), fy, W - PAD * 2.0, c);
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
        let ev = xc.conn.wait_for_event()?;
        let before = (sel, armed);
        match ev {
            Event::Expose(_) => draw(sel, armed)?,
            Event::KeyPress(e) => match keymap.lookup(e.detail, e.state) {
                (Key::Escape | Key::Char('q'), _) if armed.is_some() => armed = None,
                (Key::Escape | Key::Char('q'), _) => break,
                (Key::Char('c' | '['), true) => break,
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
        assert_eq!(tile_at(PAD + 1.0, TILE_Y + 10.0), Some(0));
        assert_eq!(tile_at(PAD + 4.0 * (tw + TGAP) + tw - 1.0, TILE_Y + 10.0), Some(4));
        assert_eq!(tile_at(PAD + tw + TGAP / 2.0, TILE_Y + 10.0), None); // the gap
        assert_eq!(tile_at(PAD + 1.0, TILE_Y - 2.0), None);
    }
}
