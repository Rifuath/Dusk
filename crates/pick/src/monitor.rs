//! System monitor (the bar's CPU / memory pill, mod+m): CPU, memory, graphics and network as
//! four tiles, the last minute of the chosen one as a graph, and one list of every app with
//! what it uses of all four. The lit app's part of the graph is filled in. Measures once a
//! second, only while it's open.
//!
//!   1-4 h l Tab   choose what to look at (and sort by)      j k g G   move between the apps
//!   x x           end the lit app (asks it to quit; the desktop's own programs can't be)
//!   x             once more when it's still there after 3 seconds: force it
//!   ⏎             go to the lit app's window                 /         find an app by name
//!   b             open btop in the terminal                 q Esc     close
//!
//! `dusk-pick monitor memory` opens it on memory.

use crate::{list::draw_marked, sources};
use crate::{place, Args};
use dusk_core::monitor::{self, rate, App, Sample, Sampler, CPU, GPU, MEM, NET};
use dusk_core::storage::human;
use dusk_core::ui::{self, FieldState, Kit, RowState, EDGE, FIELD, G_ALERT, G_SEARCH, INSET};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::{glyphs, i3, Config, Palette, Rgb};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 600.0;
const H: f64 = 644.0;
const GAP: f64 = 8.0;
/// The four tiles.
const TILE_W: f64 = (W - INSET * 2.0 - GAP * 3.0) / 4.0;
const TILE_H: f64 = 88.0;
/// The graph of the chosen one, the names under it, and the facts at its right.
const GRAPH: (f64, f64, f64, f64) = (EDGE, 184.0, 344.0, 88.0);
const LEGEND: f64 = 290.0;
const FACTS: f64 = 432.0;
/// The list: its captions, its rows, and where its four columns end.
const HEAD: f64 = 322.0;
const LIST: f64 = 344.0;
const ROW: f64 = 36.0;
const SHOWN: usize = 7;
const COLS: [f64; 4] = [352.0, 428.0, 504.0, W - EDGE];
const COL_W: f64 = 76.0;
/// The search field, over the caption.
const FIELD_W: f64 = 252.0;

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("⏎", "go to its window"), ("h/l", "what to look at"), ("Tab", "the next of the four"), ("g/G", "first, last")]),
    ("System", &[("1", "CPU"), ("2", "memory"), ("3", "graphics"), ("4", "network"), ("/", "find an app"), ("x", "quit it (twice), force"), ("b", "open btop")]),
    ("Anywhere", ui::ANYWHERE),
];

/// Seconds of history in the graphs.
const KEEP: usize = 60;
/// The list is sorted by the average of this many seconds, and stands still this long after
/// you moved in it: the app under your finger is the one you meant.
const CALM: usize = 5;
const STILL: Duration = Duration::from_secs(3);

const G_CHIP: &str = "\u{f061a}";
const G_DOWN: &str = "\u{f0140}";
const WHAT: [(&str, &str); 4] = [("CPU", "\u{f0ee0}"), ("Memory", "\u{f035b}"), ("Graphics", "\u{f08ae}"), ("Network", "\u{f06f3}")];
/// Less than this is nothing: it isn't shown, and doesn't move an app up the list.
const LEAST: [f64; 4] = [0.05, 1.0, 0.05, 100.0];
/// The temperature's place in `St::all`, after the four.
const TEMP: usize = 4;
/// From here on it's hot, °C.
const HOT: f64 = 90.0;

enum Msg {
    X(Event),
    Sample(Box<Sample>),
}

#[derive(Default)]
struct St {
    s: Option<Sample>,
    /// Every app, in the order shown.
    apps: Vec<App>,
    /// The last minute: of everything (the four, then the temperature), and of each app.
    all: [VecDeque<f64>; 5],
    part: HashMap<String, VecDeque<[f64; 4]>>,
    /// What we look at and sort by.
    m: usize,
    /// The lit app's name. None: whichever is first.
    sel: Option<String>,
    /// Only apps with this in their name, and whether it's being typed.
    q: String,
    typing: bool,
    top: usize,
    hover: Option<usize>,
    moved: Option<Instant>,
    /// The app asked about with x.
    armed: Option<String>,
    quitting: Option<Quit>,
    note: Option<(String, bool, Instant)>,
    /// The windows there are: whose they are and what i3 calls them, the last used first.
    windows: Vec<(u32, i64)>,
    /// A program's name as its launcher entry has it: "firefox" -> "Firefox".
    names: HashMap<String, String>,
}

/// An app that was asked to quit.
struct Quit {
    name: String,
    asked: Vec<monitor::Asked>,
    at: Instant,
    /// Time's up and it's still there: x forces it.
    stuck: bool,
}

/// How long an app gets to quit before we offer to force it.
const PATIENCE: Duration = Duration::from_secs(3);

fn push<T>(q: &mut VecDeque<T>, v: T) {
    if q.len() == KEEP {
        q.pop_front();
    }
    q.push_back(v);
}

impl St {
    /// The apps shown: all, or those found.
    fn list(&self) -> Vec<&App> {
        let q = self.q.trim().to_lowercase();
        self.apps.iter().filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q) || self.called(&a.name).to_lowercase().contains(&q)).collect()
    }

    /// The lit row of them.
    fn at(&self) -> usize {
        self.sel.as_ref().and_then(|n| self.list().iter().position(|a| a.name == *n)).unwrap_or(0)
    }

    fn lit(&self) -> Option<&App> {
        self.list().get(self.at()).copied()
    }

    /// Another search: the first one found is lit.
    fn find(&mut self, q: String) {
        (self.q, self.sel, self.top) = (q, None, 0);
    }

    /// Done typing: keep what was found (`all`: show every app again), with the lit one lit.
    fn found(&mut self, all: bool) {
        self.typing = false;
        self.sel = self.lit().map(|a| a.name.clone());
        if all || self.sel.is_none() {
            self.q.clear();
        }
        self.show();
    }

    fn called<'a>(&'a self, app: &'a str) -> &'a str {
        self.names.get(app).map_or(app, String::as_str)
    }

    /// The lit app's window (i3's id), the one last used.
    fn window(&self) -> Option<i64> {
        let pids = &self.lit()?.pids;
        self.windows.iter().find(|w| pids.contains(&w.0)).map(|w| w.1)
    }

    /// The lit app wouldn't quit.
    fn stuck(&self) -> Option<&Quit> {
        self.quitting.as_ref().filter(|q| q.stuck && self.lit().is_some_and(|a| a.name == q.name))
    }

    /// Has the app that was asked to quit done so?
    fn check_quit(&mut self, now: Instant, still_there: impl Fn(&[monitor::Asked]) -> bool) {
        let Some(q) = &mut self.quitting else { return };
        if still_there(&q.asked) {
            q.stuck = now.duration_since(q.at) >= PATIENCE;
        } else {
            let t = format!("{} has quit", self.names.get(&q.name).unwrap_or(&q.name));
            self.note = Some((t, false, now));
            self.quitting = None;
        }
    }

    /// The app in row `i`, or in the last one.
    fn row_name(&self, i: usize) -> Option<String> {
        let list = self.list();
        list.get(i.min(list.len().saturating_sub(1))).map(|a| a.name.clone())
    }

    /// Light row `i`.
    fn go(&mut self, i: usize) {
        self.moved = Some(Instant::now());
        self.sel = self.row_name(i);
        self.show();
    }

    /// Look at another of the four. An app you picked stays lit.
    fn look(&mut self, m: usize) {
        if m != self.m {
            self.m = m;
            self.sort();
            self.top = 0;
            self.show();
        }
    }

    /// Scroll the lit row into view.
    fn show(&mut self) {
        let i = self.at();
        self.top = self.top.min(i).max((i + 1).saturating_sub(SHOWN));
    }

    /// The most used first; where that says nothing, by CPU, then by memory.
    fn sort(&mut self) {
        let St { apps, part, m, .. } = self;
        let mean = |a: &App, m: usize| {
            let v = match part.get(&a.name) {
                Some(q) if !q.is_empty() => q.iter().rev().take(CALM).map(|u| u[m]).sum::<f64>() / q.len().min(CALM) as f64,
                _ => a.uses[m],
            };
            if v < LEAST[m] { 0.0 } else { v }
        };
        apps.sort_by(|a, b| [*m, CPU, MEM].iter().map(|&i| mean(b, i).total_cmp(&mean(a, i))).find(|o| o.is_ne()).unwrap_or_else(|| a.name.cmp(&b.name)));
    }

    /// A new second. The first sample knows only memory: it's shown, but isn't history yet.
    fn add(&mut self, mut s: Sample, now: Instant) {
        let apps = std::mem::take(&mut s.apps);
        if self.s.is_some() {
            for (q, v) in self.all.iter_mut().zip([s.cpu, s.mem_used as f64, s.gpu.unwrap_or(0.0), s.rx + s.tx, s.temp.unwrap_or(0) as f64]) {
                push(q, v);
            }
            for a in &apps {
                self.part.entry(a.name.clone()).or_default();
            }
            for (name, q) in &mut self.part {
                push(q, apps.iter().find(|a| a.name == *name).map_or([0.0; 4], |a| a.uses));
            }
            self.part.retain(|_, q| q.iter().flatten().any(|v| *v > 0.0));
        }
        self.s = Some(s);

        let row = self.at();
        let in_view = (self.top..self.top + SHOWN).contains(&row);
        let old = std::mem::replace(&mut self.apps, apps);
        if self.armed.is_some() || self.quitting.is_some() || self.moved.is_some_and(|t| now.duration_since(t) < STILL) {
            // as it was; new ones at the end
            self.sort();
            self.apps.sort_by_key(|a| old.iter().position(|o| o.name == a.name).unwrap_or(usize::MAX));
        } else {
            self.sort();
        }
        // the lit one is gone: the one that took its place
        if self.sel.as_ref().is_some_and(|n| self.apps.iter().all(|a| a.name != *n)) {
            self.sel = self.row_name(row);
        }
        self.top = self.top.min(self.list().len().saturating_sub(SHOWN));
        if in_view {
            self.show();
        }
        if self.note.as_ref().is_some_and(|n| now.duration_since(n.2) > Duration::from_secs(5)) {
            self.note = None;
        }
    }

    /// All of measure `m` there is: 100 %, the memory, or the most traffic of the last minute.
    fn full(&self, m: usize) -> f64 {
        match m {
            MEM => self.s.as_ref().map_or(1.0, |s| s.mem_total.max(1) as f64),
            NET => self.all[NET].iter().copied().fold(100_000.0, f64::max) * 1.15,
            _ => 100.0,
        }
    }

    /// How serious a share of the CPU or the memory is, with the bar's limits: 0, 1 (high), 2.
    fn level(m: usize, pct: f64) -> u8 {
        let high = match m {
            CPU => 70.0,
            MEM => 80.0,
            _ => return 0,
        };
        (pct >= high) as u8 + (pct >= 90.0) as u8
    }

    /// What's wrong, the worst first, and how bad (1, 2). A moment isn't trouble: CPU and heat
    /// have to last 3 seconds.
    fn trouble(&self) -> Option<(String, u8)> {
        let s = self.s.as_ref()?;
        let steady = |i: usize| {
            let q = &self.all[i];
            if q.len() < 3 { 0.0 } else { q.iter().rev().take(3).copied().fold(f64::MAX, f64::min) }
        };
        let mem = St::level(MEM, s.mem_used as f64 / s.mem_total.max(1) as f64 * 100.0);
        let cpu = St::level(CPU, steady(CPU));
        let (what, m, bad) = if mem == 2 {
            ("Memory is nearly full".to_string(), MEM, 2)
        } else if steady(TEMP) >= HOT {
            (format!("The CPU is hot, {} °C", s.temp.unwrap_or(0)), CPU, 2)
        } else if cpu == 2 {
            ("The CPU is working flat out".to_string(), CPU, 2)
        } else if mem == 1 {
            ("Memory is filling up".to_string(), MEM, 1)
        } else if cpu == 1 {
            ("The CPU is busy".to_string(), CPU, 1)
        } else {
            return None;
        };
        let most = self.apps.iter().max_by(|a, b| a.uses[m].total_cmp(&b.uses[m]))?;
        Some((format!("{what}: {} uses the most", self.called(&most.name)), bad))
    }
}

/// What's under the pointer.
#[derive(PartialEq, Debug)]
enum Spot {
    /// A tile, or the caption of its column.
    What(usize),
    Search,
    Row(usize),
}

fn tile_x(i: usize) -> f64 {
    INSET + i as f64 * (TILE_W + GAP)
}

/// `n`: how many rows are drawn.
fn spot(x: f64, y: f64, n: usize) -> Option<Spot> {
    if (ui::TOP..ui::TOP + TILE_H).contains(&y) {
        return (0..4).find(|&i| (tile_x(i)..tile_x(i) + TILE_W).contains(&x)).map(Spot::What);
    }
    if (HEAD - FIELD / 2.0..HEAD + FIELD / 2.0).contains(&y) {
        if (EDGE..EDGE + FIELD_W).contains(&x) {
            return Some(Spot::Search);
        }
        return COLS.iter().position(|c| (c - COL_W..*c).contains(&x)).map(Spot::What);
    }
    if y >= LIST && (INSET..W - INSET).contains(&x) {
        return Some(((y - LIST) / ROW) as usize).filter(|r| *r < n).map(Spot::Row);
    }
    None
}

fn open_btop(cfg: &Config) {
    let on_path = |b: &str| dusk_core::updates::has(b);
    let tool = if on_path("btop") || !on_path("htop") { "btop" } else { "htop" };
    let _ = std::process::Command::new(&cfg.terminal).args(["-e", tool]).spawn();
}

/// Whose windows there are. None can open while this popup has the keyboard: asked once.
fn windows(xc: &Xc) -> Vec<(u32, i64)> {
    let tree = i3::I3::connect().and_then(|mut c| c.tree());
    tree.map(|t| i3::windows_mru(&t).iter().filter_map(|(w, _)| Some((xc.window_pid(w.xid)?, w.id))).collect()).unwrap_or_default()
}

fn uptime() -> String {
    let s: f64 = std::fs::read_to_string("/proc/uptime").ok().and_then(|t| t.split_whitespace().next()?.parse().ok()).unwrap_or(0.0);
    let m = (s / 60.0) as u64;
    match m {
        0..=59 => format!("up {m} min"),
        60..=1439 => format!("up {} h {} min", m / 60, m % 60),
        _ => format!("up {} days", m / 1440),
    }
}

/// Programs by the name in their launcher entry, where the two are alike: an entry that starts
/// something through python or a shell mustn't name every python program.
fn launcher_names(p: &Palette) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for it in sources::load(sources::Kind::Apps, p) {
        let Some(program) = it.id.split_whitespace().next().and_then(|e| e.trim_matches('"').rsplit('/').next()) else { continue };
        let (a, b) = (program.to_lowercase(), it.label.to_lowercase());
        if a.contains(&b) || b.contains(&a) {
            names.entry(program.to_string()).or_insert(it.label);
        }
    }
    names
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let rect = place(&xc, cfg, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk monitor")?;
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
    // the measuring: memory at once, the rest soon, then once a second until the popup goes
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let (mut s, first) = Sampler::start();
            let mut next = Some(first);
            let mut wait = Duration::from_millis(400);
            while tx.send(Msg::Sample(Box::new(next.take().unwrap_or_else(|| s.sample())))).is_ok() {
                std::thread::sleep(wait);
                wait = Duration::from_secs(1);
            }
        });
    }
    // where the bar was clicked; else memory when that's the trouble, else the CPU
    let asked = args.files.first().map(|f| if f == "memory" { MEM } else { CPU });
    let mut st = St { m: asked.unwrap_or(CPU), names: launcher_names(&k.p), windows: windows(&xc), ..Default::default() };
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
    let mut btop = false;
    let mut go_to = None;
    loop {
        let msg = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => continue,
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
            Msg::Sample(s) => {
                let first = st.s.is_none();
                st.add(*s, Instant::now());
                st.check_quit(Instant::now(), monitor::still_there);
                if first && asked.is_none() && st.trouble().is_some() {
                    st.look(MEM);
                }
            }
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let armed = st.armed.take();
                let at = st.at();
                match keymap.lookup(e.detail, e.state) {
                    (key, ctrl) if st.typing => type_key(&mut st, key, ctrl),
                    (Key::Char('/'), _) => st.typing = true,
                    // Esc keeps the app that was about to quit, or didn't
                    (Key::Escape, _) if armed.is_some() => {}
                    (Key::Escape, _) if st.stuck().is_some() => st.quitting = None,
                    // back to every app first
                    (Key::Escape, _) if !st.q.is_empty() => st.found(true),
                    (Key::Escape | Key::Char('q'), _) | (Key::Char('c' | '['), true) => break,
                    (Key::Char('?'), _) => k.open_help(&xc, win, "System", KEYS)?,
                    (Key::Char('b'), false) => {
                        btop = true;
                        break;
                    }
                    // the key line says so when it has none
                    (Key::Enter, _) => {
                        go_to = st.window();
                        if go_to.is_some() {
                            break;
                        }
                    }
                    (Key::Char(c @ '1'..='4'), _) => st.look(c as usize - '1' as usize),
                    (Key::Char('l') | Key::Right, _) => st.look((st.m + 1).min(3)),
                    (Key::Char('h') | Key::Left, _) => st.look(st.m.saturating_sub(1)),
                    (Key::Tab, _) => st.look((st.m + 1) % 4),
                    (Key::Char('d'), true) | (Key::PageDown, _) => st.go(at + SHOWN),
                    (Key::Char('u'), true) | (Key::PageUp, _) => st.go(at.saturating_sub(SHOWN)),
                    (Key::Char('j') | Key::Down, _) => st.go(at + 1),
                    (Key::Char('k') | Key::Up, _) => st.go(at.saturating_sub(1)),
                    // whichever is first, from now on
                    (Key::Char('g') | Key::Home, _) => (st.sel, st.top, st.moved) = (None, 0, None),
                    (Key::Char('G') | Key::End, _) => st.go(usize::MAX),
                    (Key::Char('x') | Key::Delete, false) => press_end(&mut st, armed),
                    _ => {}
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes
                }
                match (e.detail, spot(x, y, st.list().len().min(SHOWN))) {
                    (4, _) => st.top = st.top.saturating_sub(2),
                    (5, _) => st.top = (st.top + 2).min(st.list().len().saturating_sub(SHOWN)),
                    (1, Some(Spot::What(m))) => {
                        st.armed = None;
                        st.look(m);
                    }
                    (1, Some(Spot::Search)) => (st.armed, st.typing) = (None, true),
                    (b @ (1 | 3), Some(Spot::Row(r))) => {
                        let armed = st.armed.take();
                        // a click lights it, a second one is Enter
                        if b == 1 && armed.is_none() && st.sel.is_some() && st.at() == st.top + r {
                            go_to = st.window();
                            if go_to.is_some() {
                                break;
                            }
                        }
                        st.typing = false;
                        st.go(st.top + r);
                        // right-click: end it (asks first, like x)
                        if b == 3 {
                            press_end(&mut st, armed);
                        }
                    }
                    _ => {}
                }
            }
            Msg::X(Event::MotionNotify(e)) => {
                let row = match spot(e.event_x as f64, e.event_y as f64, st.list().len().min(SHOWN)) {
                    Some(Spot::Row(r)) => Some(r),
                    _ => None,
                };
                // aiming at a row counts as moving too
                if row.is_some() {
                    st.moved = Some(Instant::now());
                }
                if row == st.hover {
                    continue;
                }
                st.hover = row;
            }
            _ => continue,
        }
        draw(&st)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if btop {
        open_btop(cfg);
    }
    if let Some(id) = go_to {
        i3::I3::connect()?.command(&format!("[con_id={id}] focus"))?;
    }
    Ok(())
}

/// A key while the search is typed.
fn type_key(st: &mut St, key: Key, ctrl: bool) {
    let mut q = st.q.clone();
    match key {
        Key::Escape => return st.found(true),
        Key::Char('c' | '[') if ctrl => return st.found(true),
        Key::Backspace if q.is_empty() => return st.found(true),
        Key::Enter => return st.found(false),
        Key::Down => return st.go(st.at() + 1),
        Key::Char('n') if ctrl => return st.go(st.at() + 1),
        Key::Up => return st.go(st.at().saturating_sub(1)),
        Key::Char('p') if ctrl => return st.go(st.at().saturating_sub(1)),
        Key::Tab => return st.look((st.m + 1) % 4),
        Key::Backspace => drop(q.pop()),
        Key::Char('u') if ctrl => q.clear(),
        Key::Char(c) if !ctrl => q.push(c),
        _ => return,
    }
    st.find(q);
}

/// x on an app: the first press asks, the second asks the app to quit, and once it had its
/// time a third forces it.
fn press_end(st: &mut St, armed: Option<String>) {
    let Some(app) = st.lit().cloned() else { return };
    let name = st.called(&app.name).to_string();
    let now = Instant::now();
    if monitor::essential(&app.name) {
        st.note = Some((format!("{name} is part of the desktop: it stays"), true, now));
        return;
    }
    // it stays lit, whatever the list does meanwhile
    st.sel = Some(app.name.clone());
    if let Some(q) = st.quitting.as_mut().filter(|q| q.name == app.name) {
        if q.stuck {
            monitor::force(&q.asked);
        }
        // forced or not, it gets its time (again): a held-down x never forces anything
        (q.at, q.stuck) = (now, false);
        return;
    }
    if armed.as_ref() != Some(&app.name) {
        st.note = None;
        st.armed = Some(app.name);
        return;
    }
    let asked = monitor::end(&app);
    if asked.is_empty() {
        st.note = Some((format!("Couldn't end {name}: it isn't yours"), true, now));
    } else {
        st.note = None;
        st.quitting = Some(Quit { name: app.name, asked, at: now, stuck: false });
    }
}

// ---------------------------------------------------------------- drawing

fn colour(p: &Palette, m: usize) -> Rgb {
    [p.blue, p.green, p.mauve, p.peach][m]
}

/// "4.2 %", "12 %", "1.2 GB", "62 KB/s"; nothing for next to nothing.
fn amount(m: usize, v: f64) -> String {
    match m {
        _ if v < LEAST[m] => String::new(),
        MEM => human(v as u64),
        NET => rate(v),
        _ if v < 9.95 => format!("{v:.1} %"),
        _ => format!("{v:.0} %"),
    }
}

/// `vals` (the newest at the right) scaled to `max`: an area, a line, or both.
fn graph(cr: &cairo::Context, (x0, y0, w, h): (f64, f64, f64, f64), vals: &[f64], max: f64, fill: Option<Rgb>, line: Option<Rgb>) {
    if vals.is_empty() {
        return;
    }
    let step = w / (KEEP - 1) as f64;
    let start = x0 + w - step * (vals.len() - 1) as f64;
    cr.new_path();
    for (i, v) in vals.iter().enumerate() {
        cr.line_to(start + step * i as f64, y0 + h - (v / max).clamp(0.0, 1.0) * (h - 2.0) - 1.0);
    }
    if let Some(c) = fill {
        let path = cr.copy_path().ok();
        cr.line_to(x0 + w, y0 + h);
        cr.line_to(start, y0 + h);
        cr.close_path();
        x::set(cr, c);
        let _ = cr.fill();
        if let Some(pa) = path {
            cr.append_path(&pa);
        }
    }
    if let Some(c) = line {
        x::set(cr, c);
        cr.set_line_width(1.5);
        cr.set_line_join(cairo::LineJoin::Round);
        let _ = cr.stroke();
    }
    cr.new_path();
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    // the second sample is the first that knows more than memory
    let known = st.s.as_ref().filter(|_| !st.all[CPU].is_empty());
    let trouble = st.trouble();
    let calm = match (&trouble, known) {
        (Some(_), _) => "",
        (_, None) => "Measuring…",
        _ => "All calm",
    };
    k.head(cr, W, G_CHIP, p.accent, "System", calm, &uptime());
    let bad = |level: u8| [p.text, p.peach, p.red][level as usize];
    if let Some((t, level)) = &trouble {
        k.f.draw_centered(cr, G_ALERT, 78.0, 49.0, bad(*level));
        k.s.draw_clipped(cr, t, 90.0, 49.0, W - EDGE - 90.0, bad(*level));
    }

    // ---- the four, outlined; the chosen one in its own colour
    for (i, (name, glyph)) in WHAT.iter().enumerate() {
        let (x0, y0, c) = (tile_x(i), ui::TOP, colour(p, i));
        let on = i == st.m;
        k.edge(cr, x0, y0, TILE_W, TILE_H, 8.0, if on { c } else { p.surface1 }, 1.0);
        let (l, r) = (x0 + 12.0, x0 + TILE_W - 12.0);
        k.i.draw_centered(cr, glyph, l + 7.0, y0 + 18.0, c);
        (if on { &k.b } else { &k.f }).draw(cr, name, l + 22.0, y0 + 18.0, if on { p.text } else { p.subtext0 });
        k.right(cr, &(i + 1).to_string(), r, y0 + 18.0, k.quiet);
        let pct = match (i, &st.s) {
            (MEM, Some(s)) => Some(s.mem_used as f64 / s.mem_total.max(1) as f64 * 100.0),
            (CPU, _) => known.map(|s| s.cpu),
            (GPU, _) => known.and_then(|s| s.gpu),
            _ => None,
        };
        let value = match (i, pct, known) {
            (_, Some(v), _) => format!("{v:.0} %"),
            (NET, _, Some(s)) => rate(s.rx + s.tx),
            (_, _, Some(_)) => "—".to_string(),
            _ => "…".to_string(),
        };
        let level = pct.map_or(0, |v| St::level(i, v));
        k.n.draw(cr, &value, l, y0 + 43.0, bad(level));
        if level > 0 {
            k.i.draw_centered(cr, G_ALERT, r - 7.0, y0 + 43.0, bad(level));
        }
        fill_rounded(cr, l, y0 + 77.0, r - l, 1.0, 0.0, p.surface0);
        let line: Vec<f64> = st.all[i].iter().copied().collect();
        graph(cr, (l, y0 + 59.0, r - l, 18.0), &line, st.full(i), Some(c.mix(p.base, 0.78)), Some(c));
    }

    big(cr, k, st);
    facts(cr, k, st, known);
    list(cr, k, st);

    // ---- the key line
    if st.typing {
        k.foot_mode(cr, W, H, ("SEARCH", p.green), &format!("{} of {}", st.list().len(), st.apps.len()), &[("⏎", "done"), ("Esc", "all apps")]);
    } else if let Some((t, err, _)) = &st.note {
        k.foot(cr, W, H, t, if *err { p.peach } else { p.green }, &[("?", "all keys")]);
    } else if let Some(name) = &st.armed {
        let frees = st.lit().map(|a| amount(MEM, a.uses[MEM])).filter(|t| !t.is_empty()).map(|t| format!(", frees about {t}")).unwrap_or_default();
        k.foot(cr, W, H, &format!("Press again to quit {}{frees}", st.called(name)), p.red, &[("x", "quit it"), ("Esc", "keep")]);
    } else if st.stuck().is_some() {
        k.foot(cr, W, H, "Still running. Forcing it loses unsaved work", p.red, &[("x", "force it"), ("Esc", "leave it")]);
    } else if let Some(q) = st.quitting.as_ref().filter(|q| st.lit().is_some_and(|a| a.name == q.name)) {
        k.foot(cr, W, H, &format!("Asked {} to quit…", st.called(&q.name)), p.green, &[("?", "all keys")]);
    } else {
        let (left, c) = match st.lit() {
            Some(a) if st.window().is_some() => (format!("Go to {}", st.called(&a.name)), p.accent),
            Some(a) => (format!("{} runs in the background", st.called(&a.name)), k.quiet),
            None => (String::new(), k.quiet),
        };
        k.foot(cr, W, H, &left, c, &[("x", "quit it"), ("/", "search"), ("b", "btop"), ("?", "all keys")]);
    }
    Ok(())
}

/// The last minute of the chosen one, with the lit app's part of it.
fn big(cr: &cairo::Context, k: &Kit, st: &St) {
    let (p, m) = (&k.p, st.m);
    let (c, full) = (colour(p, m), st.full(m));
    let (x0, y0, w, h) = GRAPH;
    let scale = |v: f64| match m {
        MEM => human(v as u64),
        NET => rate(v),
        _ => format!("{v:.0} %"),
    };
    for (share, y, text_y) in [(1.0, y0, 5.0), (0.5, y0 + h / 2.0, 0.0), (0.0, y0 + h - 1.0, -4.0)] {
        fill_rounded(cr, x0, y, w, 1.0, 0.0, p.surface0);
        let t = if share == 0.0 { "0".to_string() } else { scale(full * share) };
        k.s.draw(cr, &t, x0 + w + 6.0, y + text_y, k.quiet);
    }
    let all: Vec<f64> = st.all[m].iter().copied().collect();
    if all.is_empty() {
        k.s.draw(cr, "Measuring…", x0, LEGEND, k.quiet);
        return;
    }
    let (rest, own) = (c.mix(p.base, 0.78), c.mix(p.base, 0.45));
    graph(cr, GRAPH, &all, full, Some(rest), None);
    let mut x = x0;
    let mut name = |t: &str, f: &x::Font, swatch: Rgb, c: Rgb| {
        fill_rounded(cr, x, LEGEND - 4.0, 8.0, 8.0, 2.0, swatch);
        x += 14.0 + f.draw_clipped(cr, t, x + 14.0, LEGEND, 104.0, c) + 16.0;
    };
    match st.lit().and_then(|a| Some((a, st.part.get(&a.name)?))) {
        Some((a, q)) => {
            // measured at slightly different moments: a part is never more than all of it
            let part: Vec<f64> = q.iter().zip(&all[all.len() - q.len().min(all.len())..]).map(|(u, a)| u[m].min(*a)).collect();
            graph(cr, GRAPH, &part, full, Some(own), None);
            name(st.called(&a.name), &k.sb, own, p.subtext1);
            name("everything else", &k.s, rest, k.quiet);
        }
        None => name("everything", &k.s, rest, k.quiet),
    }
    graph(cr, GRAPH, &all, full, None, Some(c));
    k.right(cr, "the last minute", x0 + w, LEGEND, k.quiet);
}

/// What there is to say about the chosen one, at the graph's right.
fn facts(cr: &cairo::Context, k: &Kit, st: &St, known: Option<&Sample>) {
    let Some(s) = &st.s else { return };
    let (p, c) = (&k.p, colour(&k.p, st.m));
    let (w, y0) = (W - EDGE - FACTS, GRAPH.1);
    // under the picture, when there is one
    let mut cy = y0 + [46.0, 28.0, 4.0, 4.0][st.m];
    let mut say = |swatch: Option<Rgb>, name: &str, value: &str, c: Rgb| {
        if let Some(s) = swatch {
            fill_rounded(cr, FACTS, cy - 4.0, 8.0, 8.0, 2.0, s);
        }
        k.s.draw(cr, name, FACTS + if swatch.is_some() { 14.0 } else { 0.0 }, cy, k.quiet);
        k.right(cr, value, W - EDGE, cy, c);
        cy += 20.0;
    };
    match st.m {
        CPU => {
            // a bar for each thread: one that's full is one stuck program, a few percent in all
            let n = s.threads.len().max(1) as f64;
            let gap = (w / n * 0.25).min(3.0);
            let step = (w + gap) / n;
            for (i, v) in s.threads.iter().enumerate() {
                let x = FACTS + i as f64 * step;
                fill_rounded(cr, x, y0, step - gap, 30.0, 2.0, p.surface0);
                if known.is_some() {
                    let h = (30.0 * v / 100.0).clamp(2.0, 30.0);
                    fill_rounded(cr, x, y0 + 30.0 - h, step - gap, h, 2.0, c);
                }
            }
            if let Some(t) = s.temp {
                say(None, "Temperature", &format!("{t} °C"), if t as f64 >= HOT { p.red } else { p.text });
            }
            say(None, "Load", &format!("{:.2}", s.load), p.text);
            if let Some(w) = s.watts {
                say(None, "Battery use", &format!("{w:.1} W"), p.text);
            }
        }
        MEM => {
            let total = s.mem_total.max(1) as f64;
            let (used, free) = (s.mem_used as f64 / total, s.mem_free as f64 / total);
            let cache = c.mix(p.base, 0.45);
            fill_rounded(cr, FACTS, y0, w, 10.0, 5.0, p.surface1);
            fill_rounded(cr, FACTS, y0, w * (1.0 - free), 10.0, 5.0, cache);
            fill_rounded(cr, FACTS, y0, w * used, 10.0, 5.0, c);
            say(Some(c), "Apps", &human(s.mem_used), p.text);
            say(Some(cache), "Cache", &human((s.mem_total - s.mem_used).saturating_sub(s.mem_free)), p.text);
            say(Some(p.surface1), "Free", &human(s.mem_free), p.text);
            if s.swap_total > 0 {
                say(None, "Swap", &format!("{} of {}", human(s.swap_used), human(s.swap_total)), if s.swap_used * 2 > s.swap_total { p.peach } else { p.text });
            }
        }
        GPU => {
            if s.gpu.is_some() {
                say(None, "Drawing", &format!("{:.0} %", s.gpu_draw), p.text);
                say(None, "Video", &format!("{:.0} %", s.gpu_video), p.text);
            }
            match s.nvidia {
                Some(Some(n)) => say(None, "NVIDIA", &format!("{n:.0} %"), p.text),
                Some(None) => say(None, "NVIDIA", "asleep", p.text),
                None => {}
            }
        }
        _ => {
            if let Some(s) = known {
                say(None, "Down", &rate(s.rx), p.text);
                say(None, "Up", &rate(s.tx), p.text);
            }
            say(None, "Since start-up", &human(s.net_total), p.text);
        }
    }
}

fn list(cr: &cairo::Context, k: &Kit, st: &St) {
    let (p, m) = (&k.p, st.m);
    let (apps, at) = (st.list(), st.at());
    if st.typing || !st.q.is_empty() {
        k.field(cr, EDGE, HEAD - FIELD / 2.0, FIELD_W, G_SEARCH, &st.q, "an app's name", if st.typing { FieldState::Typing } else { FieldState::Rest });
    } else if st.apps.is_empty() {
        k.caption(cr, EDGE, HEAD, "Apps");
    } else {
        k.caption(cr, EDGE, HEAD, "Apps");
        k.s.draw(cr, &format!("{} running", st.apps.len()), EDGE + 32.0, HEAD, k.quiet);
    }
    for (i, (name, _)) in WHAT.iter().enumerate() {
        let (f, c) = if i == m { (&k.sb, colour(p, i)) } else { (&k.s, k.quiet) };
        let w = f.measure(cr, name).0;
        f.draw(cr, name, COLS[i] - w, HEAD, c);
        if i == m {
            k.f.draw_centered(cr, G_DOWN, COLS[i] - w - 9.0, HEAD, c);
        }
    }
    let total = match (&st.s, m) {
        (Some(s), NET) => (s.rx + s.tx).max(LEAST[NET]),
        _ => st.full(m),
    };
    let c = colour(p, m);
    if apps.is_empty() && !st.q.is_empty() {
        k.f.draw_clipped(cr, &format!("No app called “{}” is running", st.q.trim()), EDGE, LIST + ROW / 2.0, W - EDGE * 2.0, k.quiet);
    }
    for (r, a) in apps.iter().skip(st.top).take(SHOWN).enumerate() {
        let y = LIST + r as f64 * ROW;
        let cy = y + ROW / 2.0;
        let rs = RowState::of(at == st.top + r, st.hover == Some(r));
        k.row(cr, INSET, y, W - INSET * 2.0, ROW, rs);
        // its ring: how much of all there is; too little for an arc is too little to see
        let share = a.uses[m] / total;
        k.gauge(cr, EDGE + 14.0, cy, 13.0, 2.0, Some(if share < 0.03 { 0.0 } else { share }), c);
        k.f.draw_centered(cr, glyphs::app(&a.name, p).0, EDGE + 14.0, cy, if share < 0.01 { k.quiet_on(rs) } else { c });
        let x = EDGE + 40.0;
        let (room, name) = (COLS[0] - COL_W + 16.0 - x, st.called(&a.name));
        let marks = sources::match_positions(name, &st.q);
        if marks.is_empty() {
            k.one(cr, x, cy, room, name, rs);
        } else {
            draw_marked(cr, if rs.lit() { &k.b } else { &k.f }, name, &marks, (x, cy, room), if rs.lit() { p.text } else { p.subtext1 }, p.accent);
        }
        let asks = match (&st.armed, &st.quitting) {
            (Some(n), _) if *n == a.name && a.pids.len() > 1 => Some((format!("quit {} processes?", a.pids.len()), p.red)),
            (Some(n), _) if *n == a.name => Some(("quit?".to_string(), p.red)),
            (_, Some(q)) if q.name == a.name && q.stuck => Some(("still running".to_string(), p.red)),
            (_, Some(q)) if q.name == a.name => Some(("quitting…".to_string(), k.quiet_on(rs))),
            _ => None,
        };
        if let Some((t, c)) = asks {
            let w = k.sb.measure(cr, &t).0;
            k.sb.draw(cr, &t, W - EDGE - w, cy, c);
            continue;
        }
        for (i, v) in a.uses.iter().enumerate() {
            let t = amount(i, *v);
            let (f, c) = if i == m { (&k.sb, p.text) } else { (&k.s, k.quiet_on(rs)) };
            let w = f.measure(cr, &t).0;
            f.draw(cr, &t, COLS[i] - w, cy, c);
        }
    }
    k.scroll(cr, W, LIST, SHOWN as f64 * ROW, st.top, SHOWN, apps.len());
}

#[cfg(test)]
mod tests {
    use super::*;
    use dusk_core::ui::FOOT;

    fn app(name: &str, uses: [f64; 4]) -> App {
        App { name: name.into(), uses, pids: vec![name.len() as u32] }
    }

    fn sample(cpu: f64, mem: u64, apps: Vec<App>) -> Sample {
        Sample { cpu, mem_used: mem, mem_total: 100, apps, ..Default::default() }
    }

    fn names(st: &St) -> Vec<&str> {
        st.apps.iter().map(|a| a.name.as_str()).collect()
    }

    #[test]
    fn everything_has_its_place() {
        assert!(LIST + ROW * SHOWN as f64 <= H - FOOT, "the rows end above the key line");
        assert_eq!(spot(tile_x(2) + 5.0, 100.0, 7), Some(Spot::What(2)));
        assert_eq!(spot(tile_x(2) - 4.0, 100.0, 7), None);
        assert_eq!(spot(COLS[1] - 10.0, HEAD, 7), Some(Spot::What(1)));
        assert_eq!(spot(EDGE + 10.0, HEAD, 7), Some(Spot::Search));
        assert_eq!(spot(100.0, LIST + ROW * 1.5, 7), Some(Spot::Row(1)));
        assert_eq!(spot(100.0, LIST + ROW * 1.5, 1), None);
        assert_eq!(spot(100.0, H - 5.0, 7), None);
    }

    #[test]
    fn sorted_calmly_and_still_while_you_move() {
        let t = Instant::now();
        let mut st = St::default();
        let two = |a: f64, b: f64| vec![app("a", [a, 5.0, 0.0, 0.0]), app("b", [b, 9.0, 0.0, 0.0])];
        // the first sample knows memory alone, and is no history
        st.add(sample(0.0, 50, two(0.0, 0.0)), t);
        assert_eq!((names(&st), st.all[CPU].len()), (vec!["b", "a"], 0));
        st.add(sample(5.0, 50, two(4.0, 1.0)), t);
        assert_eq!(names(&st), ["a", "b"]);
        // one busy second doesn't change the order, more do
        for _ in 0..4 {
            st.add(sample(5.0, 50, two(4.0, 1.0)), t);
        }
        st.add(sample(5.0, 50, two(4.0, 9.0)), t);
        assert_eq!(names(&st), ["a", "b"]);
        // nothing picked: the first is lit. Picked: it stays lit, and nothing moves for a while
        assert_eq!(st.lit().unwrap().name, "a");
        st.go(1);
        let moved = st.moved.unwrap();
        for _ in 0..5 {
            st.add(sample(5.0, 50, vec![app("new", [50.0, 1.0, 0.0, 0.0]), app("b", [9.0, 9.0, 0.0, 0.0]), app("a", [1.0, 5.0, 0.0, 0.0])]), moved);
        }
        assert_eq!((names(&st), st.lit().unwrap().name.as_str()), (vec!["a", "b", "new"], "b"));
        st.add(sample(5.0, 50, vec![app("new", [50.0, 1.0, 0.0, 0.0]), app("b", [9.0, 9.0, 0.0, 0.0]), app("a", [1.0, 5.0, 0.0, 0.0])]), moved + STILL);
        assert_eq!((names(&st), st.lit().unwrap().name.as_str()), (vec!["new", "b", "a"], "b"));
        // by memory; and the lit one ends: the one in its place is lit
        st.look(MEM);
        assert_eq!((names(&st), st.lit().unwrap().name.as_str()), (vec!["b", "a", "new"], "b"));
        st.add(sample(5.0, 50, vec![app("a", [1.0, 5.0, 0.0, 0.0]), app("new", [1.0, 1.0, 0.0, 0.0])]), moved + STILL);
        assert_eq!(st.lit().unwrap().name, "a");
        // no traffic at all: by CPU
        st.look(NET);
        assert_eq!(names(&st)[0], "new");
        // an app that's gone leaves the history after a minute
        for _ in 0..KEEP {
            st.add(sample(5.0, 50, vec![app("a", [1.0, 5.0, 0.0, 0.0])]), moved + STILL);
        }
        assert_eq!((st.part.len(), st.all[CPU].len()), (1, KEEP));
    }

    #[test]
    fn quits_then_offers_to_force() {
        let t = Instant::now();
        let mut st = St::default();
        // a number no process has: nothing is ever sent to anyone here
        let mut a = app("a", [1.0, 5.0, 0.0, 0.0]);
        a.pids = vec![u32::MAX >> 1];
        st.add(sample(1.0, 50, vec![a, app("Xorg", [0.5, 1.0, 0.0, 0.0])]), t);
        press_end(&mut st, None);
        assert_eq!(st.armed.as_deref(), Some("a"));
        // it can't be asked: gone, or not ours
        let armed = st.armed.take();
        press_end(&mut st, armed);
        assert!(st.quitting.is_none() && st.note.as_ref().unwrap().1);
        let quit = |at| Some(Quit { name: "a".into(), asked: vec![], at, stuck: false });

        st.quitting = quit(t);
        st.check_quit(t + Duration::from_secs(1), |_| true);
        assert!(st.stuck().is_none() && st.quitting.is_some());
        st.check_quit(t + PATIENCE, |_| true);
        assert!(st.stuck().is_some());
        // only while it's the lit one
        st.sel = Some("Xorg".into());
        assert!(st.stuck().is_none());
        press_end(&mut st, None);
        assert!(st.armed.is_none(), "the desktop stays");
        st.sel = Some("a".into());
        // forcing it gives it its time again, and so does an impatient x
        press_end(&mut st, None);
        assert!(st.stuck().is_none() && st.quitting.as_ref().unwrap().at > t);
        st.check_quit(Instant::now(), |_| false);
        assert!(st.quitting.is_none());
        assert_eq!(st.note.as_ref().unwrap().0, "a has quit");
    }

    #[test]
    fn says_what_is_wrong() {
        let t = Instant::now();
        let mut st = St::default();
        let apps = || vec![app("firefox", [2.0, 40.0, 0.0, 0.0]), app("rustc", [90.0, 9.0, 0.0, 0.0])];
        st.names.insert("firefox".into(), "Firefox".into());
        // memory is known from the start
        st.add(sample(0.0, 93, apps()), t);
        assert_eq!(st.trouble(), Some(("Memory is nearly full: Firefox uses the most".into(), 2)));
        st.add(sample(95.0, 50, apps()), t);
        st.add(sample(95.0, 50, apps()), t);
        assert_eq!(st.trouble(), None, "two seconds are a moment");
        st.add(sample(95.0, 50, apps()), t);
        assert_eq!(st.trouble(), Some(("The CPU is working flat out: rustc uses the most".into(), 2)));
        for _ in 0..3 {
            st.add(Sample { temp: Some(92), ..sample(75.0, 50, apps()) }, t);
        }
        assert_eq!(st.trouble().unwrap().0, "The CPU is hot, 92 °C: rustc uses the most");
        for _ in 0..3 {
            st.add(Sample { temp: Some(60), ..sample(75.0, 50, apps()) }, t);
        }
        assert_eq!(st.trouble(), Some(("The CPU is busy: rustc uses the most".into(), 1)));
        st.add(sample(5.0, 50, apps()), t);
        assert_eq!(st.trouble(), None);
    }

    /// Every view: DUSK_MONITOR_PNG=dir cargo test -p dusk-pick monitor::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_MONITOR_PNG") else { return };
        let cfg = Config::load();
        let k = Kit::new(&cfg);
        let gb = 1e9;
        let apps = [
            ("firefox", [4.2, 1.2 * gb, 3.1, 62e3]),
            ("kitty", [1.8, 96e6, 0.6, 0.0]),
            ("claude", [1.4, 270e6, 0.0, 14e3]),
            ("picom", [0.9, 33e6, 1.8, 0.0]),
            ("Xorg", [0.8, 78e6, 0.0, 0.0]),
            ("pipewire", [0.3, 19e6, 0.0, 0.0]),
            ("dusk-bar", [0.2, 16e6, 0.0, 0.0]),
            ("a-program-with-a-very-long-name-indeed", [0.1, 9e6, 0.0, 0.0]),
        ];
        // a minute in which `who` does `more` from half way on
        let minute = |who: &str, more: [f64; 4], temp: u32| {
            let mut st = St { names: launcher_names(&k.p), windows: vec![(7, 1), (5, 2)], ..Default::default() };
            for i in 0..=KEEP {
                let wave = 1.0 + 0.3 * (i as f64 * 0.5).sin();
                let list: Vec<App> = apps.iter().map(|(n, u)| app(n, std::array::from_fn(|m| u[m] * if m == MEM { 1.0 } else { wave } + if *n == who && i > KEEP / 2 { more[m] * (wave * 0.1 + 0.9) } else { 0.0 }))).collect();
                let sum = |m: usize| list.iter().map(|a| a.uses[m]).sum::<f64>();
                let s = Sample {
                    cpu: sum(CPU) + 3.0,
                    threads: (0..12).map(|t| (sum(CPU) + 3.0 + (t * 7 % 11) as f64 * 1.5).min(100.0)).collect(),
                    temp: Some(temp),
                    load: 0.89,
                    watts: Some(9.4),
                    mem_used: (sum(MEM) + 0.9 * gb) as u64,
                    mem_total: (8.1 * gb) as u64,
                    mem_free: (0.4 * gb) as u64,
                    swap_used: (if more[MEM] > 0.0 { 2.4 } else { 0.1 } * gb) as u64,
                    swap_total: (4.1 * gb) as u64,
                    gpu: Some(sum(GPU)),
                    gpu_draw: sum(GPU),
                    gpu_video: more[GPU] * 0.8,
                    nvidia: Some(None),
                    rx: sum(NET) * 0.9,
                    tx: sum(NET) * 0.1,
                    net_total: (3.1 * gb) as u64,
                    apps: list,
                };
                st.add(s, Instant::now());
            }
            st
        };
        let save = |name: &str, st: &St| {
            let s = x::new_surface(W as u16, H as u16);
            paint(&cairo::Context::new(&s).unwrap(), &k, st).unwrap();
            s.write_to_png(&mut std::fs::File::create(format!("{out}/{name}.png")).unwrap()).unwrap();
        };
        let mut st = minute("", [0.0; 4], 52);
        save("1-cpu", &st);
        st.go(usize::MAX);
        st.hover = Some(2);
        save("1-cpu-last", &st);
        let mut st = minute("firefox", [0.0, 4.7 * gb, 0.0, 0.0], 61);
        st.look(MEM);
        save("2-memory", &st);
        st.armed = Some("firefox".into());
        st.apps[0].pids = (0..14).collect();
        save("2-memory-quit", &st);
        st.armed = None;
        st.quitting = Some(Quit { name: "firefox".into(), asked: vec![], at: Instant::now(), stuck: false });
        save("3-quitting", &st);
        st.quitting.as_mut().unwrap().stuck = true;
        save("3-stuck", &st);
        save("4-cpu-hot", &minute("kitty", [84.0, 0.0, 0.0, 0.0], 91));
        let mut st = minute("claude", [0.0, 0.0, 0.0, 1.1e6], 52);
        st.look(NET);
        save("5-network", &st);
        let mut st = minute("firefox", [3.0, 0.0, 24.0, 280e3], 58);
        st.look(GPU);
        save("6-graphics", &st);
        let mut st = minute("", [0.0; 4], 52);
        st.typing = true;
        save("7-search-empty", &st);
        st.find("i".into());
        save("7-search", &st);
        st.typing = false;
        save("7-search-done", &st);
        st.find("blender".into());
        st.typing = true;
        save("7-search-none", &st);
        let mut st = St::default();
        save("8-opening", &st);
        st.add(Sample { temp: Some(52), load: 0.89, threads: vec![0.0; 12], mem_used: 3_000_000_000, mem_total: 8_100_000_000, apps: apps.iter().map(|(n, u)| app(n, [0.0, u[MEM], 0.0, 0.0])).collect(), ..Default::default() }, Instant::now());
        save("8-first", &st);
    }

    #[test]
    fn finds_an_app_by_name() {
        let mut st = St { names: HashMap::from([("code-oss".to_string(), "Code".to_string())]), ..Default::default() };
        let t = Instant::now();
        let all = || ["rustc", "firefox", "rust-analyzer", "code-oss"].iter().enumerate().map(|(i, n)| app(n, [9.0 - i as f64, 5.0, 0.0, 0.0])).collect::<Vec<_>>();
        let shown = |st: &St| st.list().iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        st.add(sample(1.0, 50, all()), t);
        st.go(1);
        st.typing = true;
        for c in "Rust".chars() {
            type_key(&mut st, Key::Char(c), false);
        }
        // the first one found is lit, letters are text, and the arrows still move
        assert_eq!((shown(&st), st.at()), (vec!["rustc".to_string(), "rust-analyzer".into()], 0));
        type_key(&mut st, Key::Down, false);
        assert_eq!(st.lit().unwrap().name, "rust-analyzer");
        // done: what was found stays, also when the numbers change; then every app, still lit
        type_key(&mut st, Key::Enter, false);
        st.add(sample(1.0, 50, all()), t);
        assert_eq!((st.typing, shown(&st).len(), st.lit().unwrap().name.as_str()), (false, 2, "rust-analyzer"));
        st.found(true);
        assert_eq!((shown(&st).len(), st.lit().unwrap().name.as_str()), (4, "rust-analyzer"));
        // by its launcher name, by its program's; and nothing at all
        st.find("code".into());
        assert_eq!(shown(&st), ["code-oss"]);
        st.find("oss".into());
        assert_eq!(shown(&st), ["code-oss"]);
        st.find("zzz".into());
        assert!(st.lit().is_none() && st.window().is_none());
        press_end(&mut st, None);
        assert!(st.armed.is_none());
        st.go(3);
        type_key(&mut st, Key::Enter, false);
        assert_eq!(shown(&st).len(), 4, "nothing found: back to every app");
    }

    #[test]
    fn finds_the_window_last_used() {
        let mut st = St { windows: vec![(9, 90), (3, 31), (3, 30)], ..Default::default() };
        st.add(sample(1.0, 50, vec![app("two", [2.0, 5.0, 0.0, 0.0]), app("daemon", [1.0, 5.0, 0.0, 0.0])]), Instant::now());
        assert_eq!((st.lit().unwrap().name.as_str(), st.window()), ("two", Some(31)));
        st.go(1);
        assert_eq!((st.lit().unwrap().name.as_str(), st.window()), ("daemon", None));
    }

    #[test]
    fn amounts() {
        assert_eq!([amount(CPU, 4.23), amount(CPU, 9.97), amount(CPU, 84.4), amount(GPU, 0.01)], ["4.2 %", "10 %", "84 %", ""]);
        assert_eq!([amount(MEM, 1.2e9), amount(NET, 62_000.0), amount(NET, 40.0)], ["1.2 GB", "62 KB/s", ""]);
    }
}
