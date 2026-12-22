//! The file and folder picker: what an app opens for "Choose a folder…", "Open…" and
//! "Save as…" (through `zenity --file-selection`, see zenity.rs). Places on the left, the
//! folder you're in on the right, folders first.
//!
//!   j k move · l / ⏎ open · h up · / filter (or type a path: ~/… or /…) · . hidden · ~ home
//!   Space mark (several) · n new folder · f next file type · Tab places · 1–9 a place
//!   Esc / q cancel · ? every key
//!
//! Choosing a folder: ⏎ chooses the lit folder, c the one you're in. Saving: type the name,
//! ⏎ saves (a file that's there already asks once more).

use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, FieldState, Kit, RowState, BTN, EDGE, FIELD, FOOT, INSET, ROW1, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Rect, Res, Xc};
use dusk_core::Config;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const W: f64 = 780.0;
const H: f64 = 560.0;
/// The places' card, left of everything else.
const SIDE_W: f64 = 196.0;
const ROW: f64 = ROW1;
const BTN_W: f64 = 104.0;
/// The file types' button, right of the filter.
const KIND_W: f64 = 132.0;

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("l", "into the folder"), ("h", "up a folder"), ("~", "home"), ("Tab", "places, files"), ("1-9", "that place")]),
    ("Files", &[("⏎", "open or choose"), ("Space", "mark (several)"), ("c", "choose this folder"), ("y", "keep on the shelf"), ("n", "new folder"), ("f", "next file type"), (".", "hidden files"), ("/", "filter, or a path")]),
    ("Anywhere", &[("?", "this list"), ("Esc", "cancel"), ("q", "cancel")]),
];

pub const G_FOLDER: &str = "\u{f024b}";
const G_FOLDER_OPEN: &str = "\u{f0770}";
const G_FILE: &str = "\u{f0214}";
pub const G_IMAGE: &str = "\u{f021f}";
const G_HOME: &str = "\u{f02dc}";
const G_DOWN: &str = "\u{f01da}";
pub const G_DOCS: &str = "\u{f0219}";
const G_DESK: &str = "\u{f01c4}";
pub const G_MUSIC: &str = "\u{f075a}";
pub const G_VIDEO: &str = "\u{f0567}";
const G_DRIVE: &str = "\u{f02ca}";
const G_USB: &str = "\u{f129e}";
const G_CTX: &str = "\u{f00d6}";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// one file, or several with `multiple`
    Open,
    /// one folder, or several
    Folder,
    /// a name for a new file
    Save,
}

/// "Images | *.png *.jpg": what the list shows (folders always).
#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub name: String,
    pub pats: Vec<String>,
}

impl Filter {
    /// zenity's form: "Name | *.a *.b", or just "*.a *.b".
    pub fn parse(s: &str) -> Filter {
        let (name, pats) = match s.split_once('|') {
            Some((n, p)) => (n.trim().to_string(), p),
            None => (String::new(), s),
        };
        let pats: Vec<String> = pats.split_whitespace().map(String::from).collect();
        let name = if name.is_empty() { pats.join(" ") } else { name };
        Filter { name, pats }
    }
    pub fn matches(&self, file: &str) -> bool {
        self.pats.is_empty() || self.pats.iter().any(|p| glob(&p.to_lowercase(), &file.to_lowercase()))
    }
}

/// `*` and `?` only.
fn glob(p: &str, s: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (p.chars().collect(), s.chars().collect());
    let (mut pi, mut si, mut star, mut mark) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

pub struct Opts {
    pub mode: Mode,
    pub multiple: bool,
    pub confirm_overwrite: bool,
    pub title: Option<String>,
    /// a folder to start in, or a file (its folder, and its name to save as / light up)
    pub start: Option<PathBuf>,
    pub filters: Vec<Filter>,
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Focus {
    Places,
    Files,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Typing {
    Filter,
    Name,
    NewDir,
}

enum Flow {
    Stay,
    Cancel,
    Done(Vec<PathBuf>),
}

struct Place {
    icon: &'static str,
    label: String,
    path: PathBuf,
    drive: bool,
}

struct State {
    opts: Opts,
    dir: PathBuf,
    all: Vec<Entry>,
    /// what the list shows: indexes into `all`
    shown: Vec<usize>,
    sel: usize,
    scroll: usize,
    marked: BTreeSet<PathBuf>,
    hidden: bool,
    filter: String,
    name: String,
    newdir: String,
    typing: Option<Typing>,
    focus: Focus,
    places: Vec<Place>,
    place_sel: usize,
    kind: usize,
    /// "Replace “x”?": the next ⏎ saves over it
    armed: bool,
    /// a short line instead of the keys: (text, is an error)
    note: Option<(String, bool)>,
    unreadable: bool,
}

fn home() -> PathBuf {
    dusk_core::config::home()
}

/// "~/Documents/x" for paths under home.
fn tilde(p: &Path) -> String {
    let h = home();
    match p.strip_prefix(&h) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

fn expand(s: &str, base: &Path) -> PathBuf {
    let s = s.trim();
    if s == "~" {
        home()
    } else if let Some(r) = s.strip_prefix("~/") {
        home().join(r)
    } else if s.starts_with('/') {
        PathBuf::from(s)
    } else {
        base.join(s)
    }
}

fn last_file() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("dusk/files-last")
}

fn places() -> Vec<Place> {
    let h = home();
    let mut out = vec![Place { icon: G_HOME, label: "Home".into(), path: h.clone(), drive: false }];
    for (icon, name) in [(G_DESK, "Desktop"), (G_DOCS, "Documents"), (G_DOWN, "Downloads"), (G_IMAGE, "Pictures"), (G_VIDEO, "Videos"), (G_MUSIC, "Music"), (G_CTX, "Context")] {
        let p = h.join(name);
        if p.is_dir() {
            out.push(Place { icon, label: name.into(), path: p, drive: false });
        }
    }
    out.push(Place { icon: G_DRIVE, label: "Computer".into(), path: PathBuf::from("/"), drive: false });
    // plugged-in drives (udisks mounts them here)
    let user = std::env::var("USER").unwrap_or_default();
    if let Ok(rd) = std::fs::read_dir(Path::new("/run/media").join(user)) {
        let mut d: Vec<Place> = rd.flatten().filter(|e| e.path().is_dir()).map(|e| Place { icon: G_USB, label: e.file_name().to_string_lossy().into_owned(), path: e.path(), drive: true }).collect();
        d.sort_by(|a, b| a.label.cmp(&b.label));
        out.extend(d);
    }
    out
}

fn read(dir: &Path) -> Option<Vec<Entry>> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut v: Vec<Entry> = rd
        .flatten()
        .map(|e| {
            let path = e.path();
            // follows links: a link to a folder is a folder
            let md = std::fs::metadata(&path).ok();
            Entry {
                name: e.file_name().to_string_lossy().into_owned(),
                dir: md.as_ref().is_some_and(|m| m.is_dir()),
                size: md.as_ref().map(|m| m.len()).unwrap_or(0),
                modified: md.and_then(|m| m.modified().ok()),
                path,
            }
        })
        .collect();
    v.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Some(v)
}

pub fn size(n: u64) -> String {
    let n = n as f64;
    if n < 1024.0 {
        format!("{n} B")
    } else if n < 1024.0 * 1024.0 {
        format!("{:.0} KB", n / 1024.0)
    } else if n < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    } else {
        format!("{:.1} GB", n / 1024.0 / 1024.0 / 1024.0)
    }
}

fn when(t: SystemTime) -> String {
    let t: chrono::DateTime<chrono::Local> = t.into();
    let now = chrono::Local::now();
    if t.date_naive() == now.date_naive() {
        t.format("%H:%M").to_string()
    } else if t.format("%Y").to_string() == now.format("%Y").to_string() {
        t.format("%-d %b").to_string()
    } else {
        t.format("%-d %b %Y").to_string()
    }
}

impl State {
    fn new(opts: Opts) -> State {
        let mut name = String::new();
        let mut light = None;
        let start = opts.start.clone().map(|s| expand(&s.to_string_lossy(), &home()));
        let dir = match &start {
            Some(s) if s.is_dir() => s.clone(),
            Some(s) => {
                if let Some(f) = s.file_name() {
                    name = f.to_string_lossy().into_owned();
                    light = Some(name.clone());
                }
                s.parent().filter(|p| p.is_dir()).map(Path::to_path_buf).unwrap_or_else(home)
            }
            None => std::fs::read_to_string(last_file()).ok().map(|s| PathBuf::from(s.trim())).filter(|p| p.is_dir()).unwrap_or_else(home),
        };
        let save = opts.mode == Mode::Save;
        let mut st = State {
            opts,
            dir: dir.clone(),
            all: vec![],
            shown: vec![],
            sel: 0,
            scroll: 0,
            marked: BTreeSet::new(),
            hidden: false,
            filter: String::new(),
            name,
            newdir: String::new(),
            typing: save.then_some(Typing::Name),
            focus: Focus::Files,
            places: places(),
            place_sel: 0,
            kind: 0,
            armed: false,
            note: None,
            unreadable: false,
        };
        st.go(dir);
        if let Some(l) = light {
            if let Some(i) = st.shown.iter().position(|&i| st.all[i].name == l) {
                st.sel = i;
            }
        }
        st
    }

    fn rows() -> usize {
        ((list_bottom() - list_top()) / ROW).floor() as usize
    }

    fn go(&mut self, dir: PathBuf) {
        let came_from = self.dir.clone();
        match read(&dir) {
            Some(v) => {
                self.all = v;
                self.unreadable = false;
            }
            None => {
                self.all = vec![];
                self.unreadable = true;
            }
        }
        self.dir = dir;
        self.filter.clear();
        if self.typing == Some(Typing::Filter) {
            self.typing = None;
        }
        self.marked.clear();
        self.armed = false;
        self.refilter();
        // going up lights the folder you came out of
        self.sel = self.shown.iter().position(|&i| self.all[i].path == came_from).unwrap_or(0);
        self.scroll = 0;
        self.keep_in_view();
        if let Some(i) = self.places.iter().position(|p| p.path == self.dir) {
            self.place_sel = i;
        }
    }

    fn refilter(&mut self) {
        let q = self.filter.to_lowercase();
        let pathish = q.starts_with('/') || q.starts_with('~');
        let kind = self.opts.filters.get(self.kind);
        self.shown = (0..self.all.len())
            .filter(|&i| {
                let e = &self.all[i];
                (self.hidden || !e.name.starts_with('.') || (!q.is_empty() && q.starts_with('.')))
                    && (self.opts.mode != Mode::Folder || e.dir)
                    && (e.dir || kind.is_none_or(|k| k.matches(&e.name)))
                    && (pathish || q.is_empty() || e.name.to_lowercase().contains(&q))
            })
            .collect();
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
        self.keep_in_view();
    }

    fn keep_in_view(&mut self) {
        let n = Self::rows();
        if self.sel < self.scroll {
            self.scroll = self.sel;
        } else if self.sel >= self.scroll + n {
            self.scroll = self.sel + 1 - n;
        }
        self.scroll = self.scroll.min(self.shown.len().saturating_sub(n));
    }

    fn lit(&self) -> Option<&Entry> {
        self.shown.get(self.sel).map(|&i| &self.all[i])
    }

    fn move_by(&mut self, d: isize) {
        if self.focus == Focus::Places {
            self.place_sel = (self.place_sel as isize + d).clamp(0, self.places.len() as isize - 1) as usize;
            return;
        }
        if self.shown.is_empty() {
            return;
        }
        self.sel = (self.sel as isize + d).clamp(0, self.shown.len() as isize - 1) as usize;
        self.keep_in_view();
    }

    fn up(&mut self) {
        if let Some(p) = self.dir.parent().map(Path::to_path_buf) {
            self.go(p);
        }
    }

    /// ⏎ on the lit row (or l): into a folder, or choose a file.
    fn open_lit(&mut self, enter_only: bool) -> Flow {
        let Some(e) = self.lit().cloned() else {
            return if self.opts.mode == Mode::Folder && !enter_only { Flow::Done(vec![self.dir.clone()]) } else { Flow::Stay };
        };
        match self.opts.mode {
            Mode::Folder if !enter_only => self.choose(),
            _ if e.dir => {
                self.go(e.path);
                Flow::Stay
            }
            Mode::Open if !enter_only => self.choose(),
            Mode::Save => {
                // a file that's there: its name, to save over it
                self.name = e.name;
                self.typing = Some(Typing::Name);
                Flow::Stay
            }
            _ => Flow::Stay,
        }
    }

    /// The primary button: the marked ones, or the lit one.
    fn choose(&mut self) -> Flow {
        if self.opts.mode == Mode::Save {
            return self.save();
        }
        if !self.marked.is_empty() {
            return Flow::Done(self.marked.iter().cloned().collect());
        }
        match (self.opts.mode, self.lit().cloned()) {
            (Mode::Folder, Some(e)) if e.dir => Flow::Done(vec![e.path]),
            (Mode::Folder, _) => Flow::Done(vec![self.dir.clone()]),
            (Mode::Open, Some(e)) if e.dir => {
                self.go(e.path);
                Flow::Stay
            }
            (Mode::Open, Some(e)) => Flow::Done(vec![e.path]),
            _ => {
                self.note = Some(("Choose a file first".into(), false));
                Flow::Stay
            }
        }
    }

    fn save(&mut self) -> Flow {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            self.note = Some(("Type a name first".into(), false));
            self.typing = Some(Typing::Name);
            return Flow::Stay;
        }
        let target = expand(&name, &self.dir);
        if target.is_dir() {
            // a folder's name (or a path to one): go there, keep typing
            self.name.clear();
            self.go(target);
            self.typing = Some(Typing::Name);
            return Flow::Stay;
        }
        if !target.parent().is_some_and(Path::is_dir) {
            self.note = Some((format!("There's no folder {}", target.parent().map(tilde).unwrap_or_default()), true));
            return Flow::Stay;
        }
        if target.exists() && self.opts.confirm_overwrite && !self.armed {
            self.armed = true;
            self.note = Some((format!("“{}” is there already. Press ⏎ again to replace it", target.file_name().unwrap_or_default().to_string_lossy()), true));
            return Flow::Stay;
        }
        Flow::Done(vec![target])
    }

    fn make_dir(&mut self) {
        let n = self.newdir.trim().to_string();
        self.typing = None;
        self.newdir.clear();
        if n.is_empty() {
            return;
        }
        let p = self.dir.join(&n);
        match std::fs::create_dir(&p) {
            Ok(()) => {
                let d = self.dir.clone();
                self.go(d);
                if let Some(i) = self.shown.iter().position(|&i| self.all[i].path == p) {
                    self.sel = i;
                    self.keep_in_view();
                }
                self.note = Some((format!("Made the folder “{n}”"), false));
            }
            Err(e) => self.note = Some((format!("Couldn't make “{n}”: {}", e.kind()), true)),
        }
    }

    fn type_key(&mut self, t: Typing, k: Key, ctrl: bool) -> Flow {
        let buf = match t {
            Typing::Filter => &mut self.filter,
            Typing::Name => &mut self.name,
            Typing::NewDir => &mut self.newdir,
        };
        match k {
            Key::Escape => {
                self.typing = None;
                if t == Typing::NewDir {
                    self.newdir.clear();
                }
                // saving: Esc in the name field closes, like everywhere else
                if t == Typing::Name {
                    return Flow::Cancel;
                }
                return Flow::Stay;
            }
            Key::Char('c' | '[') if ctrl => return Flow::Cancel,
            Key::Backspace => {
                buf.pop();
            }
            Key::Char('u') if ctrl => buf.clear(),
            Key::Char('w') if ctrl => {
                let t = buf.trim_end_matches(|c: char| c != ' ' && c != '/').len();
                let t = if t == buf.len() { buf.trim_end_matches([' ', '/']).len() } else { t };
                buf.truncate(t);
            }
            Key::Char(c) if !ctrl => buf.push(c),
            Key::Down => {
                self.focus = Focus::Files;
                self.move_by(1);
                return Flow::Stay;
            }
            Key::Up => {
                self.move_by(-1);
                return Flow::Stay;
            }
            Key::Tab if t == Typing::Name => {
                self.typing = None;
                self.focus = Focus::Places;
                return Flow::Stay;
            }
            Key::Enter => {
                return match t {
                    Typing::Name => self.save(),
                    Typing::NewDir => {
                        self.make_dir();
                        Flow::Stay
                    }
                    Typing::Filter => {
                        let q = self.filter.trim().to_string();
                        if q.starts_with('/') || q.starts_with('~') {
                            let p = expand(&q, &self.dir);
                            if p.is_dir() {
                                self.go(p);
                                return if self.opts.mode == Mode::Folder && ctrl { Flow::Done(vec![self.dir.clone()]) } else { Flow::Stay };
                            }
                            if p.is_file() && self.opts.mode == Mode::Open {
                                return Flow::Done(vec![p]);
                            }
                            self.note = Some((format!("Nothing at {q}"), true));
                            return Flow::Stay;
                        }
                        self.typing = None;
                        self.open_lit(false)
                    }
                };
            }
            _ => return Flow::Stay,
        }
        if t == Typing::Filter {
            self.sel = 0;
            self.refilter();
        }
        if t == Typing::Name {
            self.armed = false;
        }
        Flow::Stay
    }

    fn key(&mut self, k: Key, ctrl: bool) -> Flow {
        let was_armed = self.armed;
        self.note = None;
        if let Some(t) = self.typing {
            return self.type_key(t, k, ctrl);
        }
        self.armed = false;
        let half = (Self::rows() / 2) as isize;
        match k {
            Key::Escape | Key::Char('q') => {
                if !self.filter.is_empty() {
                    self.filter.clear();
                    self.refilter();
                    return Flow::Stay;
                }
                return Flow::Cancel;
            }
            Key::Char('c' | '[') if ctrl => return Flow::Cancel,
            Key::Char('j') | Key::Down => self.move_by(1),
            Key::Char('k') | Key::Up => self.move_by(-1),
            Key::Char('d') if ctrl => self.move_by(half),
            Key::Char('u') if ctrl => self.move_by(-half),
            Key::PageDown => self.move_by(half * 2),
            Key::PageUp => self.move_by(-half * 2),
            Key::Char('g') | Key::Home => self.move_by(-100_000),
            Key::Char('G') | Key::End => self.move_by(100_000),
            Key::Char('h') if ctrl => self.toggle_hidden(),
            Key::Char('h') | Key::Left | Key::Backspace if self.focus == Focus::Files => self.up(),
            Key::Char('h') | Key::Left if self.focus == Focus::Places => {}
            // places → files → (saving: the name) → places
            Key::Tab if self.focus == Focus::Places => self.focus = Focus::Files,
            Key::Tab if self.opts.mode == Mode::Save => self.typing = Some(Typing::Name),
            Key::Tab => self.focus = Focus::Places,
            Key::Char('l') | Key::Right | Key::Enter | Key::Char(' ') if self.focus == Focus::Places => {
                if let Some(p) = self.places.get(self.place_sel).map(|p| p.path.clone()) {
                    self.go(p);
                    self.focus = Focus::Files;
                }
            }
            Key::Char(d @ '1'..='9') => {
                let i = d as usize - '1' as usize;
                if let Some(p) = self.places.get(i).map(|p| p.path.clone()) {
                    self.go(p);
                    self.focus = Focus::Files;
                }
            }
            Key::Char('l') | Key::Right => return self.open_lit(true),
            Key::Char(' ') if self.opts.multiple => {
                if let Some(e) = self.lit().cloned() {
                    if self.opts.mode == Mode::Folder || !e.dir {
                        if !self.marked.remove(&e.path) {
                            self.marked.insert(e.path);
                        }
                        self.move_by(1);
                    } else {
                        self.go(e.path);
                    }
                }
            }
            Key::Enter if ctrl && self.opts.mode == Mode::Folder => return Flow::Done(vec![self.dir.clone()]),
            Key::Char('y') if self.focus == Focus::Files => {
                let paths: Vec<PathBuf> = if self.marked.is_empty() { self.lit().map(|e| e.path.clone()).into_iter().collect() } else { self.marked.iter().cloned().collect() };
                if !paths.is_empty() {
                    self.note = Some(crate::shelf::keep(&paths).map_or_else(|e| (e, true), |t| (t, false)));
                }
            }
            Key::Char('c') if self.opts.mode == Mode::Folder => return Flow::Done(vec![self.dir.clone()]),
            Key::Enter if !self.marked.is_empty() => return self.choose(),
            Key::Enter | Key::Char(' ') if self.opts.mode == Mode::Save => {
                if was_armed {
                    self.armed = true;
                    return self.save();
                }
                return self.open_lit(false);
            }
            Key::Enter | Key::Char(' ') => return self.open_lit(false),
            Key::Char('/') => {
                self.focus = Focus::Files;
                self.typing = Some(Typing::Filter);
            }
            Key::Char('i' | 'a') if self.opts.mode == Mode::Save => self.typing = Some(Typing::Name),
            Key::Char('i' | 'a') => {
                self.focus = Focus::Files;
                self.typing = Some(Typing::Filter);
            }
            Key::Char('.') => self.toggle_hidden(),
            Key::Char('~') => self.go(home()),
            Key::Char('n') => self.typing = Some(Typing::NewDir),
            Key::Char('f') if self.opts.filters.len() > 1 => {
                self.kind = (self.kind + 1) % self.opts.filters.len();
                self.refilter();
            }
            _ => {}
        }
        Flow::Stay
    }

    fn toggle_hidden(&mut self) {
        self.hidden = !self.hidden;
        self.refilter();
    }

    fn title(&self) -> String {
        if let Some(t) = self.opts.title.as_ref().filter(|t| !t.trim().is_empty()) {
            return t.clone();
        }
        match (self.opts.mode, self.opts.multiple) {
            (Mode::Open, false) => "Open a file".into(),
            (Mode::Open, true) => "Open files".into(),
            (Mode::Folder, false) => "Choose a folder".into(),
            (Mode::Folder, true) => "Choose folders".into(),
            (Mode::Save, _) => "Save as".into(),
        }
    }

    fn primary(&self) -> String {
        let n = self.marked.len();
        match self.opts.mode {
            Mode::Save => "Save".into(),
            Mode::Open if n > 0 => format!("Open {n}"),
            Mode::Open => "Open".into(),
            Mode::Folder if n > 0 => format!("Choose {n}"),
            Mode::Folder => "Choose".into(),
        }
    }

    /// What the keys do now, for the key line.
    fn keys(&self) -> Vec<(&'static str, &'static str)> {
        match self.typing {
            Some(Typing::Filter) => vec![("⏎", "go there"), ("Esc", "done")],
            Some(Typing::Name) if self.armed => vec![("⏎", "replace it"), ("Esc", "cancel")],
            Some(Typing::Name) => vec![("⏎", "save"), ("Tab", "the list"), ("Esc", "cancel")],
            Some(Typing::NewDir) => vec![("⏎", "make it"), ("Esc", "never mind")],
            None if self.focus == Focus::Places => vec![("⏎", "go there"), ("Tab", "the files"), ("?", "all keys")],
            None => {
                let dir = self.lit().is_some_and(|e| e.dir);
                let mut k = vec![];
                if self.opts.multiple {
                    k.push(("Space", "mark"));
                }
                k.push(match self.opts.mode {
                    Mode::Folder if self.lit().is_none() => ("c", "choose this one"),
                    Mode::Folder => ("⏎", "choose"),
                    _ if !self.marked.is_empty() => ("⏎", "open marked"),
                    Mode::Save if !dir => ("i", "name"),
                    _ => ("⏎", "open"),
                });
                k.push(("h", "up"));
                k.push(("?", "all keys"));
                k
            }
        }
    }
}

// ---- layout

fn list_x() -> f64 {
    SIDE_W + INSET
}
fn list_w() -> f64 {
    W - list_x() - INSET
}
/// Where text starts right of the places.
fn text_x() -> f64 {
    list_x() + 8.0
}
fn list_top() -> f64 {
    TOP + 8.0 + FIELD + 12.0
}
fn btn_y() -> f64 {
    H - FOOT - 12.0 - BTN
}
fn list_bottom() -> f64 {
    btn_y() - 8.0
}
fn btn_rect(i: usize) -> (f64, f64, f64, f64) {
    // 0 cancel, 1 the action; 2 "This folder" (choosing a folder)
    let x1 = W - EDGE - BTN_W;
    match i {
        1 => (x1, btn_y(), BTN_W, BTN),
        0 => (x1 - 8.0 - BTN_W, btn_y(), BTN_W, BTN),
        _ => (x1 - 16.0 - BTN_W * 2.0 - 16.0, btn_y(), BTN_W + 16.0, BTN),
    }
}
fn name_rect() -> (f64, f64, f64, f64) {
    let x0 = text_x() + 48.0;
    (x0, btn_y(), btn_rect(0).0 - 12.0 - x0, FIELD)
}
fn filter_rect() -> (f64, f64, f64, f64) {
    (text_x(), TOP + 8.0, W - EDGE - text_x(), FIELD)
}
fn place_y(st: &State, i: usize) -> f64 {
    // the drives stand a little apart
    TOP + 8.0 + i as f64 * ROW + if st.places.get(i).is_some_and(|p| p.drive) { 8.0 } else { 0.0 }
}
fn inside(r: (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Hover {
    row: Option<usize>,
    place: Option<usize>,
    btn: Option<usize>,
}

pub fn file_icon(name: &str, dir: bool) -> &'static str {
    if dir {
        return G_FOLDER;
    }
    let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "avif" | "heic" => G_IMAGE,
        "mp4" | "mkv" | "webm" | "mov" | "avi" => G_VIDEO,
        "mp3" | "flac" | "ogg" | "wav" | "m4a" | "opus" => G_MUSIC,
        "pdf" | "md" | "txt" | "doc" | "docx" | "odt" => G_DOCS,
        _ => G_FILE,
    }
}

/// A picture cut to fill `w` × `h`, the right way up (phones store photos turned). None: not one
/// that can be read.
pub fn thumb(p: &Path, (w, h): (u32, u32)) -> Option<image::RgbaImage> {
    use image::ImageDecoder;
    // a pipe named like a picture would be waited for, for ever
    if !p.is_file() {
        return None;
    }
    let mut d = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let turn = d.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(d).ok()?;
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

fn draw(st: &State, k: &Kit, hov: Hover) -> Res<cairo::ImageSurface> {
    let surf = x::new_surface(W as u16, H as u16);
    let cr = cairo::Context::new(&surf)?;
    let p = &k.p;
    k.frame(&cr, W, H);
    // what's asked, and where you are; a long path keeps its end
    let mut path = tilde(&st.dir);
    while k.s.measure(&cr, &path).0 > W - 72.0 - EDGE && path.chars().count() > 2 {
        path = format!("…{}", path.chars().skip(2).collect::<String>());
    }
    k.head(&cr, W, G_FOLDER_OPEN, p.accent, &st.title(), &path, "");

    // ---- the key line first: the places' card stands on it
    let here = match &st.note {
        Some((t, true)) => (t.clone(), p.red),
        Some((t, false)) => (t.clone(), p.peach),
        None if st.armed => (format!("“{}” is there already", st.name), p.red),
        None => (
            match (st.typing, st.lit()) {
                (Some(Typing::Filter), _) if st.filter.starts_with(['~', '/']) => "Goes to this path".into(),
                (Some(Typing::Filter), _) => format!("{} found", st.shown.len()),
                (Some(_), _) | (None, None) => String::new(),
                (None, Some(e)) => e.name.clone(),
            },
            p.subtext0,
        ),
    };
    k.foot(&cr, W, H, &here.0, here.1, &st.keys());

    // ---- places
    x::set(&cr, k.card);
    cr.rectangle(1.5, TOP, SIDE_W - 1.5, H - FOOT - TOP);
    cr.fill()?;
    for (i, pl) in st.places.iter().enumerate() {
        let y = place_y(st, i);
        if y + ROW > H - FOOT - 4.0 {
            break;
        }
        let here = pl.path == st.dir;
        let s = RowState::of(st.focus == Focus::Places && i == st.place_sel, false);
        if s.lit() {
            k.row(&cr, INSET, y, SIDE_W - INSET * 2.0, ROW, s);
        } else if here || hov.place == Some(i) {
            fill_rounded(&cr, INSET, y, SIDE_W - INSET * 2.0, ROW, 8.0, if here { p.accent.mix(p.base, 0.8) } else { p.surface0 });
        }
        let cy = y + ROW / 2.0;
        k.i.draw_centered(&cr, pl.icon, EDGE + 8.0, cy, if here { p.accent } else { k.quiet });
        (if s.lit() || here { &k.b } else { &k.f }).draw_clipped(&cr, &pl.label, 48.0, cy, SIDE_W - 48.0 - 36.0, if s.lit() || here { p.text } else { p.subtext1 });
        if i < 9 {
            k.right(&cr, &(i + 1).to_string(), SIDE_W - EDGE, cy, if s.lit() { k.quiet_lit } else { k.quiet });
        }
    }

    // ---- filter field (or a path to go to), the file type on the right
    let fr = filter_rect();
    let kind = st.opts.filters.get(st.kind).filter(|_| st.opts.mode != Mode::Folder);
    let fw = fr.2 - if kind.is_some() { KIND_W + 12.0 } else { 0.0 };
    k.field(&cr, fr.0, fr.1, fw, ui::G_SEARCH, &st.filter, "Filter, or type a path", if st.typing == Some(Typing::Filter) { FieldState::Typing } else { FieldState::Rest });
    if let Some(f) = kind {
        let several = st.opts.filters.len() > 1;
        k.btn(&cr, (fr.0 + fr.2 - KIND_W, fr.1, KIND_W, BTN), &f.name, if several { BtnKind::Plain } else { BtnKind::Off }, false, false);
    }

    // ---- the files
    let (lx, lw) = (list_x(), list_w());
    let n = State::rows();
    if st.shown.is_empty() {
        let (icon, msg, sub) = if st.unreadable {
            (ui::G_ALERT, "Can't open this folder".to_string(), "You don't have the rights to look in it")
        } else if !st.filter.is_empty() {
            (ui::G_SEARCH, format!("Nothing called “{}” in here", st.filter), "Esc, then Esc again clears the filter")
        } else if st.opts.mode == Mode::Folder {
            (G_FOLDER, "No folders in here".to_string(), "c chooses this one, n makes a new one")
        } else {
            (G_FOLDER, "Nothing in here".to_string(), "Press h to go back up")
        };
        cr.save()?;
        cr.translate(lx, 0.0);
        k.empty(&cr, lw, (list_top() + list_bottom()) / 2.0, icon, &msg, sub);
        cr.restore()?;
    }
    let right = lx + lw - 12.0;
    let (dw, _) = k.s.measure(&cr, "28 Dec 2024");
    let (sw, _) = k.s.measure(&cr, "1023.9 MB");
    for (row, &i) in st.shown.iter().enumerate().skip(st.scroll).take(n) {
        let e = &st.all[i];
        let y = list_top() + (row - st.scroll) as f64 * ROW;
        let s = RowState::of(row == st.sel && st.focus == Focus::Files, hov.row == Some(row));
        let marked = st.marked.contains(&e.path);
        k.row(&cr, lx, y, lw, ROW, s);
        if marked && !s.lit() {
            fill_rounded(&cr, lx, y, lw, ROW, 8.0, p.accent.mix(p.base, 0.8));
        }
        // saving: files are there to show what's in the folder (and lend their name)
        let quiet = st.opts.mode == Mode::Save && !e.dir;
        let cy = y + ROW / 2.0;
        k.i.draw_centered(&cr, if marked { ui::G_CHECK } else { file_icon(&e.name, e.dir) }, lx + 20.0, cy, if marked { p.accent } else if e.dir { p.blue } else { k.quiet });
        let tx = lx + 40.0;
        let room = right - dw - 16.0 - sw - 12.0 - tx;
        if quiet {
            k.f.draw_clipped(&cr, &e.name, tx, cy, room, if s.lit() { p.text } else { k.quiet });
        } else {
            k.one(&cr, tx, cy, room, &e.name, s);
        }
        if !e.dir {
            k.right(&cr, &size(e.size), right - dw - 16.0, cy, k.quiet_on(s));
        }
        k.right(&cr, &e.modified.map(when).unwrap_or_default(), right, cy, k.quiet_on(s));
    }
    k.scroll(&cr, W, list_top(), n as f64 * ROW, st.scroll, n, st.shown.len());

    // ---- bottom: the name (saving) or what's marked, then the buttons
    let by = btn_y() + BTN / 2.0;
    if st.opts.mode == Mode::Save {
        k.f.draw(&cr, "Name", text_x(), by, p.subtext1);
        let r = name_rect();
        let s = if st.armed { FieldState::Wrong } else if st.typing == Some(Typing::Name) { FieldState::Typing } else { FieldState::Rest };
        k.field(&cr, r.0, r.1, r.2, "", &st.name, "the file's name", s);
    } else {
        let m = st.marked.len();
        let what = match (m, st.opts.mode, st.lit()) {
            (0, Mode::Folder, Some(e)) => format!("Chooses “{}”", e.name),
            (0, Mode::Folder, None) => format!("Chooses {}", tilde(&st.dir)),
            (0, ..) => String::new(),
            (1, ..) => format!("1 marked · {}", st.marked.iter().next().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            _ => format!("{m} marked"),
        };
        let room = if st.opts.mode == Mode::Folder { btn_rect(2).0 } else { btn_rect(0).0 } - text_x() - 12.0;
        k.f.draw_clipped(&cr, &what, text_x(), by, room, p.subtext1);
    }
    if st.typing == Some(Typing::NewDir) {
        // the new folder's name, over the list's top
        x::set(&cr, p.base);
        cr.rectangle(lx, list_top() - 4.0, lw, FIELD + 12.0);
        cr.fill()?;
        k.field(&cr, text_x(), list_top(), fr.2, G_FOLDER, &st.newdir, "The new folder's name", FieldState::Typing);
    }
    k.btn(&cr, btn_rect(0), "Cancel", BtnKind::Plain, hov.btn == Some(0), false);
    k.btn(&cr, btn_rect(1), &if st.armed { "Replace".into() } else { st.primary() }, if st.armed { BtnKind::Danger } else { BtnKind::Main }, hov.btn == Some(1), false);
    if st.opts.mode == Mode::Folder {
        k.btn(&cr, btn_rect(2), "This folder", BtnKind::Plain, hov.btn == Some(2), false);
    }
    drop(cr);
    Ok(surf)
}

fn hit(st: &State, x: f64, y: f64) -> Hover {
    let mut h = Hover::default();
    for i in 0..3 {
        if (i < 2 || st.opts.mode == Mode::Folder) && inside(btn_rect(i), x, y) {
            h.btn = Some(i);
        }
    }
    if inside((list_x(), list_top(), list_w(), State::rows() as f64 * ROW), x, y) {
        let r = st.scroll + ((y - list_top()) / ROW) as usize;
        if r < st.shown.len() {
            h.row = Some(r);
        }
    }
    if (INSET..SIDE_W - INSET).contains(&x) {
        for i in 0..st.places.len() {
            let py = place_y(st, i);
            if y >= py && y < py + ROW && py + ROW <= H - FOOT - 4.0 {
                h.place = Some(i);
            }
        }
    }
    h
}

/// Show the picker; the paths chosen, or None when cancelled.
pub fn pick(xc: Xc, cfg: &Config, opts: Opts) -> Res<Option<Vec<PathBuf>>> {
    let k = Kit::new(cfg);
    let mut st = State::new(opts);
    // like a password prompt: in the middle, a little above
    let mon = xc.primary_monitor();
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - H) / 2.4).max(0.0) as i16, w: W as u16, h: H as u16 };
    let (win, gc) = xc.popup(rect, "dusk files")?;
    let keymap = Keymap::load(&xc)?;
    let mut hov = Hover::default();
    let mut last_click: Option<(Instant, usize)> = None;
    let put = |st: &State, hov: Hover| -> Res<()> {
        let s = draw(st, &k, hov)?;
        xc.put_surface(win, gc, &s, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    put(&st, hov)?;
    let result = loop {
        let Some(ev) = k.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        let flow = match ev {
            Event::Expose(_) => Flow::Stay,
            Event::KeyPress(e) => {
                let (c, ctrl) = keymap.lookup(e.detail, e.state);
                if c == Key::Char('?') && st.typing.is_none() {
                    k.open_help(&xc, win, "the file picker", KEYS)?;
                    continue;
                }
                st.key(c, ctrl)
            }
            Event::MotionNotify(e) => {
                let h = hit(&st, e.event_x as f64, e.event_y as f64);
                if h == hov {
                    continue;
                }
                hov = h;
                Flow::Stay
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if !(0.0..W).contains(&x) || !(0.0..H).contains(&y) {
                    if e.detail == 1 {
                        break None; // a click outside: never mind
                    }
                    continue;
                }
                match e.detail {
                    4 | 5 => {
                        let d: isize = if e.detail == 4 { -3 } else { 3 };
                        let n = State::rows();
                        st.scroll = (st.scroll as isize + d).clamp(0, st.shown.len().saturating_sub(n) as isize) as usize;
                        st.sel = st.sel.clamp(st.scroll, (st.scroll + n).min(st.shown.len()).saturating_sub(1).max(st.scroll));
                        hov = hit(&st, x, y);
                        Flow::Stay
                    }
                    1 => {
                        st.note = None;
                        let h = hit(&st, x, y);
                        if let Some(b) = h.btn {
                            match b {
                                0 => Flow::Cancel,
                                1 => {
                                    st.typing = st.typing.filter(|t| *t == Typing::Name);
                                    st.choose()
                                }
                                _ => Flow::Done(vec![st.dir.clone()]),
                            }
                        } else if let Some(r) = h.row {
                            st.focus = Focus::Files;
                            if st.typing != Some(Typing::Name) {
                                st.typing = None;
                            }
                            let double = last_click.is_some_and(|(t, i)| i == r && t.elapsed() < Duration::from_millis(400));
                            st.sel = r;
                            last_click = Some((Instant::now(), r));
                            if double {
                                last_click = None;
                                st.open_lit(false)
                            } else {
                                if st.opts.mode == Mode::Save {
                                    if let Some(e) = st.lit().filter(|e| !e.dir).cloned() {
                                        st.name = e.name;
                                    }
                                }
                                Flow::Stay
                            }
                        } else if let Some(i) = h.place {
                            st.place_sel = i;
                            let path = st.places[i].path.clone();
                            st.go(path);
                            st.focus = Focus::Files;
                            Flow::Stay
                        } else if inside(filter_rect(), x, y) {
                            let fr = filter_rect();
                            let on_kind = st.opts.filters.len() > 1 && st.opts.mode != Mode::Folder && x > fr.0 + fr.2 - KIND_W - 6.0;
                            if on_kind {
                                st.kind = (st.kind + 1) % st.opts.filters.len();
                                st.refilter();
                            } else {
                                st.typing = Some(Typing::Filter);
                            }
                            Flow::Stay
                        } else if st.opts.mode == Mode::Save && inside(name_rect(), x, y) {
                            st.typing = Some(Typing::Name);
                            Flow::Stay
                        } else {
                            Flow::Stay
                        }
                    }
                    // right click: up a folder
                    3 => {
                        st.up();
                        Flow::Stay
                    }
                    _ => continue,
                }
            }
            _ => continue,
        };
        match flow {
            Flow::Stay => put(&st, hov)?,
            Flow::Cancel => break None,
            Flow::Done(v) => break Some(v),
        }
    };
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if result.is_some() {
        // next time it opens where you were
        let f = last_file();
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, st.dir.to_string_lossy().as_bytes());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dusk-files-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["Projects/craft", "Projects/notes", "Photos", ".cache"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        for (f, n) in [("report.pdf", 482_000), ("cover.png", 1_320_000), ("todo.txt", 220), (".hidden", 10), ("Projects/craft/scene.blend", 2_000)] {
            std::fs::write(d.join(f), vec![b'x'; n]).unwrap();
        }
        d
    }

    fn opts(mode: Mode, start: &Path) -> Opts {
        Opts { mode, multiple: false, confirm_overwrite: true, title: None, start: Some(start.to_path_buf()), filters: vec![] }
    }

    fn names(st: &State) -> Vec<String> {
        st.shown.iter().map(|&i| st.all[i].name.clone()).collect()
    }

    #[test]
    fn globs_and_filters() {
        assert!(glob("*.png", "a.png") && !glob("*.png", "a.jpg") && glob("a?c*", "abcdef"));
        let f = Filter::parse("Images | *.png *.JPG");
        assert_eq!(f.name, "Images");
        assert!(f.matches("x.jpg") && f.matches("y.PNG") && !f.matches("z.txt"));
        assert_eq!(Filter::parse("*.txt").name, "*.txt");
    }

    #[test]
    fn folders_first_hidden_hidden() {
        let d = tree("a");
        let st = State::new(opts(Mode::Open, &d));
        assert_eq!(names(&st), vec!["Photos", "Projects", "cover.png", "report.pdf", "todo.txt"]);
        let st = State::new(opts(Mode::Folder, &d));
        assert_eq!(names(&st), vec!["Photos", "Projects"], "choosing a folder shows only folders");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn moving_choosing_and_filtering() {
        let d = tree("b");
        let mut st = State::new(opts(Mode::Folder, &d));
        // l goes into Photos? no: j to Projects, l in, ⏎ chooses the lit folder (craft)
        st.key(Key::Char('j'), false);
        st.key(Key::Char('l'), false);
        assert_eq!(st.dir, d.join("Projects"));
        match st.key(Key::Enter, false) {
            Flow::Done(v) => assert_eq!(v, vec![d.join("Projects/craft")]),
            _ => panic!("⏎ chooses the lit folder"),
        }
        // h goes back up and lights where it came from; c chooses the folder you're in
        st.key(Key::Char('h'), false);
        assert_eq!(st.lit().unwrap().name, "Projects");
        match st.key(Key::Char('c'), false) {
            Flow::Done(v) => assert_eq!(v, vec![d.clone()]),
            _ => panic!("c chooses this folder"),
        }
        // / filters as you type; a path goes there
        let mut st = State::new(opts(Mode::Open, &d));
        st.key(Key::Char('/'), false);
        for c in "rep".chars() {
            st.key(Key::Char(c), false);
        }
        assert_eq!(names(&st), vec!["report.pdf"]);
        match st.key(Key::Enter, false) {
            Flow::Done(v) => assert_eq!(v, vec![d.join("report.pdf")]),
            _ => panic!("⏎ opens the one match"),
        }
        let mut st = State::new(opts(Mode::Open, &d));
        st.key(Key::Char('/'), false);
        for c in d.join("Projects/craft").to_string_lossy().chars() {
            st.key(Key::Char(c), false);
        }
        st.key(Key::Enter, false);
        assert_eq!(st.dir, d.join("Projects/craft"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn several_and_saving() {
        let d = tree("c");
        let mut o = opts(Mode::Open, &d);
        o.multiple = true;
        let mut st = State::new(o);
        st.key(Key::Char('G'), false);
        st.key(Key::Char(' '), false);
        st.key(Key::Char('k'), false);
        st.key(Key::Char('k'), false);
        st.key(Key::Char(' '), false);
        assert_eq!(st.primary(), "Open 2");
        match st.key(Key::Enter, false) {
            Flow::Done(v) => assert_eq!(v, vec![d.join("cover.png"), d.join("todo.txt")]),
            _ => panic!(),
        }
        // saving over a file asks once more
        let mut st = State::new(opts(Mode::Save, &d.join("todo.txt")));
        assert_eq!(st.name, "todo.txt");
        assert!(matches!(st.key(Key::Enter, false), Flow::Stay) && st.armed);
        match st.key(Key::Enter, false) {
            Flow::Done(v) => assert_eq!(v, vec![d.join("todo.txt")]),
            _ => panic!("the second ⏎ replaces it"),
        }
        // a new name saves at once; a folder's name goes there
        let mut st = State::new(opts(Mode::Save, &d.join("new.txt")));
        match st.key(Key::Enter, false) {
            Flow::Done(v) => assert_eq!(v, vec![d.join("new.txt")]),
            _ => panic!(),
        }
        let mut st = State::new(opts(Mode::Save, &d));
        for c in "Photos".chars() {
            st.key(Key::Char(c), false);
        }
        st.key(Key::Enter, false);
        assert_eq!(st.dir, d.join("Photos"));
        // n makes a folder
        let mut st = State::new(opts(Mode::Folder, &d));
        st.key(Key::Char('n'), false);
        for c in "Renders".chars() {
            st.key(Key::Char(c), false);
        }
        st.key(Key::Enter, false);
        assert!(d.join("Renders").is_dir());
        assert_eq!(st.lit().unwrap().name, "Renders");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// DUSK_FILES_PNG=dir cargo test -p dusk-pick files::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_FILES_PNG") else { return };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let cfg = Config::load();
        let k = Kit::new(&cfg);
        let d = tree("d");
        let save = |st: &State, hov: Hover, n: &str| {
            let s = draw(st, &k, hov).unwrap();
            s.write_to_png(&mut std::fs::File::create(out.join(n)).unwrap()).unwrap();
        };
        let mut st = State::new(Opts { title: Some("Choose a folder to work in".into()), ..opts(Mode::Folder, &d) });
        st.key(Key::Char('j'), false);
        save(&st, Hover::default(), "1-folder.png");
        let mut o = opts(Mode::Open, &d);
        o.multiple = true;
        o.filters = vec![Filter::parse("Everything | *"), Filter::parse("Images | *.png *.jpg")];
        let mut st = State::new(o);
        st.key(Key::Char('j'), false);
        st.key(Key::Char('j'), false);
        st.key(Key::Char(' '), false);
        save(&st, Hover { row: Some(4), ..Default::default() }, "2-open.png");
        let mut st = State::new(opts(Mode::Save, &d.join("todo.txt")));
        st.key(Key::Enter, false);
        save(&st, Hover::default(), "3-save.png");
        let mut st = State::new(opts(Mode::Open, &d));
        st.key(Key::Char('/'), false);
        st.key(Key::Char('z'), false);
        save(&st, Hover::default(), "4-empty.png");
        let _ = std::fs::remove_dir_all(&d);
    }
}
