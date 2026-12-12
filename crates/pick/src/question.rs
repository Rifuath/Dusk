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
use dusk_core::ui::{BtnKind, FieldState, Kit, RowState, BTN, EDGE, FIELD, FOOT, INSET, ROW1, TOP};
use dusk_core::x::{self, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::Config;

const W: f64 = 440.0;
const BTN_W: f64 = 104.0;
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
    let k = Kit::new(cfg);
    let p = &k.p;
    let title = args.title.clone().unwrap_or_else(|| "A question".into());
    let text = args.text.clone().unwrap_or_default();
    let kind = match (&args.choices, args.input) {
        (Some(c), _) => Kind::Choice(c.split('\u{1f}').map(String::from).filter(|s| !s.is_empty()).collect()),
        (None, true) => Kind::Text,
        _ => Kind::YesNo,
    };
    // other Dusk popups (Packages) let go of the keyboard while this is up
    let _open = dusk_core::sys::prompt_open();
    // a short question is the title itself; a longer one goes under the header, wrapped
    let probe = x::new_surface(10, 10);
    let pcr = cairo::Context::new(&probe)?;
    let short = k.t.measure(&pcr, &text).0 <= W - 72.0 - EDGE && !text.is_empty();
    let lines = if short { vec![] } else { wrap(&pcr, &k.b, &text, W - EDGE * 2.0) };
    let (head, sub) = if short { (text.clone(), format!("{title} · waiting for you")) } else { (title.clone(), "Waiting for you".to_string()) };
    let body_y = TOP + if lines.is_empty() { 0.0 } else { lines.len() as f64 * 20.0 + 12.0 };
    let body_h = match &kind {
        Kind::Choice(o) => o.len().min(8) as f64 * ROW1 + 12.0,
        Kind::Text => FIELD + 16.0,
        Kind::YesNo => 8.0,
    };
    let h = body_y + body_h + BTN + 20.0 + FOOT;
    let mon = xc.primary_monitor();
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.6) as i16, w: W as u16, h: h as u16 };
    let (win, gc) = xc.popup(rect, "dusk question")?;
    let keymap = Keymap::load(&xc)?;

    let mut sel: usize = match &kind {
        Kind::Choice(o) => args.default.unwrap_or(1).clamp(1, o.len().max(1)) - 1,
        Kind::YesNo => args.default.unwrap_or(2).clamp(1, 2) - 1, // on Yes, unless No is its default
        Kind::Text => 1,
    };
    let mut typed = String::new();
    let btn = |i: usize| (W - EDGE - BTN_W * (2 - i) as f64 - 8.0 * (1 - i) as f64, h - FOOT - 20.0 - BTN, BTN_W, BTN);
    let inside = |r: (f64, f64, f64, f64), x: f64, y: f64| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;
    let ok_label = args.ok.clone().unwrap_or_else(|| match kind {
        Kind::YesNo => "Yes".into(),
        _ => "Choose".into(),
    });
    let no_label = args.no.clone().unwrap_or_else(|| match kind {
        Kind::YesNo => "No".into(),
        _ => "Stop".into(),
    });

    let draw = |sel: usize, typed: &str| -> Res<()> {
        let surf = x::new_surface(W as u16, h as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            k.frame_in(&cr, W, h, p.peach);
            k.head(&cr, W, G_ASK, p.peach, &head, &sub, "");
            for (i, l) in lines.iter().enumerate() {
                k.b.draw(&cr, l, EDGE, TOP + 10.0 + i as f64 * 20.0, p.text);
            }
            match &kind {
                Kind::Choice(opts) => {
                    for (i, o) in opts.iter().take(8).enumerate() {
                        let y = body_y + i as f64 * ROW1;
                        let st = RowState::of(i == sel, false);
                        k.row(&cr, INSET, y, W - INSET * 2.0, ROW1, st);
                        let cy = y + ROW1 / 2.0;
                        k.s.draw(&cr, &(i + 1).to_string(), EDGE, cy, k.quiet_on(st));
                        let mut max = W - EDGE * 2.0 - 24.0;
                        if Some(i + 1) == args.default {
                            max -= k.right(&cr, "suggested", W - EDGE, cy, p.peach) + 12.0;
                        }
                        k.one(&cr, EDGE + 24.0, cy, max, o, st);
                    }
                }
                Kind::Text => k.field(&cr, EDGE, body_y, W - EDGE * 2.0, "", typed, "Your answer", FieldState::Typing),
                Kind::YesNo => {}
            }
            // the buttons: [no] [yes / choose]
            let yes_no = matches!(kind, Kind::YesNo);
            k.btn(&cr, btn(0), &no_label, BtnKind::Plain, false, yes_no && sel == 0);
            k.btn(&cr, btn(1), &ok_label, BtnKind::Main, false, yes_no && sel == 1);
            let (yes, no) = (ok_label.to_lowercase(), no_label.to_lowercase());
            match &kind {
                Kind::YesNo => k.foot(&cr, W, h, "", p.peach, &[("⏎", if sel == 1 { &yes } else { &no }), ("y/n", "answer"), ("Esc", &no)]),
                Kind::Choice(o) => k.foot(&cr, W, h, o.get(sel).map(String::as_str).unwrap_or(""), p.peach, &[("1-9", "pick"), ("⏎", &yes), ("Esc", "stop the job")]),
                Kind::Text => k.foot(&cr, W, h, "Enter alone takes its default", p.subtext0, &[("⏎", "send"), ("Esc", "stop")]),
            }
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(sel, &typed)?;
    let kit = &k;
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
        match kit.clicks(&keymap, ev) {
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
                    let i = ((y - body_y) / ROW1).floor();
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
                        let i = ((y - body_y) / ROW1).floor();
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
