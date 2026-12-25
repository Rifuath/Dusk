//! Storage (the bar's disk icon, mod+Shift+d): what can go, what takes the space, the biggest
//! files; clean the first, throw away from the other two. The list is on the left, what's in the
//! lit row on the right.
//!
//!   1 2 3 / Tab   Clean · Space · Big files
//!   j k  g G      move          Ctrl+D / Ctrl+U   page
//!   Clean:        Space tick · a tick all that comes back by itself · c or ⏎ clean (twice: it asks first) · j past the end: the button
//!                 l / h to each project's builds or app's cache at the right, and back
//!   Space:        l ⏎ open the folder · h ⌫ up · o show in Files · x to the Trash
//!   Big files:    ⏎ open · o show in Files · x to the Trash · l h pick which copy goes
//!   u bring back what x took · E empty the Trash (twice)
//!   r look again  q Esc close  ? every key

use crate::{place, Args};
use dusk_core::storage::{self, human, BigFile, Cleaner, Dir, Part, Scan, IN_PARTS};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, Kit, RowState, BTN, EDGE, FOOT, INSET, ROW, ROW1, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::{trash, Config, Rgb};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const W: f64 = 780.0;
const H: f64 = 620.0;
/// The list at the left: its rows, and where their text ends.
const LIST_W: f64 = 372.0;
const LIST_R: f64 = INSET + LIST_W - 12.0;
/// The card at the right, its text, and the rows in it.
const SIDE: (f64, f64, f64, f64) = (392.0, 124.0, 380.0, H - FOOT - 12.0 - 124.0);
const SIDE_X: f64 = SIDE.0 + 12.0;
const SIDE_R: f64 = SIDE.0 + SIDE.2 - 12.0;
const PART_Y: f64 = 212.0;
const PARTS: usize = 9;
/// A file's copies in the card: where they start, how far apart, and how many show.
const COPY_Y: f64 = 194.0;
const COPY_ROW: f64 = ROW + 8.0;
const COPIES: usize = 5;
/// Room for the second caption on Big files, between the copies and the rest.
const GAP: f64 = 28.0;
const TABS_Y: f64 = 124.0;
const TABS_W: f64 = LIST_R - EDGE;
/// The folder you're in (or what a list is), above the rows.
const PATH_Y: f64 = 174.0;

const CLEAN_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("l/h", "each one in it, back"), ("g/G", "first, the button"), ("Tab", "next view"), ("1-3", "that view")]),
    ("Clean", &[("Space", "tick it"), ("a", "all that comes back"), ("c", "clean (twice)")]),
    ("Anywhere", ANY),
];
const SPACE_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("l", "into the folder"), ("h", "up a folder"), ("g/G", "first, last"), ("Tab", "next view"), ("1-3", "that view")]),
    ("File", &[("⏎", "open"), ("o", "show in Files"), ("x", "to the Trash")]),
    ("Anywhere", ANY),
];
const BIG_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("l/h", "pick a copy, back"), ("g/G", "first, last"), ("Tab", "next view"), ("1-3", "that view")]),
    ("File", &[("⏎", "open"), ("o", "show in Files"), ("x", "to the Trash")]),
    ("Anywhere", ANY),
];
const ANY: &[(&str, &str)] = &[("u", "undo the last x"), ("E", "empty the Trash (twice)"), ("r", "look again"), ("?", "this list"), ("Esc", "back, then close"), ("q", "close")];

const G_DISK: &str = "\u{f02ca}";
const G_FOLDER: &str = "\u{f024b}";
const G_FILE: &str = "\u{f0214}";
const G_FILES: &str = "\u{f0222}";
const G_UP: &str = "\u{f0141}";

#[derive(Clone, Copy, PartialEq, Default)]
enum Tab {
    #[default]
    Clean,
    Space,
    Big,
}

const TABS: [(Tab, &str); 3] = [(Tab::Clean, "Clean"), (Tab::Space, "Space"), (Tab::Big, "Big files")];

enum Msg {
    X(Event),
    Progress(u64),
    Scanned(Box<Scan>, Vec<Part>),
    /// The files that are there more than once.
    Copies(Vec<Vec<BigFile>>),
    Measured(&'static str, u64, String),
    /// Cleaning: now on this one.
    Cleaning(String),
    /// Cleaning done: freed bytes, what didn't work.
    Cleaned(u64, Vec<String>),
}

/// Asked once; the same key again does it.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Clean,
    Empty,
}

/// How much of a cleaner is ticked.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Tick {
    No,
    Some,
    All,
}

/// A row of the Space list.
#[derive(Clone)]
enum Entry {
    Dir(String, u64),
    File(String, u64),
    Small(u64, u64),
}

#[derive(Default)]
struct St {
    /// There as long as the popup is: what searches in the background stops without it.
    here: Arc<()>,
    tab: Tab,
    scan: Option<Scan>,
    files_seen: u64,
    cleaners: Vec<Cleaner>,
    /// Every project's builds and app's cache, with their own ticks.
    parts: Vec<Part>,
    /// The same file twice or more, once compared (when Big files is opened), and comparing now.
    copies: Option<Vec<Vec<BigFile>>>,
    comparing: bool,
    /// The keyboard is on the parts (or the copies) at the right, and on which.
    side: bool,
    psel: usize,
    ptop: usize,
    /// The folder shown on the Space tab, below home.
    cwd: Vec<String>,
    sel: [usize; 3],
    top: [usize; 3],
    hover: Option<usize>,
    phover: Option<usize>,
    /// The keyboard is on the Clean button.
    on_btn: bool,
    /// The button under the pointer: Clean, a file's Open, a file's Move to Trash.
    hot_btn: Option<usize>,
    armed: Option<Ask>,
    /// What x took, last one last: where it was, and where it is in the Trash.
    thrown: Vec<(PathBuf, PathBuf)>,
    /// Brought back: the row to light once it's in the list again.
    back: Option<PathBuf>,
    /// Looking or cleaning now: what.
    busy: Option<String>,
    note: Option<(String, bool, Instant)>,
    disk: storage::Space,
}

impl St {
    fn i(&self) -> usize {
        self.tab as usize
    }

    /// The cleaners with something in them (or not measured yet), as rows.
    fn rows(&self) -> Vec<usize> {
        (0..self.cleaners.len()).filter(|&i| self.cleaners[i].size != Some(0)).collect()
    }

    /// The lit cleaner.
    fn lit(&self) -> Option<usize> {
        self.rows().get(self.sel[0]).copied()
    }

    /// The parts of cleaner `c`.
    fn parts_of(&self, c: usize) -> Vec<usize> {
        (0..self.parts.len()).filter(|&i| self.parts[i].of == self.cleaners[c].id).collect()
    }

    /// The parts at the right: those of the lit cleaner.
    fn lit_parts(&self) -> Vec<usize> {
        self.lit().filter(|_| self.tab == Tab::Clean).map(|c| self.parts_of(c)).unwrap_or_default()
    }

    /// The copies at the right: those of the lit file.
    fn lit_copies(&self) -> &[BigFile] {
        self.copies.iter().flatten().nth(self.sel[2]).filter(|_| self.tab == Tab::Big).map_or(&[], |s| s)
    }

    /// Rows at the right that the keyboard can be on.
    fn side_len(&self) -> usize {
        self.lit_parts().len() + self.lit_copies().len()
    }

    /// Files that are there more than once: the first rows on Big files.
    fn twice(&self) -> usize {
        self.copies.as_ref().map_or(0, Vec::len)
    }

    /// Change those; the keyboard stays on the file it's on.
    fn recopy(&mut self, f: impl FnOnce(&mut Option<Vec<Vec<BigFile>>>)) {
        let was = self.twice();
        f(&mut self.copies);
        if self.sel[2] >= was {
            self.sel[2] = self.sel[2] - was + self.twice();
        }
        let all = self.twice() + self.scan.as_ref().map_or(0, |s| s.big.len());
        self.sel[2] = self.sel[2].min(all.saturating_sub(1));
    }

    /// How much of cleaner `c` is ticked, and the bytes that would free (measured so far).
    fn ticked(&self, c: usize) -> (Tick, u64) {
        let (parts, cl) = (self.parts_of(c), &self.cleaners[c]);
        if parts.is_empty() {
            return if cl.on { (Tick::All, cl.size.unwrap_or(0)) } else { (Tick::No, 0) };
        }
        let on: Vec<u64> = parts.iter().filter(|&&p| self.parts[p].on).map(|&p| self.parts[p].size).collect();
        (if on.is_empty() { Tick::No } else if on.len() < parts.len() { Tick::Some } else { Tick::All }, on.iter().sum())
    }

    /// Bytes the ticked ones would free (measured so far).
    fn gain(&self) -> u64 {
        (0..self.cleaners.len()).map(|c| self.ticked(c).1).sum()
    }

    /// Change the cleaners; the keyboard stays on the one it's on while others come and go.
    fn relit(&mut self, f: impl FnOnce(&mut St)) {
        let was = self.lit();
        f(self);
        let rows = self.rows();
        self.sel[0] = rows.iter().position(|r| Some(*r) == was).unwrap_or(self.sel[0].min(rows.len().saturating_sub(1)));
        let n = self.side_len();
        self.side &= n > 0;
        self.psel = self.psel.min(n.saturating_sub(1));
    }

    fn say(&mut self, t: impl Into<String>, err: bool) {
        self.note = Some((t.into(), err, Instant::now()));
    }

    /// What's in the Trash.
    fn in_trash(&self) -> u64 {
        self.cleaners.iter().find(|c| c.id == "trash").and_then(|c| c.size).unwrap_or(0)
    }

    /// The size of the cleaners with parts.
    fn sum_parts(&mut self) {
        for c in self.cleaners.iter_mut().filter(|c| IN_PARTS.contains(&c.id)) {
            c.size = Some(self.parts.iter().filter(|p| p.of == c.id).map(|p| p.size).sum());
        }
    }

    /// Look at everything again.
    fn again(&mut self, tx: &Sender<Msg>) {
        self.busy = Some("Looking".into());
        self.relit(|st| st.cleaners.iter_mut().for_each(|c| c.size = None));
        look(tx, Arc::downgrade(&self.here));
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
        172.0
    } else {
        192.0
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
    st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)).map(inside).unwrap_or_default()
}

/// What's in a folder, biggest first; the small things last, as one.
fn inside(d: &Dir) -> Vec<Entry> {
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

/// Its icon, colour and name.
fn look_of(e: &Entry, k: &Kit) -> (&'static str, Rgb, String) {
    match e {
        Entry::Dir(n, _) => (G_FOLDER, k.p.blue, n.clone()),
        Entry::File(n, _) => (G_FILE, k.quiet, n.clone()),
        Entry::Small(n, _) => (G_FILES, k.quiet, format!("{n} smaller")),
    }
}

fn count(st: &St) -> usize {
    match st.tab {
        Tab::Clean => st.rows().len(),
        Tab::Space => entries(st).len(),
        Tab::Big => st.twice() + st.scan.as_ref().map(|s| s.big.len()).unwrap_or(0),
    }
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

/// "16 December", with the year when it isn't this one.
fn day(t: u64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(d) = Local.timestamp_opt(t as i64, 0).single() else { return String::new() };
    d.format(if d.year() == Local::now().year() { "%-d %B" } else { "%-d %B %Y" }).to_string()
}

/// "1 file", "233,199 files".
fn files(n: u64) -> String {
    let digits = n.to_string();
    let mut s = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            s.push(',');
        }
        s.push(c);
    }
    format!("{s} file{}", if n == 1 { "" } else { "s" })
}

/// Look at everything (on threads): the walk of home, and what isn't in it meanwhile.
fn look(tx: &Sender<Msg>, here: Weak<()>) {
    let rest = tx.clone();
    std::thread::spawn(move || {
        for c in storage::cleaners() {
            if let Some((size, sub)) = storage::measure(c.id) {
                if rest.send(Msg::Measured(c.id, size, sub)).is_err() {
                    return;
                }
            }
        }
    });
    let tx = tx.clone();
    std::thread::spawn(move || {
        let mut last = Instant::now();
        let found = storage::scan(&home(), &mut |n| {
            if last.elapsed() > Duration::from_millis(120) {
                last = Instant::now();
                let _ = tx.send(Msg::Progress(n));
            }
        }, &|| here.strong_count() > 0);
        let Some(mut s) = found else { return };
        storage::remember(&mut s);
        let parts = storage::parts(&s);
        let _ = tx.send(Msg::Scanned(Box::new(s), parts));
    });
}

fn space_now() -> storage::Space {
    storage::usage(&home()).unwrap_or_default()
}

/// Clean the ticked ones (on a thread): yours first, then the password ones together.
fn clean(tx: &Sender<Msg>, st: &St) {
    let jobs: Vec<(Cleaner, Vec<PathBuf>)> = (0..st.cleaners.len())
        .filter(|&c| st.ticked(c).1 > 0)
        .map(|c| (st.cleaners[c].clone(), st.parts_of(c).into_iter().filter(|&p| st.parts[p].on).flat_map(|p| st.parts[p].paths.clone()).collect()))
        .collect();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let before = space_now().free;
        let mut errs = vec![];
        for (c, paths) in jobs.iter().filter(|j| !j.0.root) {
            let _ = tx.send(Msg::Cleaning(c.title.to_string()));
            let r = if c.id == "orphans" {
                let (names, _) = storage::orphans();
                if names.is_empty() { Ok(()) } else { dusk_pkg::submit(dusk_pkg::Job::new("remove", names, false)).map(drop).map_err(|e| e.to_string()) }
            } else if IN_PARTS.contains(&c.id) {
                storage::clean_parts(c.id, paths)
            } else {
                storage::clean_user(c.id)
            };
            if let Err(e) = r {
                errs.push(format!("{}: {e}", c.title));
            }
        }
        let root: Vec<&str> = jobs.iter().filter(|j| j.0.root).map(|j| j.0.id).collect();
        if !root.is_empty() {
            let _ = tx.send(Msg::Cleaning("Waiting for your password".into()));
            match storage::clean_root(&root) {
                Ok(true) => {}
                Ok(false) => errs.push("Skipped what needs your password".into()),
                Err(e) => errs.push(e),
            }
        }
        let _ = tx.send(Msg::Cleaned(space_now().free.saturating_sub(before), errs));
    });
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let rect = place(&xc, cfg, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk storage")?;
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
    let tab = match args.cmd.as_deref() {
        Some("space") => Tab::Space,
        Some("big") => Tab::Big,
        _ => Tab::Clean,
    };
    let mut st = St { tab, cleaners: storage::cleaners(), busy: Some("Looking".into()), disk: space_now(), ..Default::default() };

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
    // only now: the search takes every core
    look(&tx, Arc::downgrade(&st.here));
    let mut yielded = false;
    let mut open_after: Option<(&str, PathBuf)> = None;
    loop {
        // copies: only once you look at Big files
        if let (Tab::Big, None, false, Some(s)) = (st.tab, &st.copies, st.comparing || st.busy.is_some(), &st.scan) {
            let (tx, alike, here) = (tx.clone(), s.alike.clone(), Arc::downgrade(&st.here));
            st.comparing = true;
            std::thread::spawn(move || tx.send(Msg::Copies(storage::copies(&alike, &|| here.strong_count() > 0))));
            draw(&st)?;
        }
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
            Msg::Scanned(s, parts) => scanned(&mut st, *s, parts),
            Msg::Copies(v) => {
                st.comparing = false;
                // some may have gone while it compared
                let v = v.into_iter().map(|s| s.into_iter().filter(BigFile::still).collect::<Vec<_>>()).filter(|s| s.len() > 1).collect();
                st.recopy(|c| *c = Some(v));
            }
            Msg::Measured(id, size, sub) => st.relit(|st| {
                if let Some(c) = st.cleaners.iter_mut().find(|c| c.id == id) {
                    c.size = Some(size);
                    if !sub.is_empty() {
                        c.sub = sub;
                    }
                }
            }),
            Msg::Cleaning(what) => st.busy = Some(what),
            Msg::Cleaned(freed, errs) => {
                match errs.first() {
                    None => st.say(if freed > 0 { format!("Freed {}", human(freed)) } else { "Clean".to_string() }, false),
                    Some(e) => st.say(if freed > 0 { format!("Freed {} · {e}", human(freed)) } else { e.clone() }, true),
                }
                // emptied: those don't come back
                st.thrown.retain(|t| t.1.symlink_metadata().is_ok());
                st.again(&tx);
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
                    // Esc: back to the list, up a folder on the Space tab, else close; q always closes
                    (Key::Escape, _) if st.side => st.side = false,
                    (Key::Escape, _) if st.tab == Tab::Space && !st.cwd.is_empty() => {
                        st.cwd.pop();
                        st.sel[i] = 0;
                        st.top[i] = 0;
                    }
                    (Key::Escape | Key::Char('q'), _) | (Key::Char('c' | '['), true) => break,
                    (Key::Tab, _) => go(&mut st, TABS[(i + 1) % 3].0),
                    (Key::Char(c @ '1'..='3'), false) => go(&mut st, TABS[c as usize - '1' as usize].0),
                    (Key::Char('r'), false) if st.busy.is_none() => st.again(&tx),
                    (Key::Char('u'), false) if st.busy.is_none() => undo(&mut st, &tx),
                    (Key::Char('E'), false) if st.busy.is_none() => press_empty(&mut st, armed, &tx),
                    (Key::Char('c'), false) if st.tab == Tab::Clean => {
                        st.side = false;
                        st.on_btn = true;
                        press_clean(&mut st, armed, &tx);
                    }
                    (Key::Char('a'), false) if st.tab == Tab::Clean => tick_all(&mut st),
                    // ---- the parts or copies at the right
                    (Key::Char('l') | Key::Right, false) if st.tab == Tab::Big => st.side = !st.lit_copies().is_empty(),
                    (c, ctrl) if st.side && !matches!(c, Key::Enter | Key::Delete | Key::Char('x' | 'o') if st.tab == Tab::Big) => side_key(&mut st, c, ctrl),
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
                    (Key::Enter | Key::Char(' '), _) if st.tab == Tab::Clean => tick(&mut st),
                    (Key::Char('l') | Key::Right, false) if st.tab == Tab::Clean => st.side = !st.on_btn && !st.lit_parts().is_empty(),
                    // ---- Space
                    (Key::Enter | Key::Char('l') | Key::Right, _) if st.tab == Tab::Space => {
                        if let Some(p) = enter(&mut st) {
                            open_after = Some(("open", p));
                            break;
                        }
                    }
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
                    (Key::Char('x') | Key::Delete, false) if st.tab != Tab::Clean && st.busy.is_none() => throw(&mut st),
                    _ => {}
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
                    4 | 5 => {
                        let by = |at: usize, n: usize, view: usize| if e.detail == 4 { at.saturating_sub(2) } else { (at + 2).min(n.saturating_sub(view)) };
                        if x < SIDE.0 {
                            st.top[i] = by(st.top[i], count(&st), visible(st.tab));
                        } else {
                            st.ptop = by(st.ptop, st.side_len(), side_view(st.tab));
                        }
                    }
                    1 | 3 => {
                        if let Some(t) = tab_at(x, y) {
                            go(&mut st, t);
                        } else if let Some(b) = btn_at(&st, x, y) {
                            match b {
                                0 => {
                                    st.side = false;
                                    st.on_btn = true;
                                    press_clean(&mut st, armed, &tx);
                                }
                                1 => {
                                    open_after = selected_path(&st).map(|p| ("open", p));
                                    break;
                                }
                                _ if st.busy.is_none() => throw(&mut st),
                                _ => {}
                            }
                        } else if let Some(r) = part_at(&st, x, y) {
                            (st.side, st.on_btn, st.psel) = (true, false, r);
                            tick_part(&mut st);
                        } else if let Some(r) = row_at(&st, x, y) {
                            // a click lights a row, one on the lit row does what Enter does
                            let again = st.sel[i] == r && !st.on_btn && !st.side;
                            (st.side, st.on_btn, st.sel[i]) = (false, false, r);
                            follow(&mut st);
                            match (st.tab, e.detail) {
                                (Tab::Clean, _) if again || x < EDGE + 26.0 => tick(&mut st),
                                (Tab::Clean, _) => {}
                                // right-click: show it in the file manager
                                (_, 3) => {
                                    if let Some(p) = selected_path(&st) {
                                        open_after = Some(("show", p));
                                        break;
                                    }
                                }
                                (Tab::Space, _) if again => {
                                    if let Some(p) = enter(&mut st) {
                                        open_after = Some(("open", p));
                                        break;
                                    }
                                }
                                (Tab::Big, _) if again => {
                                    if let Some(p) = selected_path(&st) {
                                        open_after = Some(("open", p));
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        } else if st.tab == Tab::Space && x < SIDE.0 && (PATH_Y - 14.0..list_y(Tab::Space)).contains(&y) && !st.cwd.is_empty() {
                            // the path line: up one
                            st.cwd.pop();
                            st.sel[1] = 0;
                            st.top[1] = 0;
                        }
                        follow(&mut st);
                    }
                    _ => {}
                }
                draw(&st)?;
                continue;
            }
            Msg::X(Event::MotionNotify(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                let at = (row_at(&st, x, y), part_at(&st, x, y), btn_at(&st, x, y));
                if at == (st.hover, st.phover, st.hot_btn) {
                    continue;
                }
                (st.hover, st.phover, st.hot_btn) = at;
                draw(&st)?;
                continue;
            }
            _ => continue,
        }
        follow(&mut st);
        draw(&st)?;
    }
    xc.close(win);
    if let Some((how, path)) = open_after {
        // a file: open it; "show": the folder it's in (a folder: itself)
        let target = if how == "show" && !path.is_dir() { path.parent().map(Path::to_path_buf).unwrap_or(path) } else { path };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
    Ok(())
}

/// The walk is done.
fn scanned(st: &mut St, s: Scan, parts: Vec<Part>) {
    st.files_seen = s.files;
    st.relit(|st| {
        // your own ticks stay when it looks again
        let was = std::mem::replace(&mut st.parts, parts);
        for p in &mut st.parts {
            if let Some(w) = was.iter().find(|w| (w.of, &w.name, w.kind) == (p.of, &p.name, p.kind)) {
                p.on = w.on;
            }
        }
        st.sum_parts();
    });
    st.recopy(|c| *c = None);
    st.scan = Some(s);
    st.comparing = false;
    st.busy = None;
    st.disk = space_now();
    // the folder shown may be gone after a clean
    while !st.cwd.is_empty() && st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)).is_none() {
        st.cwd.pop();
    }
    if let Some(p) = st.back.take() {
        light(st, &p);
    }
}

/// The keyboard to the row of `p`, on the Space and Big files tabs.
fn light(st: &mut St, p: &Path) {
    match st.tab {
        Tab::Space => {
            let Some(up) = p.parent().and_then(|u| u.strip_prefix(home()).ok()) else { return };
            st.cwd = up.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            st.sel[1] = entries(st).iter().position(|e| matches!(e, Entry::Dir(n, _) | Entry::File(n, _) if *n == name)).unwrap_or(0);
        }
        Tab::Big => st.sel[2] = st.scan.as_ref().and_then(|s| s.big.iter().position(|b| b.path == p)).map_or(st.sel[2], |i| st.twice() + i),
        Tab::Clean => {}
    }
}

fn go(st: &mut St, t: Tab) {
    st.tab = t;
    st.on_btn = false;
    st.side = false;
    (st.hover, st.phover) = (None, None);
}

/// Into the lit folder of the Space list; the path when it's a file, to open.
fn enter(st: &mut St) -> Option<PathBuf> {
    match entries(st).get(st.sel[1])? {
        Entry::Dir(name, _) => {
            st.cwd.push(name.clone());
            st.sel[1] = 0;
            st.top[1] = 0;
            None
        }
        Entry::File(..) => selected_path(st),
        Entry::Small(..) => None,
    }
}

/// A key while the keyboard is on the parts or copies at the right.
fn side_key(st: &mut St, c: Key, ctrl: bool) {
    let last = st.side_len().saturating_sub(1);
    match (c, ctrl) {
        (Key::Down | Key::Char('j'), false) => st.psel = (st.psel + 1).min(last),
        (Key::Up | Key::Char('k'), false) => st.psel = st.psel.saturating_sub(1),
        (Key::Char('d'), true) | (Key::PageDown, _) => st.psel = (st.psel + PARTS / 2).min(last),
        (Key::Char('u'), true) | (Key::PageUp, _) => st.psel = st.psel.saturating_sub(PARTS / 2),
        (Key::Char('g') | Key::Home, _) => st.psel = 0,
        (Key::Char('G') | Key::End, _) => st.psel = last,
        (Key::Enter | Key::Char(' '), _) => tick_part(st),
        (Key::Char('h') | Key::Left | Key::Backspace, _) => st.side = false,
        _ => {}
    }
}

/// Tick or untick the lit cleaner. One with parts: none of them when any was ticked, else
/// those that come back by themselves (all, when none does).
fn tick(st: &mut St) {
    let Some(c) = st.lit() else { return };
    let parts = st.parts_of(c);
    if parts.is_empty() {
        st.cleaners[c].on = !st.cleaners[c].on;
        return;
    }
    let on = st.ticked(c).0 == Tick::No;
    let some = parts.iter().any(|&p| st.parts[p].again);
    for p in parts {
        st.parts[p].on = on && (!some || st.parts[p].again);
    }
}

/// Tick everything that comes back by itself, also what was used today.
fn tick_all(st: &mut St) {
    st.parts.iter_mut().for_each(|p| p.on |= p.again);
    for (c, new) in st.cleaners.iter_mut().zip(storage::cleaners()) {
        c.on |= new.on;
    }
}

fn tick_part(st: &mut St) {
    if let Some(&p) = st.lit_parts().get(st.psel) {
        st.parts[p].on = !st.parts[p].on;
    }
}

fn press_clean(st: &mut St, armed: Option<Ask>, tx: &Sender<Msg>) {
    if st.busy.is_some() {
        return;
    }
    if st.gain() == 0 {
        st.say("Tick something with something in it first (Space)", true);
        return;
    }
    if armed == Some(Ask::Clean) {
        st.busy = Some("Cleaning".into());
        clean(tx, st);
    } else {
        st.armed = Some(Ask::Clean);
    }
}

fn selected_path(st: &St) -> Option<PathBuf> {
    match st.tab {
        Tab::Space => match entries(st).get(st.sel[1])? {
            Entry::Dir(n, _) | Entry::File(n, _) => Some(home().join(st.cwd.join("/")).join(n)),
            Entry::Small(..) => Some(home().join(st.cwd.join("/"))),
        },
        Tab::Big => lit_file(st).map(|b| b.path.clone()),
        Tab::Clean => None,
    }
}

/// The file x and ⏎ are about on Big files: of one that's there twice, the picked copy.
fn lit_file(st: &St) -> Option<&BigFile> {
    match st.sel[2].checked_sub(st.twice()) {
        Some(i) => st.scan.as_ref()?.big.get(i),
        None => st.lit_copies().get(st.psel),
    }
}

fn in_trash_now(name: &str, size: u64) -> String {
    format!("{name} is in the Trash: {} when you empty it", human(size))
}

/// Why x leaves something where it is.
fn stays(path: &Path) -> Option<&'static str> {
    if storage::protected(path) {
        Some("Dusk won't take that away: your settings or keys live there")
    } else if path.starts_with(trash::dir()) || trash::dir().starts_with(path) {
        Some("That's where the Trash is: E empties it")
    } else {
        None
    }
}

/// `x`: the lit file or folder to the Trash. `u` brings it back.
fn throw(st: &mut St) {
    let Some(path) = selected_path(st) else { return };
    if st.tab == Tab::Space && matches!(entries(st).get(st.sel[1]), Some(Entry::Small(..))) {
        return;
    }
    if let Some(why) = stays(&path) {
        return st.say(why, true);
    }
    // one of several copies: only while they're all still what was compared
    if st.lit_copies().iter().any(|f| !f.still()) {
        return st.say("One of the copies changed since Dusk compared them: r looks again", true);
    }
    match trash::put(&path) {
        Ok(at) => {
            let gone = thrown(st, &path);
            st.thrown.push((path.clone(), at));
            st.say(in_trash_now(&path.file_name().unwrap_or_default().to_string_lossy(), gone), false);
        }
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => st.say("It's on another disk than the Trash: delete it in Files (o)", true),
        Err(e) => st.say(format!("Couldn't move it to the Trash: {e}"), true),
    }
}

/// `path` went to the Trash: out of the lists, and its size over there. Returns that.
fn thrown(st: &mut St, path: &Path) -> u64 {
    let mut gone = (0, 0);
    if let Some(s) = st.scan.as_mut() {
        if let Ok(rel) = path.strip_prefix(&s.root_path) {
            gone = s.root.forget(rel);
        }
        if let Ok(rel) = trash::dir().strip_prefix(&s.root_path) {
            s.root.grow(&rel.join("files"), gone);
        }
        s.big.retain(|b| !b.path.starts_with(path));
    }
    st.recopy(|c| {
        for set in c.iter_mut().flatten() {
            set.retain(|f| !f.path.starts_with(path));
        }
        c.iter_mut().for_each(|c| c.retain(|set| set.len() > 1));
    });
    st.relit(|st| {
        st.parts.retain(|p| !p.paths.iter().all(|x| x.starts_with(path)));
        st.sum_parts();
        if let Some(n) = st.cleaners.iter_mut().find(|c| c.id == "trash").and_then(|c| c.size.as_mut()) {
            *n += gone.0;
        }
    });
    let (i, n) = (st.i(), count(st));
    st.sel[i] = st.sel[i].min(n.saturating_sub(1));
    gone.0
}

/// `u`: what x took last, back where it was.
fn undo(st: &mut St, tx: &Sender<Msg>) {
    let Some((path, at)) = st.thrown.pop() else { return st.say("Nothing to bring back", false) };
    match trash::back(&at, &path) {
        Ok(()) => {
            st.again(tx);
            st.say(format!("Back in {}", path.parent().map(tilde_path).unwrap_or_default()), false);
            st.back = Some(path);
        }
        Err(e) => st.say(format!("Couldn't bring it back, it stays in the Trash: {e}"), true),
    }
}

/// `E`, twice: empty the Trash.
fn press_empty(st: &mut St, armed: Option<Ask>, tx: &Sender<Msg>) {
    if st.in_trash() == 0 {
        st.say("The Trash is empty already", false);
    } else if armed != Some(Ask::Empty) {
        st.armed = Some(Ask::Empty);
    } else {
        st.busy = Some("Emptying the Trash".into());
        let tx = tx.clone();
        std::thread::spawn(move || {
            let before = space_now().free;
            let r = storage::clean_user("trash");
            let _ = tx.send(Msg::Cleaned(space_now().free.saturating_sub(before), r.err().into_iter().collect()));
        });
    }
}

fn follow(st: &mut St) {
    let i = st.i();
    let into = |sel: usize, top: usize, v: usize| top.min(sel).max((sel + 1).saturating_sub(v));
    st.top[i] = into(st.sel[i], st.top[i], visible(st.tab));
    if !st.side {
        // of copies the newest goes, unless you pick another
        (st.psel, st.ptop) = (st.lit_copies().len().saturating_sub(1), 0);
    }
    st.ptop = into(st.psel, st.ptop, side_view(st.tab));
}

/// Rows that fit at the right.
fn side_view(t: Tab) -> usize {
    if t == Tab::Big {
        COPIES
    } else {
        PARTS
    }
}

fn tab_at(x: f64, y: f64) -> Option<Tab> {
    Kit::tab_at(EDGE, TABS_Y, TABS_W, 3, x, y).map(|i| TABS[i].0)
}

fn btn() -> (f64, f64, f64, f64) {
    (EDGE, H - FOOT - 12.0 - BTN, TABS_W, BTN)
}

/// A big file's Open and Move to Trash, at the bottom of the card.
fn file_btns() -> [(f64, f64, f64, f64); 2] {
    let w = (SIDE_R - SIDE_X - 8.0) / 2.0;
    [0.0, 1.0].map(|i| (SIDE_X + i * (w + 8.0), SIDE.1 + SIDE.3 - 12.0 - BTN, w, BTN))
}

/// The button there: 0 cleans, 1 opens the lit big file, 2 moves it to the Trash.
fn btn_at(st: &St, x: f64, y: f64) -> Option<usize> {
    let [open, away] = file_btns();
    let on: &[_] = match st.tab {
        Tab::Clean => &[(0, btn())],
        Tab::Big if lit_file(st).is_some() => &[(1, open), (2, away)],
        _ => &[],
    };
    on.iter().find(|(_, b)| x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3).map(|b| b.0)
}

/// The top of row `r` of the list; on Big files there's a caption between its two parts.
fn row_y(st: &St, r: usize) -> f64 {
    let (top, n) = (st.top[st.i()], st.twice());
    let gap = st.tab == Tab::Big && top < n && r >= n;
    list_y(st.tab) + (r - top) as f64 * row_h(st.tab) + if gap { GAP } else { 0.0 }
}

fn row_at(st: &St, x: f64, y: f64) -> Option<usize> {
    if x >= SIDE.0 || y < list_y(st.tab) || y >= list_bottom(st.tab) {
        return None;
    }
    (st.top[st.i()]..count(st)).take(visible(st.tab)).find(|&r| (row_y(st, r)..row_y(st, r) + row_h(st.tab)).contains(&y))
}

fn part_at(st: &St, x: f64, y: f64) -> Option<usize> {
    let (y0, h) = if st.tab == Tab::Big { (COPY_Y, COPY_ROW) } else { (PART_Y, ROW1) };
    if x < SIDE.0 || y < y0 || y >= y0 + side_view(st.tab) as f64 * h {
        return None;
    }
    let r = st.ptop + ((y - y0) / h) as usize;
    (r < st.side_len()).then_some(r)
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    let sub = match &st.scan {
        Some(s) if st.busy.is_none() => format!("Your home folder: {}{}", human(s.root.size), if st.comparing { " · looking for copies…" } else { "" }),
        _ if st.busy.as_deref() == Some("Looking") => format!("Looking… {}", files(st.files_seen)),
        _ => String::new(),
    };
    k.head(cr, W, G_DISK, p.accent, "Storage", &sub, &format!("{} of {} free", human(st.disk.free), human(st.disk.total)));
    paint_disk(cr, k, st);
    let tabs: Vec<(&str, String)> = TABS
        .iter()
        .map(|(t, n)| {
            let sum: u64 = st.cleaners.iter().filter_map(|c| c.size).sum();
            (*n, match (t, &st.scan) {
                (Tab::Clean, Some(_)) if sum > 0 => human(sum),
                (Tab::Big, Some(s)) if !s.big.is_empty() => s.big.len().to_string(),
                _ => String::new(),
            })
        })
        .collect();
    k.tabs(cr, EDGE, TABS_Y, TABS_W, &tabs, st.i(), None);
    if count(st) > 0 {
        k.card(cr, SIDE.0, SIDE.1, SIDE.2, SIDE.3);
    }

    match st.tab {
        Tab::Clean => paint_clean(cr, k, st),
        Tab::Space => paint_space(cr, k, st),
        Tab::Big => paint_big(cr, k, st),
    }
    let v = visible(st.tab);
    k.scroll(cr, SIDE.0 - 2.0, list_y(st.tab), v as f64 * row_h(st.tab), st.top[st.i()].min(count(st).saturating_sub(v)), v, count(st));
    paint_foot(cr, k, st);
    Ok(())
}

/// The disk: the system, your files, and what can go, the ticked part of it brightest.
fn paint_disk(cr: &cairo::Context, k: &Kit, st: &St) {
    let (p, d) = (&k.p, st.disk);
    let w = W - EDGE * 2.0;
    fill_rounded(cr, EDGE, TOP, w, 12.0, 6.0, k.card);
    if d.total == 0 {
        return;
    }
    let low = (d.free as f64) < d.total as f64 * 0.1;
    let clean = st.tab == Tab::Clean;
    let can = |root: bool| -> u64 { if clean { st.cleaners.iter().filter(|c| (c.root || c.id == "orphans") == root).filter_map(|c| c.size).sum() } else { 0 } };
    let (gain, home) = (if clean { st.gain() } else { 0 }, st.scan.as_ref().map(|s| s.root.size));
    let mut parts: Vec<(Rgb, &str, u64)> = match home {
        Some(h) => vec![(p.surface2, "System", d.used.saturating_sub(h).saturating_sub(can(true))), (p.overlay0, "Your files", h.saturating_sub(can(false)))],
        None => vec![(p.surface2, "Used", d.used)],
    };
    let all = can(true) + can(false);
    if home.is_some() && all > 0 {
        parts.push((p.accent.mix(p.base, 0.35), "Can go", all));
    }
    // the bar: its pieces 2 px apart, the last two are one piece in two colours
    let _ = cr.save();
    x::rounded(cr, EDGE, TOP, w, 12.0, 6.0);
    cr.clip();
    let (mut at, mut lx) = (EDGE, EDGE);
    for (c, name, n) in &parts {
        let bw = (w * *n as f64 / d.total as f64).max(4.0);
        x::set(cr, *c);
        cr.rectangle(at, TOP, bw, 12.0);
        let _ = cr.fill();
        if *name == "Can go" && gain > 0 {
            let gw = (w * gain as f64 / d.total as f64).clamp(4.0, bw);
            x::set(cr, p.accent);
            cr.rectangle(at + bw - gw, TOP, gw, 12.0);
            let _ = cr.fill();
        }
        at += bw + 2.0;
    }
    let _ = cr.restore();
    for (c, name, n) in &parts {
        fill_rounded(cr, lx, 100.0, 8.0, 8.0, 2.0, *c);
        lx += 14.0;
        lx += k.s.draw(cr, name, lx, 104.0, k.quiet) + 6.0;
        lx += k.s.draw(cr, &human(*n), lx, 104.0, p.subtext1) + 18.0;
    }
    if gain > 0 {
        let t = format!("Cleaning gives you {}: {} free", human(gain), human(d.free + gain));
        k.sb.draw(cr, &t, W - EDGE - k.sb.measure(cr, &t).0, 104.0, p.accent);
    } else if low {
        k.right(cr, "Almost full", W - EDGE, 104.0, p.peach);
    }
}

/// The key line: what just happened, what's asked, or where you are.
fn paint_foot(cr: &cairo::Context, k: &Kit, st: &St) {
    let p = &k.p;
    let foot = |left: &str, c: Rgb, keys: &[(&str, &str)]| k.foot(cr, W, H, left, c, keys);
    let name = || selected_path(st).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
    match st.armed {
        Some(Ask::Clean) => {
            let root = (0..st.cleaners.len()).any(|c| st.cleaners[c].root && st.ticked(c).1 > 0);
            return foot(if root { "Press again to clean for good (asks your password)" } else { "Press again to clean for good" }, p.red, &[("c", "clean"), ("Esc", "keep")]);
        }
        Some(Ask::Empty) => return foot(&format!("Press again to empty the Trash for good: {}", human(st.in_trash())), p.red, &[("E", "empty"), ("Esc", "keep")]),
        None => {}
    }
    if let Some((t, err, _)) = &st.note {
        let keys: &[(&str, &str)] = if st.thrown.is_empty() { &[("?", "all keys")] } else { &[("u", "undo"), ("E", "empty it"), ("?", "all keys")] };
        return foot(t, if *err { p.red } else { p.green }, keys);
    }
    if let Some(b) = &st.busy {
        return foot(&format!("{b}…"), p.accent, &[("?", "all keys")]);
    }
    match st.tab {
        Tab::Clean if st.on_btn => foot("It asks once more", p.subtext0, &[("⏎", "clean"), ("k", "the list"), ("?", "all keys")]),
        Tab::Clean if st.side => {
            let part = st.lit_parts().get(st.psel).map(|&i| &st.parts[i]);
            let at = part.map(|a| if let [one] = &a.paths[..] { tilde_path(one) } else { a.paths.first().and_then(|p| p.parent()).map(tilde_path).unwrap_or_default() }).unwrap_or_default();
            foot(&at, p.subtext0, &[("Space", if part.is_some_and(|a| a.on) { "untick" } else { "tick" }), ("h", "back"), ("c", "clean"), ("?", "all keys")])
        }
        Tab::Clean => match st.lit() {
            Some(c) if !st.parts_of(c).is_empty() => foot(st.cleaners[c].title, p.subtext0, &[("Space", "tick"), ("l", "each one"), ("a", "tick all"), ("c", "clean"), ("?", "all keys")]),
            Some(c) => foot(st.cleaners[c].title, p.subtext0, &[("Space", "tick"), ("a", "tick all"), ("c", "clean"), ("?", "all keys")]),
            None => foot("", p.subtext0, &[("r", "look again"), ("?", "all keys")]),
        },
        Tab::Space => {
            let here = st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)).map_or(0, |d| d.size);
            match entries(st).get(st.sel[1]) {
                Some(e) => {
                    let keys: &[(&str, &str)] = match e {
                        Entry::Dir(..) => &[("l", "open"), ("h", "up"), ("x", "to the Trash"), ("?", "all keys")],
                        Entry::File(..) => &[("⏎", "open"), ("x", "to the Trash"), ("?", "all keys")],
                        Entry::Small(..) => &[("o", "show in Files"), ("?", "all keys")],
                    };
                    let (_, c, name) = look_of(e, k);
                    foot(&format!("{name} · {:.0} %", size_of(e) as f64 / here.max(1) as f64 * 100.0), if c == k.quiet { p.subtext0 } else { c }, keys)
                }
                None => foot("", p.accent, &[("h", "up"), ("?", "all keys")]),
            }
        }
        Tab::Big if !st.lit_copies().is_empty() => {
            let at = lit_file(st).and_then(|f| f.path.parent()).map(tilde_path).unwrap_or_default();
            let second = if st.side { ("h", "back") } else { ("l", "pick which") };
            foot(&format!("Moves the copy in {at}"), p.peach, &[("x", "to the Trash"), second, ("⏎", "open"), ("?", "all keys")])
        }
        Tab::Big => foot(&name(), p.subtext0, &[("⏎", "open"), ("o", "show in Files"), ("x", "to the Trash"), ("?", "all keys")]),
    }
}

/// The top of the card at the right: a name and its size.
fn side_head(cr: &cairo::Context, k: &Kit, title: &str, size: &str) {
    let nw = k.n.measure(cr, size).0;
    k.n.draw(cr, size, SIDE_R - nw, 146.0, k.p.text);
    k.t.draw_clipped(cr, title, SIDE_X, 146.0, SIDE_R - nw - 12.0 - SIDE_X, k.p.text);
}

fn paint_clean(cr: &cairo::Context, k: &Kit, st: &St) {
    let p = &k.p;
    let rows = st.rows();
    for (n, r) in (st.top[0]..rows.len()).take(visible(Tab::Clean)).enumerate() {
        let (c, y) = (&st.cleaners[rows[r]], list_y(Tab::Clean) + n as f64 * ROW);
        let (lit, cy) = (r == st.sel[0], y + ROW / 2.0);
        // the row whose parts you're in keeps a quiet fill
        let s = RowState::of(lit && !st.on_btn && !st.side, st.hover == Some(r) || lit && st.side);
        k.row(cr, INSET, y, LIST_W, ROW, s);
        let (tick, gain) = st.ticked(rows[r]);
        match tick {
            Tick::Some => k.tick_some(cr, EDGE, y + 15.0),
            t => k.tick(cr, EDGE, y + 15.0, t == Tick::All),
        }
        let size = c.size.map_or("…".to_string(), human);
        let f = if tick == Tick::No { &k.f } else { &k.b };
        let sw = f.measure(cr, &size).0;
        f.draw(cr, &size, LIST_R - sw, cy, if tick == Tick::No { p.subtext0 } else { p.text });
        let parts = st.parts_of(rows[r]);
        let sub = if parts.is_empty() {
            c.sub.clone()
        } else {
            let n = if c.id == "rust" { parts.iter().map(|&i| &st.parts[i].name).collect::<std::collections::HashSet<_>>().len() } else { parts.iter().map(|&i| st.parts[i].paths.len()).sum() };
            let what = if c.id == "rust" { "project" } else { "app" };
            format!("{n} {what}{} · {}", if n == 1 { "" } else { "s" }, if gain > 0 { format!("{} ticked", human(gain)) } else { "none ticked".into() })
        };
        k.two(cr, 52.0, cy, LIST_R - sw - 52.0 - 12.0, c.title, &sub, s);
    }
    // the ones with nothing in them, in a line under the rows
    let none: Vec<String> = st.cleaners.iter().filter(|c| c.size == Some(0)).map(|c| if c.title == "Trash" || c.title.starts_with("AUR") { c.title.to_string() } else { c.title.to_lowercase() }).collect();
    let y = list_y(Tab::Clean) + rows.len() as f64 * ROW + 10.0;
    if rows.is_empty() {
        k.empty(cr, INSET * 2.0 + LIST_W, 320.0, ui::G_CHECK, "Nothing to clean", "No builds, caches or leftovers");
    } else if let Some((last, first)) = none.split_last() {
        let t = if first.is_empty() { format!("Nothing in {last}") } else { format!("Nothing in {} and {last}", first.join(", ")) };
        if list_bottom(Tab::Clean) - y >= 14.0 {
            k.s.draw_wrapped(cr, &t, (EDGE, y), (LIST_R - EDGE, list_bottom(Tab::Clean) - y), k.quiet);
        }
    }

    // ---- the lit one: what it is, and each part with its tick and last use
    if let Some(c) = st.lit() {
        side_head(cr, k, st.cleaners[c].title, &st.cleaners[c].size.map_or("…".to_string(), human));
        k.s.draw_wrapped(cr, st.cleaners[c].about, (SIDE_X, 163.0), (SIDE_R - SIDE_X, 45.0), p.subtext0);
        let parts = st.lit_parts();
        for (n, r) in (st.ptop..parts.len()).take(PARTS).enumerate() {
            let (a, y) = (&st.parts[parts[r]], PART_Y + n as f64 * ROW1);
            let (s, cy) = (RowState::of(st.side && r == st.psel, st.phover == Some(r)), y + ROW1 / 2.0);
            if s != RowState::Rest {
                k.row(cr, SIDE.0 + 4.0, y, SIDE.2 - 8.0, ROW1, RowState::Lit);
            }
            k.tick(cr, SIDE_X, y + 9.0, a.on);
            let size = human(a.size);
            let f = if a.on { &k.b } else { &k.f };
            f.draw(cr, &size, SIDE_R - f.measure(cr, &size).0, cy, p.text);
            let used = k.right(cr, &ago(a.used), SIDE_R - 74.0, cy, k.quiet_on(s));
            let (x, end) = (SIDE_X + 30.0, SIDE_R - 74.0 - used - 12.0);
            let f = if s.lit() { &k.b } else { &k.f };
            let nw = f.draw_clipped(cr, &a.name, x, cy, end - x, if a.on || s.lit() { p.text } else { p.subtext1 });
            if !a.kind.is_empty() && end - x - nw > 40.0 {
                k.s.draw_clipped(cr, a.kind, x + nw + 8.0, cy, end - x - nw - 8.0, k.quiet_on(s));
            }
        }
        k.scroll_px(cr, SIDE.0 + SIDE.2 + 2.0, PART_Y, PARTS as f64 * ROW1, st.ptop as f64 * ROW1, parts.len() as f64 * ROW1);
    }

    // ---- the button
    let n = st.gain();
    let armed = st.armed == Some(Ask::Clean);
    let (label, kind) = if let Some(what) = &st.busy {
        (format!("{what}…"), BtnKind::Off)
    } else if n == 0 {
        ("Nothing ticked".to_string(), BtnKind::Off)
    } else if armed {
        (format!("Clean {} for good?", human(n)), BtnKind::Danger)
    } else {
        (format!("Clean {}", human(n)), BtnKind::Main)
    };
    k.btn(cr, btn(), &label, kind, st.hot_btn == Some(0), st.on_btn);
}

fn looking(cr: &cairo::Context, k: &Kit, st: &St) {
    k.empty(cr, INSET * 2.0 + LIST_W, (list_y(Tab::Space) + H - FOOT) / 2.0, G_DISK, "Looking at your files…", &format!("{} so far", files(st.files_seen)));
}

fn paint_space(cr: &cairo::Context, k: &Kit, st: &St) {
    let p = &k.p;
    // where we are
    let Some(d) = st.scan.as_ref().and_then(|s| s.root.at(&st.cwd)) else { return looking(cr, k, st) };
    let mut x0 = EDGE;
    if !st.cwd.is_empty() {
        k.i.draw_centered(cr, G_UP, EDGE + 5.0, PATH_Y, k.quiet);
        x0 += 18.0;
    }
    let size = human(d.size);
    let sw = k.b.measure(cr, &size).0;
    k.b.draw(cr, &size, LIST_R - sw, PATH_Y, p.text);
    k.b.draw_clipped(cr, &tilde(&st.cwd), x0, PATH_Y, LIST_R - sw - x0 - 12.0, p.text);
    let grew = |e: &Entry| if let Entry::Dir(n, _) = e { d.dirs.iter().find(|x| x.name == *n).map_or(0, |x| x.grew) } else { 0 };
    let es = entries(st);
    if es.is_empty() {
        k.empty(cr, INSET * 2.0 + LIST_W, (list_y(Tab::Space) + H - FOOT) / 2.0, G_FOLDER, "Nothing in here", "Press h to go back up");
    }
    for (n, r) in (st.top[1]..es.len()).take(visible(Tab::Space)).enumerate() {
        let y = list_y(Tab::Space) + n as f64 * ROW1;
        let cy = y + ROW1 / 2.0;
        let s = RowState::of(r == st.sel[1], st.hover == Some(r));
        k.row(cr, INSET, y, LIST_W, ROW1, s);
        let (g, c, name) = look_of(&es[r], k);
        k.i.draw_centered(cr, g, EDGE + 8.0, cy, c);
        let size = size_of(&es[r]);
        let t = human(size);
        k.f.draw(cr, &t, LIST_R - k.f.measure(cr, &t).0, cy, p.text);
        // every bar grows from the same line
        let (bx, bw) = (LIST_R - 172.0, 96.0);
        let share = if d.size > 0 { size as f64 / d.size as f64 } else { 0.0 };
        fill_rounded(cr, bx, cy - 3.0, bw, 6.0, 3.0, if s.lit() { p.surface2 } else { p.surface1 });
        if share > 0.0 {
            fill_rounded(cr, bx, cy - 3.0, (bw * share).max(6.0), 6.0, 3.0, c);
        }
        let grew = grew(&es[r]);
        let gw = if grew > 0 { k.right(cr, &format!("+{}", human(grew)), bx - 12.0, cy, p.peach) + 8.0 } else { 0.0 };
        k.one(cr, 48.0, cy, bx - 48.0 - 12.0 - gw, &name, s);
    }

    // ---- the lit one: what's in it
    let Some(e) = es.get(st.sel[1]) else { return };
    side_head(cr, k, &look_of(e, k).2, &human(size_of(e)));
    let fact = |t: &str| k.s.draw_wrapped(cr, t, (SIDE_X, 163.0), (SIDE_R - SIDE_X, 45.0), k.quiet);
    match e {
        Entry::Dir(n, _) => {
            let Some(sub) = d.dirs.iter().find(|x| x.name == *n) else { return };
            let (about, mut bottom) = (format!("{} · last used {}", files(sub.count), ago(sub.used)), SIDE.1 + SIDE.3 - 12.0);
            match st.scan.as_ref().and_then(|s| s.since) {
                // how it grew comes first, the rest goes under the map
                Some(t) if sub.grew > 0 => {
                    k.s.draw(cr, &format!("{} more than on {}", human(sub.grew), day(t)), SIDE_X, 170.0, p.peach);
                    k.s.draw(cr, &about, SIDE_X, bottom - 5.0, k.quiet);
                    bottom -= 24.0;
                }
                _ => drop(fact(&about)),
            }
            paint_map(cr, k, sub, (SIDE_X, 188.0, SIDE_R - SIDE_X, bottom - 188.0));
        }
        Entry::File(n, _) => drop(fact(&format!("{}/{n}", tilde(&st.cwd)))),
        Entry::Small(..) => drop(fact("Files and folders under 1 MB each. o shows them in Files.")),
    }
}

/// Blocks in a map, at most; what's smaller is one block, "the rest".
const BLOCKS: usize = 12;

/// The blocks of a folder's map, biggest first. A folder that's more than half of it is shown by
/// what's in it, or the map would be one block: "share/pnpm" and "share/nodejs", not "share".
fn blocks(d: &Dir) -> Vec<Entry> {
    fn add<'a>(d: &'a Dir, at: &str, to: &mut Vec<(Entry, Option<&'a Dir>)>) {
        to.extend(d.dirs.iter().map(|x| (Entry::Dir(format!("{at}{}", x.name), x.size), Some(x))));
        to.extend(d.files.iter().map(|(n, s)| (Entry::File(format!("{at}{n}"), *s), None)));
        to.sort_by_key(|e| std::cmp::Reverse(size_of(&e.0)));
    }
    let (mut v, mut rest) = (vec![], d.small);
    add(d, "", &mut v);
    while let Some((Entry::Dir(name, size), Some(sub))) = v.first() {
        if size * 2 <= d.size || sub.dirs.is_empty() && sub.files.is_empty() {
            break;
        }
        let (at, sub) = (format!("{name}/"), *sub);
        v.remove(0);
        rest = (rest.0 + sub.small.0, rest.1 + sub.small.1);
        add(sub, &at, &mut v);
    }
    for (e, _) in v.drain(BLOCKS.min(v.len())..) {
        rest = (rest.0 + 1, rest.1 + size_of(&e));
    }
    let mut v: Vec<Entry> = v.into_iter().map(|e| e.0).collect();
    if rest.1 > 0 {
        v.push(Entry::Small(rest.0, rest.1));
    }
    v
}

/// Fill a box with blocks as big as `sizes`, as square as they get: rows along the shorter side,
/// each taking blocks for as long as that makes them squarer.
fn treemap(sizes: &[u64], (mut x, mut y, mut w, mut h): (f64, f64, f64, f64)) -> Vec<(f64, f64, f64, f64)> {
    let k = w * h / (sizes.iter().sum::<u64>() as f64).max(1.0);
    let areas: Vec<f64> = sizes.iter().map(|&s| s as f64 * k).collect();
    // how far from square the worst block of a row is
    let worst = |row: &[f64], side: f64| {
        let deep = row.iter().sum::<f64>() / side;
        row.iter().map(|a| (a / deep / deep).max(deep * deep / a)).fold(0.0, f64::max)
    };
    let (mut out, mut i) = (vec![], 0);
    while i < areas.len() {
        let side = w.min(h);
        let mut n = 1;
        while i + n < areas.len() && worst(&areas[i..=i + n], side) <= worst(&areas[i..i + n], side) {
            n += 1;
        }
        let deep = areas[i..i + n].iter().sum::<f64>() / side;
        let mut at = 0.0;
        for a in &areas[i..i + n] {
            let long = a / deep;
            out.push(if w >= h { (x, y + at, deep, long) } else { (x + at, y, long, deep) });
            at += long;
        }
        if w >= h {
            (x, w) = (x + deep, w - deep);
        } else {
            (y, h) = (y + deep, h - deep);
        }
        i += n;
    }
    out
}

/// What's in a folder, drawn to size.
fn paint_map(cr: &cairo::Context, k: &Kit, d: &Dir, at: (f64, f64, f64, f64)) {
    let p = &k.p;
    let v = blocks(d);
    if matches!(v[..], [] | [Entry::Small(..)]) {
        k.s.draw_wrapped(cr, "Nothing in it is 1 MB or more.", (at.0, at.1), (at.2, 45.0), k.quiet);
        return;
    }
    let sizes: Vec<u64> = v.iter().map(size_of).collect();
    for (e, (x, y, w, h)) in v.iter().zip(treemap(&sizes, at)) {
        let (c, name) = match e {
            Entry::Dir(n, _) => (p.blue.mix(p.base, 0.74), n.as_str()),
            Entry::File(n, _) => (p.sky.mix(p.base, 0.78), n.as_str()),
            Entry::Small(..) => (p.surface0, "the rest"),
        };
        // 2 px between the blocks, none around them
        let (x1, y1) = (if x > at.0 + 0.5 { x + 1.0 } else { x }, if y > at.1 + 0.5 { y + 1.0 } else { y });
        let (x2, y2) = (if x + w < at.0 + at.2 - 0.5 { x + w - 1.0 } else { x + w }, if y + h < at.1 + at.3 - 0.5 { y + h - 1.0 } else { y + h });
        let (bw, bh) = (x2 - x1, y2 - y1);
        if bw < 2.0 || bh < 2.0 {
            continue;
        }
        fill_rounded(cr, x1, y1, bw, bh, 6.0f64.min(bw / 2.0).min(bh / 2.0), c);
        if bw < 48.0 || bh < 20.0 {
            continue;
        }
        // the whole way to it when that fits, else its own name
        let short = name.rsplit('/').next().unwrap_or(name);
        let t = if k.sb.measure(cr, name).0 <= bw - 16.0 { name } else { short };
        let two = bh >= 40.0;
        k.sb.draw_clipped(cr, t, x1 + 8.0, if two { y1 + 15.0 } else { y1 + bh / 2.0 }, bw - 14.0, p.text);
        if two {
            k.s.draw_clipped(cr, &human(size_of(e)), x1 + 8.0, y1 + 30.0, bw - 14.0, p.subtext0);
        }
    }
}

fn paint_big(cr: &cairo::Context, k: &Kit, st: &St) {
    let p = &k.p;
    let Some(sc) = &st.scan else { return looking(cr, k, st) };
    let (twice, all) = (st.twice(), count(st));
    if all == 0 {
        k.empty(cr, INSET * 2.0 + LIST_W, (list_y(Tab::Big) + H - FOOT) / 2.0, ui::G_CHECK, "No big files", "Nothing of 50 MB or more in your home folder");
        return;
    }
    let name = |b: &BigFile| b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = |b: &BigFile| b.path.parent().map(tilde_path).unwrap_or_default();
    // the captions: of what's at the top now, and between the two
    let sets = st.copies.as_deref().unwrap_or_default();
    let big_caption = |cy: f64| {
        k.caption(cr, EDGE, cy, "50 MB or more");
        k.right(cr, &sc.big.len().to_string(), LIST_R, cy, k.quiet);
    };
    if st.top[2] < twice {
        k.caption(cr, EDGE, PATH_Y, "The same file twice");
        k.right(cr, &format!("{} to win", human(sets.iter().map(|s| storage::to_win(s)).sum())), LIST_R, PATH_Y, k.quiet);
    } else {
        big_caption(PATH_Y);
    }
    for r in (st.top[2]..all).take(visible(Tab::Big)) {
        let y = row_y(st, r);
        let cy = y + ROW / 2.0;
        if r == twice && y > list_y(Tab::Big) {
            big_caption(y - 14.0);
        }
        let s = RowState::of(r == st.sel[2] && !st.side, st.hover == Some(r) || r == st.sel[2]);
        let bg = k.row(cr, INSET, y, LIST_W, ROW, s);
        let (g, c, b, size, sub) = match sets.get(r) {
            Some(set) => (G_FILES, p.peach, &set[0], storage::to_win(set), format!("{} copies", set.len())),
            None => (G_FILE, p.sky, &sc.big[r - twice], sc.big[r - twice].size, folder(&sc.big[r - twice])),
        };
        k.circle(cr, (EDGE + 16.0, cy, 16.0), g, c, bg);
        let size = human(size);
        let sw = k.b.measure(cr, &size).0;
        k.b.draw(cr, &size, LIST_R - sw, cy, p.text);
        k.two(cr, 64.0, cy, LIST_R - sw - 64.0 - 14.0, &name(b), &sub, s);
    }

    // ---- the lit one: its copies, or where it is
    let Some(b) = lit_file(st) else { return };
    let set = st.lit_copies();
    let facts = |mut y: f64, facts: &[(&str, String)]| {
        for (what, t) in facts {
            k.caption(cr, SIDE_X, y, what);
            y += 10.0 + k.f.draw_wrapped(cr, t, (SIDE_X, y + 10.0), (SIDE_R - SIDE_X, 66.0), p.subtext1) + 24.0;
        }
    };
    if set.is_empty() {
        side_head(cr, k, &name(b), &human(b.size));
        facts(180.0, &[("Name", name(b)), ("Folder", folder(b)), ("Last changed", ago(b.modified))]);
    } else {
        let win = human(storage::to_win(set));
        side_head(cr, k, &format!("{} copies of the same file", set.len()), &win);
        let t = if set.len() == 2 { format!("Keep one: the other gives you {win}.") } else { format!("Keep one: the others give you {win}.") };
        k.s.draw_wrapped(cr, &t, (SIDE_X, 163.0), (SIDE_R - SIDE_X, 20.0), p.subtext0);
        let alike = set.iter().all(|f| f.path.file_name() == set[0].path.file_name());
        for (n, r) in (st.ptop..set.len()).take(COPIES).enumerate() {
            let (f, y, goes) = (&set[r], COPY_Y + n as f64 * COPY_ROW, r == st.psel);
            let (w, cy) = (SIDE_R - SIDE_X, y + ROW / 2.0);
            let s = RowState::of(goes, false);
            if goes && st.side {
                k.row(cr, SIDE_X, y, w, ROW, s);
            } else {
                fill_rounded(cr, SIDE_X, y, w, ROW, 8.0, if goes { p.surface0 } else if st.phover == Some(r) { p.base.mix(p.surface0, 0.3) } else { p.base });
            }
            k.i.draw_centered(cr, G_FOLDER, SIDE_X + 22.0, cy, p.blue);
            let (t, c, font) = if goes { ("this one goes", p.peach, &k.sb) } else { ("stays", p.green, &k.s) };
            let tw = font.measure(cr, t).0;
            font.draw(cr, t, SIDE_R - 12.0 - tw, cy, c);
            let when = format!("changed {}{}", ago(f.modified), if r == 0 { " · the oldest" } else { "" });
            k.two(cr, SIDE_X + 42.0, cy, w - 42.0 - tw - 24.0, &folder(f), &if alike { when } else { format!("{} · {when}", name(f)) }, s);
        }
        if set.len() <= 3 {
            facts(COPY_Y + set.len() as f64 * COPY_ROW + 16.0, &[("Name", name(b))]);
        }
        k.scroll_px(cr, SIDE.0 + SIDE.2 + 2.0, COPY_Y, COPIES as f64 * COPY_ROW, st.ptop as f64 * COPY_ROW, set.len() as f64 * COPY_ROW);
    }
    let [open, away] = file_btns();
    k.btn(cr, open, "Open", BtnKind::Plain, st.hot_btn == Some(1), false);
    k.btn(cr, away, "Move to Trash", if st.busy.is_none() { BtnKind::Main } else { BtnKind::Off }, st.hot_btn == Some(2), false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_read_like_home() {
        assert_eq!(tilde(&[]), "~");
        assert_eq!(tilde(&["Dev".into(), "rust".into()]), "~/Dev/rust");
        assert_eq!(tilde_path(&home().join("Downloads/x.iso")), "~/Downloads/x.iso");
        assert_eq!(day(1_000_000_000), "9 September 2001");
        assert_eq!(ago(0), format!("{} years ago", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 86400 / 365));
        assert_eq!((files(1), files(999), files(1_000), files(1_233_199)), ("1 file".into(), "999 files".into(), "1,000 files".into(), "1,233,199 files".into()));
    }

    const RELEASE: &str = "release build";

    fn part(of: &'static str, name: &str, kind: &'static str, size: u64, days: u64, on: bool) -> Part {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        Part { of, name: name.into(), kind, paths: vec![home().join(name)], size, used: now - days * 86400, again: kind != RELEASE, on }
    }

    /// Two projects and two caches, measured.
    fn some() -> St {
        let mut st = St { cleaners: storage::cleaners(), disk: storage::Space { total: 192_000_000_000, used: 49_700_000_000, free: 134_000_000_000 }, ..Default::default() };
        let dir = |name: &str, size, count, dirs, small| Dir { name: name.into(), size, count, dirs, small, used: part("", "", "", 0, 0, false).used, ..Default::default() };
        let mb = 1_000_000;
        let share = dir("share", 8006 * mb, 230_000, vec![dir("pnpm", 3462 * mb, 9, vec![], (0, 0)), dir("nodejs", 2747 * mb, 9, vec![], (0, 0)), dir("claude", 980 * mb, 3, vec![], (0, 0)), dir("filmcraft", 293 * mb, 9, vec![], (0, 0))], (40, 524 * mb));
        let mut local = dir(".local", 8655 * mb, 233_199, vec![share, dir("bin", 572 * mb, 12, vec![], (0, 0)), dir("arke.app", 77 * mb, 3, vec![], (0, 0))], (0, 0));
        let names = [(".cache", 3683), (".config", 2528), (".rustup", 1698), (".npm", 1596), (".cargo", 1472), (".bun", 1247), (".claude", 1115), ("a-folder-with-a-very-long-name", 599), (".claude-mem", 483), ("Videos", 363)];
        local.grew = 1900 * mb;
        let mut dirs = vec![dir("Dev", 10375 * mb, 60_000, vec![], (0, 0)), local];
        dirs.extend(names.map(|(n, s)| dir(n, s * mb, 1, vec![], (0, 0))));
        dirs[8].grew = 310 * mb;
        dirs[9].grew = 599 * mb;
        let big = |p: &str, size| BigFile { path: home().join(p), size: size * mb, modified: part("", "", "", 0, 4, false).used };
        let scan = Scan {
            root: dir("me", 34_000 * mb, 533_540, dirs, (16, 70 * mb)),
            root_path: home(),
            big: vec![big(".local/bin/agy", 370), big(".local/share/claude/versions/2.1.357", 326), big("Downloads/Video/India Group A - Final UPDATEd.mp4", 199)],
            builds: vec![],
            alike: vec![],
            since: Some(part("", "", "", 0, 7, false).used),
            files: 533_540,
        };
        scanned(&mut st, scan, vec![
            part("rust", "Dusk", "test builds", 7100 * mb, 0, true),
            part("rust", "Dusk", RELEASE, 1500 * mb, 0, false),
            part("rust", "Rvim/dist/arch", "test builds", 952 * mb, 4, false),
            part("caches", "mozilla", "", 1129 * mb, 0, false),
            part("caches", "ms-playwright", "", 677 * mb, 2, false),
            part("caches", "ort.pyke.io", "", 112 * mb, 11, false),
        ]);
        for (id, n) in [("pacman", 25), ("aur", 25), ("orphans", 4), ("thumbs", 1), ("temp", 0), ("crash", 0), ("logs", 0), ("trash", 0)] {
            st.relit(|st| st.cleaners.iter_mut().find(|c| c.id == id).unwrap().size = Some(n * mb));
        }
        st
    }

    #[test]
    fn parts_tick_on_their_own() {
        let mut st = some();
        assert_eq!(st.rows().len(), 6, "the empty ones aren't rows");
        assert_eq!(st.ticked(0), (Tick::Some, 7_100_000_000), "some of it, to start with");
        st.side = true;
        side_key(&mut st, Key::Char('j'), false);
        side_key(&mut st, Key::Char(' '), false);
        side_key(&mut st, Key::Char('G'), false);
        side_key(&mut st, Key::Char(' '), false);
        assert_eq!(st.ticked(0), (Tick::All, 9_552_000_000), "the release build when you ask for it");
        side_key(&mut st, Key::Char('h'), false);
        assert!(!st.side);
        tick(&mut st);
        assert_eq!(st.ticked(0), (Tick::No, 0), "the row unticks all in it");
        tick(&mut st);
        assert_eq!(st.ticked(0), (Tick::Some, 8_052_000_000), "and ticks the test builds, not the release build");
        tick_all(&mut st);
        assert_eq!((st.ticked(0).0, st.ticked(1).0), (Tick::Some, Tick::All), "a: the caches too, a release build never");
        assert!(!st.cleaners.iter().any(|c| c.on && ["orphans", "logs", "trash"].contains(&c.id)));
        // a row that empties: the keyboard stays where it was
        st.sel[0] = 3;
        let was = st.lit();
        st.relit(|st| st.cleaners[2].size = Some(0));
        assert_eq!((st.lit(), st.sel[0]), (was, 2));
        // the parts go: back to the list
        (st.sel[0], st.side) = (0, true);
        st.relit(|st| st.parts.clear());
        assert!(!st.side);
    }

    #[test]
    fn thrown_away_goes_to_the_trash() {
        let mut st = some();
        let (home_size, vids) = (st.scan.as_ref().unwrap().root.size, home().join("Videos"));
        st.parts.push(part("rust", "Videos/app", RELEASE, 5_000_000, 0, false));
        st.sum_parts();
        go(&mut st, Tab::Space);
        st.sel[1] = count(&st) - 2;
        assert_eq!(selected_path(&st), Some(vids.clone()));
        assert_eq!(thrown(&mut st, &vids), 363_000_000);
        assert_eq!(st.in_trash(), 363_000_000, "the Trash is a row to clean now");
        assert!(st.parts.iter().all(|p| p.name != "Videos/app") && st.cleaners[0].size == Some(9_552_000_000), "nor is a build in it");
        assert!(!entries(&st).iter().any(|e| matches!(e, Entry::Dir(n, _) if n == "Videos")));
        assert_eq!(st.scan.as_ref().unwrap().root.size, home_size, "it still takes its space");
        light(&mut st, &home().join(".local/share"));
        assert_eq!((tilde(&st.cwd), st.sel[1]), ("~/.local".into(), 0));
        // your own ticks stay when it looks again
        st.parts[1].on = true;
        let (s, parts) = (st.scan.take().unwrap(), some().parts);
        scanned(&mut st, s, parts);
        assert!(st.parts[1].on);
        // the last ones, big files too
        go(&mut st, Tab::Big);
        st.sel[2] = 2;
        let p = selected_path(&st).unwrap();
        thrown(&mut st, &p);
        assert_eq!((count(&st), st.sel[2]), (2, 1));
        // never the Trash itself, nor where your settings are
        for p in [trash::dir(), trash::dir().join("files/x"), home().join(".local/share"), home().join(".config"), home()] {
            assert!(stays(&p).is_some(), "{}", p.display());
        }
        assert_eq!(stays(&vids), None);
    }

    /// Two files that are there more than once.
    fn twins(st: &mut St) {
        let f = |p: &str, size: u64, days| BigFile { path: home().join(p), size: size * 1_000_000, modified: part("", "", "", 0, days, false).used };
        let v = vec![
            vec![f("Videos/India Group A/India Group A - Final UPDATEd.mp4", 199, 6), f("Downloads/Video/India Group A - Final UPDATEd.mp4", 199, 2)],
            vec![f("Dev/a.raw", 12, 9), f("Dev/b/a.raw", 12, 8), f("Dev/b/c with quite a long name/a (1).raw", 12, 7)],
        ];
        st.recopy(|c| *c = Some(v));
    }

    #[test]
    fn of_copies_the_newest_goes_unless_you_pick() {
        let mut st = some();
        go(&mut st, Tab::Big);
        st.sel[2] = 1;
        let lit = selected_path(&st);
        twins(&mut st);
        assert_eq!((st.sel[2], selected_path(&st)), (3, lit), "the keyboard stays on its file when copies are found");
        // the rows, with a caption between the two kinds: each is where a click finds it
        for top in 0..4 {
            st.top[2] = top;
            for r in top..count(&st) {
                assert_eq!(row_at(&st, 100.0, row_y(&st, r) + 1.0), Some(r));
                assert_eq!(row_at(&st, 100.0, row_y(&st, r) + ROW - 1.0), Some(r));
            }
        }
        assert!(list_y(Tab::Big) + visible(Tab::Big) as f64 * ROW + GAP <= list_bottom(Tab::Big), "and the last still fits");
        (st.sel[2], st.top[2]) = (1, 0);
        follow(&mut st);
        assert_eq!(selected_path(&st), Some(home().join("Dev/b/c with quite a long name/a (1).raw")), "the newest");
        st.side = true;
        side_key(&mut st, Key::Char('g'), false);
        follow(&mut st);
        let oldest = selected_path(&st).unwrap();
        assert_eq!(oldest, home().join("Dev/a.raw"));
        // they aren't really there, so nothing may move
        throw(&mut st);
        assert!(st.thrown.is_empty() && st.note.as_ref().unwrap().1);
        thrown(&mut st, &oldest);
        assert_eq!((st.twice(), st.lit_copies().len()), (2, 2), "two left: still twice");
        let next = selected_path(&st).unwrap();
        thrown(&mut st, &next);
        follow(&mut st);
        assert_eq!((st.twice(), st.side, st.sel[2]), (1, false, 1), "one left: no copies, the keyboard back on the list");
        assert_eq!(selected_path(&st), Some(home().join(".local/bin/agy")));
        assert!(st.lit_parts().is_empty(), "Space never ticks something on another tab");
    }

    #[test]
    fn map_is_to_size() {
        let at = (10.0, 20.0, 356.0, 368.0);
        for sizes in [&[3462, 2747, 980, 572, 293, 200, 185, 77, 139][..], &[5], &[1, 1, 1, 1], &[1_000_000, 1], &[]] {
            let v = treemap(sizes, at);
            let (all, sum) = (at.2 * at.3, sizes.iter().sum::<u64>() as f64);
            assert_eq!(v.len(), sizes.len());
            for (i, (&(x, y, w, h), &s)) in v.iter().zip(sizes).enumerate() {
                assert!((w * h - all * s as f64 / sum).abs() < 0.01, "as big as its size");
                assert!(x >= at.0 - 0.01 && y >= at.1 - 0.01 && x + w <= at.0 + at.2 + 0.01 && y + h <= at.1 + at.3 + 0.01, "inside the box");
                for &(a, b, c, d) in &v[..i] {
                    assert!(x + 0.01 >= a + c || a + 0.01 >= x + w || y + 0.01 >= b + d || b + 0.01 >= y + h, "no two overlap");
                }
            }
        }
        // what's more than half is shown by what's in it, and nothing gets lost
        let st = some();
        let local = st.scan.as_ref().unwrap().root.at(&[".local".into()]).unwrap();
        let v = blocks(local);
        assert!(matches!(&v[0], Entry::Dir(n, _) if n == "share/pnpm"), "not one big `share`");
        assert!(v.iter().any(|e| matches!(e, Entry::Dir(n, _) if n == "bin")));
        assert_eq!(v.iter().map(size_of).sum::<u64>(), 8655 * 1_000_000);
    }

    #[test]
    fn rows_fit() {
        for t in [Tab::Clean, Tab::Space, Tab::Big] {
            assert!(visible(t) >= 7, "at least 7 rows on {}", t as usize);
        }
        assert!(PART_Y + PARTS as f64 * ROW1 <= SIDE.1 + SIDE.3);
    }

    /// Every view, in both themes: DUSK_STORAGE_PNG=dir cargo test -p dusk-pick storage::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_STORAGE_PNG") else { return };
        for theme in ["mocha", "manhattan"] {
            let k = Kit::new(&Config { theme: theme.into(), ..Config::load() });
            let save = |name: &str, st: &St| {
                let s = x::new_surface(W as u16, H as u16);
                paint(&cairo::Context::new(&s).unwrap(), &k, st).unwrap();
                s.write_to_png(&mut std::fs::File::create(format!("{out}/{theme}-{name}.png")).unwrap()).unwrap();
            };
            save("0-looking", &St { cleaners: storage::cleaners(), busy: Some("Looking".into()), files_seen: 212_000, disk: some().disk, ..Default::default() });
            let mut st = some();
            save("1-clean", &st);
            (st.sel[0], st.side, st.psel) = (1, true, 1);
            save("2-side", &st);
            (st.side, st.on_btn, st.armed) = (false, true, Some(Ask::Clean));
            save("3-armed", &st);
            let mut st = some();
            go(&mut st, Tab::Space);
            st.sel[1] = 1;
            save("4-space", &st);
            st.sel[1] = 11;
            follow(&mut st);
            st.thrown = vec![(home().join("Videos"), home().join("x"))];
            st.say(in_trash_now("Video", 199_000_000), false);
            save("5-thrown", &st);
            st.armed = Some(Ask::Empty);
            save("5-empty", &st);
            let mut st = some();
            go(&mut st, Tab::Big);
            st.sel[2] = 2;
            save("6-big", &st);
            twins(&mut st);
            st.sel[2] = 0;
            follow(&mut st);
            save("6-twice", &st);
            (st.sel[2], st.side) = (1, true);
            follow(&mut st);
            save("6-twice-side", &st);
            let mut st = some();
            st.relit(|st| {
                st.parts.clear();
                st.cleaners.iter_mut().for_each(|c| c.size = Some(0));
            });
            st.say("Freed 1.2 GB", false);
            save("7-nothing", &st);
        }
    }
}
