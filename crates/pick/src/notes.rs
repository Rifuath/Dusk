//! Notification history: what dusk-notify showed (and what Do-not-disturb hid), grouped by
//! app, newest first, with the highlighted one in full on the right.
//!
//!   dusk-pick notes
//!
//! Vim keys: j / k (or arrows) move, Ctrl+d / Ctrl+u half a page, g / G first and last.
//! Enter or Space goes to the app's window (or copies the text when it has none); y copies.
//! x, Delete or dd dismisses one; D twice clears everything; u brings back what went. `/` searches; Enter keeps the
//! results, Esc drops them. q or Esc closes. Clicks and the wheel work too.

use crate::clipdata::ago;
use dusk_core::i3::{self, I3};
use dusk_core::notes::{self, Note};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, FieldState, Kit, RowState, EDGE, FIELD, FOOT, INSET, ROW, TOP};
use dusk_core::x::{self, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const W: f64 = 780.0;
const H: f64 = 520.0;
/// The rows' fill; their text is 12 px inside it.
const PAD: f64 = INSET;
const LIST_W: f64 = 356.0;
const HEAD_H: f64 = 28.0;
const CARD_H: f64 = ROW;
const GAP: f64 = 0.0;
const PREV_X: f64 = 380.0;
const PREV_W: f64 = W - PREV_X - INSET;
const PREV_Y: f64 = TOP;
const PREV_H: f64 = H - FOOT - 16.0 - PREV_Y;

const G_BELL: &str = "\u{f009a}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up")]),
    ("Notification", &[("⏎", "go to the app"), ("y", "copy the text"), ("x", "dismiss it"), ("u", "undo"), ("D", "clear all (twice)"), ("/", "search")]),
    ("Anywhere", ui::ANYWHERE),
];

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
    /// Dismissed since this opened: u brings the last lot back, each to its place.
    gone: Vec<Vec<(usize, Note)>>,
    note: Option<String>,
    /// D was pressed once: the next D clears everything.
    clear_armed: bool,
}

impl State {
    /// The search field is there only while it's used.
    fn list_y(&self) -> f64 {
        if self.searching || !self.query.is_empty() {
            TOP + FIELD + 12.0
        } else {
            TOP - 4.0
        }
    }

    fn list_h(&self) -> f64 {
        H - FOOT - 12.0 - self.list_y()
    }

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
                    y += 8.0;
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
        (self.total - self.list_h()).max(0.0)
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
        if y + CARD_H > self.scroll + self.list_h() {
            self.scroll = y + CARD_H - self.list_h();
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
        if !(PAD..PAD + LIST_W).contains(&x) || !(self.list_y()..self.list_y() + self.list_h()).contains(&y) {
            return None;
        }
        let cy = y - self.list_y() + self.scroll;
        self.ys.iter().position(|&t| cy >= t && cy < t + CARD_H)
    }

    fn dismiss(&mut self) {
        let Some(&i) = self.shown.get(self.sel) else { return };
        let n = self.all.remove(i);
        self.note = Some(format!("Dismissed “{}”", crate::clipdata::one_line(&n.summary, 24)));
        self.gone.push(vec![(i, n)]);
        let _ = notes::save(&file(), &self.all);
        self.refilter();
    }

    fn clear(&mut self) {
        self.note = Some(format!("Cleared all {}", self.all.len()));
        self.gone.push(self.all.drain(..).enumerate().collect());
        let _ = notes::save(&file(), &self.all);
        self.refilter();
    }

    fn undo(&mut self) {
        let Some(lot) = self.gone.pop() else { return };
        let first = lot.first().map(|l| l.0);
        for (i, n) in lot {
            let i = i.min(self.all.len());
            self.all.insert(i, n);
        }
        let _ = notes::save(&file(), &self.all);
        self.refilter();
        if let Some(n) = self.shown.iter().position(|&x| Some(x) == first) {
            self.go(n as isize);
        }
        self.note = Some("It's back".into());
    }
}

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let k = Kit::new(cfg);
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
        gone: vec![],
        note: None,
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
            paint(&cr, &k, st, now, enabled)?;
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
    let half = (st.list_h() / (CARD_H + GAP) / 2.0).max(1.0) as isize;
    let chosen = loop {
        let before = (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed, st.note.clone());
        let Some(ev) = k.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        match ev {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                st.note = None;
                let sel = st.sel as isize;
                st.hover = None;
                let was_d = std::mem::take(&mut st.pending_d);
                let was_clear = std::mem::take(&mut st.clear_armed);
                match (key, ctrl) {
                    // Esc keeps everything D was about to clear
                    (Key::Escape, _) if was_clear => {}
                    (Key::Down, _) => st.go(sel + 1),
                    (Key::Up, _) => st.go(sel - 1),
                    (Key::PageDown, _) | (Key::Char('d'), true) => st.go(sel + half),
                    (Key::PageUp, _) => st.go(sel - half),
                    (Key::Char('u'), true) if !st.searching => st.go(sel - half),
                    (Key::Delete, _) if !st.searching => st.dismiss(),
                    _ if st.searching => match (key, ctrl) {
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
                    (Key::Char('/'), false) => {
                        st.searching = true;
                        st.reveal();
                    }
                    (Key::Char('?'), false) => k.open_help(&xc, win, "Notifications", KEYS)?,
                    (Key::Char('u'), false) => st.undo(),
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
        if (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed, st.note.clone()) != before {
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

/// The icon of a notification: what it's about when we can tell, else a bell in its app's colour.
fn look(p: &Palette, n: &Note) -> (&'static str, Rgb) {
    let app = n.app_name().to_lowercase();
    let has = |w: &str| app.contains(w);
    if n.urgency >= 2 {
        (ui::G_ALERT, p.red)
    } else if has("localsend") {
        ("\u{f048a}", p.accent)
    } else if has("battery") || has("power") {
        ("\u{f0079}", p.green)
    } else if has("bluetooth") {
        ("\u{f00af}", p.blue)
    } else if has("update") || has("package") {
        ("\u{f03d7}", p.sky)
    } else if n.summary.to_lowercase().starts_with("screenshot") {
        ("\u{f0e51}", p.sky)
    } else {
        (G_BELL, app_colour(p, n.app_name()))
    }
}

fn paint(cr: &cairo::Context, k: &Kit, st: &State, now: u64, enabled: bool) -> Res<()> {
    let p = &k.p;
    let (ly, lh) = (st.list_y(), st.list_h());
    k.frame(cr, W, H);
    let missed = st.all.iter().filter(|n| n.missed).count();
    let n = st.all.len();
    let sub = if n == 0 { "Nothing here".to_string() } else { format!("{n} notification{}", if n == 1 { "" } else { "s" }) };
    let right = if !st.query.is_empty() {
        format!("{} of {n}", st.shown.len())
    } else if missed > 0 {
        format!("{missed} missed")
    } else {
        String::new()
    };
    k.head(cr, W, G_BELL, p.accent, "Notifications", &sub, &right);

    // the key line: what just happened, or the one you're on
    let undo = !st.gone.is_empty();
    if st.clear_armed {
        k.foot(cr, W, H, &format!("Press again to clear all {n}"), p.red, &[("D", "clear all"), ("Esc", "keep")]);
    } else if let Some(t) = &st.note {
        if undo {
            k.foot(cr, W, H, t, p.peach, &[("u", "undo"), ("⏎", "open"), ("x", "dismiss"), ("?", "all keys")]);
        } else {
            k.foot(cr, W, H, t, p.green, &[("⏎", "open"), ("x", "dismiss"), ("?", "all keys")]);
        }
    } else if st.searching {
        k.foot(cr, W, H, &format!("{} found", st.shown.len()), p.subtext0, &[("⏎", "keep results"), ("Esc", "clear")]);
    } else if let Some(e) = st.current() {
        k.foot(cr, W, H, &one_line(&e.summary), p.subtext0, &[("⏎", "open"), ("x", "dismiss"), ("/", "search"), ("?", "all keys")]);
    } else {
        k.foot(cr, W, H, "", p.accent, &[("?", "all keys"), ("q", "close")]);
    }

    if st.all.is_empty() {
        let why = if enabled { "They show up here after they pop up, and while Do not disturb is on" } else { "Notification history is off: Settings, Panels and alerts" };
        k.empty(cr, W, (TOP + H - FOOT) / 2.0, G_BELL, "All read", why);
        return Ok(());
    }
    if st.searching || !st.query.is_empty() {
        k.field(cr, EDGE, TOP, LIST_W - 24.0, ui::G_SEARCH, &st.query, "Search", if st.searching { FieldState::Typing } else { FieldState::Rest });
    }

    // the list
    cr.save()?;
    cr.rectangle(PAD, ly, LIST_W, lh);
    cr.clip();
    for (top, app, _) in &st.heads {
        let y = ly + top - st.scroll;
        if y + HEAD_H >= ly && y <= ly + lh {
            k.caption(cr, EDGE, y + HEAD_H / 2.0 + 2.0, app);
        }
    }
    for (n, &i) in st.shown.iter().enumerate() {
        let y = ly + st.ys[n] - st.scroll;
        if y + CARD_H < ly || y > ly + lh {
            continue;
        }
        let e = &st.all[i];
        let s = RowState::of(n == st.sel, st.hover == Some(n));
        let bg = k.row(cr, PAD, y, LIST_W, CARD_H, s);
        let cy = y + CARD_H / 2.0;
        let (icon, c) = look(p, e);
        k.circle(cr, (EDGE + 16.0, cy, 16.0), icon, c, bg);
        // "missed" is written out, not only coloured
        let when = ago(now, e.ms).replace(" ago", "");
        let (when, wc) = if e.missed { (format!("missed · {when}"), p.peach) } else { (when, k.quiet_on(s)) };
        let ww = k.right(cr, &when, PAD + LIST_W - 12.0, cy - 8.0, wc);
        let max = PAD + LIST_W - 12.0 - 64.0;
        k.b.draw_clipped(cr, &one_line(&e.summary), 64.0, cy - 8.0, max - ww - 10.0, p.text);
        k.s.draw_clipped(cr, &one_line(&notes::plain(&e.body)), 64.0, cy + 9.0, max, k.quiet_on(s));
    }
    cr.restore()?;
    k.scroll_px(cr, PREV_X - 3.0, ly, lh, st.scroll, st.total);
    if st.shown.is_empty() {
        k.centred(cr, &k.b, "Nothing matches", PAD + LIST_W / 2.0, ly + 60.0, p.text);
    }

    // the whole of it (hover wins)
    k.card(cr, PREV_X, PREV_Y, PREV_W, PREV_H);
    let show = st.hover.or(Some(st.sel)).and_then(|n| st.shown.get(n)).map(|&i| &st.all[i]);
    if let Some(e) = show {
        let x0 = PREV_X + 12.0;
        let iw = PREV_W - 24.0;
        let (icon, c) = look(p, e);
        k.circle(cr, (x0 + 16.0, PREV_Y + 28.0, 16.0), icon, c, k.card);
        let mut meta = ago(now, e.ms);
        if e.urgency >= 2 {
            meta.push_str(" · critical");
        }
        if e.missed {
            meta.push_str(" · missed (Do not disturb)");
        }
        k.b.draw_clipped(cr, e.app_name(), x0 + 44.0, PREV_Y + 20.0, iw - 44.0, p.text);
        k.s.draw_clipped(cr, &meta, x0 + 44.0, PREV_Y + 37.0, iw - 44.0, if e.missed { p.peach } else { k.quiet });
        let mut y = PREV_Y + 60.0;
        let bottom = PREV_Y + PREV_H - 12.0;
        y += k.t.draw_wrapped(cr, e.summary.trim(), (x0, y), (iw, (bottom - y).min(90.0)), p.text) + 8.0;
        let body = notes::plain(&e.body);
        if !body.trim().is_empty() && y < bottom {
            k.f.draw_wrapped(cr, body.trim(), (x0, y), (iw, bottom - y), p.subtext1);
        }
    }
    Ok(())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
