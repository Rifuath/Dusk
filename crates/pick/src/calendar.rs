//! Month calendar / date picker.
//! Arrows move the day, PgUp/PgDn (or scroll) change month, Home jumps to today,
//! Enter prints the date (YYYY-MM-DD) and copies it to the clipboard.

use crate::{place, Args};
use chrono::{Datelike, Duration, Local, NaiveDate};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, Kit, EDGE, FOOT, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::Config;

const PAD: f64 = EDGE;
const DOW: f64 = 24.0;
const CW: f64 = 40.0;
const CH: f64 = 34.0;
const GRID_Y: f64 = TOP - 8.0 + DOW;

const KEYS: &[ui::Keys] = &[
    ("Move", &[("h/l", "a day back, on"), ("j/k", "a week on, back"), ("H/L", "a month back, on"), ("t", "today")]),
    ("Calendar", &[("⏎", "copy the date")]),
    ("Anywhere", ui::ANYWHERE),
];

pub(crate) fn add_months(d: NaiveDate, m: i32) -> NaiveDate {
    let total = d.year() * 12 + d.month0() as i32 + m;
    let (y, mo) = (total.div_euclid(12), total.rem_euclid(12) as u32 + 1);
    let mut day = d.day();
    loop {
        if let Some(n) = NaiveDate::from_ymd_opt(y, mo, day) {
            return n;
        }
        day -= 1;
    }
}

pub(crate) fn grid_start(d: NaiveDate) -> NaiveDate {
    let first = d.with_day(1).unwrap();
    first - Duration::days(first.weekday().num_days_from_monday() as i64)
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let p = &k.p;
    let w = (PAD * 2.0 + CW * 7.0) as u16;
    let h = (GRID_Y + CH * 6.0 + 12.0 + FOOT) as u16;
    let rect = place(&xc, cfg, args, w, h);
    let (win, gc) = xc.popup(rect, "dusk calendar")?;
    let keymap = Keymap::load(&xc)?;
    let today = Local::now().date_naive();
    let mut sel = today;
    let mut hover: Option<NaiveDate> = None;

    let draw = |sel: NaiveDate, hover: Option<NaiveDate>| -> Res<()> {
        let surf = x::new_surface(w, h);
        {
            let cr = cairo::Context::new(&surf)?;
            let (fw, fh) = (w as f64, h as f64);
            k.frame(&cr, fw, fh);
            k.t.draw(&cr, &sel.format("%B %Y").to_string(), PAD, 29.0, p.text);
            let away = (sel - today).num_days();
            let when = match away {
                0 => "Today".to_string(),
                1 => "Tomorrow".to_string(),
                -1 => "Yesterday".to_string(),
                n if n > 0 => format!("In {n} days"),
                n => format!("{} days ago", -n),
            };
            k.s.draw(&cr, &format!("{when} · week {}", sel.iso_week().week()), PAD, 49.0, k.quiet);
            for (x, g) in [(fw - PAD - 44.0, "\u{f0141}"), (fw - PAD - 8.0, ui::G_MORE)] {
                fill_rounded(&cr, x - 14.0, 24.0, 28.0, 28.0, 8.0, k.card);
                k.i.draw_centered(&cr, g, x, 38.0, p.subtext1);
            }
            for (i, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
                k.centred(&cr, &k.sb, d, PAD + CW * (i as f64 + 0.5), GRID_Y - DOW / 2.0, k.quiet);
            }

            let start = grid_start(sel);
            let gy = GRID_Y;
            for r in 0..6 {
                for c in 0..7 {
                    let d = start + Duration::days(r * 7 + c);
                    let (cx, cy) = (PAD + CW * c as f64, gy + CH * r as f64);
                    let label = d.day().to_string();
                    let in_month = d.month() == sel.month();
                    let mut fg = if in_month { p.text } else { p.overlay0 };
                    let b = (cx + (CW - 32.0) / 2.0, cy + 1.0, 32.0, CH - 2.0);
                    if d == today {
                        fill_rounded(&cr, b.0, b.1, b.2, b.3, 8.0, p.accent);
                        fg = p.crust;
                    } else if d == sel || Some(d) == hover {
                        fill_rounded(&cr, b.0, b.1, b.2, b.3, 8.0, if d == sel { p.surface0 } else { k.card });
                    }
                    if d == sel {
                        if d == today {
                            k.ring(&cr, b.0, b.1, b.2, b.3, 8.0);
                        } else {
                            k.edge(&cr, b.0, b.1, b.2, b.3, 8.0, p.accent, 2.0);
                        }
                    }
                    k.centred(&cr, if d == sel || d == today { &k.b } else { &k.f }, &label, cx + CW / 2.0, cy + CH / 2.0, fg);
                }
            }

            k.foot(&cr, fw, fh, &sel.format("%a %-d %b").to_string(), p.subtext0, &[("⏎", "copy"), ("t", "today"), ("?", "all keys")]);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    let cell_at = |sel: NaiveDate, x: f64, y: f64| -> Option<NaiveDate> {
        let gy = GRID_Y;
        if x < PAD || y < gy {
            return None;
        }
        let (c, r) = (((x - PAD) / CW) as i64, ((y - gy) / CH) as i64);
        (c < 7 && r < 6).then(|| grid_start(sel) + Duration::days(r * 7 + c))
    };

    draw(sel, hover)?;
    let mut chosen = None;
    loop {
        let Some(ev) = k.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        let before = (sel, hover);
        match ev {
            Event::Expose(_) => draw(sel, hover)?,
            Event::KeyPress(e) => match keymap.lookup(e.detail, e.state).0 {
                Key::Escape | Key::Char('q') => break,
                Key::Left | Key::Char('h') => sel -= Duration::days(1),
                Key::Right | Key::Char('l') => sel += Duration::days(1),
                Key::Up | Key::Char('k') => sel -= Duration::days(7),
                Key::Down | Key::Char('j') => sel += Duration::days(7),
                Key::PageUp | Key::Char('H') => sel = add_months(sel, -1),
                Key::PageDown | Key::Char('L') => sel = add_months(sel, 1),
                Key::Home | Key::Char('t') => sel = today,
                Key::Char('?') => k.open_help(&xc, win, "Calendar", KEYS)?,
                Key::Enter => {
                    chosen = Some(sel);
                    break;
                }
                _ => {}
            },
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > w as f64 || y > h as f64 {
                    break;
                }
                match e.detail {
                    4 => sel = add_months(sel, -1),
                    5 => sel = add_months(sel, 1),
                    1 if y < TOP - 8.0 && x > w as f64 - PAD - 22.0 => sel = add_months(sel, 1),
                    1 if y < TOP - 8.0 && x > w as f64 - PAD - 60.0 => sel = add_months(sel, -1),
                    1 if y < TOP - 8.0 => sel = today,
                    1 => {
                        if let Some(d) = cell_at(sel, x, y) {
                            if d == sel {
                                chosen = Some(d);
                                break;
                            }
                            sel = d;
                        }
                    }
                    _ => {}
                }
            }
            Event::MotionNotify(e) => hover = cell_at(sel, e.event_x as f64, e.event_y as f64),
            _ => {}
        }
        if (sel, hover) != before {
            draw(sel, hover)?;
        }
    }
    if let Some(d) = chosen {
        let s = d.format("%Y-%m-%d").to_string();
        println!("{s}");
        // Best effort clipboard copy (xclip stays alive serving the selection, detached).
        dusk_core::sys::spawn(&format!("sh -c 'printf %s {s} | xclip -selection clipboard'"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn months() {
        let d = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap();
        assert_eq!(add_months(d, 1), NaiveDate::from_ymd_opt(2026, 2, 28).unwrap());
        assert_eq!(add_months(d, -1), NaiveDate::from_ymd_opt(2025, 12, 31).unwrap());
        assert_eq!(grid_start(NaiveDate::from_ymd_opt(2026, 12, 2).unwrap()), NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
    }
}
