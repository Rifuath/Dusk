//! Storage (the bar's disk icon, mod+Shift+d): what can go, what takes the space, the
//! biggest files; clean the first, delete from the other two.
//!
//!   1 2 3 / Tab   Clean · Space · Big files
//!   j k  g G      move          Ctrl+D / Ctrl+U   page
//!   Clean:        Space tick · c or ⏎ clean (twice: it asks first) · j past the end: the button
//!   Space:        l ⏎ open the folder · h ⌫ up · o show in Files · x delete (twice)
//!   Big files:    ⏎ open · o show in Files · x delete (twice)
//!   r look again  q Esc close

use crate::{place, Args};
use dusk_core::storage::{self, human, Cleaner, Scan};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 520.0;
const H: f64 = 640.0;
const PAD: f64 = 16.0;
const HEAD: f64 = 44.0;
const BAR_Y: f64 = 70.0;
const TABS_Y: f64 = 90.0;
const LIST_Y: f64 = 150.0;
const FOOT: f64 = 30.0;
const BTN_H: f64 = 34.0;

const G_DISK: &str = "\u{f02ca}";
const G_FOLDER: &str = "\u{f024b}";
const G_FILE: &str = "\u{f0214}";
const G_FILES: &str = "\u{f0222}";
const G_CHECK: &str = "\u{f012c}";
const G_UP: &str = "\u{f0141}";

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
    match t {
        Tab::Clean => 40.0,
        Tab::Space => 34.0,
        Tab::Big => 42.0,
    }
}

fn list_bottom(t: Tab) -> f64 {
    match t {
        Tab::Clean => H - PAD - FOOT - BTN_H - 10.0,
        _ => H - PAD - FOOT,
    }
}

fn visible(t: Tab) -> usize {
    ((list_bottom(t) - LIST_Y) / row_h(t)).floor() as usize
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

fn count(st: &St) -> usize {
    match st.tab {
        Tab::Clean => st.cleaners.len(),
        Tab::Space => entries(st).len(),
        Tab::Big => st.scan.as_ref().map(|s| s.big.len()).unwrap_or(0),
    }
}

/// Bytes the ticked ones would free (measured so far).
fn ticked_size(st: &St) -> u64 {
    st.cleaners.iter().zip(&st.ticked).filter(|(_, t)| **t).filter_map(|(c, _)| c.size).sum()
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

/// Look at everything (on a thread): the walk of home, then each cleaner.
fn look(tx: &Sender<Msg>) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let mut last = Instant::now();
        let s = storage::scan(&home(), &mut |n| {
            if last.elapsed() > Duration::from_millis(120) {
                last = Instant::now();
                let _ = tx.send(Msg::Progress(n));
            }
        });
        let _ = tx.send(Msg::Scanned(Box::new(s.clone())));
        for c in storage::cleaners() {
            if let Some((size, sub)) = storage::measure(c.id, Some(&s)) {
                if tx.send(Msg::Measured(c.id, size, sub)).is_err() {
                    return;
                }
            }
        }
    });
}

fn free_now() -> (u64, u64) {
    storage::usage(&home()).unwrap_or((0, 0))
}

/// Clean the ticked ones (on a thread): yours first, then the password ones together.
fn clean(tx: &Sender<Msg>, st: &St) {
    let ids: Vec<(&'static str, &'static str, bool)> = st.cleaners.iter().zip(&st.ticked).filter(|(c, t)| **t && c.size.unwrap_or(0) > 0).map(|(c, _)| (c.id, c.title, c.root)).collect();
    let scan = st.scan.clone();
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
            if let Err(e) = storage::clean_user(id, scan.as_ref()) {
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
    let p = cfg.palette();
    let ui = Ui { font: Font::new(&cfg.font), bold: Font::new(&cfg.font).bold(), small: Font::new(&cfg.font).sized(0.88), icon: Font::new(&cfg.font).sized(1.4), row_icon: Font::new(&cfg.font).sized(1.15) };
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
    let mut st = St { tab: start, scan: None, files_seen: 0, cleaners, ticked, cwd: vec![], sel: [0; 3], top: [0; 3], hover: None, on_btn: false, hot_btn: false, armed: None, busy: Some("Looking".into()), note: None, free: free_now() };
    look(&tx);

    let draw = |st: &St| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &ui, &p, st)?;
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
        let msg = match rx.recv_timeout(Duration::from_millis(if asking || st.busy.is_some() { 200 } else { 2000 })) {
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
        match msg {
            Msg::Progress(n) => st.files_seen = n,
            Msg::Scanned(s) => {
                st.files_seen = s.files;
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
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                let i = st.i();
                let n = count(&st);
                let last = n.saturating_sub(1);
                // anything but the same key again disarms
                let armed = st.armed.take();
                match (k, ctrl) {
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
                        } else if st.tab == Tab::Space && (TABS_Y + 32.0..LIST_Y).contains(&y) && !st.cwd.is_empty() {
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

fn tick(st: &mut St, r: usize) {
    if st.cleaners.get(r).is_some_and(|c| c.size != Some(0)) {
        st.ticked[r] = !st.ticked[r];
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

fn tab_rects() -> Vec<(Tab, f64, f64)> {
    let w = (W - PAD * 2.0 - 8.0) / 3.0;
    TABS.iter().enumerate().map(|(i, (t, _))| (*t, PAD + i as f64 * (w + 4.0), w)).collect()
}

fn tab_at(x: f64, y: f64) -> Option<Tab> {
    if !(TABS_Y..TABS_Y + 30.0).contains(&y) {
        return None;
    }
    tab_rects().into_iter().find(|(_, tx, w)| x >= *tx && x < tx + w).map(|(t, ..)| t)
}

fn btn() -> (f64, f64, f64, f64) {
    (PAD, H - PAD - FOOT - BTN_H, W - PAD * 2.0, BTN_H)
}

fn in_btn(x: f64, y: f64) -> bool {
    let b = btn();
    x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3
}

fn row_at(st: &St, y: f64) -> Option<usize> {
    if y < LIST_Y || y >= list_bottom(st.tab) {
        return None;
    }
    let r = st.top[st.i()] + ((y - LIST_Y) / row_h(st.tab)) as usize;
    (r < count(st)).then_some(r)
}

struct Ui {
    font: Font,
    bold: Font,
    small: Font,
    icon: Font,
    row_icon: Font,
}

fn paint(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St) -> Res<()> {
    x::panel_bg(cr, W, H, p.base, p.surface1);
    x::set(cr, p.lavender.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
    cr.stroke()?;

    // ---- header
    let (ax, ay) = (PAD + 20.0, PAD + HEAD / 2.0);
    x::set(cr, p.accent);
    cr.arc(ax, ay, 20.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.icon.draw_centered(cr, G_DISK, ax, ay, p.crust);
    ui.bold.draw(cr, "Storage", ax + 32.0, ay - 9.0, p.text);
    let (total, free) = st.free;
    let sub = match &st.scan {
        Some(s) => format!("{} free of {} · your home folder {}", human(free), human(total), human(s.root.size)),
        None => format!("{} free of {} · looking… {} files", human(free), human(total), st.files_seen),
    };
    ui.small.draw_clipped(cr, &sub, ax + 32.0, ay + 10.0, W - ax - 32.0 - 90.0, p.overlay1);
    let (kw, _) = ui.small.measure(cr, "Esc");
    let (cw, _) = ui.small.measure(cr, "close");
    let kx = W - PAD - cw - 6.0 - kw - 10.0;
    fill_rounded(cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
    ui.small.draw(cr, "Esc", kx + 5.0, ay, p.subtext1);
    ui.small.draw(cr, "close", kx + kw + 16.0, ay, p.overlay1);

    // ---- the disk: used, and (Clean) what the ticked ones would free
    let bw = W - PAD * 2.0;
    fill_rounded(cr, PAD, BAR_Y, bw, 8.0, 4.0, p.mantle);
    if total > 0 {
        let used = (total - free) as f64 / total as f64;
        fill_rounded(cr, PAD, BAR_Y, (bw * used).max(8.0), 8.0, 4.0, if used > 0.9 { p.peach } else { p.surface2 });
        if st.tab == Tab::Clean {
            let gain = (ticked_size(st) as f64 / total as f64).min(used);
            if gain > 0.0 {
                fill_rounded(cr, PAD + bw * (used - gain), BAR_Y, (bw * gain).max(4.0), 8.0, 4.0, p.accent);
            }
        }
    }

    // ---- tabs
    for (n, (t, tx, w)) in tab_rects().into_iter().enumerate() {
        let on = t == st.tab;
        fill_rounded(cr, tx, TABS_Y, w, 30.0, 9.0, if on { p.accent.mix(p.base, 0.8) } else { p.mantle });
        let label = TABS[n].1;
        let f = if on { &ui.bold } else { &ui.font };
        let (lw, _) = f.measure(cr, label);
        f.draw(cr, label, tx + (w - lw) / 2.0, TABS_Y + 15.0, if on { p.accent } else { p.subtext0 });
        ui.small.draw(cr, &(n + 1).to_string(), tx + w - 14.0, TABS_Y + 15.0, p.overlay0);
    }

    match st.tab {
        Tab::Clean => paint_clean(cr, ui, p, st)?,
        Tab::Space => paint_space(cr, ui, p, st)?,
        Tab::Big => paint_big(cr, ui, p, st)?,
    }

    // scrollbar
    let (n, v) = (count(st), visible(st.tab));
    if n > v {
        let room = list_bottom(st.tab) - LIST_Y;
        let bh = (room * v as f64 / n as f64).max(20.0);
        let by = LIST_Y + (room - bh) * (st.top[st.i()] as f64 / (n - v) as f64).min(1.0);
        fill_rounded(cr, W - 7.0, by, 3.0, bh, 1.5, p.surface2);
    }

    // ---- footer: a note, or the keys for now
    let (line, c) = if let Some((t, err, _)) = &st.note {
        (t.clone(), if *err { p.red } else { p.green })
    } else if let Some((tab, _)) = st.armed.filter(|a| a.0 != Tab::Clean) {
        let what = selected_path(st).map(|p| tilde_path(&p)).unwrap_or_default();
        let _ = tab;
        (format!("Press x again to delete {what} for good"), p.red)
    } else if let Some(b) = &st.busy {
        (format!("{b}…"), p.yellow)
    } else {
        let keys = match (st.tab, st.on_btn) {
            (Tab::Clean, true) => "⏎ clean (it asks first) · k back to the list · Tab · q",
            (Tab::Clean, false) => "j k move · Space tick · c clean · Tab: Space, Big files · q",
            (Tab::Space, _) => "l open · h up · o show in Files · x delete · Tab · q close",
            (Tab::Big, _) => "⏎ open · o show in Files · x delete · Tab · q",
        };
        (keys.to_string(), p.overlay0)
    };
    let (lw, _) = ui.small.measure(cr, &line);
    ui.small.draw_clipped(cr, &line, ((W - lw) / 2.0).max(PAD), H - PAD - FOOT / 2.0 + 4.0, W - PAD * 2.0, c);
    Ok(())
}

fn row_bg(cr: &cairo::Context, p: &Palette, y: f64, h: f64, sel: bool, hot: bool, armed: bool) {
    if armed {
        fill_rounded(cr, PAD - 4.0, y + 1.0, W - PAD * 2.0 + 8.0, h - 2.0, 10.0, p.red.mix(p.base, 0.8));
    } else if sel || hot {
        fill_rounded(cr, PAD - 4.0, y + 1.0, W - PAD * 2.0 + 8.0, h - 2.0, 10.0, if sel { p.surface0 } else { p.surface0.mix(p.base, 0.5) });
    }
}

/// A size bar: `share` of the parent, in `c`.
fn share_bar(cr: &cairo::Context, p: &Palette, x: f64, cy: f64, share: f64, c: Rgb) {
    fill_rounded(cr, x, cy - 2.5, 64.0, 5.0, 2.5, p.mantle);
    if share > 0.0 {
        fill_rounded(cr, x, cy - 2.5, (64.0 * share).max(5.0), 5.0, 2.5, c);
    }
}

const COLOURS: fn(&Palette) -> [Rgb; 5] = |p| [p.sky, p.lavender, p.peach, p.yellow, p.pink];

fn paint_clean(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St) -> Res<()> {
    ui.small.draw(cr, "Ticked: things that come back by themselves · the rest is your call", PAD, TABS_Y + 30.0 + 14.0, p.overlay1);
    let h = row_h(Tab::Clean);
    let cols = COLOURS(p);
    for (n, r) in (st.top[0]..st.cleaners.len()).take(visible(Tab::Clean)).enumerate() {
        let c = &st.cleaners[r];
        let y = LIST_Y + n as f64 * h;
        let sel = r == st.sel[0] && !st.on_btn;
        let empty = c.size == Some(0);
        row_bg(cr, p, y, h, sel, st.hover == Some(r), false);
        let cy = y + h / 2.0;
        // the tick
        let on = st.ticked[r] && !empty;
        let bx = PAD + 2.0;
        fill_rounded(cr, bx, cy - 9.0, 18.0, 18.0, 5.0, if on { p.accent } else { p.mantle });
        if !on {
            x::set(cr, if empty { p.surface1 } else { p.surface2 });
            cr.set_line_width(1.0);
            x::rounded(cr, bx + 0.5, cy - 8.5, 17.0, 17.0, 5.0);
            cr.stroke()?;
        } else {
            ui.small.draw_centered(cr, G_CHECK, bx + 9.0, cy, p.crust);
        }
        let tx = PAD + 32.0;
        let size = match c.size {
            None => "…".to_string(),
            Some(0) => "nothing".to_string(),
            Some(s) => human(s),
        };
        let (sw, _) = ui.bold.measure(cr, &size);
        let colour = if empty { p.overlay0 } else { cols[r % 5] };
        (if c.size.is_some_and(|s| s > 0) { &ui.bold } else { &ui.small }).draw(cr, &size, W - PAD - sw, cy, if empty || c.size.is_none() { p.overlay0 } else { colour.mix(p.text, 0.3) });
        let tf = if sel { &ui.bold } else { &ui.font };
        tf.draw_clipped(cr, c.title, tx, cy - 8.0, W - PAD - sw - tx - 12.0, if empty { p.subtext0.mix(p.overlay0, 0.5) } else if sel { p.text } else { p.subtext1 });
        ui.small.draw_clipped(cr, &c.sub, tx, cy + 9.0, W - PAD - tx - sw - 12.0, p.overlay1);
    }
    // the button
    let b = btn();
    let n = ticked_size(st);
    let armed = st.armed == Some((Tab::Clean, usize::MAX));
    let (label, bg, fg) = if let Some(what) = &st.busy {
        (format!("{what}…"), p.surface0, p.overlay1)
    } else if n == 0 {
        ("Nothing ticked".to_string(), p.surface0, p.overlay1)
    } else if armed {
        let pw = st.cleaners.iter().zip(&st.ticked).any(|(c, t)| *t && c.root && c.size.unwrap_or(0) > 0);
        (format!("Clean {} for good?{} Press again", human(n), if pw { " (asks for your password)" } else { "" }), p.red, p.crust)
    } else {
        (format!("Clean {}", human(n)), if st.hot_btn { p.accent.mix(p.text, 0.15) } else { p.accent }, p.crust)
    };
    fill_rounded(cr, b.0, b.1, b.2, b.3, 10.0, bg);
    if st.on_btn {
        x::set(cr, if armed { p.red } else { p.accent });
        cr.set_line_width(1.5);
        x::rounded(cr, b.0 - 3.0, b.1 - 3.0, b.2 + 6.0, b.3 + 6.0, 13.0);
        cr.stroke()?;
    }
    let (lw, _) = ui.bold.measure(cr, &label);
    ui.bold.draw_clipped(cr, &label, b.0 + ((b.2 - lw) / 2.0).max(10.0), b.1 + b.3 / 2.0, b.2 - 20.0, fg);
    Ok(())
}

fn paint_space(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St) -> Res<()> {
    // where we are
    let py = TABS_Y + 30.0 + 14.0;
    let here = st.scan.as_ref().and_then(|s| s.root.at(&st.cwd));
    if !st.cwd.is_empty() {
        ui.small.draw_centered(cr, G_UP, PAD + 5.0, py, p.overlay1);
    }
    ui.small.bold().draw_clipped(cr, &tilde(&st.cwd), PAD + if st.cwd.is_empty() { 0.0 } else { 14.0 }, py, W - PAD * 2.0 - 90.0, p.subtext1);
    if let Some(d) = here {
        let t = human(d.size);
        let (tw, _) = ui.small.measure(cr, &t);
        ui.small.draw(cr, &t, W - PAD - tw, py, p.overlay1);
    }
    let Some(d) = here else {
        empty_state(cr, ui, p, "Looking at your files…", &format!("{} so far", st.files_seen));
        return Ok(());
    };
    let es = entries(st);
    if es.is_empty() {
        empty_state(cr, ui, p, "Nothing in here", "Press h to go back up.");
    }
    let h = row_h(Tab::Space);
    let armed = st.armed.filter(|a| a.0 == Tab::Space).map(|a| a.1);
    for (n, r) in (st.top[1]..es.len()).take(visible(Tab::Space)).enumerate() {
        let y = LIST_Y + n as f64 * h;
        let cy = y + h / 2.0;
        let sel = r == st.sel[1];
        row_bg(cr, p, y, h, sel, st.hover == Some(r), armed == Some(r));
        let (g, c, name) = match &es[r] {
            Entry::Dir(nm, _) => (G_FOLDER, p.blue, nm.clone()),
            Entry::File(nm, _) => (G_FILE, p.overlay2, nm.clone()),
            Entry::Small(k, _) => (G_FILES, p.overlay1, format!("{k} small files")),
        };
        ui.row_icon.draw_centered(cr, g, PAD + 10.0, cy, c);
        let size = size_of(&es[r]);
        let s = human(size);
        let (sw, _) = ui.font.measure(cr, &s);
        ui.font.draw(cr, &s, W - PAD - sw, cy, if sel { p.text } else { p.subtext0 });
        let bx = W - PAD - 78.0 - 64.0;
        share_bar(cr, p, bx, cy, if d.size > 0 { size as f64 / d.size as f64 } else { 0.0 }, if matches!(es[r], Entry::Dir(..)) { p.blue.mix(p.base, 0.2) } else { p.overlay1 });
        let f = if sel { &ui.bold } else { &ui.font };
        f.draw_clipped(cr, &name, PAD + 28.0, cy, bx - PAD - 40.0, if matches!(es[r], Entry::Small(..)) { p.overlay1 } else if sel { p.text } else { p.subtext1 });
    }
    Ok(())
}

fn paint_big(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St) -> Res<()> {
    let py = TABS_Y + 30.0 + 14.0;
    ui.small.draw(cr, "Files of 50 MB or more in your home folder, biggest first", PAD, py, p.overlay1);
    let Some(s) = &st.scan else {
        empty_state(cr, ui, p, "Looking at your files…", &format!("{} so far", st.files_seen));
        return Ok(());
    };
    if s.big.is_empty() {
        empty_state(cr, ui, p, "No big files", "Nothing of 50 MB or more in your home folder.");
        return Ok(());
    }
    let h = row_h(Tab::Big);
    let armed = st.armed.filter(|a| a.0 == Tab::Big).map(|a| a.1);
    for (n, r) in (st.top[2]..s.big.len()).take(visible(Tab::Big)).enumerate() {
        let b = &s.big[r];
        let y = LIST_Y + n as f64 * h;
        let cy = y + h / 2.0;
        let sel = r == st.sel[2];
        row_bg(cr, p, y, h, sel, st.hover == Some(r), armed == Some(r));
        ui.row_icon.draw_centered(cr, G_FILE, PAD + 10.0, cy, COLOURS(p)[r % 5]);
        let size = human(b.size);
        let (sw, _) = ui.bold.measure(cr, &size);
        ui.bold.draw(cr, &size, W - PAD - sw, cy, if sel { p.text } else { p.subtext0 });
        let name = b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let room = W - PAD * 2.0 - 28.0 - sw - 14.0;
        (if sel { &ui.bold } else { &ui.font }).draw_clipped(cr, &name, PAD + 28.0, cy - 8.0, room, if sel { p.text } else { p.subtext1 });
        let folder = b.path.parent().map(tilde_path).unwrap_or_default();
        ui.small.draw_clipped(cr, &format!("{folder} · {}", ago(b.modified)), PAD + 28.0, cy + 9.0, room, p.overlay1);
    }
    Ok(())
}

fn empty_state(cr: &cairo::Context, ui: &Ui, p: &Palette, t: &str, s: &str) {
    let cy = (LIST_Y + H - FOOT) / 2.0;
    ui.font.sized(2.2).draw_centered(cr, G_DISK, W / 2.0, cy - 40.0, p.surface2);
    let (tw, _) = ui.bold.measure(cr, t);
    ui.bold.draw(cr, t, (W - tw) / 2.0, cy, p.subtext1);
    let (sw, _) = ui.small.measure(cr, s);
    ui.small.draw(cr, s, (W - sw) / 2.0, cy + 20.0, p.overlay1);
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
    fn rows_fit() {
        for t in [Tab::Clean, Tab::Space, Tab::Big] {
            assert!(visible(t) >= 9, "at least 9 rows on {}", t as usize);
        }
        // all ten cleaners fit without scrolling
        assert!(visible(Tab::Clean) >= storage::cleaners().len());
    }
}
