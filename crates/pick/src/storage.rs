//! Storage (the bar's disk icon, mod+Shift+d): what can go, what takes the space, the
//! biggest files; clean the first, delete from the other two.
//!
//!   1 2 3 / Tab   Clean · Space · Big files
//!   j k  g G      move          Ctrl+D / Ctrl+U   page
//!   Clean:        Space tick · c or ⏎ clean (twice: it asks first) · j past the end: the button
//!                 l / h on Rust build files: each project's test and release builds, to tick
//!   Space:        l ⏎ open the folder · h ⌫ up · o show in Files · x delete (twice)
//!   Big files:    ⏎ open · o show in Files · x delete (twice)
//!   r look again  q Esc close  ? every key

use crate::{place, Args};
use dusk_core::storage::{self, human, Cleaner, RustBuild, Scan, FROM_WALK};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, Kit, RowState, BTN, EDGE, FOOT, INSET, ROW, ROW1, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 520.0;
const H: f64 = 736.0;
const PAD: f64 = EDGE;
const BAR_Y: f64 = TOP;
const TABS_Y: f64 = 120.0;
/// The folder you're in (or what a list is), above the rows.
const PATH_Y: f64 = 174.0;

const CLEAN_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, the button"), ("Tab", "next view"), ("1-3", "that view")]),
    ("Clean", &[("Space", "tick it"), ("l/h", "each Rust project, fold"), ("c", "clean (twice)")]),
    ("Anywhere", ANY),
];
const SPACE_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("l", "into the folder"), ("h", "up a folder"), ("g/G", "first, last"), ("Tab", "next view"), ("1-3", "that view")]),
    ("File", &[("⏎", "open"), ("o", "show in Files"), ("x", "delete (twice)")]),
    ("Anywhere", ANY),
];
const BIG_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Tab", "next view"), ("1-3", "that view")]),
    ("File", &[("⏎", "open"), ("o", "show in Files"), ("x", "delete (twice)")]),
    ("Anywhere", ANY),
];
const ANY: &[(&str, &str)] = &[("r", "look again"), ("?", "this list"), ("Esc", "back, then close"), ("q", "close")];

const G_DISK: &str = "\u{f02ca}";
const G_FOLDER: &str = "\u{f024b}";
const G_FILE: &str = "\u{f0214}";
const G_FILES: &str = "\u{f0222}";
const G_UP: &str = "\u{f0141}";
const G_OPEN: &str = "\u{f0143}";
const G_SHUT: &str = "\u{f0140}";

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Clean,
    Space,
    Big,
}

const TABS: [(Tab, &str); 3] = [(Tab::Clean, "Clean"), (Tab::Space, "Space"), (Tab::Big, "Big files")];

enum Msg {
    X(Event),
    Progress(u64),
    Scanned(Box<Scan>),
    Measured(&'static str, u64, String),
    /// Cleaning: now on this one.
    Cleaning(String),
    /// Cleaning done: freed bytes, what didn't work.
    Cleaned(u64, Vec<String>),
    Deleted(PathBuf, Result<(), String>),
}

/// A row of the Clean list: a cleaner, or (folded open under Rust) one project's builds.
#[derive(Clone, Copy, PartialEq, Debug)]
enum CRow {
    Cleaner(usize),
    Build(usize),
}

/// A row of the Space list.
#[derive(Clone)]
enum Entry {
    Dir(String, u64),
    File(String, u64),
    Small(u64, u64),
}

struct St {
    tab: Tab,
    scan: Option<Scan>,
    files_seen: u64,
    cleaners: Vec<Cleaner>,
    ticked: Vec<bool>,
    /// Each Rust project's test and release builds, ticked or not.
    builds: Vec<(RustBuild, bool)>,
    /// The builds shown under Rust build files.
    rust_open: bool,
    /// The folder shown on the Space tab, below home.
    cwd: Vec<String>,
    sel: [usize; 3],
    top: [usize; 3],
    hover: Option<usize>,
    /// The keyboard is on the Clean button.
    on_btn: bool,
    hot_btn: bool,
    /// Asked once; the same key again does it ("x" on a row, the Clean button).
    armed: Option<(Tab, usize)>,
    /// Cleaning or deleting now: what.
    busy: Option<String>,
    note: Option<(String, bool, Instant)>,
    free: (u64, u64),
}

impl St {
    fn i(&self) -> usize {
        self.tab as usize
    }
}

fn row_h(t: Tab) -> f64 {
    if t == Tab::Space {
        ROW1
    } else {
        ROW
    }
}

fn list_y(t: Tab) -> f64 {
    if t == Tab::Clean {
        160.0
    } else {
        194.0
    }
}

fn list_bottom(t: Tab) -> f64 {
    if t == Tab::Clean {
        btn().1 - 8.0
    } else {
        H - FOOT - 8.0
    }
}

fn visible(t: Tab) -> usize {
    ((list_bottom(t) - list_y(t)) / row_h(t)) as usize
}

fn home() -> PathBuf {
    dusk_core::config::home()
}

/// "~/Dev/rust" for a folder below home.
fn tilde(parts: &[String]) -> String {
    if parts.is_empty() {
        "~".into()
    } else {
        format!("~/{}", parts.join("/"))
    }
}

fn tilde_path(p: &Path) -> String {
    match p.strip_prefix(home()) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

fn entries(st: &St) -> Vec<Entry> {
    let Some(d) = st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)) else { return vec![] };
    let mut v: Vec<Entry> = d.dirs.iter().map(|x| Entry::Dir(x.name.clone(), x.size)).chain(d.files.iter().map(|(n, s)| Entry::File(n.clone(), *s))).collect();
    v.sort_by_key(|e| std::cmp::Reverse(size_of(e)));
    if d.small.0 > 0 {
        v.push(Entry::Small(d.small.0, d.small.1));
    }
    v
}

fn size_of(e: &Entry) -> u64 {
    match e {
        Entry::Dir(_, s) | Entry::File(_, s) | Entry::Small(_, s) => *s,
    }
}

fn rust_i(st: &St) -> Option<usize> {
    st.cleaners.iter().position(|c| c.id == "rust")
}

fn clean_rows(st: &St) -> Vec<CRow> {
    let mut v = vec![];
    for (i, c) in st.cleaners.iter().enumerate() {
        v.push(CRow::Cleaner(i));
        if c.id == "rust" && st.rust_open {
            v.extend((0..st.builds.len()).map(CRow::Build));
        }
    }
    v
}

/// The keyboard is on Rust build files or one of its builds.
fn on_rust(st: &St) -> bool {
    match clean_rows(st).get(st.sel[0]) {
        Some(CRow::Cleaner(i)) => Some(*i) == rust_i(st),
        Some(CRow::Build(_)) => true,
        None => false,
    }
}

/// Show or hide the builds under Rust build files; the keyboard stays on its row (or the
/// Rust one, when its build folds away).
fn fold(st: &mut St, open: bool) {
    let was = clean_rows(st).get(st.sel[0]).copied();
    st.rust_open = open && !st.builds.is_empty();
    let rows = clean_rows(st);
    st.sel[0] = rows.iter().position(|r| Some(*r) == was).or_else(|| rust_i(st)).unwrap_or(0);
}

fn count(st: &St) -> usize {
    match st.tab {
        Tab::Clean => clean_rows(st).len(),
        Tab::Space => entries(st).len(),
        Tab::Big => st.scan.as_ref().map(|s| s.big.len()).unwrap_or(0),
    }
}

/// Bytes the ticked ones would free (measured so far).
fn ticked_size(st: &St) -> u64 {
    let rust = st.builds.iter().filter(|b| b.1).map(|b| b.0.size).sum();
    st.cleaners.iter().zip(&st.ticked).filter(|(_, t)| **t).filter_map(|(c, _)| if c.id == "rust" && !st.builds.is_empty() { Some(rust) } else { c.size }).sum()
}

fn ago(t: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let d = now.saturating_sub(t) / 86400;
    match d {
        0 => "today".into(),
        1 => "yesterday".into(),
        2..=59 => format!("{d} days ago"),
        60..=729 => format!("{} months ago", d / 30),
        _ => format!("{} years ago", d / 365),
    }
}

/// Look at everything (on threads): the walk of home, and what isn't in it meanwhile.
fn look(tx: &Sender<Msg>) {
    let tell = |tx: &Sender<Msg>, id: &'static str, scan: Option<&Scan>| {
        if let Some((size, sub)) = storage::measure(id, scan) {
            let _ = tx.send(Msg::Measured(id, size, sub));
        }
    };
    let rest = tx.clone();
    std::thread::spawn(move || {
        for c in storage::cleaners().iter().filter(|c| !FROM_WALK.contains(&c.id)) {
            tell(&rest, c.id, None);
        }
    });
    let tx = tx.clone();
    std::thread::spawn(move || {
        let mut last = Instant::now();
        let s = storage::scan(&home(), &mut |n| {
            if last.elapsed() > Duration::from_millis(120) {
                last = Instant::now();
                let _ = tx.send(Msg::Progress(n));
            }
        });
        for id in FROM_WALK {
            tell(&tx, id, Some(&s));
        }
        let _ = tx.send(Msg::Scanned(Box::new(s)));
    });
}

fn free_now() -> (u64, u64) {
    storage::usage(&home()).unwrap_or((0, 0))
}

/// Clean the ticked ones (on a thread): yours first, then the password ones together.
fn clean(tx: &Sender<Msg>, st: &St) {
    let ids: Vec<(&'static str, &'static str, bool)> = st.cleaners.iter().zip(&st.ticked).filter(|(c, t)| **t && c.size.unwrap_or(0) > 0).map(|(c, _)| (c.id, c.title, c.root)).collect();
    let builds: Vec<PathBuf> = st.builds.iter().filter(|b| b.1).flat_map(|b| b.0.paths.clone()).collect();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let before = free_now().1;
        let mut errs = vec![];
        for (id, title, root) in &ids {
            if *root {
                continue;
            }
            let _ = tx.send(Msg::Cleaning(title.to_string()));
            if *id == "orphans" {
                let (names, _) = storage::orphans();
                if !names.is_empty() {
                    if let Err(e) = dusk_pkg::submit(dusk_pkg::Job::new("remove", names, false)) {
                        errs.push(format!("Unused packages: {e}"));
                    }
                }
                continue;
            }
            let r = if *id == "rust" { storage::remove_all(&builds) } else { storage::clean_user(id) };
            if let Err(e) = r {
                errs.push(format!("{title}: {e}"));
            }
        }
        let root: Vec<&str> = ids.iter().filter(|x| x.2).map(|x| x.0).collect();
        if !root.is_empty() {
            let _ = tx.send(Msg::Cleaning("Waiting for your password".into()));
            match storage::clean_root(&root) {
                Ok(true) => {}
                Ok(false) => errs.push("Skipped what needs your password".into()),
                Err(e) => errs.push(e),
            }
        }
        let _ = tx.send(Msg::Cleaned(free_now().1.saturating_sub(before), errs));
    });
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let rect = place(&xc, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk storage")?;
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
    let cleaners = storage::cleaners();
    let ticked = cleaners.iter().map(|c| c.default_on).collect();
    let start = match args.cmd.as_deref() {
        Some("space") => Tab::Space,
        Some("big") => Tab::Big,
        _ => Tab::Clean,
    };
    let mut st = St { tab: start, scan: None, files_seen: 0, cleaners, ticked, builds: vec![], rust_open: false, cwd: vec![], sel: [0; 3], top: [0; 3], hover: None, on_btn: false, hot_btn: false, armed: None, busy: Some("Looking".into()), note: None, free: free_now() };
    look(&tx);

    let draw = |st: &St| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &k, st)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    draw(&st)?;
    let mut yielded = false;
    let mut open_after: Option<(&str, PathBuf)> = None;
    loop {
        // the password prompt needs the keyboard and pointer: let go while it's up
        let asking = dusk_core::sys::prompt_waiting();
        if asking && !yielded {
            let _ = xc.ungrab();
            yielded = true;
        } else if !asking && yielded && xc.try_grab(win).unwrap_or(false) {
            yielded = false;
        }
        let msg = match rx.recv_timeout(Duration::from_millis(if asking || yielded || st.busy.is_some() { 25 } else { 2000 })) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                if st.note.as_ref().is_some_and(|n| n.2.elapsed() > Duration::from_secs(6)) {
                    st.note = None;
                    draw(&st)?;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let msg = match msg {
            Msg::X(e) => match k.event(&xc, &keymap, e) {
                Some(e) => Msg::X(e),
                None => continue,
            },
            m => m,
        };
        match msg {
            Msg::Progress(n) => st.files_seen = n,
            Msg::Scanned(s) => {
                st.files_seen = s.files;
                // test builds ticked (when Rust is), release builds not
                let on = rust_i(&st).is_some_and(|i| st.ticked[i]);
                st.builds = storage::rust_builds(&s).into_iter().map(|b| { let t = on && !b.release; (b, t) }).collect();
                let open = st.rust_open;
                fold(&mut st, open);
                st.scan = Some(*s);
                st.busy = None;
                st.free = free_now();
                // the folder shown may be gone after a clean
                while !st.cwd.is_empty() && st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)).is_none() {
                    st.cwd.pop();
                }
            }
            Msg::Measured(id, size, sub) => {
                if let Some(c) = st.cleaners.iter_mut().find(|c| c.id == id) {
                    c.size = Some(size);
                    if !sub.is_empty() {
                        c.sub = sub;
                    }
                }
            }
            Msg::Cleaning(what) => st.busy = Some(what),
            Msg::Cleaned(freed, errs) => {
                st.busy = Some("Looking".into());
                st.note = Some(match errs.first() {
                    None => (if freed > 0 { format!("Freed {}", human(freed)) } else { "Clean".to_string() }, false, Instant::now()),
                    Some(e) => (if freed > 0 { format!("Freed {} · {e}", human(freed)) } else { e.clone() }, true, Instant::now()),
                });
                for c in &mut st.cleaners {
                    c.size = None;
                }
                look(&tx);
            }
            Msg::Deleted(path, r) => {
                st.busy = None;
                match r {
                    Ok(()) => {
                        let mut gone = 0;
                        if let Some(s) = st.scan.as_mut() {
                            if let Ok(rel) = path.strip_prefix(&s.root_path) {
                                gone = s.root.forget(rel);
                            }
                            s.big.retain(|b| !b.path.starts_with(&path));
                        }
                        st.free = free_now();
                        st.note = Some((format!("Deleted {} · {}", tilde_path(&path), human(gone)), false, Instant::now()));
                        let n = count(&st);
                        let i = st.i();
                        st.sel[i] = st.sel[i].min(n.saturating_sub(1));
                    }
                    Err(e) => st.note = Some((e, true, Instant::now())),
                }
            }
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let (c, ctrl) = keymap.lookup(e.detail, e.state);
                let i = st.i();
                let n = count(&st);
                let last = n.saturating_sub(1);
                // anything but the same key again disarms
                let armed = st.armed.take();
                match (c, ctrl) {
                    (Key::Char('?'), _) => k.open_help(&xc, win, "Storage", [CLEAN_KEYS, SPACE_KEYS, BIG_KEYS][i])?,
                    // Esc keeps what was about to go
                    (Key::Escape, _) if armed.is_some() => {}
                    // Esc: up a folder on the Space tab, else close; q always closes
                    (Key::Escape, _) if st.tab == Tab::Space && !st.cwd.is_empty() => {
                        st.cwd.pop();
                        st.sel[i] = 0;
                        st.top[i] = 0;
                    }
                    (Key::Escape | Key::Char('q'), _) | (Key::Char('c' | '['), true) => break,
                    (Key::Tab, _) => {
                        st.tab = TABS[(i + 1) % 3].0;
                        st.on_btn = false;
                    }
                    (Key::Char(c @ '1'..='3'), false) => {
                        st.tab = TABS[c as usize - '1' as usize].0;
                        st.on_btn = false;
                    }
                    (Key::Char('r'), false) if st.busy.is_none() => {
                        st.busy = Some("Looking".into());
                        for c in &mut st.cleaners {
                            c.size = None;
                        }
                        look(&tx);
                    }
                    (Key::Down | Key::Char('j'), false) => {
                        if st.sel[i] < last {
                            st.sel[i] += 1;
                        } else if st.tab == Tab::Clean {
                            st.on_btn = true;
                        }
                    }
                    (Key::Up | Key::Char('k'), false) => {
                        if st.on_btn {
                            st.on_btn = false;
                        } else {
                            st.sel[i] = st.sel[i].saturating_sub(1);
                        }
                    }
                    (Key::Char('d'), true) | (Key::PageDown, _) => st.sel[i] = (st.sel[i] + visible(st.tab) / 2).min(last),
                    (Key::Char('u'), true) | (Key::PageUp, _) => st.sel[i] = st.sel[i].saturating_sub(visible(st.tab) / 2),
                    (Key::Char('g') | Key::Home, _) => {
                        st.sel[i] = 0;
                        st.on_btn = false;
                    }
                    (Key::Char('G') | Key::End, _) => {
                        st.sel[i] = last;
                        st.on_btn = st.tab == Tab::Clean;
                    }
                    // ---- Clean: Space / ⏎ tick a row; c, or ⏎ on the button, cleans (twice)
                    (Key::Enter | Key::Char(' '), _) if st.tab == Tab::Clean && st.on_btn => press_clean(&mut st, armed, &tx),
                    (Key::Enter | Key::Char(' '), _) if st.tab == Tab::Clean => {
                        let r = st.sel[0];
                        tick(&mut st, r);
                    }
                    (Key::Char('l') | Key::Right, false) if st.tab == Tab::Clean && on_rust(&st) => fold(&mut st, true),
                    (Key::Char('h') | Key::Left, false) if st.tab == Tab::Clean && on_rust(&st) => fold(&mut st, false),
                    (Key::Char('c'), false) if st.tab == Tab::Clean => {
                        st.on_btn = true;
                        press_clean(&mut st, armed, &tx);
                    }
                    // ---- Space
                    (Key::Enter | Key::Char('l') | Key::Right, _) if st.tab == Tab::Space => match entries(&st).get(st.sel[1]) {
                        Some(Entry::Dir(name, _)) => {
                            st.cwd.push(name.clone());
                            st.sel[1] = 0;
                            st.top[1] = 0;
                        }
                        Some(Entry::File(name, _)) => {
                            open_after = Some(("open", home().join(st.cwd.join("/")).join(name)));
                            break;
                        }
                        _ => {}
                    },
                    (Key::Char('h') | Key::Backspace | Key::Left, _) if st.tab == Tab::Space => {
                        if let Some(name) = st.cwd.pop() {
                            st.sel[1] = entries(&st).iter().position(|e| matches!(e, Entry::Dir(n, _) if *n == name)).unwrap_or(0);
                        }
                    }
                    (Key::Char('o'), false) if st.tab != Tab::Clean => {
                        if let Some(p) = selected_path(&st) {
                            open_after = Some(("show", p));
                            break;
                        }
                    }
                    (Key::Enter, _) if st.tab == Tab::Big => {
                        if let Some(p) = selected_path(&st) {
                            open_after = Some(("open", p));
                            break;
                        }
                    }
                    (Key::Char('x') | Key::Delete, false) if st.tab != Tab::Clean && st.busy.is_none() => press_delete(&mut st, armed, &tx),
                    _ => {}
                }
                if st.tab != Tab::Clean {
                    st.on_btn = false;
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes
                }
                let i = st.i();
                let armed = st.armed.take();
                match e.detail {
                    4 => st.top[i] = st.top[i].saturating_sub(2),
                    5 => st.top[i] = (st.top[i] + 2).min(count(&st).saturating_sub(visible(st.tab))),
                    1 | 3 => {
                        if let Some(t) = tab_at(x, y) {
                            st.tab = t;
                            st.on_btn = false;
                        } else if st.tab == Tab::Clean && in_btn(x, y) {
                            st.on_btn = true;
                            press_clean(&mut st, armed, &tx);
                        } else if let Some(r) = row_at(&st, y) {
                            st.sel[i] = r;
                            st.on_btn = false;
                            match (st.tab, e.detail) {
                                // the arrow at the right of Rust build files folds
                                (Tab::Clean, _) if x >= W - EDGE - 24.0 && clean_rows(&st)[r] == CRow::Cleaner(rust_i(&st).unwrap_or(usize::MAX)) => {
                                    let open = !st.rust_open;
                                    fold(&mut st, open);
                                }
                                (Tab::Clean, _) => tick(&mut st, r),
                                (Tab::Space, 1) => {
                                    if let Some(Entry::Dir(name, _)) = entries(&st).get(r) {
                                        st.cwd.push(name.clone());
                                        st.sel[1] = 0;
                                        st.top[1] = 0;
                                    }
                                }
                                // right-click: show it in the file manager
                                (_, 3) => {
                                    if let Some(p) = selected_path(&st) {
                                        open_after = Some(("show", p));
                                        break;
                                    }
                                }
                                (Tab::Big, _) => {
                                    if let Some(p) = selected_path(&st) {
                                        open_after = Some(("open", p));
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        } else if st.tab == Tab::Space && (PATH_Y - 14.0..list_y(Tab::Space)).contains(&y) && !st.cwd.is_empty() {
                            // the path line: up one
                            st.cwd.pop();
                            st.sel[1] = 0;
                            st.top[1] = 0;
                        }
                    }
                    _ => {}
                }
                draw(&st)?;
                continue;
            }
            Msg::X(Event::MotionNotify(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                let (h, b) = (row_at(&st, y), st.tab == Tab::Clean && in_btn(x, y));
                if (h, b) == (st.hover, st.hot_btn) {
                    continue;
                }
                st.hover = h;
                st.hot_btn = b;
                draw(&st)?;
                continue;
            }
            _ => continue,
        }
        follow(&mut st);
        draw(&st)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if let Some((how, path)) = open_after {
        // a file: open it; "show": the folder it's in (a folder: itself)
        let target = if how == "show" && !path.is_dir() { path.parent().map(Path::to_path_buf).unwrap_or(path) } else { path };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    Ok(())
}

/// Tick row `r` of the Clean list. Rust build files ticks its projects' test builds (or
/// none); a build ticks itself, and Rust build files is ticked while any build is.
fn tick(st: &mut St, r: usize) {
    let Some(i) = rust_i(st) else { return };
    match clean_rows(st).get(r) {
        Some(&CRow::Build(b)) => {
            st.builds[b].1 = !st.builds[b].1;
            st.ticked[i] = st.builds.iter().any(|b| b.1);
        }
        Some(&CRow::Cleaner(c)) if st.cleaners[c].size != Some(0) => {
            st.ticked[c] = !st.ticked[c];
            if c == i && !st.builds.is_empty() {
                let on = st.ticked[i];
                for b in &mut st.builds {
                    b.1 = on && !b.0.release;
                }
                st.ticked[i] = st.builds.iter().any(|b| b.1);
            }
        }
        _ => {}
    }
}

fn press_clean(st: &mut St, armed: Option<(Tab, usize)>, tx: &Sender<Msg>) {
    if st.busy.is_some() {
        return;
    }
    if ticked_size(st) == 0 {
        st.note = Some(("Tick something with something in it first (Space)".into(), true, Instant::now()));
        return;
    }
    if armed == Some((Tab::Clean, usize::MAX)) {
        st.busy = Some("Cleaning".into());
        clean(tx, st);
    } else {
        st.armed = Some((Tab::Clean, usize::MAX));
    }
}

fn selected_path(st: &St) -> Option<PathBuf> {
    match st.tab {
        Tab::Space => match entries(st).get(st.sel[1])? {
            Entry::Dir(n, _) | Entry::File(n, _) => Some(home().join(st.cwd.join("/")).join(n)),
            Entry::Small(..) => Some(home().join(st.cwd.join("/"))),
        },
        Tab::Big => st.scan.as_ref()?.big.get(st.sel[2]).map(|b| b.path.clone()),
        Tab::Clean => None,
    }
}

fn press_delete(st: &mut St, armed: Option<(Tab, usize)>, tx: &Sender<Msg>) {
    let i = st.i();
    let Some(path) = selected_path(st) else { return };
    if st.tab == Tab::Space && matches!(entries(st).get(st.sel[1]), Some(Entry::Small(..))) {
        return;
    }
    if storage::protected(&path) {
        st.note = Some(("Dusk won't delete that: your settings or keys live there".into(), true, Instant::now()));
        return;
    }
    if armed != Some((st.tab, st.sel[i])) {
        st.armed = Some((st.tab, st.sel[i]));
        return;
    }
    st.busy = Some(format!("Deleting {}", tilde_path(&path)));
    let tx = tx.clone();
    std::thread::spawn(move || {
        let r = storage::delete(&path);
        let _ = tx.send(Msg::Deleted(path, r));
    });
}

fn follow(st: &mut St) {
    let i = st.i();
    let v = visible(st.tab);
    if st.sel[i] < st.top[i] {
        st.top[i] = st.sel[i];
    }
    if st.sel[i] >= st.top[i] + v {
        st.top[i] = st.sel[i] + 1 - v;
    }
}

fn tab_at(x: f64, y: f64) -> Option<Tab> {
    Kit::tab_at(PAD, TABS_Y, W - PAD * 2.0, 3, x, y).map(|i| TABS[i].0)
}

fn btn() -> (f64, f64, f64, f64) {
    (PAD, H - FOOT - 12.0 - BTN, W - PAD * 2.0, BTN)
}

fn in_btn(x: f64, y: f64) -> bool {
    let b = btn();
    x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3
}

fn row_at(st: &St, y: f64) -> Option<usize> {
    if y < list_y(st.tab) || y >= list_bottom(st.tab) {
        return None;
    }
    let r = st.top[st.i()] + ((y - list_y(st.tab)) / row_h(st.tab)) as usize;
    (r < count(st)).then_some(r)
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    let (total, free) = st.free;
    let sub = match &st.scan {
        Some(s) => format!("Your home folder: {}", human(s.root.size)),
        None => format!("Looking… {} files", st.files_seen),
    };
    k.head(cr, W, G_DISK, p.accent, "Storage", &sub, &format!("{} of {} free", human(free), human(total)));

    // ---- the disk: used, and (Clean) what the ticked ones would free
    let bw = W - PAD * 2.0;
    let gain = if st.tab == Tab::Clean { ticked_size(st) } else { 0 };
    fill_rounded(cr, PAD, BAR_Y, bw, 12.0, 6.0, p.surface1);
    let mut left = 1.0;
    if total > 0 {
        let used = (total - free) as f64 / total as f64;
        left = 1.0 - used;
        fill_rounded(cr, PAD, BAR_Y, (bw * used).max(12.0), 12.0, 6.0, if left < 0.1 { p.peach } else { p.surface2 });
        let g = (gain as f64 / total as f64).min(used);
        if g > 0.0 {
            let gw = (bw * g).max(6.0);
            fill_rounded(cr, PAD + bw * used - gw, BAR_Y, gw, 12.0, 3.0, p.accent);
        }
    }
    if gain > 0 {
        k.s.draw(cr, &format!("Cleaning gives you {}: {} free", human(gain), human(free + gain)), PAD, 104.0, p.accent);
    } else if left < 0.1 {
        k.s.draw(cr, "Almost full", PAD, 104.0, p.peach);
    } else if st.tab == Tab::Clean {
        k.s.draw(cr, "Tick what may go: each says what it is", PAD, 104.0, k.quiet);
    }
    let tabs: Vec<(&str, String)> = TABS.iter().map(|(_, n)| (*n, String::new())).collect();
    k.tabs(cr, PAD, TABS_Y, bw, &tabs, st.i(), None);

    match st.tab {
        Tab::Clean => paint_clean(cr, k, st)?,
        Tab::Space => paint_space(cr, k, st)?,
        Tab::Big => paint_big(cr, k, st)?,
    }
    let v = visible(st.tab);
    k.scroll(cr, W, list_y(st.tab), v as f64 * row_h(st.tab), st.top[st.i()].min(count(st).saturating_sub(v)), v, count(st));

    // ---- the key line: what just happened, what's asked, or where you are
    let root = st.cleaners.iter().zip(&st.ticked).any(|(c, t)| *t && c.root && c.size.unwrap_or(0) > 0);
    if let Some((t, err, _)) = &st.note {
        k.foot(cr, W, H, t, if *err { p.red } else { p.green }, &[("?", "all keys")]);
        return Ok(());
    }
    if let Some((tab, _)) = st.armed {
        if tab == Tab::Clean {
            k.foot(cr, W, H, if root { "Press again (asks your password)" } else { "Press again to clean for good" }, p.red, &[("c", "clean"), ("Esc", "keep")]);
        } else {
            let what = selected_path(st).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            k.foot(cr, W, H, &format!("Press again: deletes {what} for good"), p.red, &[("x", "delete"), ("Esc", "keep")]);
        }
        return Ok(());
    }
    if let Some(b) = &st.busy {
        k.foot(cr, W, H, &format!("{b}…"), p.accent, &[("?", "all keys")]);
        return Ok(());
    }
    let es = if st.tab == Tab::Space { entries(st) } else { vec![] };
    match st.tab {
        Tab::Clean if st.on_btn => k.foot(cr, W, H, "It asks once more", p.subtext0, &[("⏎", "clean"), ("k", "the list"), ("?", "all keys")]),
        Tab::Clean => match clean_rows(st).get(st.sel[0]) {
            Some(&CRow::Build(b)) => k.foot(cr, W, H, &tilde_path(&st.builds[b].0.project), p.subtext0, &[("Space", "tick"), ("h", "fold"), ("c", "clean"), ("?", "all keys")]),
            Some(&CRow::Cleaner(c)) if Some(c) == rust_i(st) && !st.builds.is_empty() && !st.rust_open => {
                k.foot(cr, W, H, st.cleaners[c].title, p.subtext0, &[("Space", "tick"), ("l", "each project"), ("c", "clean"), ("?", "all keys")])
            }
            Some(&CRow::Cleaner(c)) => k.foot(cr, W, H, st.cleaners[c].title, p.subtext0, &[("Space", "tick"), ("c", "clean"), ("?", "all keys")]),
            None => k.foot(cr, W, H, "", p.subtext0, &[("?", "all keys")]),
        },
        Tab::Space => {
            let here = st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)).map_or(0, |d| d.size);
            match es.get(st.sel[1]) {
                Some(e) => {
                    let (name, c, keys): (String, Rgb, &[(&str, &str)]) = match e {
                        Entry::Dir(n, _) => (n.clone(), p.blue, &[("l", "open"), ("h", "up"), ("x", "delete"), ("?", "all keys")]),
                        Entry::File(n, _) => (n.clone(), p.subtext0, &[("⏎", "open"), ("x", "delete"), ("?", "all keys")]),
                        Entry::Small(n, _) => (format!("{n} smaller"), p.subtext0, &[("o", "show in Files"), ("?", "all keys")]),
                    };
                    k.foot(cr, W, H, &format!("{name} · {:.0} %", size_of(e) as f64 / here.max(1) as f64 * 100.0), c, keys);
                }
                None => k.foot(cr, W, H, "", p.accent, &[("h", "up"), ("?", "all keys")]),
            }
        }
        Tab::Big => {
            let name = selected_path(st).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            k.foot(cr, W, H, &name, p.subtext0, &[("⏎", "open"), ("x", "delete"), ("?", "all keys")]);
        }
    }
    Ok(())
}

/// A row's fill; red when the next x deletes it.
fn row_bg(cr: &cairo::Context, k: &Kit, y: f64, h: f64, s: RowState, armed: bool) -> Rgb {
    if armed {
        let c = k.p.red.mix(k.p.base, 0.8);
        fill_rounded(cr, INSET, y, W - INSET * 2.0, h, 8.0, c);
        return c;
    }
    k.row(cr, INSET, y, W - INSET * 2.0, h, s)
}

const COLOURS: fn(&Palette) -> [Rgb; 5] = |p| [p.sky, p.lavender, p.peach, p.yellow, p.pink];

fn paint_clean(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    let rows = clean_rows(st);
    for (n, r) in (st.top[0]..rows.len()).take(visible(Tab::Clean)).enumerate() {
        let y = list_y(Tab::Clean) + n as f64 * ROW;
        let s = RowState::of(r == st.sel[0] && !st.on_btn, st.hover == Some(r));
        row_bg(cr, k, y, ROW, s, false);
        let cy = y + ROW / 2.0;
        let i = match rows[r] {
            CRow::Cleaner(i) => i,
            CRow::Build(b) => {
                // one project's builds, a step in
                let (b, on) = (&st.builds[b].0, st.builds[b].1);
                k.tick(cr, EDGE + 28.0, y + 15.0, on);
                let size = human(b.size);
                let f = if on { &k.b } else { &k.f };
                let sw = f.measure(cr, &size).0;
                f.draw(cr, &size, W - EDGE - 22.0 - sw, cy, if on { p.text } else { p.subtext0 });
                let name = b.project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let what = if b.release { "Release build · you'd build it again to run it" } else { "Test builds · made again on the next build" };
                k.two(cr, 80.0, cy, W - EDGE - 22.0 - sw - 80.0 - 12.0, &name, what, s);
                continue;
            }
        };
        let c = &st.cleaners[i];
        let empty = c.size == Some(0);
        let on = st.ticked[i] && !empty;
        k.tick(cr, EDGE, y + 15.0, on);
        // Rust build files: an arrow to show each project's builds
        let folds = c.id == "rust" && !st.builds.is_empty();
        if folds {
            k.i.draw_centered(cr, if st.rust_open { G_OPEN } else { G_SHUT }, W - EDGE - 8.0, cy, k.quiet_on(s));
        }
        let right = W - EDGE - if folds { 22.0 } else { 0.0 };
        let size = match c.size {
            None => "…".to_string(),
            Some(0) => "nothing".to_string(),
            Some(s) => human(s),
        };
        let f = if on { &k.b } else if empty { &k.s } else { &k.f };
        let sw = f.measure(cr, &size).0;
        f.draw(cr, &size, right - sw, cy, if on { p.text } else if empty { k.quiet_on(s) } else { p.subtext0 });
        k.two(cr, 52.0, cy, right - sw - 52.0 - 12.0, c.title, &c.sub, s);
    }
    // the button
    let n = ticked_size(st);
    let armed = st.armed == Some((Tab::Clean, usize::MAX));
    let (label, kind) = if let Some(what) = &st.busy {
        (format!("{what}…"), BtnKind::Off)
    } else if n == 0 {
        ("Nothing ticked".to_string(), BtnKind::Off)
    } else if armed {
        (format!("Clean {} for good?", human(n)), BtnKind::Danger)
    } else {
        (format!("Clean {}", human(n)), BtnKind::Main)
    };
    k.btn(cr, btn(), &label, kind, st.hot_btn, st.on_btn);
    Ok(())
}

fn looking(cr: &cairo::Context, k: &Kit, st: &St) {
    k.empty(cr, W, (list_y(Tab::Space) + H - FOOT) / 2.0, G_DISK, "Looking at your files…", &format!("{} so far", st.files_seen));
}

fn paint_space(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    // where we are
    let Some(d) = st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)) else {
        looking(cr, k, st);
        return Ok(());
    };
    let mut x0 = EDGE;
    if !st.cwd.is_empty() {
        k.i.draw_centered(cr, G_UP, EDGE + 5.0, PATH_Y, k.quiet);
        x0 += 18.0;
    }
    let size = human(d.size);
    let sw = k.b.measure(cr, &size).0;
    k.b.draw(cr, &size, W - EDGE - sw, PATH_Y, p.text);
    k.b.draw_clipped(cr, &tilde(&st.cwd), x0, PATH_Y, W - EDGE - sw - x0 - 12.0, p.text);
    let es = entries(st);
    if es.is_empty() {
        k.empty(cr, W, (list_y(Tab::Space) + H - FOOT) / 2.0, G_FOLDER, "Nothing in here", "Press h to go back up");
    }
    let armed = st.armed.filter(|a| a.0 == Tab::Space).map(|a| a.1);
    for (n, r) in (st.top[1]..es.len()).take(visible(Tab::Space)).enumerate() {
        let y = list_y(Tab::Space) + n as f64 * ROW1;
        let cy = y + ROW1 / 2.0;
        let s = RowState::of(r == st.sel[1], st.hover == Some(r));
        row_bg(cr, k, y, ROW1, s, armed == Some(r));
        let (g, c, name) = match &es[r] {
            Entry::Dir(nm, _) => (G_FOLDER, p.blue, nm.clone()),
            Entry::File(nm, _) => (G_FILE, k.quiet, nm.clone()),
            Entry::Small(n, _) => (G_FILES, k.quiet, format!("{n} smaller")),
        };
        k.i.draw_centered(cr, g, EDGE + 8.0, cy, c);
        let size = size_of(&es[r]);
        let t = human(size);
        let tw = k.f.measure(cr, &t).0;
        k.f.draw(cr, &t, W - EDGE - tw, cy, p.text);
        // every bar grows from the same line
        let bx = W - EDGE - 80.0 - 120.0;
        let share = if d.size > 0 { size as f64 / d.size as f64 } else { 0.0 };
        fill_rounded(cr, bx, cy - 3.0, 120.0, 6.0, 3.0, if s.lit() { p.surface2 } else { p.surface1 });
        if share > 0.0 {
            fill_rounded(cr, bx, cy - 3.0, (120.0 * share).max(6.0), 6.0, 3.0, c);
        }
        k.one(cr, 48.0, cy, bx - 48.0 - 16.0, &name, s);
    }
    Ok(())
}

fn paint_big(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    let Some(sc) = &st.scan else {
        looking(cr, k, st);
        return Ok(());
    };
    if sc.big.is_empty() {
        k.empty(cr, W, (list_y(Tab::Big) + H - FOOT) / 2.0, ui::G_CHECK, "No big files", "Nothing of 50 MB or more in your home folder");
        return Ok(());
    }
    k.caption_right(cr, W, PATH_Y, "50 MB or more", &sc.big.len().to_string());
    let armed = st.armed.filter(|a| a.0 == Tab::Big).map(|a| a.1);
    for (n, r) in (st.top[2]..sc.big.len()).take(visible(Tab::Big)).enumerate() {
        let b = &sc.big[r];
        let y = list_y(Tab::Big) + n as f64 * ROW;
        let cy = y + ROW / 2.0;
        let s = RowState::of(r == st.sel[2], st.hover == Some(r));
        let bg = row_bg(cr, k, y, ROW, s, armed == Some(r));
        k.circle(cr, (EDGE + 16.0, cy, 16.0), G_FILE, COLOURS(p)[r % 5], bg);
        let size = human(b.size);
        let sw = k.b.measure(cr, &size).0;
        k.b.draw(cr, &size, W - EDGE - sw, cy, p.text);
        let name = b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = b.path.parent().map(tilde_path).unwrap_or_default();
        k.two(cr, 64.0, cy, W - EDGE - sw - 64.0 - 14.0, &name, &format!("{folder} · {}", ago(b.modified)), s);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_read_like_home() {
        assert_eq!(tilde(&[]), "~");
        assert_eq!(tilde(&["Dev".into(), "rust".into()]), "~/Dev/rust");
        assert_eq!(tilde_path(&home().join("Downloads/x.iso")), "~/Downloads/x.iso");
        assert_eq!(ago(0), format!("{} years ago", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 86400 / 365));
    }

    #[test]
    fn rust_builds_fold_and_tick() {
        let cleaners = storage::cleaners();
        let ticked = cleaners.iter().map(|c| c.default_on).collect();
        let b = |release, size| (RustBuild { project: home().join("p"), release, paths: vec![], size }, !release);
        let mut st = St { tab: Tab::Clean, scan: None, files_seen: 0, cleaners, ticked, builds: vec![b(false, 10), b(true, 5)], rust_open: false, cwd: vec![], sel: [0; 3], top: [0; 3], hover: None, on_btn: false, hot_btn: false, armed: None, busy: None, note: None, free: (0, 0) };
        st.cleaners[0].size = Some(15);
        assert_eq!(ticked_size(&st), 10, "test builds only, to start with");
        fold(&mut st, true);
        assert_eq!(clean_rows(&st)[1..3], [CRow::Build(0), CRow::Build(1)]);
        tick(&mut st, 2); // the release build
        assert!(st.builds[1].1 && st.ticked[0]);
        tick(&mut st, 1);
        tick(&mut st, 2);
        assert!(!st.ticked[0], "no build ticked: Rust isn't");
        tick(&mut st, 0);
        assert_eq!((st.builds[0].1, st.builds[1].1), (true, false), "the row ticks test builds");
        st.sel[0] = 2;
        fold(&mut st, false);
        assert_eq!((st.sel[0], clean_rows(&st).len()), (0, st.cleaners.len()), "back on Rust");
    }

    #[test]
    fn rows_fit() {
        for t in [Tab::Clean, Tab::Space, Tab::Big] {
            assert!(visible(t) >= 9, "at least 9 rows on {}", t as usize);
        }
        // all ten cleaners fit without scrolling
        assert!(visible(Tab::Clean) >= storage::cleaners().len());
    }
}
