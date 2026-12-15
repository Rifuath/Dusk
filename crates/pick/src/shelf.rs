//! The shelf: files you're carrying somewhere. `mod+Shift+f`.
//!
//! They get here by a drop on the bar, "Keep on the shelf" in the file manager, or `y` in the file
//! picker, and stay where they are until you move them.
//!
//!   j k / ↑ ↓   move        Space   mark (the keys below take the marked ones, or the lit one)
//!   ⏎           move them into the session's folder for today, or ask where
//!   m           move them somewhere else     s   send with LocalSend     y   copy (the files)
//!   i           add files   o   open         x   take off the shelf      u   undo
//!
//!   dusk-pick shelf FILE…      put them on it, no popup

use crate::files::{self, Filter, Mode, Opts};
use crate::{place, Args};
use dusk_core::shelf::{self, Item};
use dusk_core::ui::{self, BtnKind, Kit, RowState, BTN, EDGE, FOOT, INSET, ROW, TOP};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, Key, Keymap, Res, Xc};
use dusk_core::{ctx, now, sys, Config, Palette, Rgb};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 460.0;
const STEP: f64 = ROW + 4.0;
const SHOWN: usize = 6;
const EMPTY_H: f64 = 340.0;
const G_SHELF: &str = "\u{f0120}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Space", "mark it"), ("a", "mark all, none")]),
    ("Shelf", &[("⏎", "move them"), ("m", "move elsewhere"), ("s", "send to a device"), ("y", "copy the files"), ("o", "open it"), ("i", "add files"), ("x", "take it off"), ("u", "undo")]),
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
    /// A move (or a move back) is over: what went, and the first problem.
    Moved { back: bool, went: Vec<(Item, PathBuf)>, failed: Option<String>, dir: PathBuf },
}

struct St {
    items: Vec<Item>,
    /// Their size, a folder's number of things; None: not there any more.
    looks: Vec<Option<Look>>,
    marked: BTreeSet<PathBuf>,
    sel: usize,
    top: usize,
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
        self.top = self.top.min(self.sel).max((self.sel + 1).saturating_sub(SHOWN)).min(self.items.len().saturating_sub(SHOWN));
    }
    /// The marked ones, or the lit one.
    fn targets(&self) -> Vec<Item> {
        if self.marked.is_empty() {
            self.items.get(self.sel).cloned().into_iter().collect()
        } else {
            self.items.iter().filter(|i| self.marked.contains(&i.path)).cloned().collect()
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
        self.items.len().min(SHOWN)
    }
    fn height(&self) -> f64 {
        if self.items.is_empty() { EMPTY_H } else { self.btn_y() + BTN + 36.0 + FOOT }
    }
    fn btn_y(&self) -> f64 {
        TOP + self.rows() as f64 * STEP + 8.0
    }
    /// Move, Send.
    fn buttons(&self) -> [(f64, f64, f64, f64); 2] {
        [(EDGE, self.btn_y(), 272.0, BTN), (EDGE + 280.0, self.btn_y(), 140.0, BTN)]
    }
    fn row_at(&self, px: f64, py: f64) -> Option<usize> {
        if !(INSET..W - INSET).contains(&px) || py < TOP {
            return None;
        }
        let i = ((py - TOP) / STEP) as usize;
        (i < self.rows()).then_some(i + self.top)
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
    for (i, (it, l)) in st.items.iter().zip(&st.looks).enumerate().skip(st.top).take(SHOWN) {
        let y = TOP + (i - st.top) as f64 * STEP;
        let on = st.marked.contains(&it.path);
        let row = RowState::of(i == st.sel, st.hover == Some(i));
        if on && row == RowState::Rest {
            x::fill_rounded(cr, INSET, y, W - INSET * 2.0, ROW, 8.0, p.accent.mix(p.base, 0.82));
        }
        let bg = k.row(cr, INSET, y, W - INSET * 2.0, ROW, row);
        let cy = y + ROW / 2.0;
        let dir = l.is_some_and(|l| l.dir);
        let n = name(&it.path);
        let icon = files::file_icon(&n, dir);
        let (c, sub) = match l {
            Some(l) => {
                let size = if l.dir { count(l.size as usize, "thing") } else { files::size(l.size) };
                (colour(p, icon, dir), format!("{} · {size}", folder(it.path.parent().unwrap_or(Path::new("/")))))
            }
            None => (p.red, "Not there any more".into()),
        };
        k.circle(cr, (EDGE + 16.0, cy, 16.0), icon, c, if on && row == RowState::Rest { p.accent.mix(p.base, 0.82) } else { bg });
        k.tick(cr, W - EDGE - 18.0, cy - 9.0, on);
        let age = match st.now - it.at {
            s if s < 60 => "now".into(),
            s if s < 3600 => now::span(s / 60 * 60),
            s => now::span(s / 3600 * 3600),
        };
        let tw = k.right(cr, &age, W - EDGE - 30.0, cy, k.quiet_on(row));
        k.two(cr, 64.0, cy, W - EDGE - 30.0 - tw - 12.0 - 64.0, &n, &sub, row);
    }
    k.scroll(cr, W, TOP, SHOWN as f64 * STEP, st.top, SHOWN, st.items.len());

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
    let into = match &st.session {
        Some((_, d)) => format!("Into {}", folder(d).trim_start_matches("Context/")),
        None => "You choose the folder; a running session’s folder comes first".into(),
    };
    k.s.draw_clipped(cr, &into, EDGE, mv.1 + BTN + 18.0, W - EDGE * 2.0, k.quiet);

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
    let _ = std::process::Command::new("notify-send").args(["-a", "Shelf", "-i", "document-save", title, body]).status();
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
    use std::os::unix::ffi::OsStrExt as _;
    let list: Vec<String> = what.iter().map(|i| format!("file://{}", dusk_core::notes::percent(i.path.as_os_str().as_bytes()))).collect();
    let mut c = std::process::Command::new("xclip").args(["-selection", "clipboard", "-t", "x-special/gnome-copied-files"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn()?;
    if let Some(mut i) = c.stdin.take() {
        i.write_all(format!("copy\n{}", list.join("\n")).as_bytes())?;
    }
    c.wait().map(|_| ())
}

pub fn run(cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let session = ctx::active().map(|a| (a.session, a.day));
    let mut st = St { items: vec![], looks: vec![], marked: BTreeSet::new(), sel: 0, top: 0, hover: None, hot: None, session, undo: None, note: None, busy: false, now: 0 };
    let mut go: Option<(Vec<Item>, PathBuf)> = None;
    // the file picker takes over the screen for a moment, then the shelf is back
    loop {
        st.set(shelf::load());
        let pick = |mode: Mode, title: &str| -> Res<Option<Vec<PathBuf>>> {
            let start = (mode == Mode::Folder).then(ctx::root).filter(|d| d.is_dir());
            files::pick(Xc::connect()?, cfg, Opts { mode, multiple: mode == Mode::Open, confirm_overwrite: false, title: Some(title.into()), start, filters: Vec::<Filter>::new() })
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
        }
    }
}

fn show(_cfg: &Config, args: &Args, k: &Kit, st: &mut St, go: Option<(Vec<Item>, PathBuf)>) -> Res<After> {
    let xc = Arc::new(Xc::connect()?);
    let mut h = st.height();
    let (win, gc) = xc.popup(place(&xc, args, W as u16, h as u16), "dusk shelf")?;
    let keymap = Keymap::load(&xc)?;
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
    if let Some((what, dir)) = go {
        start(st, k, &tx, what, dir);
    }
    let after = loop {
        if h != st.height() {
            h = st.height();
            xc.conn.configure_window(win, &ConfigureWindowAux::new().height(h as u32))?;
            let _ = xc.round_corners(win, W as u16, h as u16, 12);
        }
        st.now = now::unix();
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
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break After::Close,
        };
        let Some(ev) = ev else { continue };
        let mut press = None;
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
                        if let Some(i) = st.row_at(px, py) {
                            st.select(i);
                            press = Some(Key::Char(' '));
                        }
                    }
                    _ => {}
                }
            }
            Event::MotionNotify(e) => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                let on = |b: (f64, f64, f64, f64)| (b.0..b.0 + b.2).contains(&px) && (b.1..b.1 + b.3).contains(&py);
                (st.hover, st.hot) = if st.items.is_empty() { (None, on(Kit::empty_btn(W, empty_mid(h))).then_some(0)) } else { (st.row_at(px, py), st.buttons().into_iter().position(on)) };
            }
            _ => {}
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
        let gone = || what.iter().find(|i| i.path.symlink_metadata().is_err()).map(|i| (format!("{} isn’t there any more; x takes it off", name(&i.path)), k.p.peach));
        match key {
            Key::Down | Key::Char('j') | Key::Tab => st.select(st.sel + 1),
            Key::Up | Key::Char('k') => st.select(st.sel.saturating_sub(1)),
            Key::PageDown => st.select(st.sel + SHOWN),
            Key::PageUp => st.select(st.sel.saturating_sub(SHOWN)),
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
            Key::Char('x') | Key::Delete => {
                let rest: Vec<Item> = shelf::load().into_iter().filter(|i| !what.contains(i)).collect();
                st.note = Some((if let [one] = &what[..] { format!("Took off {}", name(&one.path)) } else { format!("Took off {}", what.len()) }, k.p.subtext0));
                if keep_list(st, k, rest) {
                    st.undo = Some(Undo::Off(what));
                }
            }
            Key::Enter | Key::Char('m' | 's' | 'y' | 'o') if gone().is_some() => st.note = gone(),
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
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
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
        st.select(99);
        assert_eq!((st.sel, st.top), (6, 1));
        assert_eq!(st.row_at(100.0, TOP + 1.0), Some(1));
        assert_eq!(st.row_at(100.0, st.btn_y() + 5.0), None);
        // fewer left: the list comes back up
        st.items.truncate(3);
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
            let mut st = sample();
            (0..3).for_each(|i| st.mark(i));
            st.select(2);
            save(&st, "1-marked");
            st.marked.clear();
            st.session = None;
            st.undo = Some(Undo::Off(vec![]));
            st.note = Some(("Took off old.txt".into(), k.p.subtext0));
            st.select(4);
            save(&st, "2-no-session");
            (st.items, st.looks, st.undo, st.note) = (vec![], vec![], None, None);
            save(&st, "3-empty");
        }
    }
}
