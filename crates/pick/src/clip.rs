//! Clipboard history: what you copied (text and images, newest first) as cards on the left,
//! and the highlighted one in full on the right.
//!
//!   dusk-pick clip
//!
//! Vim keys: j / k (or arrows) move, Ctrl+d / Ctrl+u half a page, g / G first and last.
//! Enter or Space copies it back and closes. x, Delete or dd forgets one, u brings it back (as
//! long as this is open). `/` searches (every
//! word must be in the text; "image" finds pictures); Enter keeps the results, Esc drops them.
//! q or Esc closes. Clicks and the wheel work too.
//!
//! Images are decoded only when their card or preview is on screen, and only once.

use crate::clipdata::{self as data, Entry, Kind};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, FieldState, Kit, RowState, EDGE, FIELD, FOOT, INSET, ROW, TOP};
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const W: f64 = 780.0;
const H: f64 = 520.0;
/// The rows' fill; their text is 12 px inside it.
const PAD: f64 = INSET;
const LIST_Y: f64 = TOP + FIELD + 12.0;
const LIST_W: f64 = 356.0;
const LIST_H: f64 = ROW * 7.0;
const CARD_H: f64 = ROW;
const STEP: f64 = ROW;
const PREV_X: f64 = 380.0;
const PREV_W: f64 = W - PREV_X - INSET;
const PREV_Y: f64 = TOP;
const PREV_H: f64 = H - FOOT - 16.0 - PREV_Y;

const G_CLIP: &str = "\u{f0147}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up")]),
    ("Clipboard", &[("⏎", "copy it again"), ("x", "forget it"), ("u", "undo forgetting"), ("/", "search")]),
    ("Anywhere", ui::ANYWHERE),
];

/// What a copied thing is, its icon and its colour.
fn look(e: &Entry, p: &Palette) -> (&'static str, &'static str, Rgb) {
    if e.kind == Kind::Image {
        return ("Picture", "\u{f02e9}", p.pink);
    }
    let t = e.text.trim();
    let one = !t.contains('\n');
    let first = t.split_whitespace().next().unwrap_or("");
    if one && t.starts_with('#') {
        if let Some(c) = Rgb::parse_hex(t) {
            return ("Colour", "\u{f03d8}", c);
        }
    }
    if one && first == t && (t.starts_with("http://") || t.starts_with("https://")) {
        return ("Link", "\u{f059f}", p.blue);
    }
    const TOOLS: [&str; 18] = ["cargo", "git", "sudo", "cd", "ls", "pacman", "yay", "systemctl", "ssh", "npm", "python", "python3", "curl", "docker", "make", "cp", "mv", "nvim"];
    if one && (first == "$" || (TOOLS.contains(&first) && t.contains(' '))) {
        return ("Command", "\u{f018d}", p.green);
    }
    if !one && ["{", "};", "();", "):", "=>", "->", "</", "#include"].iter().any(|m| t.contains(m)) {
        return ("Code", "\u{f0174}", p.mauve);
    }
    ("Text", "\u{f09a8}", p.sky)
}

pub fn dir() -> PathBuf {
    sys::cache_dir().join("clip")
}

struct State {
    all: Vec<Entry>,
    /// Indices into `all` that match the search.
    shown: Vec<usize>,
    sel: usize,
    scroll: f64,
    query: String,
    searching: bool,
    hover: Option<usize>,
    /// First `d` of `dd`.
    pending_d: bool,
    /// Forgotten since this opened, with where each was and its file: u brings the last back.
    gone: Vec<(usize, Entry, Vec<u8>)>,
    note: Option<(String, bool)>,
}

impl State {
    fn refilter(&mut self) {
        self.shown = (0..self.all.len()).filter(|&i| data::matches(&self.all[i], &self.query)).collect();
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.hover = None;
        self.reveal();
    }

    fn max_scroll(&self) -> f64 {
        (self.shown.len() as f64 * STEP - LIST_H).max(0.0)
    }

    fn reveal(&mut self) {
        let y = self.sel as f64 * STEP;
        if y < self.scroll {
            self.scroll = y;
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

    fn current(&self) -> Option<&Entry> {
        self.shown.get(self.sel).map(|&i| &self.all[i])
    }

    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        if !(PAD..PAD + LIST_W).contains(&x) || !(LIST_Y..LIST_Y + LIST_H).contains(&y) {
            return None;
        }
        let cy = y - LIST_Y + self.scroll;
        let i = (cy / STEP) as usize;
        (i < self.shown.len() && cy - i as f64 * STEP < CARD_H).then_some(i)
    }

    fn forget(&mut self) {
        let Some(&i) = self.shown.get(self.sel) else { return };
        let e = self.all.remove(i);
        if e.path.starts_with(dir()) {
            let bytes = std::fs::read(&e.path).unwrap_or_default();
            let _ = std::fs::remove_file(&e.path);
            self.note = Some((format!("Forgot “{}”", data::one_line(&e.summary(60), 24)), false));
            self.gone.push((i, e, bytes));
        }
        self.refilter();
    }

    fn undo(&mut self) {
        let Some((i, e, bytes)) = self.gone.pop() else { return };
        if std::fs::write(&e.path, bytes).is_err() {
            self.note = Some(("Couldn't bring it back".into(), true));
            return;
        }
        let i = i.min(self.all.len());
        self.all.insert(i, e);
        self.refilter();
        if let Some(n) = self.shown.iter().position(|&x| x == i) {
            self.go(n as isize);
        }
        self.note = Some(("It's back".into(), false));
    }
}

/// Decoded images, scaled once per size.
#[derive(Default)]
struct Images {
    full: HashMap<PathBuf, Option<cairo::ImageSurface>>,
    scaled: HashMap<(PathBuf, u32, u32), Option<cairo::ImageSurface>>,
}

impl Images {
    /// The image fitted inside w × h (never enlarged).
    fn fit(&mut self, path: &Path, w: f64, h: f64) -> Option<cairo::ImageSurface> {
        let key = (path.to_path_buf(), w as u32, h as u32);
        if let Some(s) = self.scaled.get(&key) {
            return s.clone();
        }
        let src = self.full.entry(path.to_path_buf()).or_insert_with(|| std::fs::File::open(path).ok().and_then(|mut f| cairo::ImageSurface::create_from_png(&mut f).ok())).clone();
        let out = src.and_then(|src| {
            let (sw, sh) = (src.width() as f64, src.height() as f64);
            let k = (w / sw).min(h / sh).min(1.0);
            let (ow, oh) = ((sw * k).round().max(1.0), (sh * k).round().max(1.0));
            let out = cairo::ImageSurface::create(cairo::Format::ARgb32, ow as i32, oh as i32).ok()?;
            {
                let cr = cairo::Context::new(&out).ok()?;
                cr.scale(k, k);
                cr.set_source_surface(&src, 0.0, 0.0).ok()?;
                cr.source().set_filter(cairo::Filter::Good);
                cr.paint().ok()?;
            }
            Some(out)
        });
        self.scaled.insert(key, out.clone());
        out
    }
}

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let k = Kit::new(cfg);
    let mono = Font::new("monospace 10");
    let mut st = State { all: data::load(&dir()), shown: vec![], sel: 0, scroll: 0.0, query: String::new(), searching: false, hover: None, pending_d: false, gone: vec![], note: None };
    st.refilter();
    let enabled = cfg.panels.clipboard;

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
    let (win, gc) = xc.popup(rect, "dusk clipboard")?;
    let keymap = Keymap::load(&xc)?;
    let images = RefCell::new(Images::default());

    let draw = |st: &State| -> Res<()> {
        let surf = x::new_surface(w16, h16);
        {
            let cr = cairo::Context::new(&surf)?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            paint(&cr, &k, &mono, st, &mut images.borrow_mut(), now, enabled)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(&st)?;
    let half = (LIST_H / STEP / 2.0).max(1.0) as isize;
    let chosen = loop {
        let before = (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.note.clone());
        let Some(ev) = k.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        match ev {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                st.note = None;
                let sel = st.sel as isize;
                st.hover = None;
                let was_d = std::mem::take(&mut st.pending_d);
                match (key, ctrl) {
                    (Key::Down, _) => st.go(sel + 1),
                    (Key::Up, _) => st.go(sel - 1),
                    (Key::PageDown, _) | (Key::Char('d'), true) => st.go(sel + half),
                    (Key::PageUp, _) => st.go(sel - half),
                    (Key::Char('u'), true) if !st.searching => st.go(sel - half),
                    (Key::Delete, _) if !st.searching => st.forget(),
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
                    (Key::Char('/'), false) => st.searching = true,
                    (Key::Char('?'), false) => k.open_help(&xc, win, "Clipboard", KEYS)?,
                    (Key::Char('u'), false) => st.undo(),
                    (Key::Char('j'), false) => st.go(sel + 1),
                    (Key::Char('k'), false) => st.go(sel - 1),
                    (Key::Char('g'), false) | (Key::Home, _) => st.go(0),
                    (Key::Char('G'), false) | (Key::End, _) => st.go(isize::MAX / 2),
                    (Key::Char('x'), false) => st.forget(),
                    (Key::Char('d'), false) if was_d => st.forget(),
                    (Key::Char('d'), false) => st.pending_d = true,
                    (Key::Enter, _) | (Key::Char(' '), false) => {
                        if let Some(e) = st.current() {
                            break Some(e.clone());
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
                        st.scroll = (st.scroll + if e.detail == 4 { -STEP } else { STEP }).clamp(0.0, st.max_scroll());
                        st.hover = st.hit(x, y);
                    }
                    3 => break None,
                    _ if x < 0.0 || y < 0.0 || x > W || y > H => break None,
                    1 => {
                        if let Some(i) = st.hit(x, y) {
                            st.sel = i;
                            break st.current().cloned();
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len(), st.note.clone()) != before {
            draw(&st)?;
        }
    };
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    if let Some(e) = chosen {
        copy_back(&e);
    }
    Ok(())
}

/// Put an entry back on the clipboard (dusk-clip then moves it to the top).
fn copy_back(e: &Entry) {
    match e.kind {
        Kind::Image => {
            let _ = std::process::Command::new("xclip").args(["-selection", "clipboard", "-t", "image/png", "-i"]).arg(&e.path).status();
        }
        Kind::Text => crate::sources::copy_text(&e.text),
    }
}

fn paint(cr: &cairo::Context, k: &Kit, mono: &Font, st: &State, img: &mut Images, now: u64, enabled: bool) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    let count = if st.query.is_empty() { format!("{} item{}", st.all.len(), if st.all.len() == 1 { "" } else { "s" }) } else { format!("{} of {}", st.shown.len(), st.all.len()) };
    k.head(cr, W, G_CLIP, p.accent, "Clipboard", "Text and pictures you copied", &count);

    // the key line: what just happened, or what Enter will do
    let cur = st.current().map(|e| look(e, p));
    let undo = !st.gone.is_empty();
    match (&st.note, st.searching, cur) {
        (Some((n, bad)), _, _) if undo => k.foot(cr, W, H, n, if *bad { p.red } else { p.peach }, &[("u", "undo"), ("⏎", "copy"), ("x", "forget"), ("?", "all keys")]),
        (Some((n, bad)), _, _) => k.foot(cr, W, H, n, if *bad { p.red } else { p.green }, &[("⏎", "copy"), ("x", "forget"), ("?", "all keys")]),
        (_, true, _) => k.foot(cr, W, H, &format!("{} found", st.shown.len()), p.subtext0, &[("⏎", "keep results"), ("Esc", "clear")]),
        (_, _, Some((kind, _, c))) => k.foot(cr, W, H, &format!("Copies this {}", kind.to_lowercase()), if kind == "Colour" { p.accent } else { c }, &[("⏎", "copy"), ("x", "forget"), ("?", "all keys")]),
        _ => k.foot(cr, W, H, "", p.accent, &[("?", "all keys"), ("q", "close")]),
    }

    if st.all.is_empty() {
        let why = if enabled { "Copy some text or a picture and it shows up here" } else { "Clipboard history is off: Settings, Night and power" };
        k.empty(cr, W, (TOP + H - FOOT) / 2.0, G_CLIP, if undo { "Nothing left" } else { "Nothing copied yet" }, why);
        return Ok(());
    }
    k.field(cr, EDGE, TOP, LIST_W - 24.0, ui::G_SEARCH, &st.query, "Search", if st.searching { FieldState::Typing } else { FieldState::Rest });

    // the rows
    cr.save()?;
    cr.rectangle(PAD, LIST_Y, LIST_W, LIST_H);
    cr.clip();
    for (n, &i) in st.shown.iter().enumerate() {
        let y = LIST_Y + n as f64 * STEP - st.scroll;
        if y + ROW < LIST_Y || y > LIST_Y + LIST_H {
            continue;
        }
        let e = &st.all[i];
        let s = RowState::of(n == st.sel, st.hover == Some(n));
        let bg = k.row(cr, PAD, y, LIST_W, ROW, s);
        let cy = y + ROW / 2.0;
        let (kind, icon, c) = look(e, p);
        match (e.kind == Kind::Image).then(|| img.fit(&e.path, 32.0, 32.0)).flatten() {
            Some(t) => {
                cr.set_source_surface(&t, (EDGE + (32.0 - t.width() as f64) / 2.0).round(), (cy - t.height() as f64 / 2.0).round())?;
                cr.paint()?;
            }
            None => k.circle(cr, (EDGE + 16.0, cy, 16.0), icon, c, bg),
        }
        let what = match (&e.kind, e.size, e.text.lines().count()) {
            (Kind::Image, Some((w, h)), _) => format!("{w} × {h}"),
            (Kind::Text, _, l) if l > 1 => format!("{kind} · {l} lines"),
            _ => kind.to_string(),
        };
        k.two(cr, 64.0, cy, PAD + LIST_W - 12.0 - 64.0, &if e.kind == Kind::Image { "Picture".to_string() } else { e.summary(200) }, &format!("{what} · {}", data::ago(now, e.ms)), s);
    }
    cr.restore()?;
    k.scroll_px(cr, PREV_X - 3.0, LIST_Y, LIST_H, st.scroll, st.shown.len() as f64 * STEP);
    if st.shown.is_empty() {
        k.centred(cr, &k.b, "Nothing matches", PAD + LIST_W / 2.0, LIST_Y + 60.0, p.text);
        k.centred(cr, &k.s, "“image” finds the pictures", PAD + LIST_W / 2.0, LIST_Y + 80.0, k.quiet);
    }

    // the preview (hover wins)
    k.card(cr, PREV_X, PREV_Y, PREV_W, PREV_H);
    let show = st.hover.or(Some(st.sel)).and_then(|n| st.shown.get(n)).map(|&i| &st.all[i]);
    if let Some(e) = show {
        let ip = 12.0;
        k.s.draw(cr, &format!("{} · {}", look(e, p).0, e.detail()), PREV_X + ip, PREV_Y + 20.0, k.quiet);
        k.right(cr, &data::ago(now, e.ms), PREV_X + PREV_W - ip, PREV_Y + 20.0, k.quiet);
        let top = PREV_Y + 40.0;
        let (aw, ah) = (PREV_W - ip * 2.0, PREV_Y + PREV_H - ip - top);
        match e.kind {
            Kind::Text => {
                if let ("Colour", _, c) = look(e, p) {
                    // a colour is best shown as one
                    fill_rounded(cr, PREV_X + ip, top, aw, 120.0, 8.0, c);
                    mono.draw(cr, e.text.trim(), PREV_X + ip, top + 140.0, p.text);
                } else {
                    // tabs as spaces so they wrap sensibly
                    let t: String = e.text.replace('\t', "    ").chars().take(6000).collect();
                    mono.draw_wrapped(cr, t.trim_end(), (PREV_X + ip, top), (aw, ah), p.text);
                }
            }
            Kind::Image => {
                if let Some(big) = img.fit(&e.path, aw, ah) {
                    let (bw, bh) = (big.width() as f64, big.height() as f64);
                    cr.set_source_surface(&big, PREV_X + ip + (aw - bw) / 2.0, top + (ah - bh) / 2.0)?;
                    cr.paint()?;
                } else {
                    k.centred(cr, &k.f, "Can't read this picture", PREV_X + PREV_W / 2.0, top + ah / 2.0, k.quiet);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_things_get_a_name() {
        let p = Palette::manhattan(0.6);
        let kind = |t: &str| look(&Entry { path: PathBuf::new(), kind: Kind::Text, ms: 0, text: t.into(), size: None }, &p).0;
        assert_eq!(kind("https://wiki.archlinux.org/title/Picom"), "Link");
        assert_eq!(kind("#7aa9e6"), "Colour");
        assert_eq!(kind("cargo test --locked"), "Command");
        assert_eq!(kind("fn a() {\n  b();\n}"), "Code");
        assert_eq!(kind("Meet at the library at 4"), "Text");
        assert_eq!(kind("make"), "Text");
    }
}
