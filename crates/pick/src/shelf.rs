//! The shelf: files you're carrying somewhere. `mod+Shift+f`.
//!
//! They get here by a drop on the bar, "Keep on the shelf" in the file manager, or `y` in the file
//! picker, and stay where they are until you move them.
//!
//! A grid of tiles, with a picture of what has one. The × on the tile under the pointer takes
//! off that one. Drag a tile (or the marked ones) into another app: it gets the files, and they
//! stay on the shelf.
//!
//!   h j k l     move        Space   mark (the keys below take the marked ones, or the lit one)
//!   ⏎           move them into the session's folder for today, or ask where
//!   m           move them somewhere else     s   send with LocalSend     y   copy (the files)
//!   i           add files   o   open         x   take off the shelf      u   undo
//!
//!   dusk-pick shelf FILE…      put them on it, no popup

use crate::files::{self, Filter, Mode, Opts};
use crate::{place, Args};
use dusk_core::dnd::{self, Drag, DragEvent};
use dusk_core::shelf::{self, Item};
use dusk_core::ui::{self, BtnKind, Kit, RowState, BTN, EDGE, FOOT, ROW1, TOP};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, EventMask, GrabMode, GrabStatus, KeyButMask};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, x11rb, Key, Keymap, Rect, Res, Xc};
use dusk_core::{ctx, groups, now, sys, Config, Palette, Rgb};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 460.0;
/// The grid: tiles 8 apart, four across, three rows before it scrolls.
const TW: f64 = 99.0;
const TH: f64 = 112.0;
const GAP: f64 = 8.0;
const COLS: usize = 4;
const SHOWN: usize = 3;
/// Where files are going, above the grid.
const CARD_H: f64 = 52.0;
const GRID: f64 = TOP + CARD_H + 12.0;
/// The picture, or the icon, at the top of a tile.
const PIC: (f64, f64) = (TW - 12.0, 66.0);
const EMPTY_H: f64 = 340.0;
/// Held and moved this far, a tile is dragged.
const PULL: f64 = 6.0;
/// The label at the pointer is this far from it.
const OFF: i16 = 12;
/// An app has this long to answer once the button is let go, and to fetch the files.
// shortcut: one that asks "copy or move?" first and gets its answer later than this finds nothing;
// wait longer (and let go of the pid file, so the shelf opens meanwhile) if such an app is used
const PATIENCE: Duration = Duration::from_secs(5);
const G_SHELF: &str = "\u{f0120}";
const G_CROSS: &str = "\u{f0156}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("h/j/k/l", "around the grid"), ("g/G", "first, last"), ("Space", "mark it"), ("a", "mark all, none")]),
    ("Shelf", &[("⏎", "move them"), ("m", "move elsewhere"), ("s", "send to a device"), ("y", "copy the files"), ("o", "open it"), ("i", "add files"), ("x", "take it off"), ("u", "undo"), ("drag", "into another app")]),
    ("Anywhere", ui::ANYWHERE),
];

/// What u takes back.
enum Undo {
    /// Taken off the shelf.
    Off(Vec<Item>),
    /// Moved: the item as it was, and where it is now.
    Moved(Vec<(Item, PathBuf)>),
}

enum Msg {
    X(Event),
    /// A picture was read (None: it can't be).
    Thumb(PathBuf, Option<image::RgbaImage>),
    /// A move (or a move back) is over: what went, and the first problem.
    Moved { back: bool, went: Vec<(Item, PathBuf)>, failed: Option<String>, dir: PathBuf },
}

struct St {
    items: Vec<Item>,
    /// Their size, a folder's number of things; None: not there any more.
    looks: Vec<Option<Look>>,
    marked: BTreeSet<PathBuf>,
    sel: usize,
    /// The first row of tiles in view.
    top: usize,
    /// Pictures by file; None: being read, or not readable.
    thumbs: HashMap<PathBuf, Option<cairo::ImageSurface>>,
    hover: Option<usize>,
    hot: Option<usize>,
    /// The running session: its name and today's folder.
    session: Option<(String, PathBuf)>,
    undo: Option<Undo>,
    note: Option<(String, Rgb)>,
    busy: bool,
    now: i64,
}

#[derive(Clone, Copy)]
struct Look {
    dir: bool,
    size: u64,
}

fn look(p: &Path) -> Option<Look> {
    let m = std::fs::metadata(p).ok()?;
    let size = if m.is_dir() { std::fs::read_dir(p).map_or(0, |d| d.count() as u64) } else { m.len() };
    Some(Look { dir: m.is_dir(), size })
}

/// Where the popup goes when it closes to ask something.
enum After {
    Close,
    /// Add files.
    Add,
    /// Choose a folder for these.
    Where(Vec<Item>),
    /// Drag these out.
    Drag(Vec<Item>),
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned()
}

/// "Pictures", "Dev/rust/Dusk"
fn folder(p: &Path) -> String {
    let home = dusk_core::config::home();
    match p.strip_prefix(&home) {
        Ok(r) if r.as_os_str().is_empty() => "Home".into(),
        Ok(r) => r.display().to_string(),
        Err(_) => p.display().to_string(),
    }
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn colour(p: &Palette, icon: &str, dir: bool) -> Rgb {
    match icon {
        _ if dir => p.accent,
        files::G_IMAGE => p.pink,
        files::G_VIDEO => p.mauve,
        files::G_MUSIC => p.green,
        files::G_DOCS => p.peach,
        _ => p.subtext0,
    }
}

impl St {
    fn set(&mut self, items: Vec<Item>) {
        self.looks = items.iter().map(|i| look(&i.path)).collect();
        self.marked.retain(|m| items.iter().any(|i| i.path == *m));
        self.items = items;
        self.select(self.sel);
    }
    fn select(&mut self, i: usize) {
        self.sel = i.min(self.items.len().saturating_sub(1));
        let row = self.sel / COLS;
        self.top = self.top.min(row).max((row + 1).saturating_sub(SHOWN)).min(self.rows().saturating_sub(SHOWN));
    }
    /// A row down; from above a shorter last row, to the last one.
    fn down(&mut self) {
        let n = self.items.len();
        if self.sel + COLS < n {
            self.select(self.sel + COLS);
        } else if self.sel / COLS + 1 < self.rows() {
            self.select(n - 1);
        }
    }
    /// The marked ones, or the lit one.
    fn targets(&self) -> Vec<Item> {
        if self.marked.is_empty() {
            self.items.get(self.sel).cloned().into_iter().collect()
        } else {
            self.items.iter().filter(|i| self.marked.contains(&i.path)).cloned().collect()
        }
    }
    /// What a drag of tile `i` takes: the marked ones when it's one of them, else only that one.
    fn pulled(&self, i: usize) -> Vec<Item> {
        match self.items.get(i) {
            Some(it) if !self.marked.contains(&it.path) => vec![it.clone()],
            Some(_) => self.targets(),
            None => vec![],
        }
    }
    fn mark(&mut self, i: usize) {
        if let Some(it) = self.items.get(i) {
            if !self.marked.remove(&it.path) {
                self.marked.insert(it.path.clone());
            }
        }
    }
    fn rows(&self) -> usize {
        self.items.len().div_ceil(COLS)
    }
    /// The files whose tiles are in view.
    fn visible(&self) -> std::ops::Range<usize> {
        (self.top * COLS).min(self.items.len())..((self.top + SHOWN) * COLS).min(self.items.len())
    }
    fn grid_end(&self) -> f64 {
        GRID + self.rows().min(SHOWN) as f64 * (TH + GAP) - GAP
    }
    fn height(&self) -> f64 {
        if self.items.is_empty() { EMPTY_H } else { self.btn_y() + BTN + 16.0 + FOOT }
    }
    fn btn_y(&self) -> f64 {
        self.grid_end() + 52.0
    }
    /// Move, Send.
    fn buttons(&self) -> [(f64, f64, f64, f64); 2] {
        [(EDGE, self.btn_y(), 272.0, BTN), (EDGE + 280.0, self.btn_y(), 140.0, BTN)]
    }
    /// Where the tile of file `i` (in view) goes.
    fn tile(&self, i: usize) -> (f64, f64) {
        (EDGE + (i % COLS) as f64 * (TW + GAP), GRID + (i / COLS - self.top) as f64 * (TH + GAP))
    }
    /// The × of a tile.
    fn cross(&self, i: usize) -> (f64, f64, f64, f64) {
        let (x, y) = self.tile(i);
        (x + 9.0, y + 9.0, 18.0, 18.0)
    }
    fn tile_at(&self, px: f64, py: f64) -> Option<usize> {
        self.visible().find(|&i| {
            let (x, y) = self.tile(i);
            (x..x + TW).contains(&px) && (y..y + TH).contains(&py)
        })
    }
    /// The pictures in view nobody has asked for yet.
    fn wanted(&mut self) -> Vec<PathBuf> {
        let mut v = vec![];
        for i in self.visible() {
            let p = &self.items[i].path;
            let picture = self.looks[i].is_some_and(|l| !l.dir) && files::file_icon(&name(p), false) == files::G_IMAGE;
            if picture && !self.thumbs.contains_key(p) {
                self.thumbs.insert(p.clone(), None);
                v.push(p.clone());
            }
        }
        v
    }
    /// How many of `what`, and how big when they're all files.
    fn say(&self, what: &[Item]) -> String {
        let looks: Vec<Look> = self.items.iter().zip(&self.looks).filter(|(i, _)| what.contains(i)).filter_map(|(_, l)| *l).collect();
        if looks.iter().any(|l| l.dir) || looks.is_empty() {
            return count(what.len(), "thing");
        }
        format!("{}, {}", count(what.len(), "file"), files::size(looks.iter().map(|l| l.size).sum()))
    }
}

fn empty_mid(h: f64) -> f64 {
    TOP + (h - TOP - FOOT) / 2.0 - 12.0
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St, h: f64) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, h);
    if st.items.is_empty() {
        k.head(cr, W, G_SHELF, p.accent, "Shelf", "Nothing here yet", "");
        let cy = empty_mid(h);
        k.empty(cr, W, cy, G_SHELF, "Nothing on the shelf", "Hold files over the bar and let go");
        k.btn(cr, Kit::empty_btn(W, cy), "Pick files…", BtnKind::Main, st.hot == Some(0), false);
        let (left, c) = st.note.clone().unwrap_or(("Opens the file picker".into(), p.accent));
        let keys: &[(&str, &str)] = if st.undo.is_some() { &[("u", "undo"), ("⏎", "pick"), ("?", "all keys")] } else { &[("⏎", "pick"), ("?", "all keys")] };
        k.foot(cr, W, h, &left, c, if st.busy { &[] } else { keys });
        return Ok(());
    }
    let marked = if st.marked.is_empty() { String::new() } else { format!("{} marked", st.marked.len()) };
    k.head(cr, W, G_SHELF, p.accent, "Shelf", &st.say(&st.items), &marked);
    // where they're going
    let (to, path) = match &st.session {
        Some((s, d)) => (format!("Going to {s}"), folder(d).trim_start_matches("Context/").to_string()),
        None => ("You choose the folder".into(), "A running session’s folder comes first".into()),
    };
    k.card(cr, EDGE, TOP, W - EDGE * 2.0, CARD_H);
    let cy = TOP + CARD_H / 2.0;
    k.circle(cr, (EDGE + 28.0, cy, 16.0), files::G_FOLDER, p.accent, k.card);
    k.two(cr, EDGE + 56.0, cy, W - EDGE * 2.0 - 68.0, &to, &path, RowState::Rest);

    for i in st.visible() {
        let (it, l) = (&st.items[i], st.looks[i]);
        let (x, y) = st.tile(i);
        let (on, lit, hover) = (st.marked.contains(&it.path), i == st.sel, st.hover == Some(i));
        let bg = if on {
            p.accent.mix(p.base, 0.82)
        } else if lit || hover {
            p.surface0
        } else {
            k.card
        };
        x::fill_rounded(cr, x, y, TW, TH, 8.0, bg);
        if lit {
            k.edge(cr, x, y, TW, TH, 8.0, p.accent, 2.0);
        }
        let dir = l.is_some_and(|l| l.dir);
        let n = name(&it.path);
        let icon = files::file_icon(&n, dir);
        let c = if l.is_some() { colour(p, icon, dir) } else { p.red };
        match st.thumbs.get(&it.path).and_then(Option::as_ref).filter(|_| l.is_some()) {
            Some(pic) => {
                cr.save()?;
                x::rounded(cr, x + 6.0, y + 6.0, PIC.0, PIC.1, 6.0);
                cr.clip();
                cr.set_source_surface(pic, x + 6.0, y + 6.0)?;
                cr.paint()?;
                cr.restore()?;
            }
            None => {
                x::fill_rounded(cr, x + 6.0, y + 6.0, PIC.0, PIC.1, 6.0, c.mix(bg, 0.86));
                k.f.sized(2.7).draw_centered(cr, icon, x + TW / 2.0, y + 6.0 + PIC.1 / 2.0, c);
            }
        }
        // the name, centred when it fits
        let f = if lit { &k.sb } else { &k.s };
        let w = f.measure(cr, &n).0.min(PIC.0);
        f.draw_clipped(cr, &n, x + (TW - w) / 2.0, y + 85.0, w + 1.0, p.text);
        let (size, sc) = match l {
            Some(l) if l.dir => (count(l.size as usize, "thing"), if lit || on { k.quiet_lit } else { k.quiet }),
            Some(l) => (files::size(l.size), if lit || on { k.quiet_lit } else { k.quiet }),
            None => ("gone".into(), p.red),
        };
        k.centred(cr, &k.s, &size, x + TW / 2.0, y + 101.0, sc);
        if on {
            k.tick(cr, x + TW - 25.0, y + 9.0, true);
        }
        if hover {
            let (cx, cy, cw, ch) = st.cross(i);
            x::fill_rounded(cr, cx, cy, cw, ch, 5.0, p.surface1);
            k.f.draw_centered(cr, G_CROSS, cx + cw / 2.0, cy + ch / 2.0, p.red);
        }
    }
    k.scroll(cr, W, GRID, st.grid_end() - GRID, st.top, SHOWN, st.rows());

    // the lit one, in full
    if let Some((it, l)) = st.items.get(st.sel).zip(st.looks.get(st.sel)) {
        let y = st.grid_end();
        k.b.draw_clipped(cr, &name(&it.path), EDGE, y + 20.0, W - EDGE * 2.0, p.text);
        let from = folder(it.path.parent().unwrap_or(Path::new("/")));
        let (line, c) = match l {
            Some(l) => {
                let size = if l.dir { count(l.size as usize, "thing") } else { files::size(l.size) };
                let age = match st.now - it.at {
                    s if s < 60 => "now".into(),
                    s if s < 3600 => now::span(s / 60 * 60),
                    s => now::span(s / 3600 * 3600),
                };
                (format!("{from} · {size} · {age}"), k.quiet)
            }
            None => (format!("{from} · Not there any more"), p.red),
        };
        k.s.draw_clipped(cr, &line, EDGE, y + 38.0, W - EDGE * 2.0, c);
    }

    let what = st.targets();
    let n = what.len();
    let [mv, send] = st.buttons();
    let label = match &st.session {
        Some((s, _)) => format!("Move {n} to {s}"),
        None => format!("Move {n} to…"),
    };
    // a long session name: the folder's line under it says it whole
    let label = if k.b.measure(cr, &label).0 > mv.2 - 24.0 { format!("Move {n} to today’s folder") } else { label };
    k.btn(cr, mv, &label, if st.busy { BtnKind::Off } else { BtnKind::Main }, st.hot == Some(0), false);
    k.btn(cr, send, &format!("Send {n}…"), if st.busy { BtnKind::Off } else { BtnKind::Plain }, st.hot == Some(1), false);

    let (left, c) = st.note.clone().unwrap_or((st.say(&what), p.accent));
    let keys: &[(&str, &str)] = match (st.busy, &st.undo) {
        (true, _) => &[],
        (_, Some(_)) => &[("u", "undo"), ("?", "all keys")],
        _ => &[("⏎", "move"), ("Space", "mark"), ("x", "take off"), ("?", "all keys")],
    };
    k.foot(cr, W, h, &left, c, keys);
    Ok(())
}

/// Put files on the shelf; "3 files on the shelf", or what went wrong.
pub fn keep(paths: &[PathBuf]) -> Result<String, String> {
    let mut items = shelf::load();
    let n = shelf::add(&mut items, paths, now::unix());
    if n == 0 {
        return Err("Those files aren’t there".into());
    }
    shelf::save(&items).map_err(|e| format!("Couldn’t save the shelf: {e}"))?;
    Ok(format!("{} on the shelf", count(n, "file")))
}

/// From the file manager: a notification says it worked.
pub fn keep_and_tell(files: &[String]) -> Res<()> {
    let paths: Vec<PathBuf> = files.iter().filter_map(|f| std::path::absolute(f).ok()).collect();
    let r = keep(&paths);
    let (title, body) = match &r {
        Ok(t) => (t.as_str(), "mod+Shift+f opens it"),
        Err(t) => (t.as_str(), "Nothing was put on the shelf"),
    };
    let mut c = std::process::Command::new("notify-send");
    c.args(["-a", "Shelf", "-i", "document-save", title, body]);
    if r.is_err() {
        c.args(["-h", dusk_core::volume::ERROR_HINT]);
    }
    let _ = c.status();
    r.map(|_| ()).map_err(Into::into)
}

/// Move on a thread: a big file to a stick takes a while.
fn start(st: &mut St, k: &Kit, tx: &Sender<Msg>, what: Vec<Item>, dir: PathBuf) {
    (st.busy, st.undo) = (true, None);
    st.note = Some((format!("Moving {}…", count(what.len(), "thing")), k.p.subtext0));
    let tx = tx.clone();
    std::thread::spawn(move || {
        let (mut went, mut failed) = (vec![], None);
        for it in what {
            match shelf::move_to(&it.path, &dir) {
                Ok(to) => went.push((it, to)),
                Err(e) => failed = failed.or(Some(format!("{}: {e}", name(&it.path)))),
            }
        }
        let _ = tx.send(Msg::Moved { back: false, went, failed, dir });
    });
}

fn undo(st: &mut St, k: &Kit, tx: &Sender<Msg>) {
    match st.undo.take() {
        Some(Undo::Off(items)) => {
            let mut all = shelf::load();
            all.extend(items);
            all.sort_by_key(|i| -i.at);
            keep_list(st, k, all);
        }
        Some(Undo::Moved(went)) => {
            st.busy = true;
            st.note = Some(("Moving back…".into(), k.p.subtext0));
            let tx = tx.clone();
            std::thread::spawn(move || {
                let (mut back, mut failed) = (vec![], None);
                for (it, to) in went {
                    match shelf::move_back(&to, &it.path) {
                        Ok(()) => back.push((it, to)),
                        Err(e) => failed = failed.or(Some(format!("{}: {e}", name(&it.path)))),
                    }
                }
                let _ = tx.send(Msg::Moved { back: true, went: back, failed, dir: PathBuf::new() });
            });
        }
        None => {}
    }
}

/// Off the shelf (the files stay where they are); u puts them back.
fn take_off(st: &mut St, k: &Kit, what: Vec<Item>) {
    let lit = st.items.get(st.sel).map(|i| i.path.clone());
    let rest: Vec<Item> = shelf::load().into_iter().filter(|i| !what.contains(i)).collect();
    st.undo = None;
    st.note = Some((if let [one] = &what[..] { format!("Took off {}", name(&one.path)) } else { format!("Took off {}", what.len()) }, k.p.subtext0));
    if keep_list(st, k, rest) {
        st.undo = Some(Undo::Off(what));
    }
    // the light stays on its file
    if let Some(i) = st.items.iter().position(|i| Some(&i.path) == lit.as_ref()) {
        st.select(i);
    }
}

/// Save and show this list. False, and said, when it can't be saved.
fn keep_list(st: &mut St, k: &Kit, items: Vec<Item>) -> bool {
    let ok = match shelf::save(&items) {
        Ok(()) => true,
        Err(e) => {
            st.note = Some((format!("\u{f0026} Couldn’t save the shelf: {e}"), k.p.red));
            false
        }
    };
    st.set(items);
    ok
}

/// A move is over: what went is off the shelf (or on it again).
fn moved(st: &mut St, k: &Kit, back: bool, went: Vec<(Item, PathBuf)>, failed: Option<String>, dir: &Path) {
    st.busy = false;
    // (more may have been dropped meanwhile)
    let mut items = shelf::load();
    items.retain(|i| !went.iter().any(|(w, _)| w.path == i.path));
    st.note = Some((if back { format!("{} back where they were", count(went.len(), "thing")) } else { format!("{} in {}", count(went.len(), "thing"), name(dir)) }, k.p.green));
    if back {
        items.extend(went.into_iter().map(|(i, _)| i));
        items.sort_by_key(|i| -i.at);
    } else if !went.is_empty() {
        st.undo = Some(Undo::Moved(went));
    }
    if let Some(e) = failed {
        st.note = Some((format!("\u{f0026} {e}"), k.p.red));
    }
    keep_list(st, k, items);
}

/// The files on the clipboard, the way file managers paste them.
fn copy(what: &[Item]) -> std::io::Result<()> {
    use std::io::Write as _;
    let list: Vec<String> = what.iter().map(|i| dnd::uri(&i.path)).collect();
    let mut c = std::process::Command::new("xclip").args(["-selection", "clipboard", "-t", "x-special/gnome-copied-files"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn()?;
    if let Some(mut i) = c.stdin.take() {
        i.write_all(format!("copy\n{}", list.join("\n")).as_bytes())?;
    }
    c.wait().map(|_| ())
}

/// The first of these that isn't there any more, said.
fn gone(k: &Kit, what: &[Item]) -> Option<(String, Rgb)> {
    what.iter().find(|i| i.path.symlink_metadata().is_err()).map(|i| (format!("{} isn’t there any more; x takes it off", name(&i.path)), k.p.peach))
}

/// The label at the pointer: "beach.jpg", "3 files". Its width.
fn paint_label(cr: &cairo::Context, k: &Kit, what: &[Item], takes: bool) -> f64 {
    let p = &k.p;
    let dirs = what.iter().any(|i| i.path.is_dir());
    let (icon, c, text) = match what {
        [one] => {
            let n = name(&one.path);
            let icon = files::file_icon(&n, dirs);
            (icon, colour(p, icon, dirs), n)
        }
        _ => (G_SHELF, p.accent, count(what.len(), if dirs { "thing" } else { "file" })),
    };
    let tw = k.b.measure(cr, &text).0.min(240.0);
    let w = (40.0 + tw + 1.0 + 14.0).ceil();
    k.frame(cr, w, ROW1);
    if takes {
        k.edge(cr, 0.0, 0.0, w, ROW1, 12.0, p.accent, 2.0);
    }
    k.i.draw_centered(cr, icon, 23.0, ROW1 / 2.0, c);
    let f = if takes { &k.b } else { &k.f };
    f.draw_clipped(cr, &text, 40.0, ROW1 / 2.0, tw + 1.0, p.text);
    w
}

/// The files follow the pointer until the button is let go. True: they were handed to an app, which
/// has the keyboard now. False: Esc, or let go where nothing takes files.
fn drag(k: &Kit, what: &[Item]) -> Res<bool> {
    let xc = Arc::new(Xc::connect()?);
    let w = paint_label(&cairo::Context::new(&x::new_surface(1, 1))?, k, what, false);
    let at = xc.conn.query_pointer(xc.root)?.reply()?;
    let (win, gc) = xc.popup(Rect { x: x::units(at.root_x as i32) as i16 + OFF, y: x::units(at.root_y as i32) as i16 + OFF, w: w as u16, h: ROW1 as u16 }, "dusk shelf drag")?;
    // a popup doesn't ask for the button being let go
    let grab = xc.conn.grab_pointer(true, win, EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION, GrabMode::ASYNC, GrabMode::ASYNC, x11rb::NONE, x11rb::NONE, x11rb::CURRENT_TIME)?.reply()?;
    if grab.status != GrabStatus::SUCCESS {
        return Ok(false);
    }
    let keymap = Keymap::load(&xc)?;
    let paths: Vec<PathBuf> = what.iter().map(|i| i.path.clone()).collect();
    let mut drag = Drag::new(&xc, win, &paths)?;
    let (tx, rx) = channel::<Event>();
    {
        let xc = xc.clone();
        std::thread::spawn(move || {
            while let Ok(e) = xc.wait() {
                if tx.send(e).is_err() {
                    break;
                }
            }
        });
    }
    let paint = |takes: bool| -> Res<()> {
        let surf = x::new_surface(w as u16, ROW1 as u16);
        paint_label(&cairo::Context::new(&surf)?, k, what, takes);
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    // moved before anyone asks what's under the pointer, so that's never the label itself
    let follow = |x: i16, y: i16| xc.conn.configure_window(win, &ConfigureWindowAux::new().x(x as i32 + x::px(OFF as f64)).y(y as i32 + x::px(OFF as f64))).map(|_| ());
    paint(false)?;
    // it moved on, or was let go already, while the shelf went away
    let at = xc.conn.query_pointer(xc.root)?.reply()?;
    follow(at.root_x, at.root_y)?;
    let mut said = drag.motion(&xc, at.root_x, at.root_y, x11rb::CURRENT_TIME);
    let mut until = None;
    if !at.mask.contains(KeyButMask::BUTTON1) {
        said = drag.release(&xc, x11rb::CURRENT_TIME);
        until = Some(Instant::now() + PATIENCE);
    }
    let (mut last, mut early, mut away) = (Instant::now(), None, false);
    loop {
        if drag.dropped && !away {
            // out of the way at once, with the mouse and keyboard: the app may ask something first.
            // i3 doesn't focus what the pointer is over
            away = true;
            until = Some(Instant::now() + PATIENCE);
            xc.conn.unmap_window(win)?;
            xc.conn.flush()?;
            let _ = dusk_core::i3::I3::connect().and_then(|mut i3| i3.command(&format!("[id={}] focus", drag.to.unwrap_or(win))));
        }
        match said {
            DragEvent::Done | DragEvent::Refused => break,
            DragEvent::Redraw => paint(drag.takes)?,
            DragEvent::None => {}
        }
        let wait = until.map_or(Duration::from_secs(3600), |t: Instant| t.saturating_duration_since(Instant::now()));
        let ev = match early.take().map_or_else(|| rx.recv_timeout(wait), Ok) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) if until.is_none() => continue,
            // it never said it was done, or never answered at all
            Err(_) => break,
        };
        said = match ev {
            Event::MotionNotify(e) if until.is_none() => {
                let (e, other) = crate::quick::newest(&rx, &mut last, e, |m| match m {
                    Event::MotionNotify(e) => Ok(e),
                    other => Err(other),
                });
                early = other;
                follow(e.root_x, e.root_y)?;
                drag.motion(&xc, e.root_x, e.root_y, e.time)
            }
            Event::ButtonRelease(e) if e.detail == 1 && until.is_none() => {
                until = Some(Instant::now() + PATIENCE);
                drag.release(&xc, e.time)
            }
            Event::KeyPress(e) if keymap.lookup(e.detail, e.state).0 == Key::Escape => {
                drag.leave(&xc);
                break;
            }
            Event::Expose(_) => DragEvent::Redraw,
            e => drag.event(&xc, &e),
        };
    }
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    Ok(drag.dropped)
}

pub fn run(cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let session = ctx::active().map(|a| (a.session, a.day));
    let mut st = St { items: vec![], looks: vec![], marked: BTreeSet::new(), sel: 0, top: 0, thumbs: HashMap::new(), hover: None, hot: None, session, undo: None, note: None, busy: false, now: 0 };
    let mut go: Option<(Vec<Item>, PathBuf)> = None;
    // the file picker takes over the screen for a moment, then the shelf is back
    loop {
        st.set(shelf::load());
        let pick = |mode: Mode, title: &str| -> Res<Option<Vec<PathBuf>>> {
            let start = (mode == Mode::Folder).then(ctx::root).filter(|d| d.is_dir());
            // the file picker isn't the shelf: it stands alone, in the middle
            let was = groups::set_open(None);
            let got = files::pick(Xc::connect()?, cfg, Opts { mode, multiple: mode == Mode::Open, confirm_overwrite: false, title: Some(title.into()), start, filters: Vec::<Filter>::new() });
            groups::set_open(was);
            got
        };
        match show(cfg, args, &k, &mut st, go.take())? {
            After::Close => return Ok(()),
            After::Add => {
                if let Some(paths) = pick(Mode::Open, "Put on the shelf")? {
                    st.note = Some(keep(&paths).map_or_else(|e| (e, k.p.red), |t| (t, k.p.green)));
                }
            }
            After::Where(what) => {
                if let Some(dir) = pick(Mode::Folder, &format!("Move {} to", count(what.len(), "thing")))?.and_then(|v| v.into_iter().next()) {
                    go = Some((what, dir));
                }
            }
            After::Drag(what) => {
                let was = groups::set_open(None);
                let dropped = drag(&k, &what)?;
                groups::set_open(was);
                if dropped {
                    return Ok(());
                }
            }
        }
    }
}

fn show(cfg: &Config, args: &Args, k: &Kit, st: &mut St, go: Option<(Vec<Item>, PathBuf)>) -> Res<After> {
    let xc = Arc::new(Xc::connect()?);
    let mut h = st.height();
    let at = |h: f64| place(&xc, cfg, args, W as u16, h as u16);
    let (win, gc) = xc.popup(at(h), "dusk shelf")?;
    // a click is over when the button is let go: until then it may become a drag
    let events = EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION | EventMask::STRUCTURE_NOTIFY;
    xc.conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().event_mask(events))?;
    // the tile the button is held on, and where it was pressed
    let mut held: Option<(usize, f64, f64)> = None;
    let keymap = Keymap::load(&xc)?;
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
    // pictures are read one after another, off the screen's thread
    let (ask, asked) = channel::<PathBuf>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for p in asked {
                let pic = files::thumb(&p, (PIC.0 as u32, PIC.1 as u32));
                if tx.send(Msg::Thumb(p, pic)).is_err() {
                    break;
                }
            }
        });
    }
    // ones still unread when the file picker opened are asked for again
    st.thumbs.retain(|_, v| v.is_some());
    if let Some((what, dir)) = go {
        start(st, k, &tx, what, dir);
    }
    let after = loop {
        if h != st.height() {
            h = st.height();
            xc.resize(win, at(h))?;
        }
        st.now = now::unix();
        for p in st.wanted() {
            let _ = ask.send(p);
        }
        let surf = x::new_surface(W as u16, h as u16);
        paint(&cairo::Context::new(&surf)?, k, st, h)?;
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        let ev = match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(Msg::X(e)) => k.event(&xc, &keymap, e),
            Ok(Msg::Moved { back, went, failed, dir }) => {
                moved(st, k, back, went, failed, &dir);
                None
            }
            Ok(Msg::Thumb(p, pic)) => {
                let pic = pic.and_then(|i| dusk_core::icons::from_rgba_rows(i.as_raw(), i.width(), i.height(), i.width() as usize * 4, 4));
                st.thumbs.insert(p, pic);
                None
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break After::Close,
        };
        let Some(ev) = ev else { continue };
        let mut press = None;
        let mut off = None;
        match ev {
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                press = Some(match key {
                    Key::Char('c' | '[') if ctrl => Key::Escape,
                    Key::Char('d') if ctrl => Key::PageDown,
                    Key::Char('u') if ctrl => Key::PageUp,
                    key => key,
                });
            }
            Event::ButtonPress(e) => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                if px < 0.0 || py < 0.0 || px > W || py > h {
                    // (the next popup waits until everything is moved)
                    if st.busy && groups::next().is_some() {
                        continue;
                    }
                    break After::Close; // click outside closes
                }
                let on = |b: (f64, f64, f64, f64)| (b.0..b.0 + b.2).contains(&px) && (b.1..b.1 + b.3).contains(&py);
                match e.detail {
                    4 => press = Some(Key::Up),
                    5 => press = Some(Key::Down),
                    1 if st.items.is_empty() => press = on(Kit::empty_btn(W, empty_mid(h))).then_some(Key::Enter),
                    1 if on(st.buttons()[0]) => press = Some(Key::Enter),
                    1 if on(st.buttons()[1]) => press = Some(Key::Char('s')),
                    1 => {
                        if let Some(i) = st.tile_at(px, py) {
                            if on(st.cross(i)) {
                                off = st.items.get(i).cloned();
                            } else {
                                st.select(i);
                                held = Some((i, px, py));
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::ButtonRelease(e) if e.detail == 1 => {
                if let Some((i, ..)) = held.take().filter(|h| st.tile_at(e.event_x as f64, e.event_y as f64) == Some(h.0)) {
                    st.select(i);
                    press = Some(Key::Char(' '));
                }
            }
            Event::MotionNotify(e) => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                let on = |b: (f64, f64, f64, f64)| (b.0..b.0 + b.2).contains(&px) && (b.1..b.1 + b.3).contains(&py);
                (st.hover, st.hot) = if st.items.is_empty() { (None, on(Kit::empty_btn(W, empty_mid(h))).then_some(0)) } else { (st.tile_at(px, py), st.buttons().into_iter().position(on)) };
                held = held.filter(|_| e.state.contains(KeyButMask::BUTTON1));
                if let Some((i, ..)) = held.filter(|(_, x, y)| !st.busy && (px - x).hypot(py - y) >= PULL) {
                    held = None;
                    let mut what = st.pulled(i);
                    st.note = gone(k, &what);
                    what.retain(|i| i.path.symlink_metadata().is_ok());
                    if !what.is_empty() {
                        st.note = None;
                        break After::Drag(what);
                    }
                }
            }
            _ => {}
        }
        if let Some(it) = off.filter(|_| !st.busy) {
            take_off(st, k, vec![it]);
        }
        let Some(key) = press else { continue };
        if matches!(key, Key::Escape | Key::Char('q')) {
            break After::Close;
        }
        if st.busy {
            continue;
        }
        if key == Key::Char('?') {
            k.open_help(&xc, win, "Shelf", KEYS)?;
            continue;
        }
        if key == Key::Char('u') {
            st.note = None;
            undo(st, k, &tx);
            continue;
        }
        if key == Key::Char('i') || (st.items.is_empty() && matches!(key, Key::Enter | Key::Char(' '))) {
            break After::Add;
        }
        if st.items.is_empty() {
            continue;
        }
        (st.note, st.undo) = (None, None);
        let what = st.targets();
        match key {
            Key::Right | Key::Char('l') | Key::Tab => st.select(st.sel + 1),
            Key::Left | Key::Char('h') => st.select(st.sel.saturating_sub(1)),
            Key::Down | Key::Char('j') => st.down(),
            Key::Up | Key::Char('k') if st.sel >= COLS => st.select(st.sel - COLS),
            Key::PageDown => st.select(st.sel + COLS * SHOWN),
            Key::PageUp => st.select(st.sel.saturating_sub(COLS * SHOWN)),
            Key::Char('g') | Key::Home => st.select(0),
            Key::Char('G') | Key::End => st.select(usize::MAX),
            Key::Char(' ') => st.mark(st.sel),
            Key::Char(d @ '1'..='9') => {
                let i = d as usize - '1' as usize;
                if i < st.items.len() {
                    st.select(i);
                    st.mark(i);
                }
            }
            Key::Char('a') => {
                let all = st.marked.len() == st.items.len();
                st.marked = if all { BTreeSet::new() } else { st.items.iter().map(|i| i.path.clone()).collect() };
            }
            Key::Char('x') | Key::Delete => take_off(st, k, what),
            Key::Enter | Key::Char('m' | 's' | 'y' | 'o') if gone(k, &what).is_some() => st.note = gone(k, &what),
            Key::Enter if st.session.is_some() => {
                let dir = st.session.as_ref().map(|s| s.1.clone()).unwrap_or_default();
                start(st, k, &tx, what, dir);
            }
            Key::Enter | Key::Char('m') => break After::Where(what),
            Key::Char('o') => {
                if let Some(i) = st.items.get(st.sel) {
                    let _ = std::process::Command::new("xdg-open").arg(&i.path).spawn();
                }
                break After::Close;
            }
            Key::Char('y') => {
                st.note = Some(match copy(&what) {
                    Ok(()) => (format!("Copied {}; paste in a folder", count(what.len(), "file")), k.p.green),
                    Err(e) => (format!("\u{f0026} Couldn’t copy: {e}"), k.p.red),
                });
            }
            Key::Char('s') => {
                let files: Vec<&Item> = what.iter().filter(|i| i.path.is_file()).collect();
                if files.len() < what.len() {
                    st.note = Some(("LocalSend takes files, not folders".into(), k.p.peach));
                } else {
                    let _ = std::process::Command::new("dusk-pick").arg("send").args(files.iter().map(|i| &i.path)).spawn();
                    break After::Close;
                }
            }
            _ => {}
        }
    };
    xc.close(win);
    // closed during a move: it still finishes, and the shelf knows
    while st.busy {
        match rx.recv() {
            Ok(Msg::Moved { back, went, failed, dir }) => {
                let bad = failed.is_some();
                moved(st, k, back, went, failed, &dir);
                if let (true, Some((t, _))) = (bad, &st.note) {
                    sys::spawn(&format!("notify-send -a Shelf -i dialog-error 'Not everything moved' {}", ctx::sh_quote(t)));
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> St {
        let h = dusk_core::config::home();
        let item = |p: &str, ago: i64| Item { path: h.join(p), at: 1_000_000 - ago };
        let file = |mb: f64| Some(Look { dir: false, size: (mb * 1024.0 * 1024.0) as u64 });
        St {
            items: vec![item("Pictures/beach.jpg", 70), item("Pictures/trip.jpg", 80), item("Downloads/Essay draft.pdf", 750), item("Dev/rust/Dusk/assets", 3700), item("Documents/notes.zip", 11_000), item("gone.txt", 90_000), item("Videos/talk.mp4", 200_000)],
            looks: vec![file(4.1), file(5.2), file(3.1), Some(Look { dir: true, size: 12 }), file(1.2), None, file(700.0)],
            marked: BTreeSet::new(),
            sel: 0,
            top: 0,
            thumbs: HashMap::new(),
            hover: None,
            hot: None,
            session: Some(("Academic Writing".into(), h.join("Context/College/Academic Writing/14_Dec_2026"))),
            undo: None,
            note: None,
            busy: false,
            now: 1_000_000,
        }
    }

    #[test]
    fn keys_take_the_marked_or_the_lit() {
        let mut st = sample();
        st.select(3);
        assert_eq!(st.targets(), [st.items[3].clone()]);
        assert_eq!(st.say(&st.targets()), "1 thing");
        st.mark(0);
        st.mark(1);
        st.mark(2);
        assert_eq!(st.say(&st.targets()), "3 files, 12.4 MB");
        st.mark(1);
        assert_eq!(st.targets().len(), 2);
        // a drag of a marked tile takes the marked ones, of another only that one
        assert_eq!(st.pulled(2), st.targets());
        assert_eq!(st.pulled(1), [st.items[1].clone()]);
        assert!(st.pulled(7).is_empty());
        // seven files: two rows, so nothing scrolls
        st.select(99);
        assert_eq!((st.sel, st.top), (6, 0));
        assert_eq!(st.tile_at(EDGE + 1.0, GRID + 1.0), Some(0));
        assert_eq!(st.tile_at(EDGE + 2.0 * (TW + GAP) + 1.0, GRID + TH + GAP + 1.0), Some(6));
        // the gap between tiles, the empty place after the last, and the buttons are no tile
        assert_eq!(st.tile_at(EDGE + TW + 1.0, GRID + 1.0), None);
        assert_eq!(st.tile_at(EDGE + 3.0 * (TW + GAP) + 1.0, GRID + TH + GAP + 1.0), None);
        assert_eq!(st.tile_at(100.0, st.btn_y() + 5.0), None);
        // down from above the shorter last row goes to its end
        st.select(3);
        st.down();
        assert_eq!(st.sel, 6);
        st.down();
        assert_eq!(st.sel, 6);
        // more than three rows: the view follows, and fewer brings it back up
        let many: Vec<Item> = (0..17).map(|i| Item { path: format!("/f{i}").into(), at: 0 }).collect();
        (st.items, st.looks) = (many, vec![None; 17]);
        st.select(usize::MAX);
        assert_eq!((st.sel, st.top, st.visible()), (16, 2, 8..17));
        assert_eq!(st.tile(16).1, GRID + 2.0 * (TH + GAP));
        st.items.truncate(3);
        st.looks.truncate(3);
        st.select(st.sel);
        assert_eq!((st.sel, st.top), (2, 0));
    }

    /// DUSK_SHELF_PNG=dir cargo test -p dusk-pick shelf::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_SHELF_PNG") else { return };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let mut cfg = Config::load();
        for theme in ["manhattan", "mocha"] {
            cfg.theme = theme.into();
            let k = Kit::new(&cfg);
            let save = |st: &St, name: &str| {
                let h = st.height();
                let surf = x::new_surface(W as u16, h as u16);
                paint(&cairo::Context::new(&surf).unwrap(), &k, st, h).unwrap();
                surf.write_to_png(&mut std::fs::File::create(out.join(format!("{theme}-{name}.png"))).unwrap()).unwrap();
            };
            // a real picture, a broken one, and names longer than a tile
            let mut st = sample();
            let real = out.join("real.png");
            image::RgbImage::from_fn(640, 420, |x, y| image::Rgb(if (y as f64) > 210.0 + 80.0 * (x as f64 / 90.0).sin() { [60, 120, 70] } else { [120, 170, 220] })).save(&real).unwrap();
            let broken = out.join("broken.jpg");
            std::fs::write(&broken, b"not a picture").unwrap();
            let long = out.join("A very long name for the screenshot of the whole timetable, second try.png");
            std::fs::copy(&real, &long).unwrap();
            for (i, path) in [(0, &real), (1, &broken), (2, &long)] {
                st.items[i].path = path.clone();
                st.looks[i] = look(path);
            }
            for p in st.wanted() {
                let pic = files::thumb(&p, (PIC.0 as u32, PIC.1 as u32)).and_then(|i| dusk_core::icons::from_rgba_rows(i.as_raw(), i.width(), i.height(), i.width() as usize * 4, 4));
                st.thumbs.insert(p, pic);
            }
            assert!(st.thumbs[&real].is_some() && st.thumbs[&broken].is_none());
            (0..3).for_each(|i| st.mark(i));
            st.select(2);
            save(&st, "1-marked");
            for (what, takes, name) in [(&st.items[2..3], false, "5-label-one"), (&st.items[..3], true, "6-label-taken")] {
                let w = paint_label(&cairo::Context::new(&x::new_surface(1, 1)).unwrap(), &k, what, takes);
                let surf = x::new_surface(w as u16, ROW1 as u16);
                paint_label(&cairo::Context::new(&surf).unwrap(), &k, what, takes);
                surf.write_to_png(&mut std::fs::File::create(out.join(format!("{theme}-{name}.png"))).unwrap()).unwrap();
            }
            st.marked.clear();
            st.session = None;
            st.undo = Some(Undo::Off(vec![]));
            st.note = Some(("Took off old.txt".into(), k.p.subtext0));
            st.select(4);
            st.hover = Some(1);
            save(&st, "2-no-session");
            st.hover = None;
            // more than three rows, the last one lit
            for i in 0..10 {
                st.items.push(Item { path: dusk_core::config::home().join(format!("Music/song {i}.mp3")), at: 999_000 });
                st.looks.push(Some(Look { dir: false, size: 3_000_000 }));
            }
            st.select(usize::MAX);
            save(&st, "4-scrolled");
            (st.items, st.looks, st.undo, st.note) = (vec![], vec![], None, None);
            save(&st, "3-empty");
        }
    }
}
