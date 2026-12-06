//! A question from a background job (pacman or yay asking something mid-install): Yes / No,
//! one of a list, or something to type. Prints the answer ("y" / "n", the choice's number,
//! the text); prints nothing when closed without one.
//!
//!   dusk-pick question --title "Installing obs-studio" --text "Import PGP key …?" --ok Yes --no No
//!   dusk-pick question --title T --text Q --choices "a\x1fb\x1fc" --default 1
//!   dusk-pick question --title T --text Q --input
//!
//! Yes/No:  y / n, h l / Tab move, ⏎ choose     List:  j k, 1–9, ⏎ choose     Text:  type, ⏎
//! Esc closes without answering (the job then takes the careful way: "no", or it stops).

use crate::Args;
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::Config;

const W: f64 = 440.0;
const PAD: f64 = 20.0;
const ROW: f64 = 34.0;
const BTN_W: f64 = 104.0;
const BTN_H: f64 = 34.0;
const G_ASK: &str = "\u{f02d7}";

enum Kind {
    YesNo,
    Choice(Vec<String>),
    Text,
}

/// Split `text` into lines that fit `width`.
fn wrap(cr: &cairo::Context, f: &Font, text: &str, width: f64) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let t = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if f.measure(cr, &t).0 <= width || cur.is_empty() {
            cur = t;
        } else {
            lines.push(std::mem::replace(&mut cur, word.to_string()));
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines.truncate(4);
    lines
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let bold = font.bold();
    let small = font.sized(0.88);
    let icon = font.sized(1.6);
    let title = args.title.clone().unwrap_or_else(|| "A question".into());
    let text = args.text.clone().unwrap_or_default();
    let kind = match (&args.choices, args.input) {
        (Some(c), _) => Kind::Choice(c.split('\u{1f}').map(String::from).filter(|s| !s.is_empty()).collect()),
        (None, true) => Kind::Text,
        _ => Kind::YesNo,
    };
    // other Dusk popups (Packages) let go of the keyboard while this is up
    let _open = dusk_core::sys::prompt_open();
    // measure the question to size the window
    let probe = x::new_surface(10, 10);
    let lines = wrap(&cairo::Context::new(&probe)?, &bold, &text, W - PAD * 2.0);
    let body_y = PAD + 52.0 + lines.len() as f64 * 20.0 + 10.0;
    let body_h = match &kind {
        Kind::Choice(o) => o.len().min(8) as f64 * ROW,
        Kind::Text => 44.0,
        Kind::YesNo => 0.0,
    };
    let h = body_y + body_h + 16.0 + BTN_H + PAD + 18.0;
    let mon = xc.primary_monitor();
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.6) as i16, w: W as u16, h: h as u16 };
    let (win, gc) = xc.popup(rect, "dusk question")?;
    let keymap = Keymap::load(&xc)?;

    let mut sel: usize = match &kind {
        Kind::Choice(o) => args.default.unwrap_or(1).clamp(1, o.len().max(1)) - 1,
        _ => 1, // Yes/No: on Yes
    };
    let mut typed = String::new();
    let btn = |i: usize| (W - PAD - BTN_W * (2 - i) as f64 - 8.0 * (1 - i) as f64, h - PAD - 18.0 - BTN_H, BTN_W, BTN_H);
    let inside = |r: (f64, f64, f64, f64), x: f64, y: f64| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;
    let ok_label = args.ok.clone().unwrap_or_else(|| match kind {
        Kind::YesNo => "Yes".into(),
        _ => "Choose".into(),
    });
    let no_label = args.no.clone().unwrap_or_else(|| match kind {
        Kind::YesNo => "No".into(),
        _ => "Cancel".into(),
    });

    let draw = |sel: usize, typed: &str| -> Res<()> {
        let surf = x::new_surface(W as u16, h as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            x::panel_bg(&cr, W, h, p.base, p.surface1);
            x::set(&cr, p.peach.mix(p.base, 0.45));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, W - 1.5, h - 1.5, 12.0);
            cr.stroke()?;
            // header: a question mark in a soft peach circle, the job it's from
            let (ix, iy) = (PAD + 20.0, PAD + 20.0);
            x::set(&cr, p.peach.mix(p.base, 0.8));
            cr.arc(ix, iy, 20.0, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            icon.draw_centered(&cr, G_ASK, ix, iy, p.peach);
            bold.draw_clipped(&cr, &title, ix + 32.0, iy - 9.0, W - ix - 32.0 - PAD, p.text);
            small.draw(&cr, "needs an answer to go on", ix + 32.0, iy + 10.0, p.overlay1);
            for (i, l) in lines.iter().enumerate() {
                bold.draw(&cr, l, PAD, PAD + 58.0 + i as f64 * 20.0, p.subtext1);
            }
            match &kind {
                Kind::Choice(opts) => {
                    for (i, o) in opts.iter().take(8).enumerate() {
                        let y = body_y + i as f64 * ROW;
                        let on = i == sel;
                        if on {
                            fill_rounded(&cr, PAD - 4.0, y + 2.0, W - PAD * 2.0 + 8.0, ROW - 4.0, 8.0, p.surface0);
                        }
                        small.draw(&cr, &(i + 1).to_string(), PAD + 6.0, y + ROW / 2.0, p.overlay0);
                        (if on { &bold } else { &font }).draw_clipped(&cr, o, PAD + 26.0, y + ROW / 2.0, W - PAD * 2.0 - 40.0, if on { p.text } else { p.subtext1 });
                        if Some(i + 1) == args.default {
                            let (dw, _) = small.measure(&cr, "default");
                            small.draw(&cr, "default", W - PAD - dw, y + ROW / 2.0, p.overlay1);
                        }
                    }
                }
                Kind::Text => {
                    let fh = 40.0;
                    fill_rounded(&cr, PAD, body_y, W - PAD * 2.0, fh, fh / 2.0, p.mantle);
                    x::set(&cr, p.accent);
                    cr.set_line_width(1.5);
                    x::rounded(&cr, PAD + 0.75, body_y + 0.75, W - PAD * 2.0 - 1.5, fh - 1.5, fh / 2.0 - 0.75);
                    cr.stroke()?;
                    let tw = font.draw_clipped(&cr, typed, PAD + 18.0, body_y + fh / 2.0, W - PAD * 2.0 - 40.0, p.text);
                    fill_rounded(&cr, PAD + 19.0 + tw, body_y + fh / 2.0 - 9.0, 2.0, 18.0, 1.0, p.accent);
                }
                Kind::YesNo => {}
            }
            // the buttons: [no] [yes / choose]
            for (i, label) in [(0usize, no_label.as_str()), (1, ok_label.as_str())] {
                let r = btn(i);
                let focused = matches!(kind, Kind::YesNo) && sel == i;
                let primary = i == 1;
                let (bg, fg) = match (primary, focused || !matches!(kind, Kind::YesNo)) {
                    (true, true) => (p.accent, p.crust),
                    (true, false) => (p.accent.mix(p.base, 0.75), p.accent),
                    (false, true) => (p.surface1, p.text),
                    (false, false) => (p.surface0, p.subtext0),
                };
                fill_rounded(&cr, r.0, r.1, r.2, r.3, 10.0, bg);
                if focused {
                    x::set(&cr, if primary { p.accent } else { p.overlay1 });
                    cr.set_line_width(1.5);
                    x::rounded(&cr, r.0 - 3.0, r.1 - 3.0, r.2 + 6.0, r.3 + 6.0, 13.0);
                    cr.stroke()?;
                }
                let f = if primary { &bold } else { &font };
                let (lw, _) = f.measure(&cr, label);
                f.draw(&cr, label, r.0 + (r.2 - lw) / 2.0, r.1 + r.3 / 2.0, fg);
            }
            let keys = match kind {
                Kind::YesNo => "y / n · h l move · ⏎ choose · Esc: no",
                Kind::Choice(_) => "j k · 1–9 · ⏎ choose · Esc: stop the job",
                Kind::Text => "type · ⏎ send · Esc close",
            };
            small.draw(&cr, keys, PAD, h - PAD - 4.0, p.overlay0);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(sel, &typed)?;
    let mut answer: Option<String> = None;
    // another popup may hold the keyboard for a moment (it lets go when it sees the question)
    let mut grabbed = xc.try_grab(win).unwrap_or(false);
    loop {
        let Some(ev) = xc.conn.poll_for_event()? else {
            if !grabbed {
                grabbed = xc.try_grab(win).unwrap_or(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
            continue;
        };
        match ev {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                match (&kind, k) {
                    (_, Key::Escape) => break,
                    (_, Key::Char('c' | '[')) if ctrl => break,
                    (Kind::YesNo, Key::Char('y')) => answer = Some("y".into()),
                    (Kind::YesNo, Key::Char('n' | 'q')) => answer = Some("n".into()),
                    (Kind::YesNo, Key::Left | Key::Right | Key::Tab | Key::Char('h' | 'l')) => sel = 1 - sel,
                    (Kind::YesNo, Key::Enter | Key::Char(' ')) => answer = Some(if sel == 1 { "y" } else { "n" }.into()),
                    (Kind::Choice(o), Key::Down | Key::Char('j') | Key::Tab) => sel = (sel + 1).min(o.len().saturating_sub(1)),
                    (Kind::Choice(_), Key::Up | Key::Char('k')) => sel = sel.saturating_sub(1),
                    (Kind::Choice(o), Key::Char(d @ '1'..='9')) if (d as usize - '1' as usize) < o.len() => answer = Some((d as usize - '0' as usize).to_string()),
                    (Kind::Choice(_), Key::Enter | Key::Char(' ' | 'l')) => answer = Some((sel + 1).to_string()),
                    (Kind::Choice(_), Key::Char('q')) => break,
                    (Kind::Text, Key::Enter) => answer = Some(typed.clone()),
                    (Kind::Text, Key::Backspace) => {
                        typed.pop();
                    }
                    (Kind::Text, Key::Char('u')) if ctrl => typed.clear(),
                    (Kind::Text, Key::Char(c)) if !ctrl => typed.push(c),
                    _ => {}
                }
            }
            Event::ButtonPress(e) if e.detail == 1 => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if inside(btn(0), x, y) {
                    if matches!(kind, Kind::YesNo) {
                        answer = Some("n".into());
                    } else {
                        break;
                    }
                } else if inside(btn(1), x, y) {
                    answer = Some(match &kind {
                        Kind::YesNo => "y".into(),
                        Kind::Choice(_) => (sel + 1).to_string(),
                        Kind::Text => typed.clone(),
                    });
                } else if let Kind::Choice(o) = &kind {
                    let i = ((y - body_y) / ROW).floor();
                    if y >= body_y && (i as usize) < o.len().min(8) {
                        answer = Some((i as usize + 1).to_string());
                    }
                }
                // a click outside doesn't close it: the job is waiting on an answer
            }
            Event::MotionNotify(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                match &kind {
                    Kind::Choice(o) => {
                        let i = ((y - body_y) / ROW).floor();
                        if y >= body_y && (i as usize) < o.len().min(8) {
                            sel = i as usize;
                        }
                    }
                    Kind::YesNo => {
                        if inside(btn(0), x, y) {
                            sel = 0;
                        } else if inside(btn(1), x, y) {
                            sel = 1;
                        }
                    }
                    Kind::Text => {}
                }
            }
            _ => continue,
        }
        if answer.is_some() {
            break;
        }
        draw(sel, &typed)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if let Some(a) = answer {
        println!("{a}");
    }
    Ok(())
}
