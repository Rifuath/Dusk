//! A small "are you sure?" popup: an icon, a title, a line of text, Cancel and an action
//! button. `dusk-pick confirm --title T --text X --ok Eject --cmd CMD [--icon GLYPH]` runs
//! CMD (through sh) only when the action is chosen.
//!
//!   Enter / y   do it        Esc / q / n   cancel        h l / Tab   switch button

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::Config;

const W: f64 = 320.0;
const H: f64 = 132.0;
const PAD: f64 = 16.0;
const BTN_H: f64 = 32.0;

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let bold = font.bold();
    let small = font.sized(0.9);
    let icon_f = font.sized(1.5);
    let title = args.title.clone().unwrap_or_else(|| "Are you sure?".into());
    let text = args.text.clone().unwrap_or_default();
    let ok = args.ok.clone().unwrap_or_else(|| "OK".into());
    let icon = args.icon.clone().unwrap_or_else(|| "\u{f0026}".into());
    let rect = place(&xc, args, W as u16, H as u16);
    let (win, gc) = xc.popup(rect, "dusk confirm")?;
    let keymap = Keymap::load(&xc)?;

    let bw = 96.0;
    let by = H - PAD - BTN_H;
    let ok_r = (W - PAD - bw, by, bw, BTN_H);
    let cancel_r = (ok_r.0 - 8.0 - bw, by, bw, BTN_H);
    let inside = |r: (f64, f64, f64, f64), x: f64, y: f64| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;

    // which button has the focus (true = the action) and which is under the pointer
    let mut on_ok = true;
    let mut hover: Option<bool> = None;
    let draw = |on_ok: bool, hover: Option<bool>| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            x::panel_bg(&cr, W, H, p.base, p.surface1);
            // icon in a soft peach circle, then the title and the text
            let (icx, icy) = (PAD + 18.0, PAD + 18.0);
            x::set(&cr, p.peach.mix(p.base, 0.8));
            cr.arc(icx, icy, 18.0, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            icon_f.draw_centered(&cr, &icon, icx, icy, p.peach);
            let tx = PAD + 48.0;
            bold.draw_clipped(&cr, &title, tx, PAD + 9.0, W - tx - PAD, p.text);
            small.draw_clipped(&cr, &text, tx, PAD + 29.0, W - tx - PAD, p.subtext0);
            for (is_ok, r, label) in [(false, cancel_r, "Cancel"), (true, ok_r, ok.as_str())] {
                let focused = on_ok == is_ok;
                let hot = hover == Some(is_ok);
                let (bg, fg) = match (is_ok, focused || hot) {
                    (true, true) => (if hot { p.peach.mix(p.text, 0.15) } else { p.peach }, p.crust),
                    (true, false) => (p.peach.mix(p.base, 0.75), p.peach),
                    (false, true) => (p.surface1, p.text),
                    (false, false) => (p.surface0, p.subtext0),
                };
                fill_rounded(&cr, r.0, r.1, r.2, r.3, 9.0, bg);
                let f = if is_ok { &bold } else { &font };
                let (lw, _) = f.measure(&cr, label);
                f.draw(&cr, label, r.0 + (r.2 - lw) / 2.0, r.1 + r.3 / 2.0, fg);
            }
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(on_ok, hover)?;
    let mut go = false;
    loop {
        let ev = xc.conn.wait_for_event()?;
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
