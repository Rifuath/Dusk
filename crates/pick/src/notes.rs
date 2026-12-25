//! Notification history: what dusk-notify showed (and what Do-not-disturb hid), grouped by
//! app, newest first, at the Calendar's size. The lit one opens in its place: the whole text, the
//! files that arrived as cards in a row, or the picture it's about, over a button that says what
//! Enter does. One with nothing more to show stays a row.
//!
//!   dusk-pick notes
//!
//! Vim keys: j / k (or arrows) move, Ctrl+d / Ctrl+u half a page, g / G first and last.
//! Enter or Space opens the folder when files arrived, or the picture, or goes to the app's window
//! (or copies the text when it has none); h / l slide the files; y copies.
//! x, Delete or dd dismisses one; D twice clears everything; u brings back what went. `/` searches; Enter keeps the
//! results, Esc drops them. q or Esc closes. A click opens a row, the next one does what Enter does;
//! a click on a file opens that file.

use crate::files;
use crate::clipdata::ago;
use dusk_core::i3::{self, I3};
use dusk_core::filekind;
use dusk_core::notes::{self, Note, Received};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, FieldState, Kit, RowState, BTN, EDGE, FIELD, FOOT, INSET, ROW, TOP};
use dusk_core::x::{self, Key, Keymap, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::collections::HashMap;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const W: f64 = 384.0;
/// The Calendar's: going from one to the other moves nothing.
const H: f64 = crate::panels::panel_h();
const LIST_W: f64 = W - INSET * 2.0;
const HEAD_H: f64 = 28.0;
/// Where a row's words start, and how wide they may be.
const TEXT_X: f64 = 64.0;
const TEXT_W: f64 = W - EDGE - TEXT_X;

/// Inside an open row: how wide, and the room for its button.
const IN_W: f64 = W - EDGE * 2.0;
const UNDER: f64 = 12.0 + BTN + 12.0;
/// A file's card, from one to the next, and the picture in it.
const CARD: (f64, f64) = (99.0, 112.0);
const CARD_STEP: f64 = CARD.0 + 8.0;
const PIC: (f64, f64) = (CARD.0 - 8.0, 62.0);
/// The picture a notification is about.
const BIG: (f64, f64) = (IN_W, 180.0);

const G_BELL: &str = "\u{f009a}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up")]),
    ("Notification", &[("⏎", "what its button says"), ("h/l", "slide the files"), ("y", "copy the text"), ("x", "dismiss it"), ("u", "undo"), ("D", "clear all (twice)"), ("/", "search")]),
    ("Anywhere", ui::ANYWHERE),
];

fn file() -> PathBuf {
    sys::cache_dir().join("notes")
}

/// What the lit one shows under its row.
#[derive(Clone, Debug, PartialEq)]
enum More {
    /// The row says it all.
    Nothing,
    /// The text, this high; with its title, when the row cuts that off.
    Text(f64, bool),
    Files,
    Picture(PathBuf),
}

/// What Enter does.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Open(PathBuf),
    /// i3's id of a window of the app that sent it.
    Window(i64),
    Copy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Row(usize),
    Btn,
    File(usize),
    /// Between two files: nothing to press, but the wheel slides them.
    Strip,
}

struct State<'a> {
    k: &'a Kit,
    /// For measuring.
    cr: cairo::Context,
    all: Vec<Note>,
    /// Indices into `all` in display order (grouped by app).
    shown: Vec<usize>,
    /// Top of each row, in list coordinates, with none of them open.
    ys: Vec<f64>,
    /// Each app's name, over this row.
    heads: Vec<(usize, String)>,
    sel: usize,
    more: More,
    /// How far the files are slid.
    slide: f64,
    /// The open windows: i3's id, and the class as `norm` has it.
    wins: Vec<(i64, String)>,
    scroll: f64,
    query: String,
    searching: bool,
    hover: Option<Hit>,
    pending_d: bool,
    /// Dismissed since this opened: u brings the last lot back, each to its place.
    gone: Vec<Vec<(usize, Note)>>,
    note: Option<String>,
    /// The note says what went wrong.
    bad: bool,
    /// Small versions of the pictures that arrived (None: being read, or it can't be).
    pics: HashMap<PathBuf, Option<cairo::ImageSurface>>,
    /// D was pressed once: the next D clears everything.
    clear_armed: bool,
}

impl<'a> State<'a> {
    fn new(k: &'a Kit, all: Vec<Note>, wins: Vec<(i64, String)>) -> State<'a> {
        let mut st = State {
            k,
            cr: cairo::Context::new(x::new_surface(1, 1)).expect("a surface to measure on"),
            all,
            shown: vec![],
            ys: vec![],
            heads: vec![],
            sel: 0,
            more: More::Nothing,
            slide: 0.0,
            wins,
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
        };
        st.refilter();
        st
    }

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
        for (n, &i) in self.shown.iter().enumerate() {
            let app = self.all[i].app_name();
            if self.heads.last().is_none_or(|h| h.1 != app) {
                y += if n > 0 { 8.0 } else { 0.0 } + HEAD_H;
                self.heads.push((n, app.to_string()));
            }
            self.ys.push(y);
            y += ROW;
        }
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.hover = None;
        self.open();
        self.reveal();
    }

    /// Find out what there is to see of the lit one.
    fn open(&mut self) {
        self.slide = 0.0;
        self.more = More::Nothing;
        let Some(n) = self.current() else { return };
        self.more = if n.got.as_ref().is_some_and(|g| !g.files.is_empty()) {
            More::Files
        } else if let Some(p) = picture(n) {
            More::Picture(p)
        } else {
            let (k, cr, body) = (self.k, &self.cr, notes::plain(&n.body));
            let titled = k.b.measure(cr, &one_line(&n.summary)).0 > TEXT_W - k.s.measure(cr, &when(n, now())).0 - 10.0;
            if titled || k.s.measure(cr, &one_line(&body)).0 > TEXT_W {
                let room = self.list_h() - HEAD_H - ROW - UNDER - 20.0;
                More::Text(draw_text(cr, k, n, titled, 0.0, room) + 20.0, titled)
            } else {
                More::Nothing
            }
        };
    }

    /// How high what the lit one shows is.
    fn more_h(&self) -> f64 {
        match self.more {
            More::Nothing => 0.0,
            More::Text(h, _) => h,
            More::Files => CARD.1,
            More::Picture(_) => BIG.1,
        }
    }

    fn row_h(&self, n: usize) -> f64 {
        if n == self.sel && self.more != More::Nothing { ROW + self.more_h() + UNDER } else { ROW }
    }

    /// Where a row is in the list: the lit one pushes down what's after it.
    fn row_y(&self, n: usize) -> f64 {
        self.ys[n] + if n > self.sel { self.row_h(self.sel) - ROW } else { 0.0 }
    }

    fn total(&self) -> f64 {
        self.shown.len().checked_sub(1).map_or(0.0, |n| self.row_y(n) + self.row_h(n))
    }

    fn max_scroll(&self) -> f64 {
        (self.total() - self.list_h()).max(0.0)
    }

    fn reveal(&mut self) {
        if self.shown.is_empty() {
            self.scroll = 0.0;
            return;
        }
        let (y, h) = (self.ys[self.sel], self.row_h(self.sel));
        // first of its app: show the name too
        let top = if self.heads.iter().any(|h| h.0 == self.sel) { y - HEAD_H } else { y };
        self.scroll = self.scroll.max(y + h - self.list_h()).min(top).clamp(0.0, self.max_scroll());
    }

    fn go(&mut self, to: isize) {
        let to = to.clamp(0, (self.shown.len() as isize - 1).max(0)) as usize;
        if to != self.sel {
            self.sel = to;
            self.open();
        }
        self.reveal();
    }

    /// Light the row that was clicked, and keep it under the pointer where the list allows.
    fn click(&mut self, n: usize) {
        let on_screen = self.row_y(n) - self.scroll;
        self.go(n as isize);
        self.scroll = (self.row_y(n) - on_screen).clamp(0.0, self.max_scroll());
        self.reveal();
    }

    fn current(&self) -> Option<&Note> {
        self.shown.get(self.sel).map(|&i| &self.all[i])
    }

    /// How many cards the files take: one more for those that aren't named.
    fn cards(&self) -> usize {
        match (&self.more, self.current().and_then(|n| n.got.as_ref())) {
            (More::Files, Some(g)) => g.files.len() + (g.count > g.files.len()) as usize,
            _ => 0,
        }
    }

    fn max_slide(&self) -> f64 {
        (self.cards() as f64 * CARD_STEP - (CARD_STEP - CARD.0) - IN_W).max(0.0)
    }

    fn slide(&mut self, right: bool) {
        self.slide = (self.slide + if right { CARD_STEP } else { -CARD_STEP }).clamp(0.0, self.max_slide());
    }

    /// Pictures on the screen that nobody has asked for yet, and the size they're wanted in.
    fn missing_pics(&self) -> Vec<(PathBuf, (f64, f64))> {
        let mut v = match (&self.more, self.current().and_then(|n| n.got.as_ref())) {
            (More::Picture(p), _) => vec![(p.clone(), BIG)],
            (More::Files, Some(g)) => {
                let on = g.files.iter().skip((self.slide / CARD_STEP) as usize).take(5);
                on.filter(|f| kind_of(f) == Some(filekind::Kind::Picture)).map(|f| (f.clone(), PIC)).collect()
            }
            _ => vec![],
        };
        v.retain(|(f, _)| !self.pics.contains_key(f));
        v
    }

    fn at(&self, x: f64, y: f64) -> Option<Hit> {
        if !(INSET..INSET + LIST_W).contains(&x) || !(self.list_y()..self.list_y() + self.list_h()).contains(&y) {
            return None;
        }
        let y = y - self.list_y() + self.scroll;
        let n = (0..self.shown.len()).find(|&n| (0.0..self.row_h(n)).contains(&(y - self.row_y(n))))?;
        let (y, h) = (y - self.row_y(n) - ROW, self.more_h());
        if y < 0.0 || h == 0.0 {
            return Some(Hit::Row(n));
        }
        if (h + 12.0..h + 12.0 + BTN).contains(&y) && (EDGE..EDGE + IN_W).contains(&x) {
            return Some(Hit::Btn);
        }
        if self.more != More::Files || y >= h {
            return Some(Hit::Row(n));
        }
        let x = x - EDGE + self.slide;
        let i = (x / CARD_STEP).floor();
        Some(if x >= 0.0 && x - i * CARD_STEP < CARD.0 && (i as usize) < self.cards() { Hit::File(i as usize) } else { Hit::Strip })
    }

    /// What Enter does with the lit one: what it's about first, then who sent it.
    fn act(&self) -> Option<Act> {
        let n = self.current()?;
        Some(match (&n.got, &self.more) {
            (Some(g), _) => Act::Open(g.folder.clone()),
            (_, More::Picture(p)) => Act::Open(p.clone()),
            _ => window_of(n, &self.wins).map_or(Act::Copy, Act::Window),
        })
    }

    /// Do it, unless what it opens is gone: then the key line says so.
    fn chosen(&mut self, act: Option<Act>) -> Option<(Act, Note)> {
        let (act, n) = (act?, self.current()?.clone());
        if let Act::Open(p) = &act {
            if !p.exists() {
                let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                self.note = Some(format!("{} isn't there any more", crate::clipdata::one_line(&name, 16)));
                self.bad = true;
                return None;
            }
        }
        Some((act, n))
    }

    fn dismiss(&mut self) {
        let Some(&i) = self.shown.get(self.sel) else { return };
        let n = self.all.remove(i);
        self.note = Some(format!("Dismissed “{}”", crate::clipdata::one_line(&n.summary, 16)));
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

pub fn run(xc: Xc, cfg: &Config, args: &crate::Args) -> Res<()> {
    let k = Kit::new(cfg);
    // asked while the fonts load
    let wins = std::thread::spawn(windows);
    let all = notes::load(&file());
    let mut st = State::new(&k, all, wins.join().unwrap_or_default());
    // the bell on the bar starts counting again
    notes::mark_seen(&file());
    sys::poke_bar();
    let enabled = cfg.panels.notify_history && cfg.panels.notifications;

    let (w16, h16) = (W as u16, H as u16);
    let rect = crate::place(&xc, cfg, args, w16, h16);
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
            while let Ok(e) = xc.wait() {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
        });
    }
    // big photos take a moment to read: each on its own, and they show up as they're ready
    let read_pics = |st: &mut State| {
        for (f, (w, h)) in st.missing_pics() {
            st.pics.insert(f.clone(), None);
            let tx = tx.clone();
            std::thread::spawn(move || {
                let p = files::thumb(&f, (w as u32, h as u32));
                let _ = tx.send(Msg::Pic(f, p));
            });
        }
    };

    let draw = |st: &State| -> Res<()> {
        let surf = x::new_surface(w16, h16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &k, st, now(), enabled)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(&st)?;
    read_pics(&mut st);
    let half = (st.list_h() / ROW / 2.0).max(1.0) as isize;
    let chosen = loop {
        let before = (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed, st.note.clone(), st.slide);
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
                        st.open();
                        st.reveal();
                    }
                    (Key::Char('?'), false) => k.open_help(&xc, win, "Notifications", KEYS)?,
                    (Key::Char('u'), false) => st.undo(),
                    (Key::Char('j'), false) => st.go(sel + 1),
                    (Key::Char('k'), false) => st.go(sel - 1),
                    (Key::Char('h'), false) | (Key::Left, _) => st.slide(false),
                    (Key::Char('l'), false) | (Key::Right, _) => st.slide(true),
                    (Key::Char('g'), false) | (Key::Home, _) => st.go(0),
                    (Key::Char('G'), false) | (Key::End, _) => st.go(isize::MAX / 2),
                    (Key::Char('x'), false) => st.dismiss(),
                    (Key::Char('d'), false) if was_d => st.dismiss(),
                    (Key::Char('d'), false) => st.pending_d = true,
                    (Key::Char('D'), false) if was_clear => st.clear(),
                    (Key::Char('D'), false) if !st.all.is_empty() => st.clear_armed = true,
                    (Key::Char('y'), false) => {
                        if let Some(c) = st.chosen(Some(Act::Copy)) {
                            break Some(c);
                        }
                    }
                    (Key::Enter, _) | (Key::Char(' '), false) => {
                        if let Some(c) = st.chosen(st.act()) {
                            break Some(c);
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
                st.hover = st.at(e.event_x as f64, e.event_y as f64);
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                match e.detail {
                    4 | 5 => {
                        if st.max_slide() > 0.0 && matches!(st.at(x, y), Some(Hit::File(_) | Hit::Strip)) {
                            st.slide(e.detail == 5);
                        } else {
                            st.scroll = (st.scroll + if e.detail == 4 { -ROW } else { ROW }).clamp(0.0, st.max_scroll());
                        }
                        st.hover = st.at(x, y);
                    }
                    3 => break None,
                    _ if x < 0.0 || y < 0.0 || x > W || y > H => break None,
                    1 => {
                        let act = match st.at(x, y) {
                            Some(Hit::Row(n)) if n != st.sel => {
                                st.click(n);
                                st.hover = st.at(x, y);
                                None
                            }
                            // (the last card stands for the files that aren't named)
                            Some(Hit::File(i)) => st.current().and_then(|n| n.got.as_ref()?.files.get(i).cloned()).map(Act::Open).or(st.act()),
                            Some(Hit::Row(_) | Hit::Btn) => st.act(),
                            _ => None,
                        };
                        if let Some(c) = st.chosen(act) {
                            break Some(c);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.clear_armed, st.note.clone(), st.slide) != before {
            draw(&st)?;
            read_pics(&mut st);
        }
    };
    xc.close(win);
    match chosen {
        Some((Act::Open(p), _)) => {
            let _ = std::process::Command::new("xdg-open").arg(p).spawn();
        }
        Some((Act::Window(id), _)) if I3::connect().and_then(|mut c| c.command(&format!("[con_id={id}] focus"))).is_ok() => {}
        Some((_, n)) => crate::sources::copy_text(&text_of(&n)),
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

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// At the right of a row. "missed" is written out, not only coloured.
fn when(n: &Note, now: u64) -> String {
    let t = ago(now, n.ms).replace(" ago", "");
    if n.missed { format!("missed · {t}") } else { t }
}

/// The picture it's about: one that's there and isn't an icon, which is small or square.
fn picture(n: &Note) -> Option<PathBuf> {
    let p = match n.icon.strip_prefix("file://") {
        Some(p) => PathBuf::from(std::ffi::OsString::from_vec(notes::unpercent(p))),
        None => PathBuf::from(&n.icon),
    };
    let (w, h) = p.is_absolute().then(|| image::image_dimensions(&p).ok())??;
    (w != h && w.max(h) > 256).then_some(p)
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

/// The picture `f`, filling this place, or what kind of file it is until there's one.
fn draw_pic(cr: &cairo::Context, k: &Kit, st: &State, f: &Path, (x, y, w, h): (f64, f64, f64, f64)) -> Res<()> {
    if let Some(Some(pic)) = st.pics.get(f) {
        cr.save()?;
        x::rounded(cr, x, y, w, h, 6.0);
        cr.clip();
        cr.set_source_surface(pic, x, y)?;
        cr.paint()?;
        cr.restore()?;
    } else {
        let (icon, c) = file_look(&k.p, f);
        x::fill_rounded(cr, x, y, w, h, 6.0, c.mix(k.card, 0.75));
        k.ih.draw_centered(cr, icon, x + w / 2.0, y + h / 2.0, c);
    }
    Ok(())
}

/// The files that arrived, as cards in one row.
fn draw_files(cr: &cairo::Context, k: &Kit, st: &State, g: &Received, y: f64) -> Res<()> {
    let line = |f: &x::Font, t: &str, x: f64, cy: f64, c: Rgb| {
        let max = CARD.0 - 12.0;
        f.draw_clipped(cr, t, x + (CARD.0 - f.measure(cr, t).0.min(max)) / 2.0, cy, max, c);
    };
    for i in 0..st.cards() {
        let x = EDGE + i as f64 * CARD_STEP - st.slide;
        if x + CARD.0 < INSET || x > W - INSET {
            continue;
        }
        let over = st.hover == Some(Hit::File(i));
        x::fill_rounded(cr, x, y, CARD.0, CARD.1, 8.0, if over { k.p.surface1 } else { k.card });
        let Some(f) = g.files.get(i) else {
            line(&k.b, &format!("+{}", g.count - i), x, y + CARD.1 / 2.0 - 8.0, k.p.text);
            line(&k.s, "more", x, y + CARD.1 / 2.0 + 9.0, k.quiet);
            break;
        };
        draw_pic(cr, k, st, f, (x + 4.0, y + 4.0, PIC.0, PIC.1))?;
        line(&k.s, &f.file_name().unwrap_or_default().to_string_lossy(), x, y + 80.0, k.p.text);
        match f.metadata() {
            Ok(m) => line(&k.s, &dusk_core::storage::human(m.len()), x, y + 96.0, k.quiet),
            Err(_) => line(&k.s, "gone", x, y + 96.0, k.p.peach),
        }
    }
    Ok(())
}

/// The whole text, at most `room` high; its title too when the row cuts that off. Returns how
/// high it is.
fn draw_text(cr: &cairo::Context, k: &Kit, n: &Note, titled: bool, y: f64, room: f64) -> f64 {
    let (x, w) = (EDGE + 12.0, IN_W - 24.0);
    let (mut h, body) = (0.0, notes::plain(&n.body));
    if titled {
        h = k.b.draw_wrapped(cr, n.summary.trim(), (x, y), (w, room / 2.0), k.p.text);
    }
    if !body.trim().is_empty() {
        h += if titled { 4.0 } else { 0.0 };
        h += k.f.draw_wrapped(cr, body.trim(), (x, y + h), (w, room - h), k.p.subtext1);
    }
    h
}

/// Letters and digits only, lower case ("Telegram Desktop" → "telegramdesktop").
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn windows() -> Vec<(i64, String)> {
    let tree = I3::connect().and_then(|mut c| c.tree()).unwrap_or_default();
    i3::windows_mru(&tree).iter().map(|(w, _)| (w.id, norm(&w.class))).collect()
}

/// A window of the app that sent it.
fn window_of(n: &Note, wins: &[(i64, String)]) -> Option<i64> {
    let a = norm(&n.app);
    if a.len() < 3 || a == "notifysend" {
        return None;
    }
    wins.iter().find(|(_, k)| *k == a || (k.len() >= 4 && (k.contains(&a) || a.contains(k.as_str())))).map(|w| w.0)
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
    let keys = ("?", "keys");
    if st.clear_armed {
        k.foot(cr, W, H, &format!("Clear all {n}?"), p.red, &[("D", "clear them"), ("Esc", "keep")]);
    } else if let Some(t) = &st.note {
        if st.bad {
            k.foot(cr, W, H, &format!("{} {t}", ui::G_ALERT), p.red, &[("x", "dismiss"), keys]);
        } else if !st.gone.is_empty() {
            k.foot(cr, W, H, t, p.peach, &[("u", "undo"), keys]);
        } else {
            k.foot(cr, W, H, t, p.green, &[("⏎", "open"), ("x", "dismiss"), keys]);
        }
    } else if st.searching {
        k.foot(cr, W, H, &format!("{} found", st.shown.len()), p.subtext0, &[("⏎", "keep results"), ("Esc", "clear")]);
    } else if let (Some(e), Some(act)) = (st.current(), st.act()) {
        // (short: the keys need the room)
        let what = match &e.got {
            Some(g) => format!("{} file{}", g.count, if g.count == 1 { "" } else { "s" }),
            None => crate::clipdata::one_line(&e.summary, 11),
        };
        let enter = ("⏎", if e.got.is_some() { "folder" } else if act == Act::Copy { "copy" } else { "open" });
        let third = if st.max_slide() > 0.0 { ("h/l", "slide") } else { ("/", "search") };
        k.foot(cr, W, H, &what, p.subtext0, &[enter, ("x", "dismiss"), third, keys]);
    } else {
        k.foot(cr, W, H, "", p.accent, &[keys, ("q", "close")]);
    }

    if st.all.is_empty() {
        let why = if enabled { "They show up here after they pop up, and while Do not disturb is on" } else { "Notification history is off: Settings, Panels and alerts" };
        k.empty(cr, W, (TOP + H - FOOT) / 2.0, G_BELL, "All read", why);
        return Ok(());
    }
    if st.searching || !st.query.is_empty() {
        k.field(cr, EDGE, TOP, IN_W, ui::G_SEARCH, &st.query, "Search", if st.searching { FieldState::Typing } else { FieldState::Rest });
    }

    // the list
    cr.save()?;
    cr.rectangle(0.0, ly, W, lh);
    cr.clip();
    for (n, app) in &st.heads {
        k.caption(cr, EDGE, ly + st.row_y(*n) - st.scroll - HEAD_H / 2.0 + 2.0, app);
    }
    for (n, &i) in st.shown.iter().enumerate() {
        let (y, h) = (ly + st.row_y(n) - st.scroll, st.row_h(n));
        if y + h < ly || y > ly + lh {
            continue;
        }
        let e = &st.all[i];
        let s = RowState::of(n == st.sel, st.hover == Some(Hit::Row(n)));
        if h > ROW {
            x::fill_rounded(cr, INSET, y, LIST_W, h, 8.0, p.surface0);
        }
        let bg = k.row(cr, INSET, y, LIST_W, ROW, s);
        let cy = y + ROW / 2.0;
        let (icon, c) = look(p, e);
        k.circle(cr, (EDGE + 16.0, cy, 16.0), icon, c, bg);
        let ww = k.right(cr, &when(e, now), W - EDGE, cy - 8.0, if e.missed { p.peach } else { k.quiet_on(s) });
        k.b.draw_clipped(cr, &one_line(&e.summary), TEXT_X, cy - 8.0, TEXT_W - ww - 10.0, p.text);
        let detail = match &e.got {
            Some(g) => format!("Saved to {}", tilde(&g.folder)),
            None => one_line(&notes::plain(&e.body)),
        };
        k.s.draw_clipped(cr, &detail, TEXT_X, cy + 9.0, TEXT_W, k.quiet_on(s));
        if h > ROW {
            draw_open(cr, k, st, e, y + ROW)?;
        }
    }
    cr.restore()?;
    k.scroll_px(cr, W, ly, lh, st.scroll, st.total());
    if st.shown.is_empty() {
        k.centred(cr, &k.b, "Nothing matches", W / 2.0, ly + 60.0, p.text);
    }
    Ok(())
}

/// What the lit one shows from `y` down, and the button that says what Enter does.
fn draw_open(cr: &cairo::Context, k: &Kit, st: &State, n: &Note, y: f64) -> Res<()> {
    let h = st.more_h();
    match &st.more {
        More::Nothing => return Ok(()),
        More::Text(_, titled) => {
            k.card(cr, EDGE, y, IN_W, h);
            draw_text(cr, k, n, *titled, y + 10.0, h - 20.0);
        }
        More::Picture(f) => draw_pic(cr, k, st, f, (EDGE, y, BIG.0, BIG.1))?,
        More::Files => {
            // they slide out under the row's own edges
            cr.save()?;
            cr.rectangle(INSET, y, LIST_W, h);
            cr.clip();
            if let Some(g) = &n.got {
                draw_files(cr, k, st, g, y)?;
            }
            cr.restore()?;
        }
    }
    let label = match st.act() {
        Some(Act::Open(_)) if n.got.is_some() => "Open the folder".into(),
        Some(Act::Open(_)) => "Open the picture".into(),
        Some(Act::Window(_)) => format!("Go to {}", n.app_name()),
        _ => "Copy the text".into(),
    };
    // (a plain button has the colour of the lit row)
    let y = y + h + 12.0;
    x::fill_rounded(cr, EDGE, y, IN_W, BTN, 8.0, if st.hover == Some(Hit::Btn) { k.p.surface2 } else { k.p.surface1 });
    let tw = k.f.measure(cr, &label).0.min(IN_W - 24.0);
    k.f.draw_clipped(cr, &label, (W - tw) / 2.0, y + BTN / 2.0, IN_W - 24.0, k.p.text);
    Ok(())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Kept until the tests end: a state borrows its kit.)
    fn kit() -> &'static Kit {
        Box::leak(Box::new(Kit::with(Palette::theme("mocha", 0.6), "JetBrainsMono Nerd Font 9")))
    }

    fn note(ms: u64, app: &str, summary: &str, body: &str) -> Note {
        Note { ms, id: ms as u32, urgency: 1, app: app.into(), summary: summary.into(), body: body.into(), ..Default::default() }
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

    /// The middle of a row's first 48, where it's on the screen.
    fn mid(st: &State, n: usize) -> f64 {
        st.list_y() + st.row_y(n) - st.scroll + ROW / 2.0
    }

    #[test]
    fn days() {
        let now = 1_797_070_000_000;
        let at = |ms| since(&[Note { ms, ..Default::default() }], now);
        assert_eq!(since(&[], now), "Nothing here");
        assert_eq!((at(now), at(now - 86_400_000)), ("Today".into(), "Since yesterday".into()));
    }

    #[test]
    fn a_folder_that_is_gone() {
        let mut st = State::new(kit(), vec![arrived(1, Path::new("/not/there"), "1 photo", &["a.jpg"], 1)], vec![]);
        assert_eq!(st.act(), Some(Act::Open("/not/there".into())));
        assert!(st.chosen(st.act()).is_none() && st.bad);
        assert_eq!(st.missing_pics().len(), 1);
    }

    #[test]
    fn what_enter_does() {
        let wins = vec![(7, norm("TelegramDesktop"))];
        let long = "word ".repeat(40);
        let mut st = State::new(kit(), vec![note(3, "Telegram", "Mum", &long), note(2, "Telegram", "Sam", "Yes"), note(1, "Other", "Hi", "There")], wins);
        assert!(matches!(st.more, More::Text(h, false) if h > 60.0));
        assert_eq!(st.act(), Some(Act::Window(7)));
        // one with nothing more to show stays a row
        st.go(1);
        assert_eq!((&st.more, st.row_h(1)), (&More::Nothing, ROW));
        st.go(2);
        assert_eq!(st.act(), Some(Act::Copy));
        // an icon isn't what it's about
        assert_eq!(picture(&Note { icon: "camera-photo".into(), ..Default::default() }), None);
        assert_eq!(picture(&Note { icon: "/not/there.png".into(), ..Default::default() }), None);
    }

    #[test]
    fn a_text_longer_than_the_list_fits() {
        let st = State::new(kit(), vec![note(1, "Other", &"title ".repeat(200), &"word\n".repeat(400))], vec![]);
        assert!(st.total() <= st.list_h() + 1.0, "{} in {}", st.total(), st.list_h());
    }

    #[test]
    fn under_the_pointer() {
        let names: Vec<String> = (0..12).map(|i| format!("{i}.pdf")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut st = State::new(kit(), vec![arrived(9, Path::new("/x"), "30 files", &names, 30), note(8, "A", "one", "1"), note(7, "A", "two", "2"), note(6, "B", "three", "3")], vec![]);
        assert_eq!((&st.more, st.cards()), (&More::Files, 13));
        // every row is found where it's drawn, also those the open one pushed down
        for n in 0..4 {
            assert_eq!(st.at(100.0, mid(&st, n)), Some(Hit::Row(n)));
        }
        let y = mid(&st, 0) + ROW / 2.0;
        assert_eq!(st.at(EDGE + 1.0, y + 5.0), Some(Hit::File(0)));
        assert_eq!(st.at(EDGE + CARD.0 + 4.0, y + 5.0), Some(Hit::Strip));
        assert_eq!(st.at(100.0, y + CARD.1 + 12.0 + 5.0), Some(Hit::Btn));
        st.slide(true);
        assert_eq!(st.at(EDGE + 1.0, y + 5.0), Some(Hit::File(1)));
        (0..20).for_each(|_| st.slide(true));
        assert_eq!(st.at(W - EDGE - 1.0, y + 5.0), Some(Hit::File(12)));
        // over an app's name, and outside
        assert_eq!(st.at(100.0, st.list_y() + 5.0), None);
        assert_eq!(st.at(2.0, mid(&st, 1)), None);
        st.click(2);
        assert_eq!((st.sel, st.row_h(0), st.at(100.0, mid(&st, 2))), (2, ROW, Some(Hit::Row(2))));
    }

    #[test]
    fn a_click_keeps_its_row_under_the_pointer() {
        let long = "word ".repeat(60);
        let mut st = State::new(kit(), (1..40).rev().map(|i| note(i, "A", "hello", &long)).collect(), vec![]);
        st.go(20);
        st.scroll += 300.0;
        for n in [22, 19] {
            let y = mid(&st, n);
            st.click(n);
            assert_eq!((st.sel, mid(&st, n)), (n, y));
        }
    }

    /// DUSK_HISTORY_PNG=dir cargo test -p dusk-pick notes::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_HISTORY_PNG") else { return };
        let out = PathBuf::from(out);
        let d = out.join("in");
        std::fs::create_dir_all(&d).unwrap();
        for (i, n) in ["trip.jpg", "beach.jpg", "sunset.jpg"].iter().enumerate() {
            let i = i as u32;
            image::RgbImage::from_fn(900, 1200, |x, y| image::Rgb([(x / 4) as u8, (y / 5) as u8, (i * 90) as u8])).save(d.join(n)).unwrap();
        }
        std::fs::write(d.join("notes.pdf"), [0; 41200]).unwrap();
        image::RgbImage::from_fn(1920, 1080, |x, y| image::Rgb([(x / 12) as u8, (y / 8) as u8, 150])).save(d.join("shot.png")).unwrap();
        let min = |m: u64| now() - m * 60_000;
        let all = vec![
            note(min(3000), "Battery", "Battery is at 10 %", "Plug it in"),
            note(min(1500), "Updates", "Everything is up to date", "Nothing to install"),
            Note { missed: true, ..note(min(1490), "Updates", "14 updates", "Arch news to read first") },
            note(min(1450), "Bluetooth", "Earbuds connected", "Battery 80 %"),
            Note { icon: d.join("shot.png").display().to_string(), ..note(min(180), "notify-send", "Screenshot saved", "~/Pictures/Screenshots/Screenshot_2026-12-24_13-31-26.png · copied to the clipboard") },
            arrived(min(120), &d, "30 files", &["trip.jpg", "beach.jpg", "notes.pdf", "sunset.jpg", "a-very-long-name-of-a-file.mp3", "gone.zip"], 30),
            Note { missed: true, ..note(min(60), "Telegram", "Study group", "Room changed to B204") },
            note(min(12), "Telegram", "Mum", "Call me when you’re free, it’s about Friday. Your uncle is coming too, so we need the bigger table. Can you bring the chairs from the shop?"),
            note(min(10), "Telegram", "A group with quite a long name, and more", "Hi"),
        ];
        for scale in [1.0, 1.3] {
            for theme in ["mocha", "manhattan"] {
                let k = Kit::with(Palette::theme(theme, 0.6), "JetBrainsMono Nerd Font 9");
                let mut st = State::new(&k, all.clone(), vec![(7, norm("TelegramDesktop"))]);
                let last = st.shown.len();
                for n in 0..last + 3 {
                    match n {
                        n if n < last => st.go(n as isize),
                        n if n == last => {
                            st.go(st.shown.iter().position(|&i| st.all[i].got.is_some()).unwrap() as isize);
                            (0..9).for_each(|_| st.slide(true));
                            st.hover = Some(Hit::File(4));
                        }
                        n if n == last + 1 => st.dismiss(),
                        _ => {
                            st.query = "a".into();
                            st.searching = true;
                            st.refilter();
                        }
                    }
                    for (f, (w, h)) in st.missing_pics() {
                        let p = files::thumb(&f, (w as u32, h as u32)).and_then(|p| dusk_core::icons::from_rgba_rows(p.as_raw(), p.width(), p.height(), p.width() as usize * 4, 4));
                        st.pics.insert(f, p);
                    }
                    let s = cairo::ImageSurface::create(cairo::Format::ARgb32, (W * scale) as i32, (H * scale) as i32).unwrap();
                    let cr = cairo::Context::new(&s).unwrap();
                    cr.scale(scale, scale);
                    paint(&cr, &k, &st, now(), true).unwrap();
                    drop(cr);
                    s.write_to_png(&mut std::fs::File::create(out.join(format!("{theme}-{}-{n:02}.png", scale * 100.0))).unwrap()).unwrap();
                }
            }
        }
    }
}
