//! Notification history: what dusk-notify showed (and what Do-not-disturb hid), grouped by
//! app, newest first, with the highlighted one in full on the right.
//!
//!   dusk-pick notes
//!
//! Vim keys: j / k (or arrows) move, Ctrl+d / Ctrl+u half a page, g / G first and last.
//! Enter or Space goes to the app's window (or copies the text when it has none); y copies.
//! x, Delete or dd dismisses one; D twice clears everything. `/` searches; Enter keeps the
//! results, Esc drops them. q or Esc closes. Clicks and the wheel work too.

use crate::clipdata::ago;
use dusk_core::i3::{self, I3};
use dusk_core::notes::{self, Note};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const W: f64 = 780.0;
const H: f64 = 500.0;
const PAD: f64 = 14.0;
const SEARCH_H: f64 = 36.0;
const LIST_Y: f64 = PAD + SEARCH_H + 10.0;
const LIST_W: f64 = 350.0;
const LIST_H: f64 = H - LIST_Y - PAD;
const HEAD_H: f64 = 28.0;
const CARD_H: f64 = 56.0;
const GAP: f64 = 6.0;
const PREV_X: f64 = PAD + LIST_W + 12.0;
const PREV_W: f64 = W - PREV_X - PAD;

fn file() -> PathBuf {
    sys::cache_dir().join("notes")
}

struct State {
    all: Vec<Note>,
    /// Indices into `all` in display order (grouped by app).
    shown: Vec<usize>,
    /// Top of each shown card, in list coordinates.
    ys: Vec<f64>,
    /// Group headers: (top, app, how many).
    heads: Vec<(f64, String, usize)>,
    total: f64,
    sel: usize,
    scroll: f64,
    query: String,
    searching: bool,
    hover: Option<usize>,
    pending_d: bool,
    /// D was pressed once: the next D clears everything.
    clear_armed: bool,
}

impl State {
    fn refilter(&mut self) {
        let q = self.query.clone();
        self.shown = notes::grouped(&self.all, |n| n.matches(&q));
        self.ys.clear();
        self.heads.clear();
        let mut y = 0.0;
        let mut last: Option<&str> = None;
        for &i in &self.shown {
            let app = self.all[i].app_name();
            if last != Some(app) {
                if last.is_some() {
                    y += 6.0;
                }
                let count = self.shown.iter().filter(|&&j| self.all[j].app_name() == app).count();
                self.heads.push((y, app.to_string(), count));
                y += HEAD_H;
                last = Some(app);
            }
            self.ys.push(y);
            y += CARD_H + GAP;
        }
        self.total = (y - GAP).max(0.0);
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.hover = None;
        self.reveal();
    }

    fn max_scroll(&self) -> f64 {
        (self.total - LIST_H).max(0.0)
    }

    fn reveal(&mut self) {
        let Some(&y) = self.ys.get(self.sel) else {
            self.scroll = 0.0;
            return;
        };
        // first of its app: show the header too
        let first = self.sel == 0 || self.all[self.shown[self.sel - 1]].app_name() != self.all[self.shown[self.sel]].app_name();
        let top = if first { y - HEAD_H } else { y };
        if top < self.scroll {
            self.scroll = top;
        }
        if y + CARD_H > self.scroll + LIST_H {
            self.scroll = y + CARD_H - LIST_H;
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    fn go(&mut self, to: isize) {
        if self.shown.is_empty() {
            return;
        }
        self.sel = to.clamp(0, self.shown.len() as isize - 1) as usize;
        self.reveal();
    }

    fn current(&self) -> Option<&Note> {
        self.shown.get(self.sel).map(|&i| &self.all[i])
    }

    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        if !(PAD..PAD + LIST_W).contains(&x) || !(LIST_Y..LIST_Y + LIST_H).contains(&y) {
            return None;
        }
        let cy = y - LIST_Y + self.scroll;
        self.ys.iter().position(|&t| cy >= t && cy < t + CARD_H)
    }

    fn dismiss(&mut self) {
        let Some(&i) = self.shown.get(self.sel) else { return };
        self.all.remove(i);
        let _ = notes::save(&file(), &self.all);
        self.refilter();
    }

    fn clear(&mut self) {
        self.all.clear();
        let _ = notes::save(&file(), &self.all);
        self.refilter();
    }
}

struct Fonts {
    text: Font,
    bold: Font,
    small: Font,
    big: Font,
    title: Font,
}

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let p = cfg.palette();
    let base = Font::new(&cfg.font);
    let f = Fonts { text: base.sized(1.0), bold: base.bold(), small: base.sized(0.88), big: base.sized(2.6), title: base.bold().sized(1.15) };
    let mut st = State {
        all: notes::load(&file()),
        shown: vec![],
        ys: vec![],
        heads: vec![],
        total: 0.0,
        sel: 0,
        scroll: 0.0,
        query: String::new(),
        searching: false,
        hover: None,
        pending_d: false,
        clear_armed: false,
    };
    st.refilter();
    let enabled = cfg.panels.notify_history && cfg.panels.notifications;

    let mon = {
        let q = xc.conn.query_pointer(xc.root)?.reply()?;
        let (px, py) = (q.root_x as i32, q.root_y as i32);
        xc.monitors()
            .into_iter()
            .find(|m| px >= m.x as i32 && py >= m.y as i32 && px < m.x as i32 + m.w as i32 && py < m.y as i32 + m.h as i32)
            .unwrap_or_else(|| xc.primary_monitor())
    };
    let (w16, h16) = (W as u16, H as u16);
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - H) / 2.0) as i16, w: w16, h: h16 };
    let (win, gc) = xc.popup(rect, "dusk notifications")?;
    let keymap = Keymap::load(&xc)?;

    let draw = |st: &State| -> Res<()> {
        let surf = x::new_surface(w16, h16);
        {
            let cr = cairo::Context::new(&surf)?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            paint(&cr, &f, &p, st, now, enabled)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    enum Out {
        Open(Note),
        Copy(Note),
    }
    draw(&st)?;
    let half = (LIST_H / (CARD_H + GAP) / 2.0).max(1.0) as isize;
    let chosen = loop {
        let before = (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed);
        match xc.conn.wait_for_event()? {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                let sel = st.sel as isize;
                st.hover = None;
                let was_d = std::mem::take(&mut st.pending_d);
                let was_clear = std::mem::take(&mut st.clear_armed);
                match (k, ctrl) {
                    (Key::Down, _) => st.go(sel + 1),
                    (Key::Up, _) => st.go(sel - 1),
                    (Key::PageDown, _) | (Key::Char('d'), true) => st.go(sel + half),
                    (Key::PageUp, _) => st.go(sel - half),
                    (Key::Char('u'), true) if !st.searching => st.go(sel - half),
                    (Key::Delete, _) if !st.searching => st.dismiss(),
                    _ if st.searching => match (k, ctrl) {
                        (Key::Escape, _) | (Key::Char('['), true) => {
                            st.query.clear();
                            st.searching = false;
                            st.refilter();
                        }
                        (Key::Enter, _) => st.searching = false,
                        (Key::Char('u'), true) => {
                            st.query.clear();
                            st.refilter();
                        }
                        (Key::Backspace, _) if st.query.is_empty() => st.searching = false,
                        (Key::Backspace, _) => {
                            st.query.pop();
                            st.sel = 0;
                            st.refilter();
                        }
                        (Key::Char(c), false) if !c.is_control() => {
                            st.query.push(c);
                            st.sel = 0;
                            st.refilter();
                        }
                        _ => {}
                    },
                    (Key::Char('/'), false) => st.searching = true,
                    (Key::Char('j'), false) => st.go(sel + 1),
                    (Key::Char('k'), false) => st.go(sel - 1),
                    (Key::Char('g'), false) | (Key::Home, _) => st.go(0),
                    (Key::Char('G'), false) | (Key::End, _) => st.go(isize::MAX / 2),
                    (Key::Char('x'), false) => st.dismiss(),
                    (Key::Char('d'), false) if was_d => st.dismiss(),
                    (Key::Char('d'), false) => st.pending_d = true,
                    (Key::Char('D'), false) if was_clear => st.clear(),
                    (Key::Char('D'), false) if !st.all.is_empty() => st.clear_armed = true,
                    (Key::Char('y'), false) => {
                        if let Some(n) = st.current() {
                            break Some(Out::Copy(n.clone()));
                        }
                    }
                    (Key::Enter, _) | (Key::Char(' '), false) => {
                        if let Some(n) = st.current() {
                            break Some(Out::Open(n.clone()));
                        }
                    }
                    (Key::Escape, _) | (Key::Char('['), true) if !st.query.is_empty() => {
                        st.query.clear();
                        st.refilter();
                    }
                    (Key::Escape, _) | (Key::Char('q'), false) | (Key::Char('['), true) => break None,
                    _ => {}
                }
            }
            Event::MotionNotify(e) => st.hover = st.hit(e.event_x as f64, e.event_y as f64),
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                match e.detail {
                    4 | 5 => {
                        st.scroll = (st.scroll + if e.detail == 4 { -(CARD_H + GAP) } else { CARD_H + GAP }).clamp(0.0, st.max_scroll());
                        st.hover = st.hit(x, y);
                    }
                    3 => break None,
                    _ if x < 0.0 || y < 0.0 || x > W || y > H => break None,
                    1 => {
                        if let Some(i) = st.hit(x, y) {
                            st.sel = i;
                            if let Some(n) = st.current() {
                                break Some(Out::Open(n.clone()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed) != before {
            draw(&st)?;
        }
    };
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    match chosen {
        Some(Out::Open(n)) => {
            if !focus_app(&n) {
                crate::sources::copy_text(&text_of(&n));
            }
        }
        Some(Out::Copy(n)) => crate::sources::copy_text(&text_of(&n)),
        None => {}
    }
    Ok(())
}

fn text_of(n: &Note) -> String {
    let body = notes::plain(&n.body);
    if body.trim().is_empty() {
        n.summary.clone()
    } else {
        format!("{}\n{}", n.summary, body)
    }
}

/// Letters and digits only, lower case ("Telegram Desktop" → "telegramdesktop").
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Focus a window of the app that sent it. False when there's none.
fn focus_app(n: &Note) -> bool {
    let a = norm(&n.app);
    if a.len() < 3 || a == "notifysend" {
        return false;
    }
    let Ok(mut c) = I3::connect() else { return false };
    let Ok(tree) = c.tree() else { return false };
    let wins = i3::windows_mru(&tree);
    let found = wins.iter().find(|(w, _)| {
        let k = norm(&w.class);
        k == a || (k.len() >= 4 && (k.contains(&a) || a.contains(&k)))
    });
    match found {
        Some((w, _)) => c.command(&format!("[con_id={}] focus", w.id)).is_ok(),
        None => false,
    }
}

/// A steady colour per app, for its badge.
fn app_colour(p: &Palette, app: &str) -> Rgb {
    let pick = [p.pink, p.mauve, p.blue, p.teal, p.green, p.peach, p.yellow, p.sky, p.lavender, p.red];
    let h = app.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    pick[h as usize % pick.len()]
}

fn badge(cr: &cairo::Context, f: &Font, p: &Palette, app: &str, cx: f64, cy: f64, r: f64) {
    let c = app_colour(p, app);
    x::set(cr, c.mix(p.base, 0.55));
    cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    let letter: String = app.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "•".into());
    f.draw_centered(cr, &letter, cx, cy, c);
}

fn paint(cr: &cairo::Context, f: &Fonts, p: &Palette, st: &State, now: u64, enabled: bool) -> Res<()> {
    x::panel_bg(cr, W, H, p.base, p.surface1);
    x::set(cr, p.accent.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
    cr.stroke()?;

    // search
    let sw = W - PAD * 2.0;
    fill_rounded(cr, PAD, PAD, sw, SEARCH_H, 6.0, if st.searching { p.surface1 } else { p.surface0 });
    let cy = PAD + SEARCH_H / 2.0;
    if st.searching {
        x::set(cr, p.accent);
        cr.set_line_width(1.5);
        x::rounded(cr, PAD + 0.75, PAD + 0.75, sw - 1.5, SEARCH_H - 1.5, 6.0);
        cr.stroke()?;
        let tw = f.text.draw_clipped(cr, &format!("/{}", st.query), PAD + 12.0, cy, sw - 30.0, p.text);
        cr.rectangle(PAD + 14.0 + tw, PAD + 10.0, 1.5, SEARCH_H - 20.0);
        cr.fill()?;
    } else if st.clear_armed {
        f.text.draw_clipped(cr, "Press D again to clear every notification", PAD + 12.0, cy, sw - 140.0, p.red);
    } else if !st.query.is_empty() {
        let tw = f.text.draw_clipped(cr, &format!("/{}", st.query), PAD + 12.0, cy, sw - 110.0, p.text);
        f.small.draw(cr, "Esc clears", PAD + 24.0 + tw, cy, p.overlay0);
    } else {
        f.small.draw_clipped(cr, "/ search   j k move   Enter open   y copy   x dismiss   D clear all   q close", PAD + 12.0, cy, sw - 140.0, p.subtext0);
    }
    let missed = st.all.iter().filter(|n| n.missed).count();
    let count = if !st.query.is_empty() {
        format!("{} of {}", st.shown.len(), st.all.len())
    } else if missed > 0 {
        format!("{} · {missed} missed", st.all.len())
    } else {
        format!("{} notification{}", st.all.len(), if st.all.len() == 1 { "" } else { "s" })
    };
    let (cw, _) = f.small.measure(cr, &count);
    f.small.draw(cr, &count, W - PAD - 12.0 - cw, cy, if missed > 0 && st.query.is_empty() { p.peach } else { p.overlay1 });

    if st.all.is_empty() {
        f.big.draw_centered(cr, "\u{f009a}", W / 2.0, LIST_Y + LIST_H / 2.0 - 40.0, p.overlay0);
        f.bold.draw_centered(cr, "No notifications", W / 2.0, LIST_Y + LIST_H / 2.0 + 10.0, p.subtext1);
        let why = if enabled { "They show up here after they pop up (and while Do not disturb is on)" } else { "Notification history is off (Settings → Panels & alerts)" };
        f.small.draw_centered(cr, why, W / 2.0, LIST_Y + LIST_H / 2.0 + 34.0, p.subtext0);
        return Ok(());
    }

    // the list
    cr.save()?;
    cr.rectangle(PAD - 2.0, LIST_Y, LIST_W + 4.0, LIST_H);
    cr.clip();
    if st.shown.is_empty() {
        f.text.draw_centered(cr, "Nothing matches", PAD + LIST_W / 2.0, LIST_Y + 40.0, p.subtext0);
    }
    for (top, app, count) in &st.heads {
        let y = LIST_Y + top - st.scroll;
        if y + HEAD_H < LIST_Y || y > LIST_Y + LIST_H {
            continue;
        }
        badge(cr, &f.small, p, app, PAD + 10.0, y + HEAD_H / 2.0, 9.0);
        let tw = f.bold.draw_clipped(cr, app, PAD + 26.0, y + HEAD_H / 2.0, LIST_W - 80.0, p.text);
        f.small.draw(cr, &count.to_string(), PAD + 34.0 + tw, y + HEAD_H / 2.0, p.overlay1);
    }
    for (n, &i) in st.shown.iter().enumerate() {
        let y = LIST_Y + st.ys[n] - st.scroll;
        if y + CARD_H < LIST_Y || y > LIST_Y + LIST_H {
            continue;
        }
        let e = &st.all[i];
        let sel = n == st.sel;
        let bg = if sel { p.accent.mix(p.base, 0.75) } else if st.hover == Some(n) { p.surface0 } else { p.surface0.mix(p.base, 0.45) };
        fill_rounded(cr, PAD, y, LIST_W, CARD_H, 8.0, bg);
        if sel {
            x::set(cr, p.accent);
            cr.set_line_width(1.5);
            x::rounded(cr, PAD + 0.75, y + 0.75, LIST_W - 1.5, CARD_H - 1.5, 7.5);
            cr.stroke()?;
        }
        // urgency / missed stripe
        let stripe = if e.urgency >= 2 { Some(p.red) } else if e.missed { Some(p.peach) } else { None };
        if let Some(c) = stripe {
            fill_rounded(cr, PAD + 4.0, y + 12.0, 3.0, CARD_H - 24.0, 1.5, c);
        }
        let tx = PAD + 14.0;
        let max = LIST_W - 28.0;
        let when = ago(now, e.ms);
        let (ww, _) = f.small.measure(cr, &when);
        f.small.draw(cr, &when, PAD + LIST_W - 12.0 - ww, y + CARD_H / 2.0 - 9.0, p.overlay1);
        f.bold.draw_clipped(cr, &one_line(&e.summary), tx, y + CARD_H / 2.0 - 9.0, max - ww - 10.0, if sel { p.text } else { p.subtext1 });
        let body = one_line(&notes::plain(&e.body));
        let sub = match (e.missed, body.is_empty()) {
            (true, true) => "missed (Do not disturb)".to_string(),
            (true, false) => format!("missed · {body}"),
            (false, _) => body,
        };
        f.small.draw_clipped(cr, &sub, tx, y + CARD_H / 2.0 + 11.0, max, p.overlay1);
    }
    cr.restore()?;
    if st.total > LIST_H {
        let thumb = (LIST_H * LIST_H / st.total).max(24.0);
        let at = LIST_Y + (LIST_H - thumb) * (st.scroll / (st.total - LIST_H)).clamp(0.0, 1.0);
        fill_rounded(cr, PAD + LIST_W + 3.0, at, 3.0, thumb, 1.5, p.overlay0);
    }

    // the preview (hover wins)
    fill_rounded(cr, PREV_X, LIST_Y, PREV_W, LIST_H, 10.0, p.mantle);
    let show = st.hover.or(Some(st.sel)).and_then(|n| st.shown.get(n)).map(|&i| &st.all[i]);
    if let Some(e) = show {
        let ip = 16.0;
        let iw = PREV_W - ip * 2.0;
        badge(cr, &f.bold, p, e.app_name(), PREV_X + ip + 14.0, LIST_Y + ip + 14.0, 14.0);
        f.bold.draw_clipped(cr, e.app_name(), PREV_X + ip + 38.0, LIST_Y + ip + 7.0, iw - 38.0, p.text);
        let mut meta = ago(now, e.ms);
        if e.urgency >= 2 {
            meta.push_str(" · critical");
        }
        if e.missed {
            meta.push_str(" · missed (Do not disturb)");
        }
        f.small.draw_clipped(cr, &meta, PREV_X + ip + 38.0, LIST_Y + ip + 23.0, iw - 38.0, if e.missed { p.peach } else { p.overlay1 });
        let mut y = LIST_Y + ip + 44.0;
        let bottom = LIST_Y + LIST_H - ip;
        y += f.title.draw_wrapped(cr, e.summary.trim(), (PREV_X + ip, y), (iw, (bottom - y).min(90.0)), p.text) + 10.0;
        let body = notes::plain(&e.body);
        if !body.trim().is_empty() && y < bottom {
            f.text.draw_wrapped(cr, body.trim(), (PREV_X + ip, y), (iw, bottom - y), p.subtext1);
        }
    }
    Ok(())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
