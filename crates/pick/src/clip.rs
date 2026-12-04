//! Clipboard history: what you copied (text and images, newest first) as cards on the left,
//! and the highlighted one in full on the right.
//!
//!   dusk-pick clip
//!
//! Vim keys: j / k (or arrows) move, Ctrl+d / Ctrl+u half a page, g / G first and last.
//! Enter or Space copies it back and closes. x, Delete or dd forgets one. `/` searches (every
//! word must be in the text; "image" finds pictures); Enter keeps the results, Esc drops them.
//! q or Esc closes. Clicks and the wheel work too.
//!
//! Images are decoded only when their card or preview is on screen, and only once.

use crate::clipdata::{self as data, Entry, Kind};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const W: f64 = 780.0;
const H: f64 = 500.0;
const PAD: f64 = 14.0;
const SEARCH_H: f64 = 36.0;
const LIST_Y: f64 = PAD + SEARCH_H + 10.0;
const LIST_W: f64 = 340.0;
const LIST_H: f64 = H - LIST_Y - PAD;
const CARD_H: f64 = 56.0;
const CARD_GAP: f64 = 6.0;
const STEP: f64 = CARD_H + CARD_GAP;
const THUMB_W: f64 = 64.0;
const THUMB_H: f64 = 40.0;
const PREV_X: f64 = PAD + LIST_W + 12.0;
const PREV_W: f64 = W - PREV_X - PAD;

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
}

impl State {
    fn refilter(&mut self) {
        self.shown = (0..self.all.len()).filter(|&i| data::matches(&self.all[i], &self.query)).collect();
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.hover = None;
        self.reveal();
    }

    fn max_scroll(&self) -> f64 {
        (self.shown.len() as f64 * STEP - CARD_GAP - LIST_H).max(0.0)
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
        let path = self.all[i].path.clone();
        if path.starts_with(dir()) {
            let _ = std::fs::remove_file(&path);
        }
        self.all.remove(i);
        self.refilter();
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

struct Fonts {
    text: Font,
    bold: Font,
    small: Font,
    mono: Font,
    big: Font,
}

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let p = cfg.palette();
    let base = Font::new(&cfg.font);
    let f = Fonts { text: base.sized(1.0), bold: base.bold(), small: base.sized(0.88), mono: Font::new("monospace 10"), big: base.sized(2.6) };
    let mut st = State { all: data::load(&dir()), shown: vec![], sel: 0, scroll: 0.0, query: String::new(), searching: false, hover: None, pending_d: false };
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
            paint(&cr, &f, &p, st, &mut images.borrow_mut(), now, enabled)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(&st)?;
    let half = (LIST_H / STEP / 2.0).max(1.0) as isize;
    let chosen = loop {
        let before = (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len());
        match xc.conn.wait_for_event()? {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                let sel = st.sel as isize;
                st.hover = None;
                let was_d = std::mem::take(&mut st.pending_d);
                match (k, ctrl) {
                    (Key::Down, _) => st.go(sel + 1),
                    (Key::Up, _) => st.go(sel - 1),
                    (Key::PageDown, _) | (Key::Char('d'), true) => st.go(sel + half),
                    (Key::PageUp, _) => st.go(sel - half),
                    (Key::Char('u'), true) if !st.searching => st.go(sel - half),
                    (Key::Delete, _) if !st.searching => st.forget(),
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
        if (st.sel, st.scroll, st.query.clone(), st.searching, st.hover, st.all.len()) != before {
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

fn paint(cr: &cairo::Context, f: &Fonts, p: &Palette, st: &State, img: &mut Images, now: u64, enabled: bool) -> Res<()> {
    x::panel_bg(cr, W, H, p.base, p.surface1);
    x::set(cr, p.lavender.mix(p.base, 0.35));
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
    } else if !st.query.is_empty() {
        let tw = f.text.draw_clipped(cr, &format!("/{}", st.query), PAD + 12.0, cy, sw - 110.0, p.text);
        f.small.draw(cr, "Esc clears", PAD + 24.0 + tw, cy, p.overlay0);
    } else {
        f.small.draw_clipped(cr, "/ search   j k move   Enter copy   x forget   q close", PAD + 12.0, cy, sw - 180.0, p.subtext0);
    }
    // count on the right of the search bar
    let count = if st.query.is_empty() { format!("{} item{}", st.all.len(), if st.all.len() == 1 { "" } else { "s" }) } else { format!("{} of {}", st.shown.len(), st.all.len()) };
    let (cw, _) = f.small.measure(cr, &count);
    f.small.draw(cr, &count, W - PAD - 12.0 - cw, cy, p.overlay1);

    if st.all.is_empty() {
        f.big.draw_centered(cr, "\u{f014c}", W / 2.0, LIST_Y + LIST_H / 2.0 - 40.0, p.overlay0);
        f.bold.draw_centered(cr, "Nothing copied yet", W / 2.0, LIST_Y + LIST_H / 2.0 + 10.0, p.subtext1);
        let why = if enabled { "Copy some text or an image and it shows up here" } else { "Clipboard history is off (Settings → Night & power)" };
        f.small.draw_centered(cr, why, W / 2.0, LIST_Y + LIST_H / 2.0 + 34.0, p.subtext0);
        return Ok(());
    }

    // the cards
    cr.save()?;
    cr.rectangle(PAD - 2.0, LIST_Y, LIST_W + 4.0, LIST_H);
    cr.clip();
    if st.shown.is_empty() {
        f.text.draw_centered(cr, "Nothing matches", PAD + LIST_W / 2.0, LIST_Y + 40.0, p.subtext0);
    }
    for (n, &i) in st.shown.iter().enumerate() {
        let y = LIST_Y + n as f64 * STEP - st.scroll;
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
        let mut tx = PAD + 12.0;
        if e.kind == Kind::Image {
            let (bx, by) = (PAD + 8.0, y + (CARD_H - THUMB_H) / 2.0);
            fill_rounded(cr, bx, by, THUMB_W, THUMB_H, 5.0, p.mantle);
            if let Some(t) = img.fit(&e.path, THUMB_W, THUMB_H) {
                cr.set_source_surface(&t, bx + (THUMB_W - t.width() as f64) / 2.0, by + (THUMB_H - t.height() as f64) / 2.0)?;
                cr.paint()?;
            }
            tx = bx + THUMB_W + 10.0;
        }
        let max = PAD + LIST_W - tx - 12.0;
        f.text.draw_clipped(cr, &e.summary(200), tx, y + CARD_H / 2.0 - 9.0, max, if sel { p.text } else { p.subtext1 });
        let meta = format!("{} · {}", data::ago(now, e.ms), e.detail());
        f.small.draw_clipped(cr, &meta, tx, y + CARD_H / 2.0 + 11.0, max, p.overlay1);
    }
    cr.restore()?;
    let content = st.shown.len() as f64 * STEP - CARD_GAP;
    if content > LIST_H {
        let thumb = (LIST_H * LIST_H / content).max(24.0);
        let at = LIST_Y + (LIST_H - thumb) * (st.scroll / (content - LIST_H)).clamp(0.0, 1.0);
        fill_rounded(cr, PAD + LIST_W + 3.0, at, 3.0, thumb, 1.5, p.overlay0);
    }

    // the preview (hover wins)
    fill_rounded(cr, PREV_X, LIST_Y, PREV_W, LIST_H, 10.0, p.mantle);
    let show = st.hover.or(Some(st.sel)).and_then(|n| st.shown.get(n)).map(|&i| &st.all[i]);
    if let Some(e) = show {
        let ip = 14.0;
        let meta = format!("{}  ·  {}", e.detail(), data::ago(now, e.ms));
        f.small.draw_clipped(cr, &meta, PREV_X + ip, LIST_Y + ip + 6.0, PREV_W - ip * 2.0, p.overlay1);
        let top = LIST_Y + ip + 22.0;
        let (aw, ah) = (PREV_W - ip * 2.0, LIST_Y + LIST_H - ip - top);
        match e.kind {
            Kind::Text => {
                // tabs as spaces so they wrap sensibly
                let t = e.text.replace('\t', "    ");
                let t: String = t.chars().take(6000).collect();
                f.mono.draw_wrapped(cr, t.trim_end(), (PREV_X + ip, top), (aw, ah), p.text);
            }
            Kind::Image => {
                if let Some(big) = img.fit(&e.path, aw, ah) {
                    let (bw, bh) = (big.width() as f64, big.height() as f64);
                    let (bx, by) = (PREV_X + ip + (aw - bw) / 2.0, top + (ah - bh) / 2.0);
                    cr.set_source_surface(&big, bx, by)?;
                    cr.paint()?;
                    x::set(cr, p.surface1);
                    cr.set_line_width(1.0);
                    cr.rectangle(bx - 0.5, by - 0.5, bw + 1.0, bh + 1.0);
                    cr.stroke()?;
                } else {
                    f.text.draw_centered(cr, "Can't read this image", PREV_X + PREV_W / 2.0, top + ah / 2.0, p.subtext0);
                }
            }
        }
    }
    Ok(())
}
