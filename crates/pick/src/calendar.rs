//! Month calendar / date picker.
//! Arrows move the day, PgUp/PgDn (or scroll) change month, Home jumps to today,
//! Enter prints the date (YYYY-MM-DD) and copies it to the clipboard.

use crate::{place, Args};
use chrono::{Datelike, Duration, Local, NaiveDate};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::Config;

const PAD: f64 = 10.0;
const HEAD: f64 = 26.0;
const DOW: f64 = 20.0;
const CW: f64 = 32.0;
const CH: f64 = 26.0;
const FOOT: f64 = 24.0;

fn add_months(d: NaiveDate, m: i32) -> NaiveDate {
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

fn grid_start(d: NaiveDate) -> NaiveDate {
    let first = d.with_day(1).unwrap();
    first - Duration::days(first.weekday().num_days_from_monday() as i64)
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let bold = font.bold();
    let small = font.sized(0.85);
    let w = (PAD * 2.0 + CW * 7.0) as u16;
    let h = (PAD * 2.0 + HEAD + DOW + CH * 6.0 + FOOT) as u16;
    let rect = place(&xc, args, w, h);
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
            x::set(&cr, p.surface1);
            cr.paint()?;
            x::set(&cr, p.base);
            cr.rectangle(1.0, 1.0, fw - 2.0, fh - 2.0);
            cr.fill()?;

            let hy = PAD + HEAD / 2.0;
            let title = sel.format("%B %Y").to_string();
            let (tw, _) = bold.measure(&cr, &title);
            bold.draw(&cr, &title, (fw - tw) / 2.0, hy, p.text);
            font.draw(&cr, "\u{f0141}", PAD + 4.0, hy, p.accent);
            let (aw, _) = font.measure(&cr, "\u{f0142}");
            font.draw(&cr, "\u{f0142}", fw - PAD - 4.0 - aw, hy, p.accent);

            let dy = PAD + HEAD + DOW / 2.0;
            for (i, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
                let (dw, _) = small.measure(&cr, d);
                let c = if i >= 5 { p.overlay2 } else { p.overlay1 };
                small.draw(&cr, d, PAD + CW * i as f64 + (CW - dw) / 2.0, dy, c);
            }

            let start = grid_start(sel);
            let gy = PAD + HEAD + DOW;
            for r in 0..6 {
                for c in 0..7 {
                    let d = start + Duration::days(r * 7 + c);
                    let (cx, cy) = (PAD + CW * c as f64, gy + CH * r as f64);
                    let label = d.day().to_string();
                    let in_month = d.month() == sel.month();
                    let mut fg = if in_month { if c >= 5 { p.subtext0 } else { p.text } } else { p.surface2 };
                    if d == today {
                        fill_rounded(&cr, cx + 3.0, cy + 2.0, CW - 6.0, CH - 4.0, 6.0, p.accent);
                        fg = p.crust;
                    } else if Some(d) == hover {
                        fill_rounded(&cr, cx + 3.0, cy + 2.0, CW - 6.0, CH - 4.0, 6.0, p.surface0);
                    }
                    if d == sel && d != today {
                        x::set(&cr, p.lavender);
                        cr.set_line_width(1.5);
                        x::rounded(&cr, cx + 3.5, cy + 2.5, CW - 7.0, CH - 5.0, 6.0);
                        cr.stroke()?;
                    }
                    let (lw, _) = font.measure(&cr, &label);
                    font.draw(&cr, &label, cx + (CW - lw) / 2.0, cy + CH / 2.0, fg);
                }
            }

            let foot = format!("{}  ·  week {}", sel.format("%A, %-d %B"), sel.iso_week().week());
            let fy = fh - PAD - FOOT / 2.0 + 2.0;
            let (ftw, _) = small.measure(&cr, &foot);
            small.draw(&cr, &foot, (fw - ftw) / 2.0, fy, p.subtext0);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    let cell_at = |sel: NaiveDate, x: f64, y: f64| -> Option<NaiveDate> {
        let gy = PAD + HEAD + DOW;
        if x < PAD || y < gy {
            return None;
        }
        let (c, r) = (((x - PAD) / CW) as i64, ((y - gy) / CH) as i64);
        (c < 7 && r < 6).then(|| grid_start(sel) + Duration::days(r * 7 + c))
    };

    draw(sel, hover)?;
    let mut chosen = None;
    loop {
        let ev = xc.conn.wait_for_event()?;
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
                    1 if y < PAD + HEAD && x < PAD + 30.0 => sel = add_months(sel, -1),
                    1 if y < PAD + HEAD && x > w as f64 - PAD - 30.0 => sel = add_months(sel, 1),
                    1 if y < PAD + HEAD => sel = today,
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
