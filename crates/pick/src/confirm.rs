//! A small "are you sure?" popup: an icon, a title, a line of text, Cancel and an action
//! button. `dusk-pick confirm --title T --text X --ok Eject --cmd CMD [--icon GLYPH]` runs
//! CMD (through sh) only when the action is chosen.
//!
//!   y   do it        Enter   the lit button (Cancel at first)        Esc / q / n   cancel

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{BtnKind, Kit, BTN, EDGE, FOOT, TOP};
use dusk_core::x::{self, Key, Keymap, Res, Xc};
use dusk_core::Config;

const W: f64 = 360.0;
const H: f64 = TOP + 8.0 + BTN + 20.0 + FOOT;

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let p = &k.p;
    let title = args.title.clone().unwrap_or_else(|| "Are you sure?".into());
    let text = args.text.clone().unwrap_or_default();
    let ok = args.ok.clone().unwrap_or_else(|| "OK".into());
    let icon = args.icon.clone().unwrap_or_else(|| "\u{f0026}".into());
    let rect = place(&xc, cfg, args, W as u16, H as u16);
    let (win, gc) = xc.popup(rect, "dusk confirm")?;
    let keymap = Keymap::load(&xc)?;

    let bw = 96.0;
    let by = TOP + 8.0;
    // the action's button grows with its words
    let ow = {
        let probe = x::new_surface(8, 8);
        let cr = cairo::Context::new(&probe)?;
        (k.b.measure(&cr, &ok).0 + 28.0).clamp(bw, W - EDGE * 2.0 - bw - 8.0)
    };
    let ok_r = (W - EDGE - ow, by, ow, BTN);
    let cancel_r = (ok_r.0 - 8.0 - bw, by, bw, BTN);
    let inside = |r: (f64, f64, f64, f64), x: f64, y: f64| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;

    // which button has the focus (true = the action) and which is under the pointer
    let mut on_ok = false;
    let mut hover: Option<bool> = None;
    let draw = |on_ok: bool, hover: Option<bool>| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            k.frame(&cr, W, H);
            k.head(&cr, W, &icon, p.peach, &title, &text, "");
            k.btn(&cr, cancel_r, "Cancel", BtnKind::Plain, hover == Some(false), !on_ok);
            k.btn(&cr, ok_r, &ok, BtnKind::Careful, hover == Some(true), on_ok);
            // the button names the act; the line says what Enter does now
            let act = ok.to_lowercase();
            if on_ok {
                k.foot(&cr, W, H, "", p.peach, &[("⏎", &act), ("n", "cancel")]);
            } else {
                k.foot(&cr, W, H, "", p.peach, &[("y", &act), ("⏎", "cancel")]);
            }
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(on_ok, hover)?;
    let mut go = false;
    loop {
        let Some(ev) = xc.mine(xc.conn.wait_for_event()?) else { continue };
        let ev = k.clicks(&keymap, ev);
        let before = (on_ok, hover);
        match ev {
            Event::Expose(_) => draw(on_ok, hover)?,
            Event::KeyPress(e) => match keymap.lookup(e.detail, e.state) {
                (Key::Escape | Key::Char('q' | 'n'), _) => break,
                (Key::Char('c' | '['), true) => break,
                (Key::Char('y'), _) => {
                    go = true;
                    break;
                }
                (Key::Enter | Key::Char(' '), _) => {
                    go = on_ok;
                    break;
                }
                (Key::Left | Key::Right | Key::Tab | Key::Char('h' | 'l'), _) => on_ok = !on_ok,
                _ => {}
            },
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside cancels
                }
                if e.detail == 1 && inside(ok_r, x, y) {
                    go = true;
                    break;
                }
                if e.detail == 1 && inside(cancel_r, x, y) {
                    break;
                }
            }
            Event::MotionNotify(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                hover = if inside(ok_r, x, y) { Some(true) } else if inside(cancel_r, x, y) { Some(false) } else { None };
            }
            _ => {}
        }
        if (on_ok, hover) != before {
            draw(on_ok, hover)?;
        }
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if go {
        if let Some(cmd) = &args.cmd {
            let _ = std::process::Command::new("sh").args(["-c", cmd]).spawn();
        }
    }
    Ok(())
}
