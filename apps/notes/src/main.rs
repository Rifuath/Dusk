//! dusk-notes: Markdown notes with vim keys, kept with your class days.
//!
//! Left: your notes (every context, or just the course you're in), #tags, and the dates that
//! are coming up (from any note, yours or Claude's). Right: the note, in a vim editor, with the
//! Markdown styled as you type and pictures shown under their line.
//!
//!   dusk-notes                 today's note of the running session, else every note
//!   dusk-notes FILE.md         that note
//!   dusk-notes --version       Notes has its own version, apart from Dusk's
//!   dusk-notes --claude day|course|all [DIR]   ask Claude to write its note (no window)

mod mindmap;

use cairo::{Context, Format, ImageSurface};
use dusk_core::notebook::{self, Dated, Note};
use dusk_core::ui::{BtnKind, FieldState, Keys, Kit, RowState, ANYWHERE, BTN, G_ALERT, G_CHECK, G_SEARCH};
use dusk_core::x::{self, Font, Key, Keymap, Res, Xc};
use dusk_core::{ctx, Config, Palette, Rgb};
use dusk_notes::claude::{self, Scope};
use dusk_notes::cards::{self, Card, Deck};
use dusk_notes::math::{self, Formula};
use dusk_notes::md;
use dusk_notes::table::{self, Align};
use dusk_notes::vim::{Ed, Effect, Mode, K};
use mindmap::MapView;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

const SIDE: f64 = 320.0;
/// A row of two lines (tags, dates, the class), and of one (the All tab's tree).
const ROW: f64 = 48.0;
const TREE_ROW: f64 = 36.0;
/// The key line along the bottom.
const STATUS: f64 = dusk_core::ui::FOOT;

const LIST_KEYS: Keys = ("In the list", &[("j/k", "move"), ("h/l", "tabs"), ("⏎", "open, or fold"), ("n", "new note"), ("f", "new folder"), ("m", "as a mind map"), ("/", "find"), ("t", "tags"), ("d", "dates"), ("x", "to the bin"), ("u", "bring it back"), ("R", "revise its cards"), ("r", "read again"), ("Tab", "back to writing")]);
const WRITE_KEYS: Keys = ("While writing", &[("Tab", "the list"), ("Ctrl+B", "list on or off"), ("Ctrl+C", "copy what's selected"), ("Ctrl+V", "paste a picture"), ("gx", "open the link"), ("[[", "link a note"), ("gm", "as a mind map"), (":table", "a table"), (":image", "a picture"), (":todo", "a tick box"), (":shots", "add screenshots"), (":folder", "open its folder"), (":delete", "to the bin"), ("%", "the matching bracket"), ("* #", "find the word, on or back"), (":w", "save"), (":help", "these keys"), ("vim", "keys work too")]);
const CLAUDE_KEYS: Keys = ("Claude", &[("c", "sum up the class"), ("C", "the whole course"), ("O", "everything"), (":sum", "the same, writing"), (":ask", "then a question"), (":stop", "stop it")]);
const KEYS: &[Keys] = &[LIST_KEYS, WRITE_KEYS, ("Anywhere", ANYWHERE)];
const KEYS_CLAUDE: &[Keys] = &[LIST_KEYS, WRITE_KEYS, CLAUDE_KEYS, ("Anywhere", ANYWHERE)];

const LOGO: &str = include_str!("../../../assets/notes.svg");
const I_NOTES: &str = "\u{f082e}";
const I_TAG: &str = "\u{f0423}";
const I_DATE: &str = "\u{f00ed}";
const I_CLAUDE: &str = "\u{f0674}";
const I_NOTE: &str = "\u{f0219}";
const I_CARDS: &str = "\u{f0474}";
const I_FOLDER: &str = "\u{f024b}";
const I_FOLDER_OPEN: &str = "\u{f0770}";

enum Msg {
    X(Event),
    Claude(Result<String, String>, Scope, Option<String>),
    /// What Claude is doing now ("Reading Notes.md").
    Step(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    /// The running session's notes (only while one runs).
    Class,
    /// Every note, in folders: context › session.
    Notes,
    Tags,
    Dates,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    List,
    Editor,
}

struct Open {
    path: PathBuf,
    ed: Ed,
    saved: String,
    /// First line on screen.
    top: usize,
    /// When it last changed (autosave in insert mode after a pause).
    edited: Option<Instant>,
    /// Its too-long lines are yet to be broken: that waits for the first drawing, which knows
    /// how wide the text is.
    fresh: bool,
}

/// A round of flashcards.
struct Rev {
    /// What's revised: "Physics", "College", "every note".
    title: String,
    /// The cards still to see, the one shown first.
    queue: std::collections::VecDeque<Card>,
    /// Every card of what's revised (for when the next ones are due).
    all: Vec<Card>,
    /// The answer is showing.
    shown: bool,
    knew: usize,
    again: usize,
    /// Cards at the start of the round.
    total: usize,
    /// Missed once this round: they come back at the end, once.
    missed: std::collections::HashSet<u64>,
}

struct Job {
    pid: u32,
    /// What it has done so far (shared with the session menu).
    prog: notebook::Progress,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Row(usize),
    Tab(View),
    ClearTag,
    Editor,
    /// The revise card: turn it over, knew it, again, open its note.
    RevShow,
    RevKnew,
    RevAgain,
    RevNote,
    /// Write a note (the button while none is open).
    New,
    /// The tick box on this line.
    Tick(usize),
    Map,
    /// A cell of the table grid: a table this many columns and rows.
    Grid(usize, usize),
}

/// A line drawn in the editor (or a cell of a table's), for clicks.
struct Drawn {
    row: usize,
    /// The byte of the line it starts at.
    start: usize,
    x: f64,
    y: f64,
    h: f64,
    layout: pango::Layout,
}

/// A picture in the text, at this byte: a formula.
struct Inline {
    at: usize,
    f: Formula,
}

/// A piece of text ready to draw.
struct Text {
    l: pango::Layout,
    maths: Vec<Inline>,
}

type FormulaKey = (String, bool, u32, (u8, u8, u8));

struct App {
    pal: Palette,
    font: Font,
    /// Settings › Notes and Claude.
    notes: dusk_core::config::NotesConfig,
    all: Vec<Note>,
    texts: HashMap<PathBuf, String>,
    dates: Vec<Dated>,
    view: View,
    focus: Focus,
    /// The All tab's folders opened (true) or closed (false); by default a context is open and
    /// a session closed.
    folds: HashMap<String, bool>,
    tag: Option<String>,
    query: String,
    searching: bool,
    /// `[[` typed: the list picks a note to link to. Whether the list showed before.
    linking: Option<bool>,
    /// `:table` with no size: the grid picking one, columns and rows (the header not counted).
    grid: Option<(usize, usize)>,
    /// f in the list: a new folder in Normal, its name being typed.
    new_folder: Option<String>,
    sel: usize,
    list_top: usize,
    open: Option<Open>,
    job: Option<Job>,
    /// A message for a moment: (text, is it bad news).
    note: Option<(String, bool)>,
    images: HashMap<(PathBuf, u32), Option<ImageSurface>>,
    hits: Vec<(f64, f64, f64, f64, Hit)>,
    drawn: Vec<Drawn>,
    /// Formulas drawn before.
    formulas: RefCell<HashMap<FormulaKey, Result<Formula, String>>>,
    /// How wide each table's columns are (its rows, the room it has).
    columns: RefCell<HashMap<(Vec<String>, u32), Vec<f64>>>,
    /// The open note as a mind map.
    map: Option<MapView>,
    /// Where the mouse button went down in the text: (x, y), (row, col).
    press: Option<((f64, f64), (usize, usize))>,
    mouse: (f64, f64),
    quit: bool,
    /// The open note while it isn't saved yet (today's note before you write in it): listed
    /// first, so the list shows what's open.
    draft: Option<Note>,
    /// When each flashcard comes back.
    deck: Deck,
    /// Revising: the cards going through now.
    rev: Option<Rev>,
    /// The session Notes last looked at (context, session): when it changes, Notes follows.
    followed: Option<(String, String)>,
    /// The list on the left shown (Ctrl+B hides it; it's always there when no note is open).
    side: bool,
    /// The background's opacity (1 = solid); the text is always solid.
    alpha: f64,
    /// Claude working for someone else (the session menu): shown the same way.
    outside: Option<notebook::Progress>,
    /// The note moved to the bin last: (where it was, where it is now, its title). u brings it back.
    binned: Option<(PathBuf, PathBuf, String)>,
    /// ? was pressed (or :help typed).
    want_help: bool,
    /// The parts shared with the popups.
    k: Kit,
}

// ------------------------------------------------------------------ the notes and their list

enum Row<'a> {
    Note(&'a Note),
    /// A folder in the All tab: a context, or a session in it.
    Folder(Folder),
    Tag(String, usize),
    Date(&'a Dated),
}

struct Folder {
    key: String,
    label: String,
    depth: usize,
    open: bool,
    count: usize,
    context: String,
    session: String,
}

fn fold_key(context: &str, session: &str) -> String {
    if session.is_empty() { format!("{context}/") } else { format!("{context}/{session}") }
}

impl App {
    fn new(pal: Palette, font: &str, notes: dusk_core::config::NotesConfig) -> App {
        App {
            k: Kit::with(pal.clone(), font),
            pal,
            font: Font::new(font),
            notes,
            all: vec![],
            texts: HashMap::new(),
            dates: vec![],
            view: View::Notes,
            focus: Focus::List,
            folds: HashMap::new(),
            tag: None,
            query: String::new(),
            searching: false,
            linking: None,
            grid: None,
            new_folder: None,
            sel: 0,
            list_top: 0,
            open: None,
            job: None,
            note: None,
            images: HashMap::new(),
            hits: vec![],
            drawn: vec![],
            formulas: RefCell::default(),
            columns: RefCell::default(),
            map: None,
            press: None,
            mouse: (0.0, 0.0),
            quit: false,
            binned: None,
            want_help: false,
            outside: None,
            draft: None,
            side: true,
            alpha: 1.0,
            followed: None,
            deck: Deck::default(),
            rev: None,
        }
    }

    fn reload(&mut self) {
        self.all = notebook::all();
        self.texts = self.all.iter().filter_map(|n| std::fs::read_to_string(&n.path).ok().map(|t| (n.path.clone(), t.to_lowercase()))).collect();
        self.dates = notebook::upcoming(&self.all, chrono::Local::now().date_naive());
    }

    /// In the Class tab: the running session's notes only.
    fn in_scope(&self, n: &Note) -> bool {
        match (&self.view, &self.followed) {
            (View::Class, Some((c, s))) => n.context == *c && n.session == *s,
            _ => true,
        }
    }

    /// The tabs there are now: Class only while a session runs.
    fn tabs(&self) -> Vec<View> {
        let mut v = vec![];
        if self.followed.is_some() {
            v.push(View::Class);
        }
        v.extend([View::Notes, View::Tags, View::Dates]);
        v
    }

    /// Where the list starts, and where Esc goes back to.
    fn home_view(&self) -> View {
        if self.followed.is_some() { View::Class } else { View::Notes }
    }

    /// A list of notes (Class or All), not of tags or dates.
    fn listing(&self) -> bool {
        matches!(self.view, View::Class | View::Notes)
    }

    fn folder_open(&self, key: &str, depth: usize) -> bool {
        // searching or a #tag: every folder with a match is open
        if !self.query.is_empty() || self.tag.is_some() {
            return true;
        }
        self.folds.get(key).copied().unwrap_or(depth == 0)
    }

    /// Open the folders a note is in, so it can be lit.
    fn reveal(&mut self, path: &Path) {
        let found = self.all.iter().chain(self.draft.iter()).find(|n| n.path == path).map(|n| (n.context.clone(), n.session.clone()));
        if let Some((c, s)) = found {
            self.folds.insert(fold_key(&c, ""), true);
            if !s.is_empty() {
                self.folds.insert(fold_key(&c, &s), true);
            }
        }
    }

    /// The All tab: contexts, their sessions, their notes; newest first at each level.
    fn tree(&self) -> Vec<Row<'_>> {
        let mut groups: Vec<(String, Vec<(String, Vec<&Note>)>)> = vec![];
        for n in self.shown_notes() {
            let gi = match groups.iter().position(|(c, _)| *c == n.context) {
                Some(i) => i,
                None => {
                    groups.push((n.context.clone(), vec![]));
                    groups.len() - 1
                }
            };
            let ss = &mut groups[gi].1;
            match ss.iter_mut().find(|(s, _)| *s == n.session) {
                Some(x) => x.1.push(n),
                None => ss.push((n.session.clone(), vec![n])),
            }
        }
        let mut rows = vec![];
        for (c, sessions) in groups {
            let key = fold_key(&c, "");
            let open = self.folder_open(&key, 0);
            let count = sessions.iter().map(|(_, ns)| ns.len()).sum();
            let label = if c.is_empty() { "Normal".to_string() } else { c.clone() };
            rows.push(Row::Folder(Folder { key, label, depth: 0, open, count, context: c.clone(), session: String::new() }));
            if !open {
                continue;
            }
            for (s, ns) in sessions {
                if s.is_empty() {
                    rows.extend(ns.into_iter().map(Row::Note));
                    continue;
                }
                let key = fold_key(&c, &s);
                let open = self.folder_open(&key, 1);
                rows.push(Row::Folder(Folder { key, label: s.clone(), depth: 1, open, count: ns.len(), context: c.clone(), session: s.clone() }));
                if open {
                    rows.extend(ns.into_iter().map(Row::Note));
                }
            }
        }
        rows
    }

    fn shown_notes(&self) -> Vec<&Note> {
        let q = self.query.to_lowercase();
        let draft = self.draft.iter().filter(|d| !self.all.iter().any(|n| n.path == d.path));
        draft
            .chain(self.all.iter())
            .filter(|n| self.in_scope(n))
            .filter(|n| self.tag.as_ref().is_none_or(|t| n.tags.contains(t)))
            .filter(|n| {
                q.is_empty() || n.title.to_lowercase().contains(&q) || n.place().to_lowercase().contains(&q) || self.texts.get(&n.path).is_some_and(|t| t.contains(&q))
            })
            .collect()
    }

    fn rows(&self) -> Vec<Row<'_>> {
        match self.view {
            View::Class => self.shown_notes().into_iter().map(Row::Note).collect(),
            View::Notes => self.tree(),
            View::Tags => {
                let mut count: Vec<(String, usize)> = vec![];
                for n in self.all.iter() {
                    for t in &n.tags {
                        match count.iter_mut().find(|(x, _)| x == t) {
                            Some(c) => c.1 += 1,
                            None => count.push((t.clone(), 1)),
                        }
                    }
                }
                count.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                count.into_iter().map(|(t, n)| Row::Tag(t, n)).collect()
            }
            View::Dates => self
                .dates
                .iter()
                .map(Row::Date)
                .collect(),
        }
    }

    fn scope_label(&self) -> String {
        match (&self.view, &self.followed) {
            (View::Class, Some((c, s))) => format!("{c} › {s}"),
            _ => "every context".into(),
        }
    }

    fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.note = Some((text.into(), bad));
    }

    // -------------------------------------------------------------- opening and saving

    fn save(&mut self) {
        let Some(o) = &mut self.open else { return };
        let text = o.ed.text();
        if text == o.saved {
            o.edited = None;
            return;
        }
        // an empty note that was never saved isn't made
        if !o.path.exists() && text.trim().is_empty() {
            return;
        }
        if let Some(d) = o.path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match std::fs::write(&o.path, &text) {
            Ok(()) => {
                o.saved = text;
                o.edited = None;
                self.reload();
            }
            Err(e) => self.say(format!("Couldn't save: {e}"), true),
        }
    }

    fn open_path(&mut self, path: &Path, at_line: Option<usize>) {
        self.save();
        self.map = None;
        self.press = None;
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut ed = Ed::new(&text);
        let saved = if path.exists() { ed.text() } else { String::new() };
        self.draft = (!path.exists()).then(|| {
            let (context, session, day) = match scope_of_path(path) {
                Some(Scope::Day(d, c, s)) => (c, s, d.file_name().and_then(|n| ctx::parse_day(&n.to_string_lossy()))),
                _ => (String::new(), String::new(), None),
            };
            let title = if day == Some(chrono::Local::now().date_naive()) && path.file_name().is_some_and(|f| f == notebook::MINE) { "Today's note (not written yet)" } else { "New note (not written yet)" };
            Note { path: path.to_path_buf(), context, session, day, claude: false, title: title.into(), tags: vec![], modified: chrono::Local::now().timestamp() }
        });
        if let Some(l) = at_line {
            ed.row = l.min(ed.lines.len() - 1);
        }
        save_last(path);
        self.open = Some(Open { path: path.to_path_buf(), ed, saved, top: at_line.unwrap_or(0).saturating_sub(3), edited: None, fresh: true });
        self.reveal(path);
        self.focus = Focus::Editor;
    }

    fn open_note(&self) -> Option<&Note> {
        let o = self.open.as_ref()?;
        self.all.iter().find(|n| n.path == o.path)
    }

    /// What the open note is about, for Claude: its day, its course, or everything.
    fn open_scope(&self) -> Scope {
        if let Some(n) = self.open_note() {
            return Scope::of(n);
        }
        // a new day note not saved yet
        if let Some(o) = &self.open {
            if let Some(s) = scope_of_path(&o.path) {
                return s;
            }
        }
        match &self.followed {
            Some((c, s)) => ctx::session(c, s).map(|(_, x)| Scope::Session(x.dir, c.clone(), s.clone())).unwrap_or(Scope::All),
            None => Scope::All,
        }
    }

    /// `n`: today's note of the running session, else a new note in the course or in Normal.
    /// Today's note for the running class (Notes.md in the day folder), at its end.
    fn today_note(&mut self) {
        if let Some(a) = ctx::active() {
            let p = notebook::day_note(&a.day);
            self.open_path(&p, None);
            if let Some(o) = &mut self.open {
                o.ed.row = o.ed.lines.len() - 1;
            }
        }
    }

    fn new_note(&mut self) {
        // in a session: today's note first; once that's written, another note in the day's folder
        if let Some(a) = ctx::active() {
            let today = notebook::day_note(&a.day);
            let open_is_today = self.open.as_ref().is_some_and(|o| o.path == today);
            if !today.exists() && !open_is_today {
                self.today_note();
                return;
            }
            let _ = std::fs::create_dir_all(&a.day);
            let p = notebook::new_note_in(&a.day);
            self.open_path(&p, None);
            if let Some(o) = &mut self.open {
                o.ed.key(K::Ch('i'));
                for c in "# ".chars() {
                    o.ed.key(K::Ch(c));
                }
            }
            return;
        }
        // no session: in the course whose folder is lit (All tab), else in Normal
        let lit = match self.rows().get(self.sel) {
            Some(Row::Folder(f)) if !f.session.is_empty() => Some((f.context.clone(), f.session.clone())),
            _ => None,
        };
        let p = match &lit {
            Some((c, s)) if c.is_empty() => notebook::new_note_in(&notebook::normal_dir().join(s)),
            Some((c, s)) => match ctx::session(c, s) {
                Some((_, x)) => {
                    notebook::new_note_in(&x.dir)
                }
                None => notebook::new_normal_note(),
            },
            None => notebook::new_normal_note(),
        };
        self.open_path(&p, None);
        if let Some(o) = &mut self.open {
            o.ed.key(K::Ch('i'));
            for c in "# ".chars() {
                o.ed.key(K::Ch(c));
            }
        }
    }

    // -------------------------------------------------------------- Claude

    fn ask_claude(&mut self, scope: Scope, ask: Option<String>, tx: &Sender<Msg>) {
        if self.job.is_some() {
            self.say("Claude is still on the last one (:stop to stop it)", true);
            return;
        }
        self.save();
        // the settings may have changed since Notes opened
        self.notes = Config::load().notes;
        match claude::start(&scope, ask.as_deref(), &self.notes) {
            Ok(child) => {
                let pid = child.id();
                let mut prog = notebook::Progress::new(&scope.label(), &scope.note(), ask.as_deref());
                prog.pid = pid;
                prog.save();
                self.outside = None;
                self.job = Some(Job { pid, prog });
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let tx2 = tx.clone();
                    let r = claude::follow(child, |s| {
                        let _ = tx2.send(Msg::Step(s));
                    });
                    let _ = tx.send(Msg::Claude(r, scope, ask));
                });
            }
            Err(e) => self.say(e, true),
        }
    }

    fn claude_done(&mut self, r: Result<String, String>, scope: Scope, ask: Option<String>) {
        let stopped = self.job.is_none();
        if let Some(mut j) = self.job.take() {
            j.prog.finish(r.as_ref().err().cloned());
        }
        self.reload();
        match r {
            Ok(answer) => {
                let note = scope.note();
                let what = match &ask {
                    Some(_) => format!("Claude answered in {}", short_path(&note)),
                    None => format!("Claude wrote its notes on {}", scope.label()),
                };
                notify(&what, ask.as_ref().map(|_| answer.as_str()).unwrap_or(""));
                // show it (unless you're typing in another note)
                let busy = self.naming() || self.open.as_ref().is_some_and(|o| o.ed.mode == Mode::Insert && o.path != note);
                if !busy {
                    let end = ask.is_some();
                    self.open_path(&note, None);
                    if let Some(o) = &mut self.open {
                        if end {
                            // the answer is the last section
                            let at = o.ed.lines.iter().rposition(|l| l.starts_with("## Q:")).unwrap_or(0);
                            o.ed.row = at;
                            o.top = at;
                        }
                    }
                }
                self.say(what, false);
            }
            Err(_) if stopped => self.say("Stopped Claude", false),
            Err(e) => self.say(format!("Claude: {e}"), true),
        }
    }

    /// Claude started from the session menu: follow it, and show its note when it's done.
    fn follow_outside(&mut self) {
        if self.job.is_some() {
            return;
        }
        let was = self.outside.as_ref().is_some_and(|o| o.working());
        self.outside = notebook::progress();
        let now = self.outside.as_ref().is_some_and(|o| o.working());
        if was && !now {
            self.reload();
            if let Some(o) = self.outside.clone() {
                if o.error.is_empty() {
                    let open_is_it = self.open.as_ref().is_some_and(|x| x.path == o.note);
                    let busy = self.open.as_ref().is_some_and(|x| x.ed.mode == Mode::Insert || x.ed.text() != x.saved);
                    if (open_is_it || !busy) && !self.naming() {
                        self.open_path(&o.note, None);
                    }
                    self.say(format!("Claude wrote its notes on {}", o.label), false);
                } else {
                    self.say(format!("Claude: {}", o.error), true);
                }
            }
        }
    }

    // -------------------------------------------------------------- commands (:sum, :ask …)

    fn command(&mut self, cmd: &str, tx: &Sender<Msg>) {
        let (name, arg) = cmd.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((cmd, ""));
        match name {
            "sum" | "summary" | "summarise" | "summarize" | "claude" => {
                let s = self.open_scope();
                self.ask_claude(s, None, tx);
            }
            "course" => {
                let s = self.open_scope().course();
                self.ask_claude(s, None, tx);
            }
            "overview" | "all" => self.ask_claude(Scope::All, None, tx),
            "ask" if !arg.is_empty() => {
                let s = self.open_scope().course();
                self.ask_claude(s, Some(arg.to_string()), tx);
            }
            "ask" => self.say("Write the question after it: :ask when is the exam?", true),
            "delete" | "del" | "rm" => match &self.open {
                Some(o) => {
                    let path = o.path.clone();
                    let title = self.open_note().map(|n| n.title.clone()).unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
                    if !path.exists() {
                        // never saved: nothing to keep
                        self.open = None;
                        self.focus = Focus::List;
                    } else {
                        self.delete(&path, &title);
                    }
                }
                None => self.say("Open the note first", false),
            },
            "stop" => match &mut self.job {
                Some(j) => {
                    let _ = std::process::Command::new("kill").arg(j.pid.to_string()).status();
                    j.prog.finish(Some("stopped".into()));
                    self.job = None;
                }
                None => self.say("Claude isn't working on anything", false),
            },
            "map" | "mindmap" => self.open_map(),
            "table" => self.make_table(arg),
            "image" | "img" | "picture" => self.insert_image(),
            "todo" | "task" | "check" => {
                if let Some(o) = &mut self.open {
                    o.ed.toggle_todo();
                }
                self.save();
            }
            "shots" | "pics" => self.insert_shots(),
            "new" => self.new_note(),
            "help" | "keys" => self.want_help = true,
            "revise" | "rev" => self.start_revise(),
            "e" | "edit" if !arg.is_empty() => {
                let p = expand(arg, self.open.as_ref().map(|o| o.path.as_path()));
                self.open_path(&p, None);
            }
            "folder" | "open" => {
                if let Some(o) = &self.open {
                    if let Some(d) = o.path.parent() {
                        let _ = std::fs::create_dir_all(d);
                        spawn("xdg-open", &[&d.to_string_lossy()]);
                    }
                }
            }
            _ => self.say(format!("Not a command: {cmd}  (try :map :table :todo :sum :ask … :shots)"), true),
        }
    }

    /// `:table`, `:table 4x3`: an empty table to fill in; in a table, line it up.
    fn make_table(&mut self, size: &str) {
        let Some(o) = &mut self.open else { return };
        if o.ed.tidy_table() {
            self.save();
        } else if size.is_empty() {
            self.grid = Some((3, 2));
        } else {
            self.put_table(size);
        }
    }

    /// A new table under the cursor, `size` "columns x rows".
    fn put_table(&mut self, size: &str) {
        let Some(o) = &mut self.open else { return };
        {
            let Some(rows) = table::new_table(size) else {
                self.say("Columns, then rows: :table 4x3", true);
                return;
            };
            let r = o.ed.row;
            let blank = o.ed.lines[r].trim().is_empty();
            let first = if blank { r } else { r + 1 };
            let mut with = if blank { vec![] } else { vec![o.ed.lines[r].clone()] };
            with.extend(rows);
            o.ed.replace(r, r, with);
            o.ed.row = first;
            o.ed.col = 2;
            o.ed.mode = Mode::Insert;
        }
        self.save();
    }

    /// `:shots`: a picture line for each screenshot of the day that the note doesn't show yet.
    fn insert_shots(&mut self) {
        let Some(o) = &mut self.open else { return };
        let Some(dir) = o.path.parent() else { return };
        let shots = dir.join("Screenshots");
        let mut files: Vec<String> = std::fs::read_dir(&shots)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| dusk_core::filekind::of(n) == Some(dusk_core::filekind::Kind::Picture))
            .collect();
        files.sort();
        let text = o.ed.text();
        let new: Vec<String> = files.into_iter().filter(|f| !text.contains(f.as_str()) && !text.contains(&f.replace(' ', "%20"))).map(|f| format!("![{}](<Screenshots/{f}>)", f.trim_end_matches(".png"))).collect();
        if new.is_empty() {
            self.say("No new screenshots today", false);
            return;
        }
        let n = new.len();
        let at = o.ed.row + 1;
        for (i, l) in new.into_iter().enumerate() {
            o.ed.lines.insert(at + i, l);
        }
        o.ed.row = at + n - 1;
        o.edited = Some(Instant::now());
        self.save();
        self.say(format!("Added {n} screenshot{}", if n == 1 { "" } else { "s" }), false);
    }

    /// Ctrl+V: a picture on the clipboard is saved next to the note; text is typed in.
    fn paste(&mut self) {
        let Some(o) = &mut self.open else { return };
        let targets = dusk_core::sys::output("xclip", &["-o", "-selection", "clipboard", "-t", "TARGETS"]);
        if targets.lines().any(|t| t.trim() == "image/png") {
            let dir = o.path.parent().map(Path::to_path_buf).unwrap_or_default();
            let name = format!("Pasted {}.png", chrono::Local::now().format("%H-%M-%S"));
            let _ = std::fs::create_dir_all(&dir);
            let ok = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("xclip -o -selection clipboard -t image/png > {}", sh_quote(&dir.join(&name).to_string_lossy())))
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                picture_line(o, &name);
            }
        } else if let Some(t) = std::process::Command::new("xclip").args(["-o", "-selection", "clipboard"]).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()) {
            o.ed.insert_text(&t.replace("\r\n", "\n"));
            o.edited = Some(Instant::now());
        }
    }

    /// `:image`: a picture picked in the file picker, copied next to the note (unless it's
    /// there already) and shown under the cursor.
    fn insert_image(&mut self) {
        let Some(dir) = self.open.as_ref().and_then(|o| o.path.parent().map(Path::to_path_buf)) else { return };
        let picked = std::process::Command::new("dusk-pick")
            .args(["zenity", "--file-selection", "--title", "A picture for the note", "--file-filter", "Pictures | *.png *.jpg *.jpeg *.gif *.webp *.bmp *.svg"])
            .output();
        // nothing picked (Esc): nothing to do
        let Some(src) = picked.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty()) else { return };
        let src = PathBuf::from(src);
        let name = if src.parent() == Some(dir.as_path()) {
            src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            let name = free_name(&dir, &src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "picture.png".into()));
            let _ = std::fs::create_dir_all(&dir);
            if let Err(e) = std::fs::copy(&src, dir.join(&name)) {
                return self.say(format!("Couldn't copy the picture: {e}"), true);
            }
            name
        };
        if let Some(o) = &mut self.open {
            picture_line(o, &name);
        }
        self.save();
    }

    // -------------------------------------------------------------- keys

    fn key(&mut self, key: Key, ctrl: bool, tx: &Sender<Msg>) {
        self.note = None;
        if self.rev.is_some() {
            if key == Key::Char('?') {
                self.want_help = true;
                return;
            }
            self.rev_key(key);
            return;
        }
        if ctrl && key == Key::Char('b') && !self.naming() {
            self.toggle_side();
            return;
        }
        if !self.shows_side() {
            self.focus = Focus::Editor;
        }
        if self.focus == Focus::Editor && self.map.is_some() {
            self.map_key(key, ctrl);
        } else if self.focus == Focus::Editor && self.open.is_some() {
            self.editor_key(key, ctrl, tx);
        } else {
            self.list_key(key, ctrl, tx);
        }
    }

    /// Text is being typed (not commands): only then does Caps Lock change letters.
    fn typing(&self) -> bool {
        let in_editor = self.focus == Focus::Editor || !self.shows_side();
        self.naming()
            || self.searching
            || self.new_folder.is_some()
            || (in_editor && self.map.is_none() && self.open.as_ref().is_some_and(|o| matches!(o.ed.mode, Mode::Insert | Mode::Command | Mode::Search)))
    }

    fn editor_key(&mut self, key: Key, ctrl: bool, tx: &Sender<Msg>) {
        if let Some((c, r)) = self.grid {
            self.grid = match key {
                Key::Char('h') | Key::Left => Some((c.saturating_sub(1).max(1), r)),
                Key::Char('l') | Key::Right => Some(((c + 1).min(GRID), r)),
                Key::Char('k') | Key::Up => Some((c, r.saturating_sub(1).max(1))),
                Key::Char('j') | Key::Down => Some((c, (r + 1).min(GRID))),
                Key::Enter | Key::Char(' ') => {
                    self.put_table(&format!("{c}x{r}"));
                    None
                }
                _ => None,
            };
            return;
        }
        let Some(o) = &mut self.open else { return };
        let normal = o.ed.mode == Mode::Normal && o.ed.pending().is_empty();
        // the app's own keys
        if ctrl && key == Key::Char('s') {
            self.save();
            self.say("Saved", false);
            return;
        }
        if normal && key == Key::Tab {
            self.save();
            if !self.side {
                self.side = true;
                save_side(true);
            }
            self.focus = Focus::List;
            return;
        }
        // Esc in Normal with the list hidden: nothing to go back to, so hide Notes (like :q)
        if normal && !self.side && (key == Key::Escape || (ctrl && key == Key::Char('['))) {
            self.save();
            self.quit = true;
            return;
        }
        // gm: the note as a mind map
        if o.ed.mode == Mode::Normal && o.ed.pending() == "g" && key == Key::Char('m') {
            o.ed.key(K::Esc);
            self.open_map();
            return;
        }
        // gx / gf: open the link or file under the cursor; Enter: the [[note]] under it
        if o.ed.mode == Mode::Normal && o.ed.pending() == "g" && matches!(key, Key::Char('x' | 'f')) {
            o.ed.key(K::Esc);
            self.follow_link(false);
            return;
        }
        if o.ed.mode == Mode::Normal && o.ed.pending().is_empty() && key == Key::Enter && self.follow_link(true) {
            return;
        }
        let Some(o) = &mut self.open else { return };
        let k = match (key, ctrl) {
            (Key::Char(c), true) => K::Ctrl(c.to_ascii_lowercase()),
            (Key::Char(c), false) => K::Ch(c),
            (Key::Enter, _) => K::Enter,
            (Key::Escape, _) => K::Esc,
            (Key::Backspace, _) => K::Back,
            (Key::Delete, _) => K::Del,
            (Key::Tab, _) => K::Tab,
            (Key::Up, _) => K::Up,
            (Key::Down, _) => K::Down,
            (Key::Left, _) => K::Left,
            (Key::Right, _) => K::Right,
            (Key::Home, _) => K::Home,
            (Key::End, _) => K::End,
            (Key::PageUp, _) => K::PgUp,
            (Key::PageDown, _) => K::PgDn,
            _ => return,
        };
        // Ctrl+[ is Esc
        let k = if k == K::Ctrl('[') { K::Esc } else { k };
        let bracket = k == K::Ch('[');
        let fx = o.ed.key(k);
        if let Some(t) = o.ed.last_copy.take() {
            copy(&t);
        }
        if o.ed.text() != o.saved {
            o.edited.get_or_insert_with(Instant::now);
        }
        let insert = o.ed.mode == Mode::Insert;
        // [[ starts a link: the list finds the note
        if insert && bracket && o.ed.lines[o.ed.row].chars().take(o.ed.col).collect::<String>().ends_with("[[") {
            self.linking = Some(self.side);
            self.side = true;
            self.focus = Focus::List;
            self.set_view(self.home_view());
            (self.searching, self.tag, self.sel) = (true, None, 0);
            self.query.clear();
            return;
        }
        if let Some(m) = o.ed.message.clone() {
            self.say(m, false);
        }
        match fx {
            Effect::Changed if !insert => self.save(),
            Effect::Save => {
                self.save();
                self.say("Saved", false);
            }
            Effect::Quit | Effect::SaveQuit => {
                self.save();
                // with the list hidden there's nothing to go back to: hide Notes, like q in the list
                if self.side {
                    self.focus = Focus::List;
                } else {
                    self.quit = true;
                }
            }
            Effect::Copy(t) => {
                copy(&t);
                self.say("Copied", false);
            }
            Effect::Paste => self.paste(),
            Effect::Cmd(c) => self.command(&c, tx),
            _ => {}
        }
    }

    fn list_key(&mut self, key: Key, ctrl: bool, tx: &Sender<Msg>) {
        let n = self.rows().len();
        if let Some(name) = &mut self.new_folder {
            match key {
                Key::Escape => self.new_folder = None,
                Key::Char('c' | '[') if ctrl => self.new_folder = None,
                Key::Backspace => {
                    name.pop();
                }
                Key::Char('u') if ctrl => name.clear(),
                Key::Char(c) if !ctrl && c != '/' => name.push(c),
                Key::Enter => {
                    let name = self.new_folder.take().unwrap_or_default();
                    self.make_folder(name.trim());
                }
                _ => {}
            }
            return;
        }
        if self.linking.is_some() && key == Key::Escape {
            self.end_link(None);
            return;
        }
        if self.searching {
            match key {
                Key::Enter if self.linking.is_some() => {
                    self.searching = false;
                    // the first note found (not a folder over it)
                    let rows = self.rows();
                    if !matches!(rows.get(self.sel), Some(Row::Note(_))) {
                        self.sel = rows.iter().position(|r| matches!(r, Row::Note(_))).unwrap_or(self.sel);
                    }
                    self.choose();
                    return;
                }
                Key::Escape => {
                    self.searching = false;
                    self.query.clear();
                }
                Key::Enter | Key::Down | Key::Tab => self.searching = false,
                // past the last letter it takes the #tag away, then stops searching
                Key::Backspace => {
                    if self.query.pop().is_none() && self.tag.take().is_none() {
                        self.searching = false;
                    }
                }
                Key::Char('u') if ctrl => self.query.clear(),
                Key::Char(c) if !ctrl => self.query.push(c),
                _ => {}
            }
            self.sel = 0;
            return;
        }
        let k = match (key, ctrl) {
            (Key::Char('d'), true) => Key::PageDown,
            (Key::Char('u'), true) => Key::PageUp,
            (Key::Char('['), true) | (Key::Char('c'), true) => Key::Escape,
            (k, _) => k,
        };
        match k {
            Key::Char('j') | Key::Down => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
            Key::Char('k') | Key::Up => self.sel = self.sel.saturating_sub(1),
            Key::Char('g') | Key::Home => self.sel = 0,
            Key::Char('G') | Key::End => self.sel = n.saturating_sub(1),
            Key::PageDown => self.sel = (self.sel + 6).min(n.saturating_sub(1)),
            Key::PageUp => self.sel = self.sel.saturating_sub(6),
            Key::Enter | Key::Char(' ') => self.choose(),
            // h l: the tabs (Notes, Tags, Coming up)
            Key::Char('l') | Key::Right => self.step_tab(1),
            Key::Char('h') | Key::Left => self.step_tab(-1),
            Key::Escape if self.view != self.home_view() => self.set_view(self.home_view()),
            Key::Escape if self.tag.is_some() => {
                self.tag = None;
                self.sel = 0;
            }
            Key::Escape if !self.query.is_empty() => {
                self.query.clear();
                self.sel = 0;
            }
            Key::Escape | Key::Char('q') => {
                self.save();
                self.quit = true;
            }
            Key::Char('/') => {
                if !self.listing() {
                    self.set_view(self.home_view());
                }
                self.searching = true;
            }
            Key::Char('n') => self.new_note(),
            Key::Char('f') => self.new_folder = Some(String::new()),
            Key::Char('m') if matches!(self.rows().get(self.sel), Some(Row::Note(_))) => {
                self.choose();
                self.open_map();
            }
            Key::Char('u') => self.undelete(),
            Key::Char('?') => self.want_help = true,
            Key::Char('t') => self.set_view(if self.view == View::Tags { self.home_view() } else { View::Tags }),
            Key::Char('d') => self.set_view(if self.view == View::Dates { self.home_view() } else { View::Dates }),
            // a: this class or everything
            Key::Char('a') if self.followed.is_some() => self.set_view(if self.view == View::Class { View::Notes } else { View::Class }),
            Key::Char('x') if self.listing() => {
                let lit = match self.rows().get(self.sel) {
                    Some(Row::Note(n)) => Some((n.path.clone(), n.title.clone())),
                    _ => None,
                };
                if let Some((path, title)) = lit {
                    self.delete(&path, &title);
                }
            }
            // Backspace in the list works like in the search box: a letter, then the #tag
            Key::Backspace if self.listing() => {
                if self.query.pop().is_none() {
                    self.tag = None;
                }
                self.sel = 0;
            }
            Key::Char('R') => self.start_revise(),
            Key::Char('r') => {
                self.reload();
                self.say("Read again", false);
            }
            // Tab: the list away, back to writing (Tab in the editor brings it back)
            Key::Tab if self.open.is_some() => self.toggle_side(),
            Key::Char(c @ ('c' | 'C' | 'O')) => {
                let base = match self.rows().get(self.sel) {
                    Some(Row::Note(n)) => Scope::of(n),
                    Some(Row::Folder(f)) if !f.session.is_empty() => ctx::session(&f.context, &f.session).map(|(_, x)| Scope::Session(x.dir, f.context.clone(), f.session.clone())).unwrap_or(Scope::All),
                    Some(Row::Folder(_)) => Scope::All,
                    _ => self.open_scope(),
                };
                let s = match c {
                    'c' => base,
                    'C' => base.course(),
                    _ => Scope::All,
                };
                self.ask_claude(s, None, tx);
            }
            Key::Char(d @ '1'..='9') => {
                let i = d as usize - '1' as usize;
                if i < n {
                    self.sel = i;
                    self.choose();
                }
            }
            _ => {}
        }
    }

    /// A folder in Normal, with its first note open (a folder shows once a note is in it).
    fn make_folder(&mut self, name: &str) {
        if name.is_empty() || name.starts_with('.') {
            return self.say("Give the folder a name", true);
        }
        let dir = notebook::normal_dir().join(name);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return self.say(format!("Couldn't make {name}: {e}"), true);
        }
        self.open_path(&notebook::new_note_in(&dir), None);
        if let Some(o) = &mut self.open {
            o.ed.key(K::Ch('i'));
            for c in "# ".chars() {
                o.ed.key(K::Ch(c));
            }
        }
        self.say(format!("{name} is in Normal; it stays once this note has words"), false);
    }

    /// `x` / `:delete`: the note goes to the bin, and `u` brings it back.
    fn delete(&mut self, path: &Path, title: &str) {
        // the open one isn't saved again after it's gone
        if self.open.as_ref().is_some_and(|o| o.path == path) {
            self.save();
            self.open = None;
            self.focus = Focus::List;
        }
        match trash(path) {
            Ok(to) => {
                self.binned = Some((path.to_path_buf(), to, title.to_string()));
                self.reload();
                self.say(format!("“{title}” is in the bin. u brings it back"), false);
            }
            Err(e) => self.say(format!("Couldn't delete it: {e}"), true),
        }
    }

    /// `u`: the note deleted last, back where it was.
    fn undelete(&mut self) {
        let Some((path, from, title)) = self.binned.take() else {
            self.say("Nothing to bring back", false);
            return;
        };
        if path.exists() {
            self.say(format!("There's a new note in its place; “{title}” stays in the bin"), true);
            return;
        }
        match std::fs::rename(&from, &path) {
            Ok(()) => {
                let name = from.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if let Some(bin) = from.parent().and_then(Path::parent) {
                    let _ = std::fs::remove_file(bin.join("info").join(format!("{name}.trashinfo")));
                }
                self.reload();
                self.reveal(&path);
                if let Some(i) = self.rows().iter().position(|r| matches!(r, Row::Note(n) if n.path == path)) {
                    self.sel = i;
                }
                self.say(format!("“{title}” is back"), false);
            }
            Err(e) => self.say(format!("Couldn't bring it back: {e}"), true),
        }
    }

    /// Shown again: if the session changed since Notes last looked, go with it (the new class
    /// and today's note for it; every note once it ended). The same session: left as it was.
    fn follow_session(&mut self) {
        let now = ctx::active().map(|a| (a.context, a.session));
        if now == self.followed {
            return;
        }
        self.save();
        self.followed = now.clone();
        self.tag = None;
        self.query.clear();
        self.searching = false;
        self.set_view(self.home_view());
        if self.followed.is_some() {
            self.today_note();
        } else {
            self.focus = Focus::List;
        }
    }

    /// Is the list on screen, and how wide.
    fn shows_side(&self) -> bool {
        self.side || self.open.is_none()
    }

    fn side_w(&self) -> f64 {
        if self.shows_side() { SIDE } else { 0.0 }
    }

    /// Ctrl+B: the list away (more room to write) or back, remembered for next time.
    fn toggle_side(&mut self) {
        if self.shows_side() && self.open.is_some() {
            self.side = false;
            self.focus = Focus::Editor;
        } else {
            // back: and you're in it, to pick another note
            self.save();
            self.side = true;
            self.focus = Focus::List;
        }
        save_side(self.side);
    }

    fn set_view(&mut self, v: View) {
        self.view = v;
        self.sel = 0;
        self.list_top = 0;
    }

    // -------------------------------------------------------------- revising (flashcards)

    /// What R revises: the class (its tab), the lit folder (All), or every note.
    fn revise_scope(&self) -> (String, Vec<PathBuf>) {
        let pick = |c: &str, s: Option<&str>| -> Vec<PathBuf> { self.all.iter().filter(|n| n.context == c && s.is_none_or(|s| n.session == s)).map(|n| n.path.clone()).collect() };
        match (self.view, self.rows().get(self.sel)) {
            (View::Notes, Some(Row::Folder(f))) if !f.session.is_empty() => (f.session.clone(), pick(&f.context, Some(&f.session))),
            (View::Notes, Some(Row::Folder(f))) if !f.context.is_empty() => (f.context.clone(), pick(&f.context, None)),
            (View::Class, _) if self.followed.is_some() => {
                let (c, s) = self.followed.clone().unwrap_or_default();
                (s.clone(), pick(&c, Some(&s)))
            }
            _ => ("every note".into(), self.all.iter().map(|n| n.path.clone()).collect()),
        }
    }

    /// How many cards are waiting in what R would revise.
    fn due_count(&self) -> usize {
        let (_, paths) = self.revise_scope();
        let all = cards::from_notes(paths.iter().map(PathBuf::as_path));
        cards::due_now(&all, &self.deck, chrono::Local::now().date_naive()).len()
    }

    fn start_revise(&mut self) {
        self.save();
        let today = chrono::Local::now().date_naive();
        self.deck = Deck::load();
        let (title, paths) = self.revise_scope();
        let all = cards::from_notes(paths.iter().map(PathBuf::as_path));
        if all.is_empty() {
            let how = if self.notes.claude { "c asks Claude for questions, or write Q: … / A: …" } else { "write Q: … then A: … in a note" };
            self.say(format!("No flashcards in {title} yet: {how}"), false);
            return;
        }
        let due = cards::due_now(&all, &self.deck, today);
        if due.is_empty() {
            let next = self.deck.next_due(&all, today).map(|d| notebook::until(d, today)).unwrap_or_default();
            self.say(format!("Nothing to revise in {title} now · next {next}"), false);
            return;
        }
        let total = due.len();
        self.rev = Some(Rev { title, queue: due.into(), all, shown: false, knew: 0, again: 0, total, missed: Default::default() });
        self.focus = Focus::Editor;
    }

    /// Knew it (l) or again (h): spaced out, and the next card.
    fn rev_answer(&mut self, knew: bool) {
        let today = chrono::Local::now().date_naive();
        let Some(r) = &mut self.rev else { return };
        if !r.shown {
            return;
        }
        let Some(card) = r.queue.pop_front() else { return };
        self.deck.answer(&card, knew, today);
        if knew {
            r.knew += 1;
        } else {
            r.again += 1;
            // once more at the end of this round
            if r.missed.insert(card.id()) {
                r.queue.push_back(card);
            }
        }
        r.shown = false;
        self.deck.save();
    }

    fn rev_key(&mut self, key: Key) {
        let Some(r) = &mut self.rev else { return };
        let done = r.queue.is_empty();
        match key {
            Key::Escape | Key::Char('q') => self.rev = None,
            _ if done => {
                if matches!(key, Key::Enter | Key::Char(' ')) {
                    self.rev = None;
                }
            }
            Key::Char(' ') | Key::Enter | Key::Char('j') | Key::Down if !r.shown => r.shown = true,
            Key::Char('l' | 'y') | Key::Right => self.rev_answer(true),
            Key::Char('h' | 'n') | Key::Left => self.rev_answer(false),
            Key::Char('e') => self.rev_open_note(),
            _ => {}
        }
    }

    /// e: the note the card is from, at its line (to fix it).
    fn rev_open_note(&mut self) {
        let Some(c) = self.rev.as_ref().and_then(|r| r.queue.front().cloned()) else { return };
        self.rev = None;
        self.open_path(&c.note, Some(c.line));
    }

    /// h l: the tab to the left or right.
    fn step_tab(&mut self, by: i32) {
        let tabs = self.tabs();
        let i = tabs.iter().position(|v| *v == self.view).unwrap_or(0) as i32;
        let j = (i + by).clamp(0, tabs.len() as i32 - 1) as usize;
        if tabs[j] != self.view {
            self.set_view(tabs[j]);
        }
    }

    /// Open what's under the cursor: a [[note]], a web link, a file or picture. `notes_only`:
    /// only a [[note]] (Enter). False: nothing of that under the cursor.
    fn follow_link(&mut self, notes_only: bool) -> bool {
        let Some(o) = &self.open else { return false };
        let line = &o.ed.lines[o.ed.row];
        let at = line.char_indices().nth(o.ed.col).map_or(line.len(), |(b, _)| b);
        let target = md::link_at(line, at).or_else(|| md::image(line).map(String::from));
        if notes_only && !target.as_ref().is_some_and(|t| t.starts_with("[[")) {
            return false;
        }
        let here = o.path.clone();
        match target {
            Some(t) if t.starts_with("[[") => {
                let name = &t[2..t.len() - 2];
                match self.note_named(name, &here) {
                    Some(p) => self.open_path(&p, None),
                    None => self.say(format!("No note called {name}"), true),
                }
            }
            Some(t) if t.starts_with("http") => spawn("xdg-open", &[&t]),
            Some(t) => {
                let p = expand(&t, Some(&here));
                if p.extension().is_some_and(|e| e == "md") {
                    self.open_path(&p, None);
                } else {
                    spawn("xdg-open", &[&p.to_string_lossy()]);
                }
            }
            None => self.say("No link under the cursor", false),
        }
        true
    }

    /// The note a [[link]] names: by its title, else its file's name; the one nearest `from`
    /// (in the most folders shared with it) when several are called that.
    fn note_named(&self, name: &str, from: &Path) -> Option<PathBuf> {
        let is = |n: &Note| n.title.eq_ignore_ascii_case(name) || n.path.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(name));
        let near = |n: &Note| n.path.components().zip(from.components()).take_while(|(a, b)| a == b).count();
        self.all.iter().filter(|n| is(n)).max_by_key(|n| near(n)).map(|n| n.path.clone())
    }

    /// Done picking a note for a [[link]]: its name goes in (None: Esc, nothing does), and
    /// you're back writing.
    fn end_link(&mut self, name: Option<String>) {
        let Some(side) = self.linking.take() else { return };
        self.side = side;
        self.searching = false;
        self.query.clear();
        self.focus = Focus::Editor;
        if let (Some(name), Some(o)) = (name, &mut self.open) {
            o.ed.insert_text(&format!("{name}]]"));
            o.edited.get_or_insert_with(Instant::now);
        }
    }

    fn choose(&mut self) {
        if let (Some(_), Some(Row::Note(n))) = (self.linking, self.rows().get(self.sel)) {
            let name = n.title.clone();
            self.end_link(Some(name));
            return;
        }
        let what = match self.rows().get(self.sel) {
            Some(Row::Note(n)) => Some((n.path.clone(), None, None)),
            Some(Row::Folder(f)) => {
                // a folder opens or closes
                let (key, open) = (f.key.clone(), f.open);
                self.folds.insert(key, !open);
                return;
            }
            Some(Row::Tag(t, _)) => Some((PathBuf::new(), None, Some(t.clone()))),
            Some(Row::Date(d)) => Some((d.note.clone(), Some(d.line), None)),
            None => None,
        };
        match what {
            Some((_, _, Some(tag))) => {
                self.tag = Some(tag);
                self.set_view(View::Notes);
            }
            Some((p, line, None)) => {
                self.open_path(&p, line);
                // as a side panel there's little room: the list goes once a note is picked
                // (Ctrl+B or Tab brings it back)
                if self.notes.place != "window" {
                    self.side = false;
                    self.focus = Focus::Editor;
                }
            }
            None => {}
        }
    }

    /// The topmost click target under (x, y), as drawn last: its index in `hits`.
    fn hit_at(&self, x: f64, y: f64) -> Option<usize> {
        self.hits.iter().rposition(|(hx, hy, w, h, _)| x >= *hx && x < hx + w && y >= *hy && y < hy + h)
    }

    fn click(&mut self, x: f64, y: f64) {
        self.note = None;
        let hit = self.hit_at(x, y).map(|i| self.hits[i].4);
        // the table grid: a cell puts that table in, anywhere else puts the grid away
        if self.grid.take().is_some() {
            if let Some(Hit::Grid(c, r)) = hit {
                self.put_table(&format!("{c}x{r}"));
            }
            return;
        }
        match hit {
            Some(Hit::Row(i)) => {
                self.focus = Focus::List;
                self.sel = i;
                self.choose();
            }
            Some(Hit::Tab(v)) => {
                self.focus = Focus::List;
                self.set_view(v);
            }
            Some(Hit::RevShow) => {
                if let Some(r) = &mut self.rev {
                    r.shown = true;
                }
            }
            Some(Hit::RevKnew) => self.rev_answer(true),
            Some(Hit::RevAgain) => self.rev_answer(false),
            Some(Hit::RevNote) => self.rev_open_note(),
            Some(Hit::New) => self.new_note(),
            Some(Hit::ClearTag) => {
                self.tag = None;
                self.sel = 0;
            }
            Some(Hit::Map) => {
                self.focus = Focus::Editor;
                self.map_click(x, y);
            }
            // (taken above, while the grid is up)
            Some(Hit::Grid(..)) => {}
            Some(Hit::Tick(r)) => {
                if let Some(o) = &mut self.open {
                    o.ed.tick(r);
                }
                self.save();
            }
            Some(Hit::Editor) => {
                self.focus = Focus::Editor;
                let insert = self.open.as_ref().is_some_and(|o| o.ed.mode == Mode::Insert);
                let at = self.text_at(x, y, insert);
                if let (Some((row, col)), Some(o)) = (at, &mut self.open) {
                    if !insert {
                        o.ed.key(K::Esc);
                    }
                    (o.ed.row, o.ed.col) = (row, col);
                    self.press = Some(((x, y), (row, col)));
                }
            }
            None => {}
        }
    }

    /// The letter at a point of the text (row, col). `between`: the gap nearest to it, where
    /// typing would go.
    fn text_at(&self, x: f64, y: f64, between: bool) -> Option<(usize, usize)> {
        // (a table's cells are side by side)
        let on_line = || self.drawn.iter().filter(|d| y >= d.y && y < d.y + d.h);
        let d = on_line().filter(|d| x >= d.x - 12.0).last().or_else(|| on_line().next())?;
        let (_, idx, trailing) = d.layout.xy_to_index(((x - d.x) * pango::SCALE as f64) as i32, ((y - d.y) * pango::SCALE as f64) as i32);
        let line = &self.open.as_ref()?.ed.lines.get(d.row)?;
        let byte = (d.start + idx as usize).min(line.len());
        let (col, n) = (line[..byte].chars().count(), line.chars().count());
        Some((d.row, if between { (col + trailing as usize).min(n) } else { col.min(n.saturating_sub(1)) }))
    }

    /// The mouse moved with its button down: select from where it went down to here.
    fn drag(&mut self, x: f64, y: f64) {
        if self.map.is_some() {
            self.map_drag(x, y);
            return;
        }
        let Some(((px, py), from)) = self.press else { return };
        let selecting = self.open.as_ref().is_some_and(|o| o.ed.mode == Mode::Visual);
        // a click that shakes a little isn't a selection
        if !selecting && (x - px).abs() < 6.0 && (y - py).abs() < 6.0 {
            return;
        }
        // past the last line shown: on to the next one
        let (top, end) = (self.drawn.first().map_or(0.0, |d| d.y), self.drawn.last().map_or(0.0, |d| d.y + d.h));
        let to = self.text_at(x, y, false);
        let Some(o) = &mut self.open else { return };
        let to = match to {
            Some(t) => t,
            None if y < top => (o.ed.row.saturating_sub(1), 0),
            None if y >= end => {
                let r = (o.ed.row + 1).min(o.ed.lines.len() - 1);
                (r, o.ed.lines[r].chars().count().saturating_sub(1))
            }
            None => return,
        };
        if !selecting {
            o.ed.key(K::Esc);
            o.ed.mode = Mode::Visual;
            o.ed.anchor = from;
        }
        (o.ed.row, o.ed.col) = to;
    }

    fn wheel(&mut self, down: bool) {
        if self.mouse.0 < self.side_w() {
            let n = self.rows().len();
            self.sel = if down { (self.sel + 3).min(n.saturating_sub(1)) } else { self.sel.saturating_sub(3) };
        } else if let Some(m) = &mut self.map {
            m.pan(0.0, if down { 60.0 } else { -60.0 });
        } else if let Some(o) = &mut self.open {
            let last = o.ed.lines.len() - 1;
            o.top = if down { (o.top + 3).min(last) } else { o.top.saturating_sub(3) };
            o.ed.row = o.ed.row.clamp(o.top, last);
        }
    }
}

// ------------------------------------------------------------------ helpers

fn scope_of_path(p: &Path) -> Option<Scope> {
    let day_dir = p.parent()?;
    let session_dir = day_dir.parent()?;
    let ctx_dir = session_dir.parent()?;
    let name = |d: &Path| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    ctx::parse_day(&name(day_dir))?;
    Some(Scope::Day(day_dir.to_path_buf(), name(ctx_dir), name(session_dir)))
}

fn short_path(p: &Path) -> String {
    let h = dusk_core::config::home();
    match p.strip_prefix(&h) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

/// A path as written in a note: ~/…, absolute, or next to the note; %20 decoded.
fn expand(t: &str, note: Option<&Path>) -> PathBuf {
    let t = percent_decode(t.trim());
    if let Some(r) = t.strip_prefix("~/") {
        return dusk_core::config::home().join(r);
    }
    let p = PathBuf::from(&t);
    if p.is_absolute() {
        return p;
    }
    note.and_then(Path::parent).map(|d| d.join(&p)).unwrap_or(p)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Move a file to the bin (the freedesktop Trash that file managers show, with where it came
/// from, so “Restore” puts it back).
fn trash(path: &Path) -> std::io::Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/share")).join("Trash");
    let (files, info) = (base.join("files"), base.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "note.md".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) => (a.to_string(), format!(".{b}")),
        None => (name.clone(), String::new()),
    };
    let mut pick = name.clone();
    let mut n = 2;
    while files.join(&pick).exists() || info.join(format!("{pick}.trashinfo")).exists() {
        pick = format!("{stem}.{n}{ext}");
        n += 1;
    }
    let enc: String = path
        .to_string_lossy()
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    std::fs::write(info.join(format!("{pick}.trashinfo")), format!("[Trash Info]\nPath={enc}\nDeletionDate={}\n", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")))?;
    if let Err(e) = std::fs::rename(path, files.join(&pick)) {
        let _ = std::fs::remove_file(info.join(format!("{pick}.trashinfo")));
        return Err(e);
    }
    Ok(files.join(&pick))
}

/// A picture's line under the cursor (on it, when the line is empty); `name` is next to the note.
fn picture_line(o: &mut Open, name: &str) {
    let stem = Path::new(name).file_stem().map_or(name.into(), |s| s.to_string_lossy());
    let line = format!("![{stem}](<{name}>)");
    if o.ed.lines[o.ed.row].trim().is_empty() {
        o.ed.lines[o.ed.row] = line;
    } else {
        o.ed.lines.insert(o.ed.row + 1, line);
        o.ed.row += 1;
    }
    o.ed.col = 0;
    o.edited = Some(Instant::now());
}

/// `name` in `dir`, or "name 2", "name 3"… when that's taken.
fn free_name(dir: &Path, name: &str) -> String {
    let p = Path::new(name);
    let (stem, ext) = (p.file_stem().map_or(name.into(), |s| s.to_string_lossy()), p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
    (1..).map(|i| if i == 1 { name.to_string() } else { format!("{stem} {i}{ext}") }).find(|n| !dir.join(n).exists()).unwrap_or_default()
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn spawn(prog: &str, args: &[&str]) {
    let _ = std::process::Command::new(prog).args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}

/// Put text on the clipboard (xclip stays to serve it).
fn copy(text: &str) {
    use std::io::Write;
    if let Ok(mut c) = std::process::Command::new("xclip").args(["-selection", "clipboard", "-i"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(text.as_bytes());
        }
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
}

/// A notification that can be updated: pass back the id it returns.
fn notify_id(title: &str, body: &str, id: Option<u32>, failed: bool) -> Option<u32> {
    let mut c = std::process::Command::new("notify-send");
    c.args(["-a", "Notes", "-i", "accessories-text-editor", "-p"]);
    if failed {
        c.args(["-h", dusk_core::volume::ERROR_HINT]);
    }
    if let Some(i) = id {
        c.args(["-r", &i.to_string()]);
    }
    let out = c.arg(title).arg(body).stderr(std::process::Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok().or(id)
}

fn notify(title: &str, body: &str) {
    let body: String = body.chars().take(300).collect();
    spawn("notify-send", &["-a", "Notes", "-i", "accessories-text-editor", title, &body]);
}

/// A picture, scaled to fit (cairo surface, premultiplied).
fn load_image(p: &Path, max_w: u32, max_h: u32) -> Option<ImageSurface> {
    let img = image::open(p).ok()?;
    let img = if img.width() > max_w || img.height() > max_h { img.thumbnail(max_w, max_h) } else { img };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut surf = ImageSurface::create(Format::ARgb32, w as i32, h as i32).ok()?;
    let stride = surf.stride() as usize;
    {
        let mut data = surf.data().ok()?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = rgba.get_pixel(x as u32, y as u32).0;
                let a = p[3] as u32;
                let o = y * stride + x * 4;
                data[o] = (p[2] as u32 * a / 255) as u8;
                data[o + 1] = (p[1] as u32 * a / 255) as u8;
                data[o + 2] = (p[0] as u32 * a / 255) as u8;
                data[o + 3] = a as u8;
            }
        }
    }
    Some(surf)
}

// ------------------------------------------------------------------ drawing

fn c16(c: Rgb) -> (u16, u16, u16) {
    (c.0 as u16 * 257, c.1 as u16 * 257, c.2 as u16 * 257)
}

fn fg(list: &pango::AttrList, c: Rgb, s: usize, e: usize) {
    let (r, g, b) = c16(c);
    let mut a = pango::AttrColor::new_foreground(r, g, b);
    a.set_start_index(s as u32);
    a.set_end_index(e as u32);
    list.insert(a);
}

fn bg(list: &pango::AttrList, c: Rgb, s: usize, e: usize) {
    let (r, g, b) = c16(c);
    let mut a = pango::AttrColor::new_background(r, g, b);
    a.set_start_index(s as u32);
    a.set_end_index(e as u32);
    list.insert(a);
}

fn weight(list: &pango::AttrList, w: pango::Weight, s: usize, e: usize) {
    let mut a = pango::AttrInt::new_weight(w);
    a.set_start_index(s as u32);
    a.set_end_index(e as u32);
    list.insert(a);
}

fn italic(list: &pango::AttrList, s: usize, e: usize) {
    let mut a = pango::AttrInt::new_style(pango::Style::Italic);
    a.set_start_index(s as u32);
    a.set_end_index(e as u32);
    list.insert(a);
}

fn strike(list: &pango::AttrList, s: usize, e: usize) {
    let mut a = pango::AttrInt::new_strikethrough(true);
    a.set_start_index(s as u32);
    a.set_end_index(e as u32);
    list.insert(a);
}

fn underline(list: &pango::AttrList, s: usize, e: usize) {
    let mut a = pango::AttrInt::new_underline(pango::Underline::Single);
    a.set_start_index(s as u32);
    a.set_end_index(e as u32);
    list.insert(a);
}

fn byte_of(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map_or(line.len(), |(b, _)| b)
}

/// Give `s..e` of the text this much room (pixels) in place of its letters.
fn squash(list: &pango::AttrList, text: &str, (s, e): (usize, usize), w: f64, (up, down): (f64, f64)) {
    let u = pango::SCALE as f64;
    let rect = |w: f64| pango::Rectangle::new(0, (-up * u) as i32, (w * u) as i32, ((up + down) * u) as i32);
    // each letter gets the room of its attribute: the first all of it, the others none
    let first = s + text[s..].chars().next().map_or(1, char::len_utf8);
    for (a, b, w) in [(s, first, w), (first, e, 0.0)] {
        if a < b {
            let mut at = pango::AttrShape::new(&rect(w), &rect(w));
            at.set_start_index(a as u32);
            at.set_end_index(b as u32);
            list.insert(at);
        }
    }
}

/// Text at this font size, in pixels.
fn px_of(font: &Font) -> f64 {
    font.desc.size() as f64 / pango::SCALE as f64 * 96.0 / 72.0
}

/// A formula, drawn once and kept.
fn formula(app: &App, tex: &str, display: bool, px: f64, c: Rgb) -> Result<Formula, String> {
    let mut seen = app.formulas.borrow_mut();
    // (typing one makes a new one with each key)
    if seen.len() > 400 {
        seen.clear();
    }
    seen.entry((tex.to_string(), display, (px * 10.0) as u32, (c.0, c.1, c.2))).or_insert_with(|| math::formula(tex, display, px, c)).clone()
}

/// The look of each span. Formulas become pictures unless `raw`; the ones to draw are returned.
fn style_spans(app: &App, list: &pango::AttrList, text: &str, spans: &[md::Span], raw: bool, px: f64, c: Rgb) -> Vec<Inline> {
    let p = &app.pal;
    let mut maths = vec![];
    for s in spans {
        let (a, b) = (s.start, s.end.min(text.len()));
        if a >= b {
            continue;
        }
        match s.style {
            md::Style::Mark => fg(list, p.overlay1, a, b),
            md::Style::Bold => {
                weight(list, pango::Weight::Bold, a, b);
                fg(list, c, a, b);
            }
            md::Style::Italic => {
                italic(list, a, b);
                fg(list, c, a, b);
            }
            md::Style::Code => {
                fg(list, p.peach, a, b);
                bg(list, p.surface0, a, b);
            }
            md::Style::Link => {
                fg(list, p.blue, a, b);
                underline(list, a, b);
            }
            md::Style::Tag => {
                fg(list, p.accent, a, b);
                bg(list, p.accent.mix(p.base, 0.82), a, b);
            }
            md::Style::Done => {
                fg(list, p.overlay2, a, b);
                strike(list, a, b);
            }
            md::Style::Todo => {
                fg(list, p.accent, a, b);
                weight(list, pango::Weight::Bold, a, b);
            }
            md::Style::Date => {
                fg(list, p.yellow, a, b);
                weight(list, pango::Weight::Bold, a, b);
            }
            md::Style::Math => {
                let t = &text[a..b];
                match formula(app, t.trim_matches('$'), t.starts_with("$$"), px, c) {
                    Ok(f) if !raw => {
                        squash(list, text, (a, b), f.surf.width() as f64, (f.ascent, f.surf.height() as f64 - f.ascent));
                        maths.push(Inline { at: a, f });
                    }
                    Ok(_) => fg(list, p.teal, a, b),
                    // it can't be read: as it's written, marked
                    Err(_) => {
                        fg(list, p.red, a, b);
                        underline(list, a, b);
                    }
                }
            }
        }
    }
    maths
}

fn text_layout(cr: &Context, font: &Font, text: &str, width: f64) -> pango::Layout {
    let l = pangocairo::functions::create_layout(cr);
    l.set_font_description(Some(&font.desc));
    l.set_width((width * pango::SCALE as f64) as i32);
    l.set_wrap(pango::WrapMode::WordChar);
    l.set_text(if text.is_empty() { " " } else { text });
    l
}

/// A few words in one colour, with their styles and without the marks for them (a table's cell, a branch of the mind map).
fn piece(cr: &Context, app: &App, font: &Font, text: &str, width: f64, c: Rgb, bold: bool) -> Text {
    let l = text_layout(cr, font, text, width);
    let list = pango::AttrList::new();
    fg(&list, c, 0, text.len().max(1));
    if bold {
        weight(&list, pango::Weight::Bold, 0, text.len());
    }
    let spans = md::spans(text);
    let maths = style_spans(app, &list, text, &spans, false, px_of(font), c);
    for m in spans.iter().filter(|m| m.style == md::Style::Mark) {
        squash(&list, text, (m.start, m.end), 0.0, (1.0, 0.0));
    }
    l.set_attributes(Some(&list));
    Text { l, maths }
}

impl Text {
    fn size(&self) -> (f64, f64) {
        let (w, h) = self.l.pixel_size();
        (w as f64, h as f64)
    }

    fn draw(&self, cr: &Context, x: f64, y: f64) {
        cr.move_to(x, y);
        pangocairo::functions::show_layout(cr, &self.l);
        let u = pango::SCALE as f64;
        for m in &self.maths {
            let mut it = self.l.iter();
            // the line it's on (they're in order: the last that starts before it)
            let mut base = it.baseline();
            while it.next_line() && it.index() as usize <= m.at {
                base = it.baseline();
            }
            let mx = x + self.l.index_to_pos(m.at as i32).x() as f64 / u;
            draw_surf(cr, &m.f.surf, mx, y + base as f64 / u - m.f.ascent);
        }
    }
}

fn draw_surf(cr: &Context, s: &ImageSurface, x: f64, y: f64) {
    let _ = cr.set_source_surface(s, x.round(), y.round());
    let _ = cr.paint();
}

/// The room of a task's `- [ ] ` with a box drawn in its place.
const TICK_W: f64 = 28.0;

/// The styled layout of one line of the note. `raw`: with its formulas as they're written;
/// `marker`: a task's `- [ ]` too.
#[allow(clippy::too_many_arguments)]
/// `here`: the cursor is on the line, so a heading's #s show.
fn line_layout(cr: &Context, app: &App, text: &str, fenced: bool, width: f64, sel: Option<(usize, usize)>, raw: bool, marker: bool, here: bool) -> (Text, md::Kind) {
    let p = &app.pal;
    let font = app.font.sized(1.111);
    let l = text_layout(cr, &font, text, width);
    l.set_spacing(9 * pango::SCALE);
    let list = pango::AttrList::new();
    let (kind, spans) = md::line(text, fenced);
    let all = text.len().max(1);
    let mut px = px_of(&font);
    match kind {
        md::Kind::Heading(n) => {
            let scale = match n {
                1 => 1.5,
                2 => 1.3,
                3 => 1.15,
                _ => 1.05,
            };
            px *= scale;
            let mut a = pango::AttrFloat::new_scale(scale);
            a.set_start_index(0);
            a.set_end_index(all as u32);
            list.insert(a);
            weight(&list, pango::Weight::Bold, 0, all);
            fg(&list, p.text, 0, all);
            if !here {
                let ind = text.len() - text.trim_start().len();
                squash(&list, text, (ind, ind + n as usize + 1), 0.0, (px, px * 0.3));
            }
        }
        md::Kind::Quote => {
            fg(&list, p.subtext0, 0, all);
            italic(&list, 0, all);
        }
        md::Kind::Code => fg(&list, p.peach.mix(p.text, 0.25), 0, all),
        md::Kind::Rule => fg(&list, p.surface2, 0, all),
        md::Kind::Text => fg(&list, p.subtext1, 0, all),
    }
    if kind == md::Kind::Code && text.trim_start().starts_with("```") {
        fg(&list, p.overlay1, 0, all);
    }
    let maths = style_spans(app, &list, text, &spans, raw, px, p.text);
    // the ** and * around bold and italic words show only on the cursor's line, like a heading's #s
    if !here && kind != md::Kind::Code {
        for s in spans.iter().filter(|s| matches!(s.style, md::Style::Bold | md::Style::Italic)) {
            for m in spans.iter().filter(|m| m.style == md::Style::Mark && (m.end == s.start || m.start == s.end)) {
                squash(&list, text, (m.start, m.end), 0.0, (px, px * 0.3));
            }
        }
    }
    // a list's - shows as a bullet (drawn over it) when the cursor isn't on the line
    if let (Some(at), false, md::Kind::Text) = (md::bullet(text), here, kind) {
        let mut a = pango::AttrInt::new_foreground_alpha(1);
        a.set_start_index(at as u32);
        a.set_end_index(at as u32 + 1);
        list.insert(a);
    }
    if let (Some((at, _)), false, false) = (md::task(text), marker, kind == md::Kind::Code) {
        squash(&list, text, (at, at + 6), TICK_W, (px, px * 0.3));
    }
    if let Some((a, b)) = sel {
        bg(&list, p.surface2, a, b.min(all).max(a));
    }
    l.set_attributes(Some(&list));
    (Text { l, maths }, kind)
}

/// Room inside a table's cells, beside and above the text.
const CELL: (f64, f64) = (12.0, 8.0);

/// How wide each column of a table is, its cells' room included: as wide as its text, or when
/// that's too much, the widest ones share what's left.
fn columns(cr: &Context, app: &App, rows: &[String], width: f64) -> Vec<f64> {
    let key = (rows.to_vec(), width as u32);
    if let Some(c) = app.columns.borrow().get(&key) {
        return c.clone();
    }
    let font = app.font.sized(1.111);
    let n = table::cells(&rows[0]).len();
    let mut w = vec![24.0f64; n];
    for (i, r) in rows.iter().enumerate().filter(|(i, _)| *i != 1) {
        for (w, (a, b)) in w.iter_mut().zip(table::cells(r)) {
            *w = w.max(piece(cr, app, &font, &r[a..b], 10000.0, app.pal.text, i == 0).size().0 + 1.0);
        }
    }
    let mut by: Vec<usize> = (0..n).collect();
    by.sort_by(|a, b| w[*a].total_cmp(&w[*b]));
    let mut left = width - CELL.0 * 2.0 * n as f64;
    for (i, c) in by.into_iter().enumerate() {
        w[c] = w[c].min(left / (n - i) as f64).max(12.0);
        left -= w[c];
    }
    let w: Vec<f64> = w.into_iter().map(|w| w + CELL.0 * 2.0).collect();
    let mut seen = app.columns.borrow_mut();
    if seen.len() > 60 {
        seen.clear();
    }
    seen.insert(key, w.clone());
    w
}

/// What a line of the note looks like, ready to draw.
struct Look {
    kind: md::Kind,
    h: f64,
    /// Its text: (the byte it starts at, x, y, the text), from the line's corner.
    parts: Vec<(usize, f64, f64, Text)>,
    /// A picture's, or `![]()`'s that isn't there (None).
    img: Option<Option<ImageSurface>>,
    formula: Option<Result<Formula, String>>,
    /// A table's row: its columns, and whether it's the header.
    table: Option<(Vec<f64>, bool)>,
    /// A list item's mark, drawn as a bullet (the cursor isn't on its line).
    bullet: Option<usize>,
}

/// Lines that are drawn together when the cursor isn't in them.
enum Block {
    Table,
    Math(String),
}

fn render(cr: &Context, app: &mut App, w: f64, h: f64) {
    let p = app.pal.clone();
    app.hits.clear();
    app.drawn.clear();
    app.k.no_keys();
    fill_bg(cr, p.base, app.alpha, 0.0, 0.0, w, h);
    if app.shows_side() {
        draw_side(cr, app, h);
    }
    draw_editor(cr, app, w, h);
    draw_grid(cr, app, w, h);
    draw_job(cr, app, w, h);
    draw_status(cr, app, w, h);
}

/// A background: replaces what's there, at the window's opacity (so it's see-through when set).
fn fill_bg(cr: &Context, c: Rgb, alpha: f64, x0: f64, y0: f64, w: f64, h: f64) {
    let (r, g, b) = c.f();
    cr.save().ok();
    cr.set_operator(cairo::Operator::Source);
    cr.set_source_rgba(r * alpha, g * alpha, b * alpha, alpha);
    cr.rectangle(x0, y0, w, h);
    let _ = cr.fill();
    cr.restore().ok();
}

/// A row of the list (which is a card already, so a hover is a little lighter than it).
fn side_row(cr: &Context, k: &Kit, y: f64, h: f64, st: RowState, active: bool) {
    let p = &k.p;
    let soft = p.surface0.mix(k.card, 0.5);
    match st {
        RowState::Rest => {}
        RowState::Hover => x::fill_rounded(cr, 8.0, y, SIDE - 16.0, h, 8.0, soft),
        RowState::Lit => {
            x::fill_rounded(cr, 8.0, y, SIDE - 16.0, h, 8.0, if active { p.surface0 } else { soft });
            x::fill_rounded(cr, 8.0, y + 9.0, 3.0, h - 18.0, 1.5, if active { p.accent } else { p.overlay0 });
        }
    }
}

fn draw_side(cr: &Context, app: &mut App, h: f64) {
    let k = &app.k;
    let p = app.pal.clone();
    let active = app.focus == Focus::List && app.rev.is_none();
    let h = h - STATUS;
    fill_bg(cr, k.card, app.alpha, 0.0, 0.0, SIDE, h);

    // header: logo, title, where
    dusk_core::icons::draw_logo(cr, LOGO, 40.0, 38.0, 36);
    let n = app.shown_notes().len();
    k.t.draw(cr, "Notes", 72.0, 29.0, p.text);
    k.s.draw_clipped(cr, &format!("{} note{} · {}", n, if n == 1 { "" } else { "s" }, app.scope_label()), 72.0, 49.0, SIDE - 92.0, k.quiet);

    // tabs: as wide as each other
    let tabs = app.tabs();
    let (tx, ty, tw) = (20.0, 76.0, SIDE - 40.0);
    let one = (tw - 4.0) / tabs.len() as f64;
    x::fill_rounded(cr, tx, ty, tw, 32.0, 8.0, p.base);
    let mut hits = vec![];
    for (i, v) in tabs.into_iter().enumerate() {
        let x0 = tx + 2.0 + i as f64 * one;
        let on = app.view == v;
        let hover = app.mouse.0 >= x0 && app.mouse.0 < x0 + one && app.mouse.1 >= ty && app.mouse.1 < ty + 32.0;
        if on || hover {
            x::fill_rounded(cr, x0, ty + 2.0, one, 28.0, 6.0, if on { p.surface1 } else { p.surface0 });
        }
        let label = match v {
            View::Class => app.followed.as_ref().map(|(_, s)| s.clone()).unwrap_or_default(),
            View::Notes => "All".into(),
            View::Tags => "Tags".into(),
            View::Dates => "Dates".into(),
        };
        let f = if on { &k.b } else { &k.f };
        let lw = f.measure(cr, &label).0.min(one - 12.0);
        f.draw_clipped(cr, &label, x0 + (one - lw) / 2.0, ty + 16.0, one - 12.0, if on { p.text } else { p.subtext0 });
        hits.push((x0, ty, one, 32.0, Hit::Tab(v)));
    }

    // search and filters
    let mut y = 120.0;
    if let Some(name) = &app.new_folder {
        k.field_box(cr, 20.0, y, SIDE - 40.0, G_SEARCH, FieldState::Typing);
        let (cy, qx, room) = (y + 18.0, 58.0, SIDE - 20.0 - 16.0 - 58.0);
        let w = if name.is_empty() {
            k.f.draw_clipped(cr, "New folder in Normal", qx + 5.0, cy, room, k.quiet);
            0.0
        } else {
            k.f.draw_clipped(cr, name, qx, cy, room, p.text).min(room)
        };
        k.caret(cr, qx + w + 1.0, cy);
        y += 44.0;
    } else if app.searching || !app.query.is_empty() || app.tag.is_some() {
        k.field_box(cr, 20.0, y, SIDE - 40.0, G_SEARCH, if app.searching { FieldState::Typing } else { FieldState::Rest });
        let cy = y + 18.0;
        let mut qx = 58.0;
        if let Some(t) = &app.tag {
            let chip = format!("#{t}  ×");
            let cw = k.s.measure(cr, &chip).0;
            x::fill_rounded(cr, qx, cy - 10.0, cw + 14.0, 20.0, 10.0, p.accent.mix(p.base, 0.78));
            k.s.draw(cr, &chip, qx + 7.0, cy, p.accent);
            hits.push((qx, cy - 12.0, cw + 14.0, 24.0, Hit::ClearTag));
            qx += cw + 20.0;
        }
        let room = SIDE - 20.0 - 16.0 - qx;
        if app.query.is_empty() && app.searching {
            k.f.draw_clipped(cr, "Find in every note", qx + 5.0, cy, room, k.quiet);
        } else {
            qx += k.f.draw_clipped(cr, &app.query, qx, cy, room, p.text).min(room);
        }
        if app.searching {
            k.caret(cr, qx + 1.0, cy);
        }
        y += 44.0;
    }

    // rows
    let list_h = h - y - 8.0;
    let rows_len = app.rows().len();
    // the All tab is a compact tree: one line a folder or note
    let tree = app.view == View::Notes;
    let row_h = if tree { TREE_ROW } else { ROW };
    let fits = ((list_h / row_h).floor() as usize).max(1);
    // while you're in the editor, the list lights the note that's open
    if app.focus == Focus::Editor && app.listing() {
        if let Some(i) = app.open.as_ref().and_then(|o| app.rows().iter().position(|r| matches!(r, Row::Note(n) if n.path == o.path))) {
            app.sel = i;
        }
    }
    app.sel = app.sel.min(rows_len.saturating_sub(1));
    if app.sel < app.list_top {
        app.list_top = app.sel;
    } else if app.sel >= app.list_top + fits {
        app.list_top = app.sel + 1 - fits;
    }
    let today = chrono::Local::now().date_naive();
    let open_path = app.open.as_ref().map(|o| o.path.clone());
    let k = &app.k;
    if rows_len == 0 {
        let (icon, msg, hint) = match app.view {
            View::Notes | View::Class if !app.query.is_empty() || app.tag.is_some() => (G_SEARCH, "Nothing matches", "Esc clears the search"),
            View::Class => (I_NOTE, "No notes for this class yet", "Press n to write today's"),
            View::Notes => (I_NOTE, "No notes yet", "Press n to write one"),
            View::Tags => (I_TAG, "No tags yet", "Write #anything in a note"),
            View::Dates => (I_DATE, "Nothing coming up", "Write a date in a note,\nlike 2026-12-20"),
        };
        k.empty(cr, SIDE, y + list_h * 0.4, icon, msg, hint);
    }
    let rows = app.rows();
    for (i, row) in rows.iter().enumerate().skip(app.list_top).take(fits) {
        let ry = y + (i - app.list_top) as f64 * row_h;
        let hover = app.mouse.0 >= 8.0 && app.mouse.0 < SIDE - 8.0 && app.mouse.1 >= ry && app.mouse.1 < ry + row_h;
        let lit = i == app.sel;
        let st = RowState::of(lit, hover);
        side_row(cr, k, ry, row_h, st, active);
        hits.push((8.0, ry, SIDE - 16.0, row_h, Hit::Row(i)));
        let cy = ry + row_h / 2.0;
        let open_here = matches!(row, Row::Note(n) if Some(&n.path) == open_path.as_ref());
        let is_claude = |n: &Note| n.claude || n.path.file_name().is_some_and(|f| f == "Overview.md");
        let edited = |n: &Note| chrono::DateTime::from_timestamp(n.modified, 0).map(|t| t.with_timezone(&chrono::Local).date_naive());
        // the tree: a folder or a note's icon, the name; how many, or the day
        if tree {
            let (depth, glyph, colour, label, right, strong) = match row {
                Row::Folder(fo) => (fo.depth, if fo.open { I_FOLDER_OPEN } else { I_FOLDER }, if fo.depth == 0 { p.yellow } else { p.blue }, fo.label.clone(), fo.count.to_string(), fo.depth == 0),
                Row::Note(n) => {
                    let day = n.day.or_else(|| edited(n)).map(|d| d.format("%-d %b").to_string()).unwrap_or_default();
                    let (g, c) = if is_claude(n) { (I_CLAUDE, p.peach) } else { (I_NOTE, p.blue) };
                    (if n.session.is_empty() { 1 } else { 2 }, g, c, n.title.clone(), day, false)
                }
                _ => continue,
            };
            let ind = depth as f64 * 18.0;
            k.i.draw_centered(cr, glyph, 28.0 + ind, cy, colour);
            let rw = k.right(cr, &right, SIDE - 20.0, cy, k.quiet_on(st));
            let tx = 44.0 + ind;
            let f = if strong || lit || open_here { &k.b } else { &k.f };
            f.draw_clipped(cr, &label, tx, cy, SIDE - 20.0 - rw - 10.0 - tx, if strong || lit || open_here { p.text } else { p.subtext1 });
            continue;
        }
        let (icon, colour, title, line2) = match row {
            Row::Folder(_) => unreachable!(),
            Row::Note(n) => {
                let tags = n.tags.iter().take(3).map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ");
                let at = n.day.or_else(|| edited(n)).map(|d| d.format("%a %-d %b %Y").to_string()).unwrap_or_default();
                let l2 = if tags.is_empty() { at } else { format!("{at} · {tags}") };
                let (icon, colour) = if is_claude(n) { (I_CLAUDE, p.peach) } else { (I_NOTE, p.blue) };
                (icon, colour, n.title.clone(), l2)
            }
            Row::Tag(t, c) => (I_TAG, p.accent, format!("#{t}"), format!("{c} note{}", if *c == 1 { "" } else { "s" })),
            Row::Date(d) => {
                let place = app.all.iter().find(|n| n.path == d.note).map(|n| n.place()).unwrap_or_default();
                let soon = (d.date - today).num_days() <= 7;
                (I_DATE, if soon { p.peach } else { p.yellow }, d.text.clone(), format!("{} · {place}", dusk_core::ui::capital(&notebook::until(d.date, today))))
            }
        };
        k.i.draw_centered(cr, icon, 28.0, cy, colour);
        k.two(cr, 48.0, cy, SIDE - 68.0, &title, &line2, st);
    }
    k.scroll(cr, SIDE, y, list_h, app.list_top, fits, rows_len);
    app.hits.extend(hits);
}

fn draw_editor(cr: &Context, app: &mut App, w: f64, h: f64) {
    let p = app.pal.clone();
    let x0 = if app.shows_side() { SIDE } else { 0.0 };
    let ew = w - x0;
    if app.rev.is_some() {
        draw_rev(cr, app, x0, w, h);
        return;
    }
    let k = &app.k;
    let Some(path) = app.open.as_ref().map(|o| o.path.clone()) else {
        // too narrow for it next to the list: the list has the keys
        if ew >= 320.0 {
            let cy = (h - STATUS) / 2.0 - 20.0;
            let _ = cr.save();
            cr.translate(x0, 0.0);
            let hint = if app.notes.claude { "Or press c and Claude sums up a class" } else { "It's saved as you type" };
            k.empty(cr, ew, cy, I_NOTES, "Pick a note, or write one", hint);
            let (bx, by, bw, bh) = Kit::empty_btn(ew, cy);
            let (mx, my) = (app.mouse.0 - x0, app.mouse.1);
            k.btn(cr, (bx, by, bw, bh), "New note", BtnKind::Main, mx >= bx && mx < bx + bw && my >= by && my < by + bh, false);
            let _ = cr.restore();
            app.hits.push((x0 + bx, by, bw, bh, Hit::New));
        }
        return;
    };

    // the text uses the width, with margins that grow on a big window (full screen)
    // (at least 20: code bands and quote bars sit 14 left of the text)
    let pad = if ew >= 900.0 { ew * 0.08 } else if ew >= 560.0 { 32.0 } else { 20.0 };
    let text_x = x0 + pad;
    let tf = app.font.sized(1.111);
    let em = tf.measure(cr, "mmmmmmmmmm").0 / 10.0;
    let text_w = (ew - pad * 2.0).max(100.0);
    // typing breaks lines where they'd wrap on screen
    if let Some(o) = &mut app.open {
        o.ed.width = ((text_w / em) as usize).max(20);
        // saved soon after, like any change; one `u` brings the lines back
        if std::mem::take(&mut o.fresh) && o.ed.reflow(0, usize::MAX, true) {
            o.edited = Some(Instant::now());
        }
    }

    // the strip over it: where this note is, and whether it's saved
    let place = app.open_note().map(|n| n.place()).or_else(|| scope_of_path(&path).map(|s| s.label())).unwrap_or_else(|| short_path(path.parent().unwrap_or(&path)));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let is_claude = name == notebook::CLAUDE || name == "Overview.md";
    let top_h = 48.0;
    let dirty = app.open.as_ref().is_some_and(|o| o.ed.text() != o.saved && !(o.saved.is_empty() && o.ed.text().trim().is_empty()));
    let sw = k.right(cr, if dirty { "not saved yet" } else { "saved" }, w - 24.0, 30.0, if dirty { p.peach } else { k.quiet });
    let mut tx = text_x;
    if is_claude {
        k.i.draw_centered(cr, I_CLAUDE, tx + 7.0, 30.0, p.peach);
        tx += 22.0;
    }
    k.s.draw_clipped(cr, &format!("{place} › {name}"), tx, 30.0, w - 24.0 - sw - 16.0 - tx, k.quiet);
    if app.map.is_some() {
        mindmap::draw(cr, app, (x0, top_h, ew, h - STATUS - top_h));
        return;
    }
    app.hits.push((x0, 0.0, ew, h - STATUS, Hit::Editor));

    let body_y = top_h + 8.0;
    let body_h = h - STATUS - body_y - 6.0;
    let focused = app.focus == Focus::Editor;

    let (lines, row, col, mode, sel, mut top) = {
        let o = app.open.as_ref().unwrap();
        (o.ed.lines.clone(), o.ed.row, o.ed.col, o.ed.mode, o.ed.selection(), o.top)
    };
    let mut fences = md::fences(&lines);
    let mut blocks: Vec<(usize, usize, Block)> = table::tables(&lines, &fences).into_iter().map(|(a, b)| (a, b, Block::Table)).collect();
    for (a, b, tex) in md::math_blocks(&lines, &fences) {
        // (its source looks like code)
        fences[a..=b].fill(true);
        blocks.push((a, b, Block::Math(tex)));
    }
    blocks.sort_by_key(|b| b.0);
    let note_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let img_w = (text_w.min(640.0)) as u32;
    // as it's written where the cursor or the selection is, drawn everywhere else
    let raw = |a: usize, b: usize| (focused && row >= a && row <= b) || sel.is_some_and(|(s, e)| s.0 <= b && e.0 >= a);

    // each line, with its height for scrolling (pictures count)
    let look = |app: &mut App, r: usize| -> Look {
        let mut v = Look { kind: md::Kind::Text, h: 0.0, parts: vec![], img: None, formula: None, table: None, bullet: None };
        let mut source = raw(r, r);
        let block = blocks[..blocks.partition_point(|b| b.0 <= r)].last().filter(|b| b.1 >= r);
        if let Some((a, b, what)) = block {
            let raw = raw(*a, *b);
            source = raw;
            match what {
                Block::Table if !raw => {
                    if r == a + 1 {
                        return v;
                    }
                    let cols = columns(cr, app, &lines[*a..=*b], text_w);
                    let aligns = table::aligns(&lines[a + 1]).unwrap_or_default();
                    let mut x = 0.0;
                    let mut tall = 0.0f64;
                    for (i, ((s, e), cw)) in table::cells(&lines[r]).into_iter().zip(&cols).enumerate() {
                        let t = piece(cr, app, &tf, &lines[r][s..e], cw - CELL.0 * 2.0, if r == *a { p.text } else { p.subtext1 }, r == *a);
                        t.l.set_alignment(match aligns.get(i) {
                            Some(Align::Right) => pango::Alignment::Right,
                            Some(Align::Center) => pango::Alignment::Center,
                            _ => pango::Alignment::Left,
                        });
                        tall = tall.max(t.size().1);
                        v.parts.push((s, x + CELL.0, CELL.1, t));
                        x += cw;
                    }
                    v.h = tall + CELL.1 * 2.0 + if r == *b { 10.0 } else { 0.0 };
                    v.table = Some((cols, r == *a));
                    return v;
                }
                // the formula goes under its last line: on its own, or while it's being written
                Block::Math(tex) if r == *b => {
                    let f = formula(app, tex, true, px_of(&tf) * 1.1, p.text);
                    if !raw && f.is_ok() {
                        v.h = f.as_ref().map_or(0.0, |f| f.surf.height() as f64) + 16.0;
                        v.formula = Some(f);
                        return v;
                    }
                    v.h = f.as_ref().map_or(18.0, |f| f.surf.height() as f64) + 16.0;
                    v.formula = Some(f);
                }
                Block::Math(tex) if !raw && formula(app, tex, true, px_of(&tf) * 1.1, p.text).is_ok() => return v,
                _ => {}
            }
        }
        let line = &lines[r];
        let sel_r = sel.and_then(|(a, b)| {
            if r < a.0 || r > b.0 {
                return None;
            }
            if mode == Mode::VisualLine {
                return Some((0, line.len().max(1)));
            }
            let s = if r == a.0 { byte_of(line, a.1) } else { 0 };
            let e = if r == b.0 { byte_of(line, b.1 + 1) } else { line.len().max(1) };
            Some((s, e))
        });
        // (a task's box stays while you write its text)
        let marker = sel_r.is_some() || (focused && r == row && md::task(line).is_some_and(|(at, _)| byte_of(line, col) < at + 6));
        let here = sel_r.is_some() || focused && r == row;
        let (t, kind) = line_layout(cr, app, line, fences[r], text_w, sel_r, source, marker, here);
        v.kind = kind;
        v.bullet = md::bullet(line).filter(|_| !here && kind == md::Kind::Text);
        v.h += t.size().1 + if matches!(kind, md::Kind::Heading(_)) { 14.0 } else { 10.0 };
        v.parts.push((0, 0.0, 0.0, t));
        if let Some(t) = md::image(line).filter(|_| kind != md::Kind::Code) {
            let p = expand(t, Some(&note_dir.join("x")));
            let img = app.images.entry((p.clone(), img_w)).or_insert_with(|| load_image(&p, img_w, 360)).clone();
            v.h += img.as_ref().map_or(0.0, |i| i.height() as f64 + 10.0);
            v.img = Some(img);
        }
        v
    };
    // keep the cursor's line on screen
    if row < top {
        top = row;
    }
    // (a screen never holds 200 lines: start near the cursor after a long jump)
    top = top.max(row.saturating_sub(200));
    let heights: Vec<f64> = (top..=row).map(|r| look(app, r).h).collect();
    let mut sum: f64 = heights.iter().sum();
    let mut i = 0;
    while sum > body_h && top < row {
        sum -= heights[i];
        i += 1;
        top += 1;
    }
    if let Some(o) = &mut app.open {
        o.top = top;
    }

    cr.save().ok();
    cr.rectangle(x0, top_h, ew, h - STATUS - top_h);
    cr.clip();
    let mut y = body_y;
    let mut r = top;
    let mut shown = 0;
    while r < lines.len() && y < body_y + body_h {
        let v = look(app, r);
        let hh = v.h;
        let text_h = v.parts.first().map_or(0.0, |t| t.3.size().1);
        // code blocks get a sunken band; a rule a line
        if v.kind == md::Kind::Code {
            x::set(cr, p.crust);
            cr.rectangle(text_x - 12.0, y - 5.0, text_w + 24.0, text_h + 10.5);
            let _ = cr.fill();
        }
        if v.kind == md::Kind::Quote {
            x::fill_rounded(cr, text_x - 14.0, y - 4.0, 3.0, text_h + 8.0, 1.5, p.accent);
        }
        if v.kind == md::Kind::Rule {
            x::set(cr, p.surface1);
            cr.rectangle(text_x, y + text_h / 2.0, text_w, 1.0);
            let _ = cr.fill();
        }
        // a table's row: the header on a card, thin lines around the cells
        if let Some((cols, head)) = &v.table {
            let tall = v.parts.iter().map(|t| t.3.size().1).fold(0.0, f64::max) + CELL.1 * 2.0;
            let wide: f64 = cols.iter().sum();
            if *head {
                x::set(cr, app.k.card);
                cr.rectangle(text_x, y, wide, tall);
                let _ = cr.fill();
            }
            x::set(cr, p.surface1);
            if *head {
                cr.rectangle(text_x, y, wide, 1.0);
            }
            cr.rectangle(text_x, (y + tall).floor(), wide + 1.0, 1.0);
            let mut lx = text_x;
            for w in std::iter::once(&0.0).chain(cols) {
                lx += w;
                cr.rectangle(lx.floor(), y, 1.0, tall);
            }
            let _ = cr.fill();
        }
        // the cursor (under the text, so the letter stays readable)
        if let Some((_, _, _, t)) = v.parts.first().filter(|_| r == row && v.table.is_none()) {
            let s = pango::SCALE as f64;
            let pos = t.l.index_to_pos(byte_of(&lines[r], col) as i32);
            let (cx, cy, ch) = (text_x + pos.x() as f64 / s, y + pos.y() as f64 / s, (pos.height() as f64 / s).max(14.0));
            let cw = if pos.width() > 0 { pos.width() as f64 / s } else { em };
            let (cw, c) = match mode {
                _ if !focused => (2.0, p.surface1),
                Mode::Insert => (2.0, p.accent),
                _ => (cw, p.accent.mix(p.base, 0.45)),
            };
            x::set(cr, c);
            cr.rectangle(cx, cy, cw, ch);
            let _ = cr.fill();
        }
        // a task's box, where its "- [ ]" is
        if let (Some((at, done)), Some((_, _, _, t)), md::Kind::Text) = (md::task(&lines[r]), v.parts.first(), v.kind) {
            let s = pango::SCALE as f64;
            let pos = t.l.index_to_pos(at as i32);
            if (pos.width() as f64 / s - TICK_W).abs() < 1.0 {
                let (bx, by) = ((text_x + pos.x() as f64 / s).round(), (y + (pos.y() + pos.height() / 2) as f64 / s - 9.0).round());
                app.k.tick(cr, bx, by, done);
                app.hits.push((bx - 4.0, by - 4.0, 26.0, 26.0, Hit::Tick(r)));
            }
        }
        if let (Some(at), Some((_, _, _, t))) = (v.bullet, v.parts.first()) {
            let s = pango::SCALE as f64;
            let pos = t.l.index_to_pos(at as i32);
            tf.draw_centered(cr, "•", text_x + (pos.x() + pos.width() / 2) as f64 / s, y + (pos.y() + pos.height() / 2) as f64 / s, p.subtext0);
        }
        for (start, dx, dy, t) in v.parts {
            t.draw(cr, text_x + dx, y + dy);
            app.drawn.push(Drawn { row: r, start, x: text_x + dx, y: y + dy, h: hh, layout: t.l });
        }
        match v.img {
            Some(Some(i)) => {
                let iy = y + text_h + 5.0;
                cr.save().ok();
                x::rounded(cr, text_x, iy, i.width() as f64, i.height() as f64, 8.0);
                cr.clip();
                let _ = cr.set_source_surface(&i, text_x, iy);
                let _ = cr.paint();
                cr.restore().ok();
            }
            Some(None) => {
                app.k.s.draw(cr, "This picture isn't there any more", text_x, y + text_h + 4.0, p.overlay2);
            }
            None => {}
        }
        match v.formula {
            Some(Ok(f)) => {
                let fy = if text_h > 0.0 { y + text_h + 14.0 } else { y + 4.0 };
                // in the middle, or from the left edge when it's wider than the text
                draw_surf(cr, &f.surf, text_x + ((text_w - f.surf.width() as f64) / 2.0).max(0.0), fy);
                if text_h == 0.0 {
                    // a click on it goes into its source
                    app.drawn.push(Drawn { row: r, start: 0, x: text_x, y, h: hh, layout: text_layout(cr, &tf, "", text_w) });
                }
            }
            Some(Err(e)) => {
                app.k.s.draw_clipped(cr, &format!("Can't read this formula: {e}"), text_x, y + text_h + 20.0, text_w, p.red);
            }
            None => {}
        }
        y += hh;
        r += 1;
        shown += 1;
    }
    cr.restore().ok();
    if let Some(o) = &mut app.open {
        o.ed.page = shown.max(4);
    }
    app.k.scroll(cr, w, body_y, body_h, top, shown, lines.len());
}

/// While Claude works: a card above the status line with what it has done and what it's on.
fn draw_job(cr: &Context, app: &App, w: f64, h: f64) {
    let Some(j) = app.job.as_ref().map(|j| &j.prog).or(app.outside.as_ref().filter(|o| o.working())) else { return };
    let (k, p) = (&app.k, &app.pal);
    let n = j.steps.len();
    let first = n.saturating_sub(6);
    let cw = 400.0f64.min(w - 32.0);
    let ch = 76.0 + (n - first) as f64 * 24.0 + 12.0 + STATUS;
    let _ = cr.save();
    cr.translate(w - cw - 16.0, h - STATUS - ch - 16.0);
    // (the frame paints all it can reach)
    x::rounded(cr, 0.0, 0.0, cw, ch, 12.0);
    cr.clip();
    k.frame_in(cr, cw, ch, p.peach.mix(p.base, 0.35));
    let what = if j.ask.is_empty() { format!("Notes on {}", j.label) } else { format!("Answering “{}”", j.ask) };
    k.head(cr, cw, I_CLAUDE, p.peach, &what, &format!("{} file{} read so far", j.files, if j.files == 1 { "" } else { "s" }), &j.clock());
    // the steps: done ones ticked, the last one going
    for (i, text) in j.steps.iter().enumerate().skip(first) {
        let now = i + 1 == n;
        let cy = 88.0 + (i - first) as f64 * 24.0;
        if now {
            // a dot that breathes with the seconds
            x::set(cr, p.peach);
            cr.new_path();
            cr.arc(30.0, cy, if j.seconds() % 2 == 0 { 4.0 } else { 3.0 }, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        } else {
            k.f.draw_centered(cr, G_CHECK, 30.0, cy, p.green);
        }
        (if now { &k.b } else { &k.f }).draw_clipped(cr, text, 48.0, cy, cw - 68.0, if now { p.text } else { k.quiet });
    }
    let keys: &[(&str, &str)] = if app.job.is_some() { &[(":stop", "stop it")] } else { &[] };
    k.foot_bar(cr, 0.0, cw, ch);
    k.foot_row(cr, 20.0, cw, ch, "You can keep writing", p.subtext0, keys);
    // (its keys aren't at their own place in the window: the key line's are drawn last)
    let _ = cr.restore();
}

/// Revising: a card in the middle, the question, then (Space) the answer, and h / l.
fn draw_rev(cr: &Context, app: &mut App, x0: f64, w: f64, h: f64) {
    let p = app.pal.clone();
    let k = &app.k;
    let Some(r) = &app.rev else { return };
    let ew = w - x0;
    let cx = x0 + ew / 2.0;
    let mut hits = vec![];
    // header: what's revised, how far
    let left = r.queue.len();
    let frac = if r.total == 0 { 1.0 } else { (r.total - left.min(r.total)) as f64 / r.total as f64 };
    let _ = cr.save();
    cr.translate(x0, 0.0);
    let sub = if left == 0 { "All done".to_string() } else { format!("{left} card{} to go", if left == 1 { "" } else { "s" }) };
    k.head(cr, ew, I_CARDS, p.peach, &format!("Revise {}", r.title), &sub, "");
    k.level(cr, 20.0, 78.0, ew - 40.0, frac, p.accent, false);
    let _ = cr.restore();

    let cw = (ew - 80.0).min(680.0).max(200.0);
    let body_h = h - STATUS;
    let measure = |font: &Font, text: &str, mw: f64| -> f64 {
        let s = ImageSurface::create(Format::ARgb32, 1, 1).ok();
        s.and_then(|s| Context::new(&s).ok()).map(|c| font.draw_wrapped(&c, text, (0.0, 0.0), (mw, 2000.0), p.text)).unwrap_or(20.0)
    };
    let Some(card) = r.queue.front() else {
        // the end of the round
        let cy = body_h / 2.0;
        k.circle(cr, (cx, cy - 60.0, 28.0), G_CHECK, p.green, p.green.mix(p.base, 0.8));
        k.centred(cr, &k.t, "Done for now", cx, cy - 10.0, p.text);
        let mut sum = format!("You knew {}, and {} come{} again", r.knew, r.again, if r.again == 1 { "s" } else { "" });
        if r.again == 0 {
            sum = format!("You knew {}", if r.knew == 1 { "it".into() } else { format!("all {}", r.knew) });
        }
        k.centred(cr, &k.f, &sum, cx, cy + 14.0, p.subtext1);
        let today = chrono::Local::now().date_naive();
        if let Some(d) = app.deck.next_due(&r.all, today) {
            let n = r.all.iter().filter(|c| app.deck.seen.get(&c.id()).is_some_and(|s| s.due == d)).count();
            k.centred(cr, &k.s, &format!("Next: {} card{} {}", n, if n == 1 { "" } else { "s" }, notebook::until(d, today)), cx, cy + 36.0, k.quiet);
        }
        return;
    };
    // the card
    let inner = cw - 48.0;
    let qf = k.f.sized(1.333).bold();
    let af = k.f.sized(1.111);
    let qh = measure(&qf, &card.question, inner);
    let ah = if r.shown { measure(&af, &card.answer, inner) + 44.0 } else { 0.0 };
    let ch = (84.0 + qh + ah).max(180.0);
    let (cx0, cy0) = (cx - cw / 2.0, ((body_h - ch) / 2.0 - 10.0).max(100.0));
    x::fill_rounded(cr, cx0, cy0, cw, ch, 12.0, k.card);
    // where it's from (click: open it)
    let from = app
        .all
        .iter()
        .find(|n| n.path == card.note)
        .map(|n| match (n.context.is_empty(), n.claude) {
            (true, _) => n.title.clone(),
            (false, true) => format!("{}, by Claude", n.place()),
            (false, false) => format!("{} › {}", n.place(), n.title),
        })
        .unwrap_or_default();
    let new = app.deck.is_new(card);
    let lab = if new { "New card" } else { "Question" };
    let lw = k.sb.draw(cr, lab, cx0 + 24.0, cy0 + 26.0, if new { p.peach } else { p.accent });
    k.s.draw_clipped(cr, &from, cx0 + 24.0 + lw + 12.0, cy0 + 26.0, inner - lw - 12.0, k.quiet);
    qf.draw_wrapped(cr, &card.question, (cx0 + 24.0, cy0 + 48.0), (inner, qh + 4.0), p.text);
    if r.shown {
        let ly = cy0 + 48.0 + qh + 18.0;
        k.line(cr, cx0 + 24.0, ly, inner);
        af.draw_wrapped(cr, &card.answer, (cx0 + 24.0, ly + 18.0), (inner, ah), p.subtext1);
    } else {
        hits.push((cx0, cy0, cw, ch, Hit::RevShow));
    }
    hits.push((cx0 + 24.0, cy0 + 14.0, inner, 24.0, Hit::RevNote));
    // under the card: turn it over, or how it went
    let by = cy0 + ch + 20.0;
    let over = |x: f64, w: f64| app.mouse.0 >= x && app.mouse.0 < x + w && app.mouse.1 >= by && app.mouse.1 < by + BTN;
    if !r.shown {
        let (bx, bw) = (cx - 80.0, 160.0);
        k.btn(cr, (bx, by, bw, BTN), "Show the answer", BtnKind::Main, over(bx, bw), false);
        hits.push((bx, by, bw, BTN, Hit::RevShow));
    } else {
        for (bx, label, kind, hit) in [(cx - 164.0, "Again", BtnKind::Plain, Hit::RevAgain), (cx + 4.0, "Knew it", BtnKind::Main, Hit::RevKnew)] {
            k.btn(cr, (bx, by, 160.0, BTN), label, kind, over(bx, 160.0), false);
            hits.push((bx, by, 160.0, BTN, hit));
        }
        let when = if new { "Knew it: back tomorrow. Again: once more now, and tomorrow" } else { "Knew it: back later than last time. Again: once more now, and tomorrow" };
        k.centred(cr, &k.s, when, cx, by + BTN + 20.0, k.quiet);
    }
    app.hits.extend(hits);
}

/// The key line, along the whole window: the mode, what's going on, the keys for now.
/// The table grid's most columns and rows.
const GRID: usize = 8;

/// `:table`'s grid over the note: the cells from the corner to the lit one are the table.
/// The pointer over a cell lights it too, and a click puts that one in.
fn draw_grid(cr: &Context, app: &mut App, w: f64, h: f64) {
    let Some((mut c, mut r)) = app.grid else { return };
    let (cell, gap) = (24.0, 4.0);
    let side = GRID as f64 * (cell + gap) - gap;
    let (bw, bh) = (side + 40.0, side + 76.0);
    let x0 = app.side_w();
    let (bx, by) = (x0 + ((w - x0 - bw) / 2.0).max(0.0), ((h - STATUS - bh) / 2.0).max(0.0));
    let (gx, gy) = (bx + 20.0, by + 56.0);
    // under the pointer
    let (mx, my) = app.mouse;
    if mx >= gx && mx < gx + side && my >= gy && my < gy + side {
        (c, r) = (((mx - gx) / (cell + gap)) as usize + 1, ((my - gy) / (cell + gap)) as usize + 1);
    }
    let (k, p) = (&app.k, &app.pal);
    x::fill_rounded(cr, bx, by, bw, bh, 12.0, k.card);
    x::set(cr, p.surface1);
    x::rounded(cr, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0, 12.0);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
    k.f.bold().sized(1.111).draw(cr, "A table", bx + 20.0, by + 22.0, p.text);
    k.s.draw(cr, &format!("{c} × {r}, and a header row"), bx + 20.0, by + 40.0, p.overlay2);
    let mut hits = vec![];
    for j in 1..=GRID {
        for i in 1..=GRID {
            let (x, y) = (gx + (i - 1) as f64 * (cell + gap), gy + (j - 1) as f64 * (cell + gap));
            let on = i <= c && j <= r;
            x::fill_rounded(cr, x, y, cell, cell, 5.0, if on { p.accent } else { p.surface0 });
            hits.push((x, y, cell + gap, cell + gap, Hit::Grid(i, j)));
        }
    }
    app.hits.push((bx, by, bw, bh, Hit::Editor));
    app.hits.extend(hits);
}

fn draw_status(cr: &Context, app: &App, w: f64, h: f64) {
    let (k, p) = (&app.k, &app.pal);
    let y = h - STATUS;
    let cy = y + STATUS / 2.0;
    // Claude's card is over the note: only this line's keys can be clicked
    k.no_keys();
    fill_bg(cr, k.card, app.alpha, 0.0, y, w, STATUS);
    let x0 = if app.shows_side() && w - SIDE >= 420.0 { SIDE } else { 0.0 };
    let x = x0 + 12.0;
    // Claude at work, or a message, before anything else
    let busy = app.job.as_ref().map(|j| &j.prog).or(app.outside.as_ref().filter(|o| o.working())).map(|j| (format!("Claude: {}, {}", j.now(), j.clock()), p.peach));
    let news = app.note.as_ref().map(|(m, bad)| (m.clone(), if *bad { p.red } else { p.green })).or(busy);
    let line = |x: f64, left: String, keys: &[(&str, &str)]| {
        let (left, c) = news.clone().unwrap_or((left, p.subtext0));
        if c == p.red {
            k.f.draw_centered(cr, G_ALERT, x + 6.0, cy, c);
        }
        k.foot_row(cr, if c == p.red { x + 20.0 } else { x }, w, h, &left, c, keys);
    };
    if let Some(r) = &app.rev {
        let x = x + k.badge(cr, x, cy, "REVISE", p.peach) + 14.0;
        let left = format!("{} knew, {} again", r.knew, r.again);
        match (r.queue.is_empty(), r.shown) {
            (true, _) => line(x, left, &[("⏎", "back to your notes")]),
            (_, false) => line(x, left, &[("Space", "answer"), ("e", "its note"), ("Esc", "stop")]),
            (_, true) => line(x, left, &[("l", "knew it"), ("h", "again"), ("e", "its note"), ("Esc", "stop")]),
        }
        return;
    }
    if let Some((c, r)) = app.grid {
        line(x + 8.0, format!("Puts in a table of {c} columns and {r} rows"), &[("h j k l", "size"), ("⏎", "put it in"), ("Esc", "cancel")]);
        return;
    }
    if app.focus == Focus::Editor || app.searching {
        if app.searching {
            let n = app.shown_notes().len();
            let left = if app.query.is_empty() { String::new() } else { format!("{n} found") };
            line(x + 8.0, left, &[("⏎", "done"), ("Esc", "clear")]);
            return;
        }
    }
    if let Some(m) = app.map.as_ref().filter(|_| app.focus == Focus::Editor) {
        let naming = m.typing.is_some();
        let x = x + k.badge(cr, x, cy, if naming { "INSERT" } else { "MAP" }, if naming { p.green } else { p.accent }) + 14.0;
        match (naming, m.sel) {
            (true, _) => line(x, "Writes it in the note".into(), &[("⏎", "done"), ("Tab", "and one under it"), ("Esc", "cancel")]),
            (_, at) => line(x, at.map_or("The note".into(), |l| format!("Opens line {}", l + 1)), &[("⏎", "open"), ("Tab", "branch"), ("o", "next to it"), ("i", "rename"), ("?", "all keys")]),
        }
        return;
    }
    if let Some(o) = app.open.as_ref().filter(|_| app.focus == Focus::Editor) {
        // : and / typing take the whole line
        if matches!(o.ed.mode, Mode::Command | Mode::Search) {
            let lead = if o.ed.mode == Mode::Command { ":" } else { "/" };
            let tw = k.b.draw(cr, &format!("{lead}{}", o.ed.cmdline), x + 8.0, cy, p.text);
            k.caret(cr, x + 9.0 + tw, cy);
            if o.ed.mode == Mode::Command && o.ed.cmdline.is_empty() {
                let cmds = if app.notes.claude { "map   table   todo   sum   course   ask …   shots   delete   help" } else { "map   table   todo   shots   new   folder   delete   help" };
                k.s.draw_clipped(cr, cmds, x + 28.0 + tw, cy, w - x - tw - 48.0, k.quiet);
            }
            return;
        }
        let (label, colour) = match o.ed.mode {
            Mode::Insert => ("INSERT", p.green),
            Mode::Visual => ("VISUAL", p.mauve),
            Mode::VisualLine => ("V-LINE", p.mauve),
            _ => ("NORMAL", p.accent),
        };
        let x = x + k.badge(cr, x, cy, label, colour) + 14.0;
        let pend = o.ed.pending();
        let left = if pend.is_empty() { format!("line {}", o.ed.row + 1) } else { format!("line {}   {pend}", o.ed.row + 1) };
        let sum = (":sum", "ask Claude");
        match (o.ed.mode, app.notes.claude) {
            (Mode::Insert, _) => line(x, left, &[("Ctrl+V", "picture"), ("Esc", "back to moving")]),
            (Mode::Visual | Mode::VisualLine, _) => line(x, left, &[("y", "copy"), ("d", "cut"), ("Esc", "let go")]),
            (_, true) => line(x, left, &[("Tab", "list"), sum, ("gm", "mind map"), (":help", "all keys")]),
            (_, false) => line(x, left, &[("Tab", "list"), ("gm", "mind map"), (":help", "all keys")]),
        }
        return;
    }
    // the list: what Enter does there
    let rows = app.rows();
    let (left, act) = match rows.get(app.sel) {
        Some(Row::Note(n)) => (format!("Opens {}", n.title), "open"),
        Some(Row::Folder(f)) => (format!("{} {}", if f.open { "Closes" } else { "Opens" }, f.label), if f.open { "close" } else { "open" }),
        Some(Row::Tag(t, _)) => (format!("Every note with #{t}"), "show"),
        Some(Row::Date(_)) => ("Opens the line it's written on".into(), "open"),
        None => (String::new(), ""),
    };
    let due = if app.listing() { app.due_count() } else { 0 };
    let cards = format!("revise {due}");
    let mut keys: Vec<(&str, &str)> = vec![];
    if !act.is_empty() {
        keys.push(("⏎", act));
    }
    keys.push(("n", "new"));
    if due > 0 {
        keys.push(("R", &cards));
    }
    keys.extend([("/", "find"), ("?", "all keys")]);
    line(x + 8.0, left, &keys);
}

// ------------------------------------------------------------------ the window

fn claim_single_instance(xc: &Xc, win: Window) -> Res<bool> {
    let sel = xc.conn.intern_atom(false, b"_DUSK_NOTES")?.reply()?.atom;
    if xc.conn.get_selection_owner(sel)?.reply()?.owner != x11rb::NONE {
        return Ok(false);
    }
    xc.conn.set_selection_owner(win, sel, x11rb::CURRENT_TIME)?;
    Ok(xc.conn.get_selection_owner(sel)?.reply()?.owner == win)
}

fn headless(args: &[String]) -> i32 {
    let what = args.get(2).map(String::as_str).unwrap_or("day");
    let dir = args.get(3).map(PathBuf::from).or_else(|| ctx::active().map(|a| a.day));
    let scope = match (what, dir) {
        ("all", _) => Scope::All,
        (_, None) => {
            eprintln!("No session is running; give the folder");
            return 2;
        }
        ("course", Some(d)) => match scope_of_path(&d.join("x")) {
            Some(s) => s.course(),
            None => {
                let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                Scope::Session(d.clone(), d.parent().map(name).unwrap_or_default(), name(&d))
            }
        },
        (_, Some(d)) => match scope_of_path(&d.join("x")) {
            Some(s) => s,
            None => {
                eprintln!("{} isn't a class day folder", d.display());
                return 2;
            }
        },
    };
    // one notification that follows along: what it's doing, how long so far
    let title = format!("Claude · {}", scope.label());
    if notebook::progress().is_some_and(|p| p.working()) {
        notify("Claude is already working", "Super+X shows how far it is");
        return 1;
    }
    let id = notify_id(&title, "Starting…", None, false);
    let mut prog = notebook::Progress::new(&scope.label(), &scope.note(), None);
    let r = claude::start(&scope, None, &Config::load().notes).and_then(|child| {
        prog.pid = child.id();
        prog.save();
        claude::follow(child, |s| {
            prog.step(&s);
            let body = format!("{s}…\n{} file{} read · {}", prog.files, if prog.files == 1 { "" } else { "s" }, prog.clock());
            notify_id(&title, &body, id, false);
        })
    });
    prog.finish(r.as_ref().err().cloned());
    match r {
        Ok(_) => {
            notify_id(&format!("Claude wrote its notes on {}", scope.label()), &format!("{} · open Notes (Super+N) to read it", short_path(&scope.note())), id, false);
            0
        }
        Err(e) => {
            notify_id("Claude couldn't finish", &e, id, true);
            1
        }
    }
}

// ------------------------------------------------------------------ shown and hidden (i3)

const WIN: &str = r#"[class="dusk-notes"]"#;

/// Where the Notes window is right now.
#[derive(Debug, PartialEq)]
enum Seen {
    Missing,
    /// In the scratchpad (hidden), or on another workspace.
    Hidden,
    /// On this workspace but something else has the focus.
    Visible,
    Focused,
}

fn find<'a>(v: &'a serde_json::Value, ws: Option<&'a str>, out: &mut Option<(&'a serde_json::Value, Option<&'a str>)>) {
    use serde_json::Value;
    let ws = if v.get("type").and_then(Value::as_str) == Some("workspace") { v.get("name").and_then(Value::as_str) } else { ws };
    if v.pointer("/window_properties/class").and_then(Value::as_str) == Some("dusk-notes") {
        *out = Some((v, ws));
        return;
    }
    for k in ["nodes", "floating_nodes"] {
        for c in v.get(k).and_then(Value::as_array).into_iter().flatten() {
            find(c, ws, out);
            if out.is_some() {
                return;
            }
        }
    }
}

fn seen(c: &mut dusk_core::i3::I3) -> Seen {
    let Ok(tree) = c.tree() else { return Seen::Missing };
    let mut hit = None;
    find(&tree, None, &mut hit);
    let Some((node, ws)) = hit else { return Seen::Missing };
    let here = c.workspaces().ok().and_then(|w| w.into_iter().find(|w| w.focused)).map(|w| w.name);
    if node.get("focused").and_then(serde_json::Value::as_bool) == Some(true) {
        Seen::Focused
    } else if ws.is_some() && ws.map(str::to_string) == here && ws != Some("__i3_scratch") {
        Seen::Visible
    } else {
        Seen::Hidden
    }
}

/// (x, y, w, h) on a workspace's free area: in the middle, or down the left or right side.
fn place((wx, wy, ww, wh): (i32, i32, i32, i32), gap: i32, notes: &dusk_core::config::NotesConfig) -> (i32, i32, i32, i32) {
    if notes.place == "right" || notes.place == "left" {
        let w = (ww * notes.width.clamp(25, 70) as i32 / 100).max(520).min(ww - gap * 2);
        let h = (wh - gap * 2).max(300);
        let x = if notes.place == "left" { wx + gap } else { wx + ww - gap - w };
        (x, wy + gap, w, h)
    } else {
        let (w, h) = (1180.min(ww - 80), 760.min(wh - 80));
        (wx + (ww - w) / 2, wy + (wh - h) / 2, w, h)
    }
}

/// Bring it to this workspace, where the settings say, and give it the keys.
fn show(c: &mut dusk_core::i3::I3) -> Res<()> {
    let cfg = Config::load();
    let ws = c.workspaces()?.into_iter().find(|w| w.focused).map(|w| w.rect).unwrap_or_default();
    let (x, y, w, h) = place((ws.x, ws.y, ws.width, ws.height), cfg.i3.gaps as i32, &cfg.notes);
    c.command(&format!("{WIN} move scratchpad, {WIN} scratchpad show, {WIN} resize set {w} px {h} px, {WIN} move absolute position {x} px {y} px, {WIN} focus"))?;
    Ok(())
}

/// Notes is running already: show it (and open `file`), or hide it when it's what you're on.
fn toggle(xc: &Xc, file: Option<&Path>, keep: bool) -> Res<()> {
    let sel = xc.conn.intern_atom(false, b"_DUSK_NOTES")?.reply()?.atom;
    let open = xc.conn.intern_atom(false, b"_DUSK_NOTES_OPEN")?.reply()?.atom;
    let owner = xc.conn.get_selection_owner(sel)?.reply()?.owner;
    let mut c = dusk_core::i3::I3::connect()?;
    if seen(&mut c) == Seen::Focused && file.is_none() && !keep {
        c.command(&format!("{WIN} move scratchpad"))?;
        return Ok(());
    }
    // tell it: read the settings again, and the note to open (if any)
    let path = file.map(|f| f.display().to_string()).unwrap_or_default();
    xc.conn.change_property8(PropMode::REPLACE, owner, open, AtomEnum::STRING, path.as_bytes())?;
    xc.conn.flush()?;
    if seen(&mut c) == Seen::Visible {
        c.command(&format!("{WIN} focus"))?;
    } else {
        show(&mut c)?;
    }
    Ok(())
}

/// The list shown or hidden, remembered between openings (it starts hidden as a side panel).
fn side_file() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/state")).join("dusk/notes-list")
}

/// The note open last, if it's still there.
fn load_last() -> Option<PathBuf> {
    let p = PathBuf::from(std::fs::read_to_string(side_file().with_file_name("notes-last")).ok()?.trim());
    p.is_file().then_some(p)
}

fn save_last(path: &Path) {
    // tests open notes of their own: the real one stays
    if cfg!(test) {
        return;
    }
    let f = side_file().with_file_name("notes-last");
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, format!("{}\n", path.display()));
}

fn load_side(place: &str) -> bool {
    match std::fs::read_to_string(side_file()) {
        Ok(t) => t.trim() != "hidden",
        Err(_) => place == "window",
    }
}

fn save_side(shown: bool) {
    let f = side_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, if shown { "shown\n" } else { "hidden\n" });
}

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--claude") {
        std::process::exit(headless(&args));
    }
    if args.get(1).is_some_and(|a| a == "--version") {
        println!("dusk-notes {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // --show: never hide (the session menu's "Today's notes")
    let keep = args.iter().any(|a| a == "--show");
    args.retain(|a| a != "--show");
    if let Err(e) = run(args.get(1).map(PathBuf::from), keep) {
        eprintln!("dusk-notes: {e}");
        std::process::exit(1);
    }
}

fn run(file: Option<PathBuf>, keep: bool) -> Res<()> {
    let cfg = Config::load();
    let pal = cfg.palette();
    let xc = Arc::new(Xc::connect()?);
    let file = file.map(|f| if f.is_absolute() { f } else { std::env::current_dir().unwrap_or_default().join(f) });
    // running already: show it or hide it (Super+N), like the dropdown terminal
    let sel = xc.conn.intern_atom(false, b"_DUSK_NOTES")?.reply()?.atom;
    if xc.conn.get_selection_owner(sel)?.reply()?.owner != x11rb::NONE {
        return toggle(&xc, file.as_deref(), keep);
    }
    let open_atom = xc.conn.intern_atom(false, b"_DUSK_NOTES_OPEN")?.reply()?.atom;
    let mon = xc.primary_monitor();
    let (mut w, mut h) = ((1180u16).min(mon.w.saturating_sub(80)), (760u16).min(mon.h.saturating_sub(100)));
    let win = xc.conn.generate_id()?;
    // 32-bit (with alpha) so the background can be see-through
    let argb = xc.argb_visual();
    let depth = if argb.is_some() { 32 } else { xc.depth };
    let base = pal.base;
    let mut aux = CreateWindowAux::new().event_mask(
        EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION | EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE,
    );
    if let Some(v) = argb {
        let cmap = xc.conn.generate_id()?;
        xc.conn.create_colormap(ColormapAlloc::NONE, cmap, xc.root, v)?;
        aux = aux.colormap(cmap).border_pixel(0).background_pixel(0);
    } else {
        aux = aux.background_pixel(((base.0 as u32) << 16) | ((base.1 as u32) << 8) | base.2 as u32);
    }
    xc.conn.create_window(
        depth,
        win,
        xc.root,
        mon.x + (mon.w as i16 - w as i16) / 2,
        mon.y + (mon.h as i16 - h as i16) / 2,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        argb.unwrap_or(xc.visual),
        &aux,
    )?;
    xc.set_title(win, "Notes", "dusk-notes")?;
    xc.conn.change_property32(PropMode::REPLACE, win, xc.atoms.WM_PROTOCOLS, AtomEnum::ATOM, &[xc.atoms.WM_DELETE_WINDOW])?;
    let mut hints = [0u32; 18];
    hints[0] = 16;
    hints[5] = 760;
    hints[6] = 480;
    xc.conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_NORMAL_HINTS, AtomEnum::WM_SIZE_HINTS, &hints)?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    if !claim_single_instance(&xc, win)? {
        return toggle(&xc, file.as_deref(), keep);
    }
    xc.conn.map_window(win)?;
    xc.conn.flush()?;
    let keymap = Keymap::load(&xc)?;
    // where the settings say (in the middle, or down the right side), once i3 has it
    if let Ok(mut c) = dusk_core::i3::I3::connect() {
        for _ in 0..40 {
            if seen(&mut c) != Seen::Missing {
                let _ = show(&mut c);
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    let mut app = App::new(pal, &cfg.font, cfg.notes.clone());
    let see_through = |o: f64| if argb.is_some() && xc.compositor_running() { o.clamp(0.5, 1.0) } else { 1.0 };
    app.alpha = see_through(cfg.notes.opacity);
    app.side = load_side(&cfg.notes.place);
    app.reload();
    app.followed = ctx::active().map(|a| (a.context, a.session));
    app.deck = Deck::load();
    app.view = app.home_view();
    app.outside = notebook::progress().filter(|o| o.working());
    // what to show first
    match file {
        Some(f) => {
            app.open_path(&f, None);
        }
        None => {
            // in a study session, today's note; else the one you had open last
            if ctx::active().is_some() {
                app.today_note();
            } else if let Some(p) = load_last() {
                app.open_path(&p, None);
            }
        }
    }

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

    let mut redraw = true;
    loop {
        if redraw {
            let surf = if argb.is_some() { ImageSurface::create(Format::ARgb32, w.max(1) as i32, h.max(1) as i32)? } else { x::new_surface(w, h) };
            {
                let cr = Context::new(&surf)?;
                render(&cr, &mut app, w as f64, h as f64);
            }
            surf.flush();
            xc.put_surface_depth(win, gc, &surf, 0, 0, depth)?;
            xc.conn.flush()?;
        }
        redraw = false;
        // wake up each second while Claude works (its clock) or a note waits to be saved
        let waiting = app.job.is_some() || app.outside.as_ref().is_some_and(|o| o.working()) || app.open.as_ref().is_some_and(|o| o.edited.is_some());
        let first = if waiting {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(m) => Some(m),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => break,
            }
        } else {
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            }
        };
        if first.is_none() {
            // saved after two quiet seconds of typing
            if app.open.as_ref().and_then(|o| o.edited).is_some_and(|t| t.elapsed() >= Duration::from_secs(2)) {
                app.save();
            }
            app.follow_outside();
            redraw = true;
            continue;
        }
        let mut batch: Vec<Msg> = first.into_iter().collect();
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        for msg in batch {
            // "all keys" first, while it's open; and a click on a key of the key line presses it
            let msg = match msg {
                Msg::X(e) => match app.k.event(&xc, &keymap, e) {
                    Some(e) => Msg::X(e),
                    None => continue,
                },
                m => m,
            };
            match msg {
                Msg::X(Event::Expose(e)) => redraw |= e.count == 0,
                Msg::X(Event::ConfigureNotify(e)) => {
                    if (e.width, e.height) != (w, h) {
                        w = e.width;
                        h = e.height;
                        redraw = true;
                    }
                }
                // shown again from Super+N or the session menu: the settings again, and a note to open
                Msg::X(Event::PropertyNotify(e)) if e.atom == open_atom && e.state == Property::NEW_VALUE => {
                    let path = xc.conn.get_property(true, win, open_atom, AtomEnum::STRING, 0, 4096)?.reply().map(|r| String::from_utf8_lossy(&r.value).into_owned()).unwrap_or_default();
                    let notes = Config::load().notes;
                    app.alpha = see_through(notes.opacity);
                    app.notes = notes;
                    app.reload();
                    app.follow_session();
                    if !path.is_empty() {
                        app.open_path(Path::new(&path), None);
                    }
                    redraw = true;
                }
                Msg::X(Event::ClientMessage(e)) => {
                    if e.type_ == xc.atoms.WM_PROTOCOLS && e.data.as_data32()[0] == xc.atoms.WM_DELETE_WINDOW {
                        app.save();
                        app.quit = true;
                    }
                }
                Msg::X(Event::MotionNotify(e)) => {
                    let was = app.hit_at(app.mouse.0, app.mouse.1);
                    app.mouse = (e.event_x as f64, e.event_y as f64);
                    if e.state.contains(KeyButMask::BUTTON1) {
                        app.drag(app.mouse.0, app.mouse.1);
                        redraw = true;
                    }
                    // hover is only drawn on click targets: redraw when the one under the pointer changes
                    redraw |= app.hit_at(app.mouse.0, app.mouse.1) != was;
                }
                Msg::X(Event::ButtonPress(e)) => {
                    app.mouse = (e.event_x as f64, e.event_y as f64);
                    if e.detail == 1 {
                        app.press = None;
                    }
                    match e.detail {
                        1 => app.click(app.mouse.0, app.mouse.1),
                        4 => app.wheel(false),
                        5 => app.wheel(true),
                        _ => {}
                    }
                    redraw = true;
                }
                Msg::X(Event::KeyPress(e)) => {
                    // Caps Lock left on mustn't turn j into J: it counts only while typing text
                    let state = if app.typing() { e.state } else { e.state.remove(KeyButMask::LOCK) };
                    let (key, ctrl) = keymap.lookup(e.detail, state);
                    if key != Key::Other {
                        app.key(key, ctrl, &tx);
                        if std::mem::take(&mut app.want_help) {
                            let (name, keys) = match (&app.map, app.focus, app.notes.claude) {
                                (Some(_), Focus::Editor, _) => ("the mind map", mindmap::KEYS),
                                (.., true) => ("Notes", KEYS_CLAUDE),
                                (.., false) => ("Notes", KEYS),
                            };
                            app.k.open_help(&xc, win, name, keys)?;
                        }
                        redraw = true;
                    }
                }
                Msg::Step(s) => {
                    if let Some(j) = &mut app.job {
                        j.prog.step(&s);
                    }
                    redraw = true;
                }
                Msg::Claude(r, scope, ask) => {
                    app.claude_done(r, scope, ask);
                    redraw = true;
                }
                _ => {}
            }
        }
        if app.quit {
            break;
        }
    }
    // Claude keeps going if it's working: its note still lands
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures of each view, from sample notes in a made-up home:
    /// DUSK_NOTES_PNG=/some/dir cargo test -p dusk-notes pictures -- --nocapture
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_NOTES_PNG") else { return };
        let out = PathBuf::from(out);
        let home = out.join("home");
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_STATE_HOME", home.join(".local/state"));
        let day = home.join("Context/College/Mathematics/09_Dec_2026");
        std::fs::create_dir_all(day.join("Screenshots")).unwrap();
        std::fs::create_dir_all(home.join("Context/College/Physics/08_Dec_2026")).unwrap();
        std::fs::create_dir_all(home.join("Context/Notes")).unwrap();
        // a screenshot: a little board drawing
        let img = ImageSurface::create(Format::Rgb24, 900, 420).unwrap();
        {
            let cr = Context::new(&img).unwrap();
            cr.set_source_rgb(0.12, 0.2, 0.17);
            let _ = cr.paint();
            cr.set_source_rgb(0.9, 0.9, 0.85);
            cr.set_line_width(4.0);
            cr.move_to(60.0, 340.0);
            cr.curve_to(250.0, 40.0, 500.0, 40.0, 840.0, 330.0);
            let _ = cr.stroke();
            cr.move_to(40.0, 360.0);
            cr.line_to(860.0, 360.0);
            let _ = cr.stroke();
        }
        let mut f = std::fs::File::create(day.join("Screenshots/Mathematics - 09_Dec_2026 - 10-42-15.png")).unwrap();
        img.write_to_png(&mut f).unwrap();
        std::fs::write(
            day.join("Notes.md"),
            "# Integrals, part 2\n#calculus #integrals\n\nThe **area under a curve** is the limit of sums. See *Riemann* sums.\n\n- [x] Read chapter 5\n- [ ] Problems 1 to 12, due 2026-12-14\n- Midterm on 20 Dec 2026, room 4\n\n> Ask about `u = g(x)` substitution\n\n![board](<Screenshots/Mathematics - 09_Dec_2026 - 10-42-15.png>)\n\nLecture video: https://example.org/lecture-7\n",
        )
        .unwrap();
        std::fs::write(
            day.join("Claude.md"),
            "# Mathematics · 9 Dec 2026\n#calculus #integrals #substitution\n\n## Summary\nThe class moved from Riemann sums to the definite integral.\n\n## Important dates\n- 2026-12-14 — Problems 1 to 12 due\n- 2026-12-20 — Midterm exam, room 4\n\n## Revise\n- [ ] What does the definite integral measure?\n  - Answer: the signed area under the curve.\n- [ ] What does the Fundamental Theorem of Calculus connect?\n  - Answer: differentiation and integration: integrating a rate of change gives the total change, so ∫ₐᵇ f′(x) dx = f(b) − f(a).\n",
        )
        .unwrap();
        std::fs::write(home.join("Context/College/Physics/08_Dec_2026/Notes.md"), "# Waves\n#physics #waves\nLab report due 2026-12-11.\n").unwrap();
        std::fs::write(home.join("Context/Notes/Ideas.md"), "# Things to try\n#ideas\n- a reading list for January\n").unwrap();

        let pal = Config::default().palette();
        let mut app = App::new(pal, "JetBrainsMono Nerd Font 9", Default::default());
        app.reload();
        let shot = |app: &mut App, name: &str| {
            let surf = x::new_surface(1180, 760);
            {
                let cr = Context::new(&surf).unwrap();
                render(&cr, app, 1180.0, 760.0);
            }
            let mut f = std::fs::File::create(out.join(format!("{name}.png"))).unwrap();
            surf.write_to_png(&mut f).unwrap();
        };
        let (tx, _rx) = channel::<Msg>();
        shot(&mut app, "1-list");
        // x moves a note to the bin at once, u brings it back
        std::env::set_var("XDG_DATA_HOME", home.join("share"));
        let before = app.all.len();
        app.sel = app.rows().iter().position(|r| matches!(r, Row::Note(_))).unwrap();
        app.key(Key::Char('x'), false, &tx);
        assert_eq!(app.all.len(), before - 1);
        shot(&mut app, "1a-binned");
        app.key(Key::Char('u'), false, &tx);
        assert_eq!(app.all.len(), before);
        assert!(app.binned.is_none() && std::fs::read_dir(home.join("share/Trash/info")).unwrap().next().is_none());
        app.note = None;
        app.sel = 0;
        // today's note not written yet: it's listed first and lit, not Claude's
        let today = home.join("Context/College/Physics/08_Dec_2026/Notes2.md");
        app.open_path(&day.join("Claude.md"), None);
        app.open_path(&today, None);
        shot(&mut app, "1b-draft");
        assert!(matches!(app.rows().get(app.sel), Some(Row::Note(n)) if n.path == today));
        app.open_path(&day.join("Notes.md"), None);
        shot(&mut app, "1c-open");
        assert!(matches!(app.rows().get(app.sel), Some(Row::Note(n)) if n.path == day.join("Notes.md")));
        app.open_path(&day.join("Notes.md"), None);
        for c in "jjj".chars() {
            app.key(Key::Char(c), false, &tx);
        }
        shot(&mut app, "2-editor");
        for c in "wvee".chars() {
            app.key(Key::Char(c), false, &tx);
        }
        shot(&mut app, "3-visual");
        app.key(Key::Escape, false, &tx);
        app.key(Key::Char('o'), false, &tx);
        for c in "typing here #exam".chars() {
            app.key(Key::Char(c), false, &tx);
        }
        shot(&mut app, "4-insert");
        app.key(Key::Escape, false, &tx);
        app.key(Key::Char(':'), false, &tx);
        shot(&mut app, "5-command");
        app.key(Key::Escape, false, &tx);
        app.key(Key::Tab, false, &tx);
        app.key(Key::Char('t'), false, &tx);
        shot(&mut app, "6-tags");
        app.key(Key::Char('d'), false, &tx);
        shot(&mut app, "7-dates");
        app.key(Key::Char('h'), false, &tx);
        // a #tag, then Backspace past the letters takes it away
        app.tag = Some("calculus".into());
        app.key(Key::Char('/'), false, &tx);
        app.key(Key::Char('z'), false, &tx);
        app.key(Key::Backspace, false, &tx);
        assert_eq!(app.tag.as_deref(), Some("calculus"));
        app.key(Key::Backspace, false, &tx);
        assert_eq!(app.tag, None);
        assert!(app.searching);
        app.key(Key::Escape, false, &tx);
        app.tag = Some("calculus".into());
        app.key(Key::Backspace, false, &tx);
        assert_eq!(app.tag, None);
        app.key(Key::Char('/'), false, &tx);
        for c in "midterm".chars() {
            app.key(Key::Char(c), false, &tx);
        }
        shot(&mut app, "8-search");
        app.searching = false;
        app.query.clear();
        app.open_path(&day.join("Claude.md"), None);
        let steps = ["Starting", "Reading Notes.md", "Looking for Screenshots/*", "Reading Mathematics - 09_Dec_2026 - 10-42-15.png", "Opening example.org", "Writing Claude.md"];
        let scope = Scope::Day(day.clone(), "College".into(), "Mathematics".into());
        let mut prog = notebook::Progress::new(&scope.label(), &scope.note(), None);
        prog.steps = steps.iter().map(|s| s.to_string()).collect();
        prog.files = 2;
        app.job = Some(Job { pid: 0, prog });
        shot(&mut app, "9-claude");
        app.job = None;
        // revising: the College folder's cards, a round of them
        app.set_view(View::Notes);
        app.focus = Focus::List;
        app.sel = app.rows().iter().position(|r| matches!(r, Row::Folder(f) if f.label == "College")).unwrap();
        assert_eq!(app.due_count(), 2);
        shot(&mut app, "14-revise-list");
        app.key(Key::Char('R'), false, &tx);
        assert_eq!(app.rev.as_ref().map(|r| r.total), Some(2));
        shot(&mut app, "15-revise-question");
        app.key(Key::Char(' '), false, &tx);
        shot(&mut app, "16-revise-answer");
        app.key(Key::Char('l'), false, &tx);
        app.key(Key::Char(' '), false, &tx);
        app.key(Key::Char('h'), false, &tx);
        // the missed one comes back at the end
        assert_eq!(app.rev.as_ref().unwrap().queue.len(), 1);
        app.key(Key::Char(' '), false, &tx);
        app.key(Key::Char('l'), false, &tx);
        assert!(app.rev.as_ref().unwrap().queue.is_empty());
        shot(&mut app, "17-revise-done");
        app.key(Key::Escape, false, &tx);
        assert!(app.rev.is_none());
        // kept: nothing more today
        assert_eq!(Deck::load().seen.len(), 2);
        assert_eq!(app.due_count(), 0);
        app.key(Key::Char('R'), false, &tx);
        assert!(app.rev.is_none());
        // h l walk the tabs in the list
        app.focus = Focus::List;
        app.key(Key::Char('l'), false, &tx);
        assert_eq!(app.view, View::Tags);
        app.key(Key::Char('l'), false, &tx);
        assert_eq!(app.view, View::Dates);
        app.key(Key::Char('h'), false, &tx);
        app.key(Key::Char('h'), false, &tx);
        assert_eq!(app.view, View::Notes);
        // Ctrl+B: the list away, as a see-through panel on the right over a wallpaper
        app.open_path(&day.join("Notes.md"), None);
        app.key(Key::Char('b'), true, &tx);
        assert!(!app.shows_side() && app.focus == Focus::Editor);
        assert_eq!(std::fs::read_to_string(side_file()).unwrap().trim(), "hidden");
        app.alpha = 0.75;
        let (pw, ph) = (640, 760);
        let wall = ImageSurface::create(Format::Rgb24, pw * 2, ph).unwrap();
        {
            let panel = ImageSurface::create(Format::ARgb32, pw, ph).unwrap();
            {
                let cr = Context::new(&panel).unwrap();
                render(&cr, &mut app, pw as f64, ph as f64);
            }
            let cr = Context::new(&wall).unwrap();
            let g = cairo::LinearGradient::new(0.0, 0.0, (pw * 2) as f64, ph as f64);
            g.add_color_stop_rgb(0.0, 0.25, 0.35, 0.6);
            g.add_color_stop_rgb(1.0, 0.85, 0.55, 0.45);
            cr.set_source(&g).unwrap();
            let _ = cr.paint();
            cr.set_source_surface(&panel, pw as f64, 0.0).unwrap();
            let _ = cr.paint();
        }
        wall.write_to_png(&mut std::fs::File::create(out.join("10-panel.png")).unwrap()).unwrap();
        app.alpha = 1.0;
        // and back, in the list
        app.key(Key::Char('b'), true, &tx);
        assert!(app.shows_side() && app.focus == Focus::List);
        // shown again after the session changed: it goes with it; the same session: left alone
        app.followed = Some(("College".into(), "Mathematics".into()));
        std::fs::create_dir_all(home.join(".local/state/dusk")).unwrap();
        let phys = home.join("Context/College/Physics/08_Dec_2026");
        let state = format!("context = \"College\"\nsession = \"Physics\"\nicon = \"x\"\nday = \"{}\"\nstarted = 0\n", phys.display());
        std::fs::write(home.join(".local/state/dusk/context.toml"), state).unwrap();
        assert!(ctx::active().is_some(), "the made-up session should read");
        {
            app.follow_session();
            // a Class tab with this session's notes, and All with every note in folders
            assert_eq!(app.tabs(), vec![View::Class, View::Notes, View::Tags, View::Dates]);
            assert_eq!(app.view, View::Class);
            assert!(app.rows().iter().all(|r| matches!(r, Row::Note(n) if n.session == "Physics")));
            app.side = true;
            app.focus = Focus::List;
            shot(&mut app, "11-class");
            app.key(Key::Char('l'), false, &tx);
            assert_eq!(app.view, View::Notes);
            // College open; Physics and Mathematics open (a note of each was opened)
            let names: Vec<String> = app.rows().iter().map(|r| match r { Row::Folder(f) => format!("{}{}", if f.open { "v " } else { "> " }, f.label), Row::Note(n) => n.title.clone(), _ => String::new() }).collect();
            assert!(names.contains(&"v College".to_string()) && names.contains(&"v Mathematics".to_string()) && names.contains(&"v Physics".to_string()), "{names:?}");
            shot(&mut app, "12-all");
            // ⏎ on Mathematics closes it, again opens it
            app.sel = app.rows().iter().position(|r| matches!(r, Row::Folder(f) if f.label == "Mathematics")).unwrap();
            app.key(Key::Enter, false, &tx);
            assert!(!app.rows().iter().any(|r| matches!(r, Row::Note(n) if n.session == "Mathematics")));
            shot(&mut app, "13-all-closed");
            app.key(Key::Enter, false, &tx);
            assert!(app.rows().iter().any(|r| matches!(r, Row::Note(n) if n.session == "Mathematics")));
            app.set_view(View::Class);
            assert_eq!(app.open.as_ref().unwrap().path, notebook::day_note(&phys));
            // n: today's note is there, so another note in the day's folder
            std::fs::write(notebook::day_note(&phys), "# Today\n").unwrap();
            app.new_note();
            let second = app.open.as_ref().unwrap().path.clone();
            assert_eq!(second.parent(), Some(phys.as_path()));
            assert_ne!(second, notebook::day_note(&phys));
            app.open_path(&notebook::day_note(&phys), None);
            app.open_path(&day.join("Notes.md"), None);
            app.follow_session();
            assert_eq!(app.open.as_ref().unwrap().path, day.join("Notes.md"));
        }
        std::fs::remove_file(home.join(".local/state/dusk/context.toml")).unwrap();
        app.follow_session();
        assert_eq!(app.view, View::Notes);
        assert_eq!(app.tabs(), vec![View::Notes, View::Tags, View::Dates]);
        // Tab: in the editor, to the list; in the list, the list away and back to writing
        app.notes.place = "window".into();
        app.open_path(&day.join("Notes.md"), None);
        app.side = true;
        app.focus = Focus::Editor;
        app.key(Key::Tab, false, &tx);
        assert!(app.shows_side() && app.focus == Focus::List);
        app.key(Key::Tab, false, &tx);
        assert!(!app.shows_side() && app.focus == Focus::Editor);
        app.key(Key::Tab, false, &tx);
        assert!(app.shows_side() && app.focus == Focus::List);
        // as a side panel, picking a note puts the list away
        app.notes.place = "left".into();
        app.side = true;
        app.focus = Focus::List;
        app.sel = app.rows().iter().position(|r| matches!(r, Row::Note(_))).unwrap();
        app.key(Key::Enter, false, &tx);
        assert!(!app.shows_side() && app.focus == Focus::Editor);
        // the edit was saved
        assert!(std::fs::read_to_string(day.join("Notes.md")).unwrap().contains("typing here #exam"));
    }

    const RICH: &str = "# Integrals\n#calculus\n\nThe area is $\\int_a^b f(x)\\,dx$, and $\\frac{1}{2}$ of it costs $5. A second line follows so that this paragraph wraps around, with $x_1^2$ at its end.\n\n$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\n## To do\n- [x] Read chapter 5\n- [ ] Problems 1 to 12 with $u = g(x)$\n  - [ ] The hard ones\n- a plain item\n\n| Rule | Formula | Marks |\n|---|:-:|--:|\n| Power | $\\frac{x^{n+1}}{n+1}$ | 5 |\n| **Parts** | $uv - \\int v\\,du$, which is the one that needs more than a line to say what it is for | 12 |\n\n## Broken\n$$ \\frac{1 $$\nafter\n";

    /// An app on a note of its own (nothing of yours is touched), drawn once.
    fn rich(name: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("dusk-notes-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("N.md"), RICH).unwrap();
        let mut app = App::new(Config::default().palette(), "JetBrainsMono Nerd Font 9", Default::default());
        app.side = false;
        app.open_path(&dir.join("N.md"), None);
        // RICH's long line is there to wrap on screen: breaking it as it opens is vim.rs's test
        app.open.as_mut().unwrap().fresh = false;
        see(&mut app, None);
        (app, dir)
    }

    fn see(app: &mut App, name: Option<&str>) {
        let surf = x::new_surface(1000, 860);
        render(&Context::new(&surf).unwrap(), app, 1000.0, 860.0);
        if let (Some(n), Ok(out)) = (name, std::env::var("DUSK_NOTES_PNG")) {
            surf.write_to_png(&mut std::fs::File::create(Path::new(&out).join(format!("{n}.png"))).unwrap()).unwrap();
        }
    }

    #[test]
    fn selecting_with_the_mouse() {
        let (mut app, dir) = rich("mouse");
        see(&mut app, Some("20-rich"));
        let spot = |app: &App, r: usize| app.drawn.iter().find(|d| d.row == r).map(|d| (d.x, d.y + 8.0)).unwrap();
        let em = app.font.sized(1.111).measure(&Context::new(&x::new_surface(9, 9)).unwrap(), "m").0;
        // "- a plain item": "plain"
        let (x0, y0) = spot(&app, 13);
        app.click(x0 + em * 4.5, y0);
        app.drag(x0 + em * 5.0, y0);
        assert_eq!(app.open.as_ref().unwrap().ed.mode, Mode::Normal, "a small shake isn't a selection");
        see(&mut app, None);
        app.drag(x0 + em * 8.5, y0);
        let ed = &app.open.as_ref().unwrap().ed;
        assert_eq!((ed.mode, ed.selection()), (Mode::Visual, Some(((13, 4), (13, 8)))));
        // over the table: it's shown as written, selected
        see(&mut app, None);
        let (x1, y1) = spot(&app, 17);
        app.drag(x1 + em * 3.0, y1);
        see(&mut app, Some("21-selected"));
        assert_eq!(app.open.as_mut().unwrap().ed.key(K::Ctrl('c')), Effect::Copy("plain item\n\n| Rule | Formula | Marks |\n|---|:-:|--:|\n| Powe".into()));
        // a click lets go of it, and goes into a cell
        app.open.as_mut().unwrap().ed.row = 0;
        see(&mut app, None);
        let d = app.drawn.iter().rfind(|d| d.row == 17).map(|d| (d.x + 400.0, d.y + 8.0, d.start)).unwrap();
        app.click(d.0 - 390.0, d.1);
        let ed = &app.open.as_ref().unwrap().ed;
        assert_eq!((ed.row, ed.mode), (17, Mode::Normal));
        assert!(ed.col >= ed.lines[17][..d.2].chars().count());
        see(&mut app, Some("22-table-source"));
        // the box is ticked by a click, and saved
        let (hx, hy, ..) = *app.hits.iter().find(|h| h.4 == Hit::Tick(12)).unwrap();
        app.click(hx + 9.0, hy + 9.0);
        assert!(std::fs::read_to_string(dir.join("N.md")).unwrap().contains("  - [x] The hard ones"));
        // inside a formula: its source, and how it looks under it
        app.open.as_mut().unwrap().ed.row = 6;
        see(&mut app, Some("23-formula-source"));
        // every line can have the cursor without trouble
        for r in 0..app.open.as_ref().unwrap().ed.lines.len() {
            app.open.as_mut().unwrap().ed.row = r;
            see(&mut app, None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mind_map() {
        let (mut app, dir) = rich("map");
        let (tx, _rx) = channel::<Msg>();
        let mut press = |app: &mut App, keys: &str| {
            for c in keys.chars() {
                let k = match c {
                    '\n' => Key::Enter,
                    '\t' => Key::Tab,
                    '\u{1b}' => Key::Escape,
                    c => Key::Char(c),
                };
                app.key(k, false, &tx);
                see(app, None);
            }
        };
        let saved = || std::fs::read_to_string(dir.join("N.md")).unwrap();
        press(&mut app, "gm");
        assert!(app.map.is_some());
        // it opens fully folded: only the main branches show
        let nodes = app.nodes();
        assert!(nodes.iter().skip(1).all(|n| n.parent == 0) && nodes.iter().any(|n| n.hidden > 0), "{nodes:?}");
        see(&mut app, Some("24-map"));
        // To do is on the right; a branch under it, one under that
        press(&mut app, "l\tRevise\tsums $x^2$");
        see(&mut app, Some("25-map-typing"));
        press(&mut app, "\n");
        assert!(saved().contains("- a plain item\n- Revise\n  - sums $x^2$\n\n| Rule"), "{}", saved());
        // renamed, taken out, brought back; an empty new one leaves nothing
        press(&mut app, "hi now\n");
        assert!(saved().contains("\n- Revise now\n"));
        press(&mut app, "xx");
        assert!(!saved().contains("Revise") && !saved().contains("sums") && saved().contains("| Rule"));
        press(&mut app, "u");
        let before = saved();
        assert!(before.contains("- Revise now\n  - sums"));
        press(&mut app, "o\n");
        assert_eq!(saved(), before);
        press(&mut app, "o\u{1b}");
        assert_eq!(saved(), before);
        // a click lights one, a second opens its line
        press(&mut app, "g");
        assert_eq!(app.map.as_ref().unwrap().sel, Some(0));
        press(&mut app, "l\n");
        assert!(app.map.is_none());
        assert_eq!(app.open.as_ref().unwrap().ed.row, 9);
        // an empty note starts with its file's name in the middle
        app.open_path(&dir.join("New.md"), None);
        press(&mut app, "gm");
        see(&mut app, Some("26-map-empty"));
        press(&mut app, "\tone\nitwo\noten\n");
        assert_eq!(std::fs::read_to_string(dir.join("New.md")).unwrap().trim(), "## onetwo\n\n## ten");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn linking_notes() {
        let (mut app, dir) = rich("link");
        let (tx, _rx) = channel::<Msg>();
        let other = dir.join("Big O.md");
        std::fs::write(&other, "# Big O\n").unwrap();
        let big = Note { path: other.clone(), context: String::new(), session: String::new(), day: None, claude: false, title: "Big O".into(), tags: vec![], modified: 0 };
        app.all.push(big.clone());
        let mut press = |app: &mut App, keys: &str| {
            for c in keys.chars() {
                app.key(if c == '\n' { Key::Enter } else if c == '\u{1b}' { Key::Escape } else { Key::Char(c) }, false, &tx);
                see(app, None);
            }
        };
        // [[ finds the note in the list; Enter writes its name
        press(&mut app, "Go[[");
        assert!(app.linking.is_some() && app.searching && app.focus == Focus::List);
        press(&mut app, "big\n");
        assert!(app.focus == Focus::Editor);
        let o = app.open.as_ref().unwrap();
        assert_eq!(o.ed.lines.last().unwrap(), "[[Big O]]");
        // Esc leaves just the [[
        press(&mut app, "\n[[\u{1b}");
        assert!(app.linking.is_none() && app.open.as_ref().unwrap().ed.lines.last().unwrap() == "[[");
        // Enter on the link opens that note
        press(&mut app, "\u{1b}kh");
        // (saving read the notebook again, without this test's note)
        app.all.push(big);
        press(&mut app, "\n");
        assert_eq!(app.open.as_ref().unwrap().path, other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn table_grid() {
        let (mut app, dir) = rich("grid");
        let (tx, _rx) = channel::<Msg>();
        let mut press = |app: &mut App, keys: &str| {
            for c in keys.chars() {
                app.key(if c == '\n' { Key::Enter } else if c == '\u{1b}' { Key::Escape } else { Key::Char(c) }, false, &tx);
                see(app, None);
            }
        };
        let n = app.open.as_ref().unwrap().ed.lines.len();
        press(&mut app, ":table\n");
        assert_eq!(app.grid, Some((3, 2)));
        press(&mut app, "llj");
        see(&mut app, Some("27-table-grid"));
        press(&mut app, "\n");
        let o = app.open.as_ref().unwrap();
        assert!(app.grid.is_none() && o.ed.lines.len() == n + 5, "a header, its line and 3 rows");
        assert_eq!(table::cells(&o.ed.lines[o.ed.row]).len(), 5);
        // Esc puts it away; a click on a cell puts that table in
        press(&mut app, "\u{1b}:table\n\u{1b}");
        assert!(app.grid.is_none());
        // (in a table, :table tidies it: from the last line)
        press(&mut app, "G:table\n");
        let (hx, hy, ..) = *app.hits.iter().find(|h| h.4 == Hit::Grid(2, 1)).unwrap();
        app.click(hx + 4.0, hy + 4.0);
        assert!(app.grid.is_none() && app.open.as_ref().unwrap().ed.lines.len() == n + 5 + 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pictures_get_a_free_name() {
        let dir = std::env::temp_dir().join(format!("dusk-notes-pic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "cat.png"), "cat.png");
        std::fs::write(dir.join("cat.png"), "").unwrap();
        std::fs::write(dir.join("cat 2.png"), "").unwrap();
        assert_eq!(free_name(&dir, "cat.png"), "cat 3.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_goes_to_the_bin() {
        let dir = std::env::temp_dir().join(format!("dusk-notes-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a b")).unwrap();
        std::env::set_var("XDG_DATA_HOME", dir.join("share"));
        for _ in 0..2 {
            std::fs::write(dir.join("a b/Notes.md"), "x").unwrap();
            trash(&dir.join("a b/Notes.md")).unwrap();
        }
        assert!(!dir.join("a b/Notes.md").exists());
        let bin = dir.join("share/Trash");
        assert!(bin.join("files/Notes.md").exists() && bin.join("files/Notes.2.md").exists());
        let info = std::fs::read_to_string(bin.join("info/Notes.md.trashinfo")).unwrap();
        assert!(info.contains("a%20b/Notes.md"), "{info}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_in_notes() {
        let note = Path::new("/h/Context/C/S/09_Dec_2026/Notes.md");
        assert_eq!(expand("Screenshots/a%20b.png", Some(note)), PathBuf::from("/h/Context/C/S/09_Dec_2026/Screenshots/a b.png"));
        assert_eq!(expand("/x/y.png", Some(note)), PathBuf::from("/x/y.png"));
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("%é"), "%é");
    }
    #[test]
    fn caps_lock_only_counts_while_typing() {
        let (mut app, dir) = rich("caps");
        let (tx, _rx) = std::sync::mpsc::channel();
        assert!(!app.typing(), "Normal: keys are commands");
        app.key(Key::Char('i'), false, &tx);
        assert!(app.typing());
        app.key(Key::Escape, false, &tx);
        app.key(Key::Char(':'), false, &tx);
        assert!(app.typing());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn taking_a_branch_out_needs_x_twice() {
        let (mut app, dir) = rich("xx");
        let (tx, _rx) = std::sync::mpsc::channel();
        app.open_map();
        see(&mut app, None);
        app.key(Key::Char('l'), false, &tx);
        let before = app.open.as_ref().unwrap().ed.lines.clone();
        app.key(Key::Char('x'), false, &tx);
        assert_eq!(app.open.as_ref().unwrap().ed.lines, before, "one x only asks");
        app.key(Key::Char('j'), false, &tx);
        app.key(Key::Char('k'), false, &tx);
        app.key(Key::Char('x'), false, &tx);
        assert_eq!(app.open.as_ref().unwrap().ed.lines, before, "another key in between: asks again");
        app.key(Key::Char('x'), false, &tx);
        assert!(app.open.as_ref().unwrap().ed.lines.len() < before.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

}
