//! Notification history: what dusk-notify showed (and what Do-not-disturb hid), grouped by
//! app, newest first, with the highlighted one in full on the right.
//!
//!   dusk-pick notes
//!
//! Vim keys: j / k (or arrows) move, Ctrl+d / Ctrl+u half a page, g / G first and last.
//! Enter or Space goes to the app's window (or copies the text when it has none), or opens the
//! folder when files arrived; y copies.
//! x, Delete or dd dismisses one; D twice clears everything; u brings back what went. `/` searches; Enter keeps the
//! results, Esc drops them. q or Esc closes. Clicks and the wheel work too.

use crate::clipdata::ago;
use dusk_core::i3::{self, I3};
use dusk_core::filekind;
use dusk_core::notes::{self, Note, Received};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, FieldState, Kit, RowState, BTN, EDGE, FIELD, FOOT, INSET, ROW, TOP};
use dusk_core::x::{self, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::Arc;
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

/// "Open the folder", along the bottom of the card.
const FOLDER_BTN: (f64, f64, f64, f64) = (PREV_X + 12.0, PREV_Y + PREV_H - 12.0 - BTN, PREV_W - 24.0, BTN);
/// The pictures that arrived: three side by side, two rows at most.
const PIC: (f64, f64) = (117.0, 80.0);
const PIC_GAP: f64 = 8.0;
const PICS: usize = 6;

const G_BELL: &str = "\u{f009a}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up")]),
    ("Notification", &[("⏎", "go to the app, or open the folder"), ("y", "copy the text"), ("x", "dismiss it"), ("u", "undo"), ("D", "clear all (twice)"), ("/", "search")]),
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
    /// The note says what went wrong.
    bad: bool,
    /// Small versions of the pictures that arrived (None: being read, or it can't be).
    pics: HashMap<PathBuf, Option<cairo::ImageSurface>>,
    on_btn: bool,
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

    /// The one on the right: under the pointer, else the lit one.
    fn shown_note(&self) -> Option<&Note> {
        self.hover.or(Some(self.sel)).and_then(|n| self.shown.get(n)).map(|&i| &self.all[i])
    }

    /// Pictures on the right that nobody has asked for yet.
    fn missing_pics(&self) -> Vec<PathBuf> {
        let got = self.shown_note().and_then(|n| n.got.as_ref());
        let pics = got.into_iter().flat_map(|g| g.files.iter().take(PICS));
        pics.filter(|f| kind_of(f) == Some(filekind::Kind::Picture) && !self.pics.contains_key(*f)).cloned().collect()
    }

    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        if !(PAD..PAD + LIST_W).contains(&x) || !(self.list_y()..self.list_y() + self.list_h()).contains(&y) {
            return None;
        }
        let cy = y - self.list_y() + self.scroll;
        self.ys.iter().position(|&t| cy >= t && cy < t + CARD_H)
    }

    fn on_folder_btn(&self, x: f64, y: f64) -> bool {
        let (bx, by, bw, bh) = FOLDER_BTN;
        (bx..bx + bw).contains(&x) && (by..by + bh).contains(&y) && self.current().is_some_and(|n| n.got.is_some())
    }

    /// The lit one, unless its folder is gone: then the key line says so.
    fn openable(&mut self) -> Option<Note> {
        let n = self.current()?.clone();
        if let Some(g) = n.got.as_ref().filter(|g| !g.folder.is_dir()) {
            self.note = Some(format!("{} isn't there any more", tilde(&g.folder)));
            self.bad = true;
            return None;
        }
        Some(n)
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
        bad: false,
        pics: HashMap::new(),
        on_btn: false,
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
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk notifications")?;
    let keymap = Keymap::load(&xc)?;
    enum Msg {
        X(Event),
        Pic(PathBuf, Option<image::RgbaImage>),
    }
    let (tx, rx) = channel::<Msg>();
    {
        let (xc, tx) = (xc.clone(), tx.clone());
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
        });
    }
    // big photos take a moment to read: each on its own, and they show up as they're ready
    let read_pics = |st: &mut State| {
        for f in st.missing_pics() {
            st.pics.insert(f.clone(), None);
            let tx = tx.clone();
            std::thread::spawn(move || {
                let p = small(&f);
                let _ = tx.send(Msg::Pic(f, p));
            });
        }
    };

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
    read_pics(&mut st);
    let half = (st.list_h() / (CARD_H + GAP) / 2.0).max(1.0) as isize;
    let chosen = loop {
        let before = (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed, st.note.clone(), st.on_btn);
        let ev = match rx.recv()? {
            Msg::Pic(f, p) => {
                if let Some(s) = p.and_then(|p| dusk_core::icons::from_rgba_rows(p.as_raw(), p.width(), p.height(), p.width() as usize * 4, 4)) {
                    st.pics.insert(f, Some(s));
                    draw(&st)?;
                }
                continue;
            }
            Msg::X(e) => e,
        };
        let Some(ev) = k.event(&xc, &keymap, ev) else { continue };
        match ev {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                st.note = None;
                st.bad = false;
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
                        if let Some(n) = st.openable() {
                            break Some(Out::Open(n));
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
            Event::MotionNotify(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                st.hover = st.hit(x, y);
                st.on_btn = st.on_folder_btn(x, y);
            }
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
                            if let Some(n) = st.openable() {
                                break Some(Out::Open(n));
                            }
                        } else if st.on_folder_btn(x, y) {
                            if let Some(n) = st.openable() {
                                break Some(Out::Open(n));
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed, st.note.clone(), st.on_btn) != before {
            draw(&st)?;
            read_pics(&mut st);
        }
    };
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    match chosen {
        Some(Out::Open(n)) => {
            if let Some(g) = &n.got {
                let _ = std::process::Command::new("xdg-open").arg(&g.folder).spawn();
            } else if !focus_app(&n) {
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

fn tilde(p: &Path) -> String {
    match p.strip_prefix(dusk_core::config::home()) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

fn kind_of(p: &Path) -> Option<filekind::Kind> {
    filekind::of(&p.file_name()?.to_string_lossy())
}

/// A picture cut to fill its place on the card, the right way up (phones store photos turned).
fn small(p: &Path) -> Option<image::RgbaImage> {
    use image::ImageDecoder;
    let mut d = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let turn = d.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(d).ok()?;
    let (w, h) = (PIC.0 as u32, PIC.1 as u32);
    // small first, so turning it is cheap
    let side = img.width().min(img.height()).max(1);
    let s = (w.max(h) as f64 * 2.0 / side as f64).min(1.0);
    if s < 1.0 {
        img = img.thumbnail_exact(((img.width() as f64 * s) as u32).max(1), ((img.height() as f64 * s) as u32).max(1));
    }
    if let Some(t) = turn {
        img.apply_orientation(t);
    }
    Some(img.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgba8())
}

/// The title as it's shown: who sent the files is said next to it.
fn title(n: &Note) -> &str {
    let t = n.summary.trim();
    match &n.got {
        Some(g) => t.strip_suffix(g.from.as_str()).and_then(|t| t.strip_suffix(" from ")).unwrap_or(t),
        None => t,
    }
}

/// How far back the history goes: "Today", "Since yesterday", "Since 3 December".
fn since(all: &[Note], now: u64) -> String {
    use chrono::{Local, TimeZone};
    let day = |ms: u64| Local.timestamp_millis_opt(ms as i64).single().map(|t| t.date_naive());
    let (Some(first), Some(today)) = (all.iter().map(|n| n.ms).min().and_then(day), day(now)) else { return "Nothing here".into() };
    match (today - first).num_days() {
        ..=0 => "Today".into(),
        1 => "Since yesterday".into(),
        _ => format!("Since {}", first.format("%-d %B")),
    }
}

/// What a file that has no picture to show looks like.
fn file_look(p: &Palette, f: &Path) -> (&'static str, Rgb) {
    use filekind::Kind::*;
    match kind_of(f) {
        Some(Picture) => ("\u{f021f}", p.sky),
        Some(Video) => ("\u{f0567}", p.mauve),
        Some(Music) => ("\u{f075a}", p.pink),
        Some(Document) => ("\u{f0219}", p.blue),
        Some(Archive) => ("\u{f03d7}", p.yellow),
        Some(App) => ("\u{f03d7}", p.green),
        None => ("\u{f0214}", p.subtext0),
    }
}

/// The files that arrived, from `y` down, as many rows as fit above `bottom`.
fn draw_files(cr: &cairo::Context, k: &Kit, st: &State, g: &Received, x0: f64, y: f64, bottom: f64) -> Res<()> {
    let (w, h) = PIC;
    let rows = (((bottom - y + PIC_GAP) / (h + PIC_GAP)).floor().max(0.0) as usize).min(PICS / 3);
    let places = rows * 3;
    for (i, f) in g.files.iter().take(places).enumerate() {
        let (x, y) = (x0 + (i % 3) as f64 * (w + PIC_GAP), y + (i / 3) as f64 * (h + PIC_GAP));
        // the last place says how many more there are
        if i + 1 == places && g.count > places {
            x::fill_rounded(cr, x, y, w, h, 8.0, k.p.surface0);
            k.centred(cr, &k.b, &format!("+{}", g.count - i), x + w / 2.0, y + h / 2.0, k.p.text);
            break;
        }
        if let Some(Some(pic)) = st.pics.get(f) {
            x::fill_rounded(cr, x, y, w, h, 8.0, k.p.surface0);
            cr.save()?;
            x::rounded(cr, x, y, w, h, 8.0);
            cr.clip();
            cr.set_source_surface(pic, x, y)?;
            cr.paint()?;
            cr.restore()?;
        } else {
            let (icon, c) = file_look(&k.p, f);
            x::fill_rounded(cr, x, y, w, h, 8.0, c.mix(k.card, 0.75));
            k.ih.draw_centered(cr, icon, x + w / 2.0, y + h / 2.0, c);
        }
    }
    Ok(())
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
    let sub = since(&st.all, now);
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
        if st.bad {
            k.foot(cr, W, H, &format!("{} {t}", ui::G_ALERT), p.red, &[("x", "dismiss"), ("?", "all keys")]);
        } else if undo {
            k.foot(cr, W, H, t, p.peach, &[("u", "undo"), ("⏎", "open"), ("x", "dismiss"), ("?", "all keys")]);
        } else {
            k.foot(cr, W, H, t, p.green, &[("⏎", "open"), ("x", "dismiss"), ("?", "all keys")]);
        }
    } else if st.searching {
        k.foot(cr, W, H, &format!("{} found", st.shown.len()), p.subtext0, &[("⏎", "keep results"), ("Esc", "clear")]);
    } else if let Some(e) = st.current() {
        k.foot(cr, W, H, &one_line(title(e)), p.subtext0, &[("⏎", "open"), ("x", "dismiss"), ("/", "search"), ("?", "all keys")]);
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
        k.b.draw_clipped(cr, &one_line(title(e)), 64.0, cy - 8.0, max - ww - 10.0, p.text);
        let detail = match &e.got {
            Some(g) => format!("Saved to {}", tilde(&g.folder)),
            None => one_line(&notes::plain(&e.body)),
        };
        k.s.draw_clipped(cr, &detail, 64.0, cy + 9.0, max, k.quiet_on(s));
    }
    cr.restore()?;
    k.scroll_px(cr, PREV_X - 3.0, ly, lh, st.scroll, st.total);
    if st.shown.is_empty() {
        k.centred(cr, &k.b, "Nothing matches", PAD + LIST_W / 2.0, ly + 60.0, p.text);
    }

    // the whole of it (hover wins)
    k.card(cr, PREV_X, PREV_Y, PREV_W, PREV_H);
    if let Some(e) = st.shown_note() {
        let x0 = PREV_X + 12.0;
        let iw = PREV_W - 24.0;
        let (icon, c) = look(p, e);
        k.circle(cr, (x0 + 16.0, PREV_Y + 28.0, 16.0), icon, c, k.card);
        let mut meta = ago(now, e.ms);
        if let Some(g) = &e.got {
            meta.push_str(&format!(" · from {}", g.from));
        }
        if e.urgency >= 2 {
            meta.push_str(" · critical");
        }
        if e.missed {
            meta.push_str(" · missed (Do not disturb)");
        }
        k.b.draw_clipped(cr, e.app_name(), x0 + 44.0, PREV_Y + 20.0, iw - 44.0, p.text);
        k.s.draw_clipped(cr, &meta, x0 + 44.0, PREV_Y + 37.0, iw - 44.0, if e.missed { p.peach } else { k.quiet });
        let mut y = PREV_Y + 60.0;
        let bottom = if e.got.is_some() { FOLDER_BTN.1 - 12.0 } else { PREV_Y + PREV_H - 12.0 };
        y += k.t.draw_wrapped(cr, title(e), (x0, y), (iw, (bottom - y).min(90.0)), p.text) + 8.0;
        let body = notes::plain(&e.body);
        if !body.trim().is_empty() && y < bottom {
            // (leave room for a row of pictures)
            let room = if e.got.is_some() { bottom - y - PIC.1 - 12.0 } else { bottom - y };
            y += k.f.draw_wrapped(cr, body.trim(), (x0, y), (iw, room), p.subtext1) + 12.0;
        }
        if let Some(g) = &e.got {
            draw_files(cr, k, st, g, x0, y, bottom)?;
            k.btn(cr, FOLDER_BTN, "Open the folder", BtnKind::Plain, st.on_btn, false);
        }
    }
    Ok(())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(all: Vec<Note>) -> State {
        let mut st = State {
            all,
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
            gone: vec![],
            note: None,
            bad: false,
            pics: HashMap::new(),
            on_btn: false,
            clear_armed: false,
        };
        st.refilter();
        st
    }

    fn arrived(ms: u64, folder: &Path, what: &str, names: &[&str], count: usize) -> Note {
        Note {
            ms,
            id: ms as u32,
            urgency: 1,
            app: "LocalSend".into(),
            summary: format!("Received {what} from Pixel 8"),
            body: format!("{}\nSaved to {}", names.iter().take(3).copied().collect::<Vec<_>>().join(", "), tilde(folder)),
            got: Some(Received { from: "Pixel 8".into(), folder: folder.into(), count, files: names.iter().map(|n| folder.join(n)).collect() }),
            ..Default::default()
        }
    }

    #[test]
    fn titles_and_days() {
        let n = arrived(1, Path::new("/x"), "3 photos", &["a.jpg"], 3);
        assert_eq!(title(&n), "Received 3 photos");
        assert_eq!(title(&Note { got: None, ..n }), "Received 3 photos from Pixel 8");
        let now = 1_797_070_000_000;
        assert_eq!(since(&[], now), "Nothing here");
        assert_eq!(since(&[Note { ms: now, ..Default::default() }], now), "Today");
        assert_eq!(since(&[Note { ms: now - 86_400_000, ..Default::default() }], now), "Since yesterday");
    }

    #[test]
    fn a_folder_that_is_gone() {
        let mut st = state(vec![arrived(1, Path::new("/not/there"), "1 photo", &["a.jpg"], 1)]);
        assert!(st.openable().is_none() && st.bad);
        let (x, y, ..) = FOLDER_BTN;
        assert!(st.on_folder_btn(x + 5.0, y + 5.0) && !st.on_folder_btn(x + 5.0, y - 5.0));
        assert_eq!(st.missing_pics().len(), 1);
    }

    /// DUSK_HISTORY_PNG=dir cargo test -p dusk-pick notes::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_HISTORY_PNG") else { return };
        let out = PathBuf::from(out);
        let k = Kit::new(&Config::load());
        let d = out.join("in");
        std::fs::create_dir_all(&d).unwrap();
        for (i, n) in ["trip.jpg", "beach.jpg", "sunset.jpg", "a.jpg", "b.jpg"].iter().enumerate() {
            let i = i as u32;
            image::RgbImage::from_fn(900, 1200, |x, y| image::Rgb([(x / 4) as u8, (y / 5) as u8, (i * 50) as u8])).save(d.join(n)).unwrap();
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let min = |m: u64| now - m * 60_000;
        let many = ["trip.jpg", "beach.jpg", "sunset.jpg", "a.jpg", "b.jpg", "c.jpg", "d.jpg"];
        let mut st = state(vec![
            Note { ms: min(180), id: 900, urgency: 1, missed: true, app: "Discord".into(), summary: "Sam".into(), body: "Are you coming tonight?".into(), ..Default::default() },
            Note { ms: min(60), id: 901, urgency: 1, missed: true, app: "LocalSend".into(), summary: "Pixel 8 wants to send 3 photos".into(), body: "a.jpg, b.jpg, c.jpg · 12.4 MB".into(), ..Default::default() },
            arrived(min(30), &d, "4 files", &["clip.mp4", "notes.pdf", "song.mp3", "thing.xyz"], 4),
            arrived(min(20), &d, "30 photos", &many, 30),
            arrived(min(12), &d, "3 photos", &many[..3], 3),
        ]);
        for n in 0..4 {
            st.go(n);
            for f in st.missing_pics() {
                let p = small(&f).and_then(|p| dusk_core::icons::from_rgba_rows(p.as_raw(), p.width(), p.height(), p.width() as usize * 4, 4));
                st.pics.insert(f, p);
            }
            if n == 3 {
                st.sel = 0;
                st.note = Some("~/Downloads isn't there any more".into());
                st.bad = true;
            }
            let s = x::new_surface(W as u16, H as u16);
            paint(&cairo::Context::new(&s).unwrap(), &k, &st, now, true).unwrap();
            s.write_to_png(&mut std::fs::File::create(out.join(format!("{n}.png"))).unwrap()).unwrap();
        }
    }
}
