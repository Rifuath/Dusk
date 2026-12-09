//! dusk-notes: Markdown notes with vim keys, kept with your class days.
//!
//! Left: your notes (every context, or just the course you're in), #tags, and the dates that
//! are coming up (from any note, yours or Claude's). Right: the note, in a vim editor, with the
//! Markdown styled as you type and pictures shown under their line.
//!
//!   dusk-notes                 today's note of the running session, else every note
//!   dusk-notes FILE.md         that note
//!   dusk-notes --claude day|course|all [DIR]   ask Claude to write its note (no window)

use cairo::{Context, Format, ImageSurface};
use dusk_core::notebook::{self, Dated, Note};
use dusk_core::x::{self, Font, Key, Keymap, Res, Xc};
use dusk_core::{ctx, Config, Palette, Rgb};
use dusk_notes::claude::{self, Scope};
use dusk_notes::cards::{self, Card, Deck};
use dusk_notes::md;
use dusk_notes::vim::{Ed, Effect, Mode, K};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

const SIDE: f64 = 330.0;
const ROW: f64 = 50.0;
/// A row of the All tab's tree.
const TREE_ROW: f64 = 30.0;
const STATUS: f64 = 30.0;

const I_NOTES: &str = "\u{f082e}";
const I_TAG: &str = "\u{f0423}";
const I_DATE: &str = "\u{f00ed}";
const I_CLAUDE: &str = "\u{f0674}";
const I_NOTE: &str = "\u{f0219}";
const I_SEARCH: &str = "\u{f0349}";
const I_CARDS: &str = "\u{f0474}";
const I_FOLDER: &str = "\u{f024b}";
const I_FOLDER_OPEN: &str = "\u{f0770}";
const I_SESSION: &str = "\u{f0474}";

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
}

/// A line drawn in the editor, for clicks.
struct Drawn {
    row: usize,
    x: f64,
    y: f64,
    h: f64,
    layout: pango::Layout,
}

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
    sel: usize,
    list_top: usize,
    open: Option<Open>,
    job: Option<Job>,
    /// A message for a moment: (text, is it bad news).
    note: Option<(String, bool)>,
    images: HashMap<(PathBuf, u32), Option<ImageSurface>>,
    hits: Vec<(f64, f64, f64, f64, Hit)>,
    drawn: Vec<Drawn>,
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
    /// The note `x` (or `:delete`) was pressed on once: the next press moves it to the bin.
    armed: Option<PathBuf>,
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
    fn new(pal: Palette, font: Font, notes: dusk_core::config::NotesConfig) -> App {
        App {
            pal,
            font,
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
            sel: 0,
            list_top: 0,
            open: None,
            job: None,
            note: None,
            images: HashMap::new(),
            hits: vec![],
            drawn: vec![],
            mouse: (0.0, 0.0),
            quit: false,
            armed: None,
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
        self.open = Some(Open { path: path.to_path_buf(), ed, saved, top: at_line.unwrap_or(0).saturating_sub(3), edited: None });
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
                let busy = self.open.as_ref().is_some_and(|o| o.ed.mode == Mode::Insert && o.path != note);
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
                    if open_is_it || !busy {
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
                        self.delete(&path, &title, ":delete");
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
            "shots" | "pics" => self.insert_shots(),
            "new" => self.new_note(),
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
            _ => self.say(format!("Not a command: {cmd}  (try :sum :course :overview :ask … :shots :stop)"), true),
        }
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
                let line = format!("![{}](<{name}>)", name.trim_end_matches(".png"));
                if o.ed.lines[o.ed.row].trim().is_empty() {
                    o.ed.lines[o.ed.row] = line;
                } else {
                    o.ed.lines.insert(o.ed.row + 1, line);
                    o.ed.row += 1;
                }
                o.ed.col = 0;
                o.edited = Some(Instant::now());
            }
        } else if let Some(t) = std::process::Command::new("xclip").args(["-o", "-selection", "clipboard"]).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()) {
            o.ed.insert_text(&t.replace("\r\n", "\n"));
            o.edited = Some(Instant::now());
        }
    }

    // -------------------------------------------------------------- keys

    fn key(&mut self, key: Key, ctrl: bool, tx: &Sender<Msg>) {
        self.note = None;
        // any other key disarms a delete
        let deleting = matches!(key, Key::Char('x') | Key::Char(':') | Key::Enter) || self.open.as_ref().is_some_and(|o| o.ed.mode == Mode::Command);
        if !deleting {
            self.armed = None;
        }
        if self.rev.is_some() {
            self.rev_key(key);
            return;
        }
        if ctrl && key == Key::Char('b') {
            self.toggle_side();
            return;
        }
        if !self.shows_side() {
            self.focus = Focus::Editor;
        }
        if self.focus == Focus::Editor && self.open.is_some() {
            self.editor_key(key, ctrl, tx);
        } else {
            self.list_key(key, ctrl, tx);
        }
    }

    fn editor_key(&mut self, key: Key, ctrl: bool, tx: &Sender<Msg>) {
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
        // gx / gf: open the link or file under the cursor
        if o.ed.mode == Mode::Normal && o.ed.pending() == "g" && matches!(key, Key::Char('x' | 'f')) {
            o.ed.key(K::Esc);
            let line = &o.ed.lines[o.ed.row];
            let at = line.char_indices().nth(o.ed.col).map_or(line.len(), |(b, _)| b);
            let target = md::link_at(line, at).or_else(|| md::image(line).map(String::from));
            match target {
                Some(t) if t.starts_with("http") => spawn("xdg-open", &[&t]),
                Some(t) => {
                    let p = expand(&t, Some(&o.path));
                    if p.extension().is_some_and(|e| e == "md") {
                        let p = p.clone();
                        self.open_path(&p, None);
                    } else {
                        spawn("xdg-open", &[&p.to_string_lossy()]);
                    }
                }
                None => self.say("No link under the cursor", false),
            }
            return;
        }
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
        let fx = o.ed.key(k);
        if let Some(t) = o.ed.last_copy.take() {
            copy(&t);
        }
        if o.ed.text() != o.saved {
            o.edited.get_or_insert_with(Instant::now);
        }
        let insert = o.ed.mode == Mode::Insert;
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
                self.focus = Focus::List;
            }
            Effect::Copy(t) => copy(&t),
            Effect::Paste => self.paste(),
            Effect::Cmd(c) => self.command(&c, tx),
            _ => {}
        }
    }

    fn list_key(&mut self, key: Key, ctrl: bool, tx: &Sender<Msg>) {
        let n = self.rows().len();
        if self.searching {
            match key {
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
        if self.quit_armed(&k) {
            return;
        }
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
                    self.delete(&path, &title, "x");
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

    /// `x` / `:delete`: the first press asks, the second moves the note to the bin.
    fn delete(&mut self, path: &Path, title: &str, again: &str) {
        if self.armed.as_deref() != Some(path) {
            self.armed = Some(path.to_path_buf());
            self.say(format!("Press {again} again to move “{title}” to the bin"), true);
            return;
        }
        self.armed = None;
        // the open one isn't saved again after it's gone
        if self.open.as_ref().is_some_and(|o| o.path == path) {
            self.open = None;
            self.focus = Focus::List;
        }
        match trash(path) {
            Ok(()) => {
                self.reload();
                self.say(format!("“{title}” is in the bin (Files › Trash to get it back)"), false);
            }
            Err(e) => self.say(format!("Couldn't delete it: {e}"), true),
        }
    }

    /// Nothing destructive here, so `q` just quits; kept as a hook for the footer.
    fn quit_armed(&mut self, _k: &Key) -> bool {
        false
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

    fn choose(&mut self) {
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

    fn click(&mut self, x: f64, y: f64) {
        self.note = None;
        let hit = self.hits.iter().rev().find(|(hx, hy, w, h, _)| x >= *hx && x < hx + w && y >= *hy && y < hy + h).map(|h| h.4);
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
            Some(Hit::ClearTag) => {
                self.tag = None;
                self.sel = 0;
            }
            Some(Hit::Editor) => {
                self.focus = Focus::Editor;
                let at = self.drawn.iter().find(|d| y >= d.y && y < d.y + d.h).map(|d| {
                    let (inside, idx, trailing) = d.layout.xy_to_index(((x - d.x) * pango::SCALE as f64) as i32, ((y - d.y) * pango::SCALE as f64) as i32);
                    let _ = inside;
                    (d.row, idx as usize + trailing as usize)
                });
                if let (Some((row, byte)), Some(o)) = (at, &mut self.open) {
                    if o.ed.mode != Mode::Insert {
                        o.ed.key(K::Esc);
                    }
                    let line = &o.ed.lines[row];
                    o.ed.row = row;
                    o.ed.col = line[..byte.min(line.len())].chars().count().min(line.chars().count().saturating_sub(1));
                }
            }
            None => {}
        }
    }

    fn wheel(&mut self, down: bool) {
        if self.mouse.0 < self.side_w() {
            let n = self.rows().len();
            self.sel = if down { (self.sel + 3).min(n.saturating_sub(1)) } else { self.sel.saturating_sub(3) };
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
fn trash(path: &Path) -> std::io::Result<()> {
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
    Ok(())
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
fn notify_id(title: &str, body: &str, id: Option<u32>) -> Option<u32> {
    let mut c = std::process::Command::new("notify-send");
    c.args(["-a", "Notes", "-i", "accessories-text-editor", "-p"]);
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

/// The styled layout of one line of the note.
fn line_layout(cr: &Context, app: &App, text: &str, fenced: bool, width: f64, sel: Option<(usize, usize)>) -> (pango::Layout, md::Kind) {
    let p = &app.pal;
    let l = pangocairo::functions::create_layout(cr);
    l.set_font_description(Some(&app.font.desc));
    l.set_width((width * pango::SCALE as f64) as i32);
    l.set_wrap(pango::WrapMode::WordChar);
    let shown = if text.is_empty() { " " } else { text };
    l.set_text(shown);
    let list = pango::AttrList::new();
    let (kind, spans) = md::line(text, fenced);
    let all = shown.len();
    match kind {
        md::Kind::Heading(n) => {
            let mut a = pango::AttrFloat::new_scale(match n {
                1 => 1.5,
                2 => 1.3,
                3 => 1.15,
                _ => 1.05,
            });
            a.set_start_index(0);
            a.set_end_index(all as u32);
            list.insert(a);
            weight(&list, pango::Weight::Bold, 0, all);
            fg(&list, if n == 1 { p.accent } else { p.text }, 0, all);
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
        fg(&list, p.overlay0, 0, all);
    }
    for s in spans {
        let (a, b) = (s.start, s.end.min(text.len()));
        if a >= b {
            continue;
        }
        match s.style {
            md::Style::Mark => fg(&list, p.overlay0, a, b),
            md::Style::Bold => {
                weight(&list, pango::Weight::Bold, a, b);
                fg(&list, p.text, a, b);
            }
            md::Style::Italic => {
                italic(&list, a, b);
                fg(&list, p.text, a, b);
            }
            md::Style::Code => {
                fg(&list, p.peach, a, b);
                bg(&list, p.surface0, a, b);
            }
            md::Style::Link => {
                fg(&list, p.blue, a, b);
                underline(&list, a, b);
            }
            md::Style::Tag => {
                fg(&list, p.accent, a, b);
                bg(&list, p.accent.mix(p.base, 0.82), a, b);
            }
            md::Style::Done => {
                fg(&list, p.overlay1, a, b);
                strike(&list, a, b);
            }
            md::Style::Todo => {
                fg(&list, p.accent, a, b);
                weight(&list, pango::Weight::Bold, a, b);
            }
            md::Style::Date => {
                fg(&list, p.yellow, a, b);
                weight(&list, pango::Weight::Bold, a, b);
            }
        }
    }
    if let Some((a, b)) = sel {
        bg(&list, p.surface2, a, b.min(all).max(a));
    }
    l.set_attributes(Some(&list));
    (l, kind)
}

fn render(cr: &Context, app: &mut App, w: f64, h: f64) {
    let p = app.pal.clone();
    app.hits.clear();
    app.drawn.clear();
    fill_bg(cr, p.base, app.alpha, 0.0, 0.0, w, h);
    if app.shows_side() {
        draw_side(cr, app, h);
    }
    draw_editor(cr, app, w, h);
    draw_job(cr, app, w, h);
    // the list's thin edge
    if app.shows_side() {
        x::set(cr, p.surface0);
        cr.rectangle(SIDE, 0.0, 1.0, h);
        let _ = cr.fill();
    }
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

fn draw_side(cr: &Context, app: &mut App, h: f64) {
    let p = app.pal.clone();
    let f = &app.font;
    let small = f.sized(0.88);
    let bold = f.bold();
    let active = app.focus == Focus::List;
    fill_bg(cr, p.mantle, app.alpha, 0.0, 0.0, SIDE, h);

    // header: icon, title, where
    let (cx, cy) = (34.0, 32.0);
    x::set(cr, p.accent.mix(p.mantle, 0.8));
    cr.arc(cx, cy, 18.0, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    f.sized(1.3).draw_centered(cr, I_NOTES, cx, cy, p.accent);
    bold.draw(cr, "Notes", 62.0, 24.0, p.text);
    let n = app.shown_notes().len();
    let sub = format!("{} note{} · {}", n, if n == 1 { "" } else { "s" }, app.scope_label());
    small.draw_clipped(cr, &sub, 62.0, 42.0, SIDE - 80.0, p.overlay1);

    // tabs
    let mut tx = 14.0;
    let ty = 62.0;
    let class = app.followed.as_ref().map(|(_, s)| if s.chars().count() > 12 { format!("{}…", s.chars().take(11).collect::<String>()) } else { s.clone() }).unwrap_or_default();
    let tabs: Vec<(View, String, &str)> = app
        .tabs()
        .into_iter()
        .map(|v| match v {
            View::Class => (v, class.clone(), I_SESSION),
            View::Notes => (v, "All".to_string(), I_FOLDER),
            View::Tags => (v, "Tags".to_string(), I_TAG),
            View::Dates => (v, "Coming up".to_string(), I_DATE),
        })
        .collect();
    // icons when they fit
    let with_icons = tabs.iter().map(|(_, l, i)| small.measure(cr, &format!("{i}  {l}")).0 + 28.0).sum::<f64>() <= SIDE - 22.0;
    for (v, label, icon) in tabs {
        let v = v;
        let text = if with_icons { format!("{icon}  {label}") } else { label.clone() };
        let (tw, _) = small.measure(cr, &text);
        let bw = tw + 22.0;
        let on = app.view == v;
        let hover = app.mouse.0 >= tx && app.mouse.0 < tx + bw && app.mouse.1 >= ty && app.mouse.1 < ty + 26.0;
        if on || hover {
            x::fill_rounded(cr, tx, ty, bw, 26.0, 9.0, if on { p.surface0 } else { p.surface0.mix(p.mantle, 0.5) });
        }
        let font = if on { small.bold() } else { small.sized(1.0) };
        font.draw(cr, &text, tx + 11.0, ty + 13.0, if on { p.text } else { p.overlay1 });
        app.hits.push((tx, ty, bw, 26.0, Hit::Tab(v)));
        tx += bw + 6.0;
    }

    // search and filters
    let mut y = 98.0;
    if app.searching || !app.query.is_empty() || app.tag.is_some() {
        let fw = SIDE - 28.0;
        x::fill_rounded(cr, 14.0, y, fw, 28.0, 14.0, p.base);
        x::set(cr, if app.searching { p.accent } else { p.surface1 });
        cr.set_line_width(1.0);
        x::rounded(cr, 14.5, y + 0.5, fw - 1.0, 27.0, 13.5);
        let _ = cr.stroke();
        f.draw_centered(cr, I_SEARCH, 30.0, y + 14.0, p.overlay1);
        let mut qx = 44.0;
        if let Some(t) = &app.tag {
            let chip = format!("#{t}  ×");
            let (cw, _) = small.measure(cr, &chip);
            x::fill_rounded(cr, qx, y + 4.0, cw + 14.0, 20.0, 10.0, p.accent.mix(p.base, 0.78));
            small.draw(cr, &chip, qx + 7.0, y + 14.0, p.accent);
            app.hits.push((qx, y + 4.0, cw + 14.0, 20.0, Hit::ClearTag));
            qx += cw + 20.0;
        }
        if app.query.is_empty() && !app.searching {
        } else if app.query.is_empty() {
            small.draw(cr, "Search notes…", qx, y + 14.0, p.overlay0);
        } else {
            qx += f.draw_clipped(cr, &app.query, qx, y + 14.0, 14.0 + fw - qx - 12.0, p.text);
        }
        if app.searching {
            x::set(cr, p.accent);
            cr.rectangle(qx + 1.0, y + 7.0, 2.0, 14.0);
            let _ = cr.fill();
        }
        y += 36.0;
    }

    // rows
    let foot = 50.0;
    let list_h = h - y - foot;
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
    let mut hits = vec![];
    if rows_len == 0 {
        let (msg, hint) = match app.view {
            View::Notes | View::Class if !app.query.is_empty() || app.tag.is_some() => ("Nothing matches", "Esc clears the search"),
            View::Class => ("No notes for this class yet", "n writes today's"),
            View::Notes => ("No notes yet", if app.notes.claude { "n writes one · c asks Claude" } else { "n writes one" }),
            View::Tags => ("No #tags yet", "Write #anything in a note"),
            View::Dates => ("Nothing coming up", "Dates in notes show here (2026-12-20)"),
        };
        f.sized(2.0).draw_centered(cr, I_NOTES, SIDE / 2.0, y + 60.0, p.surface2);
        bold.draw_centered(cr, msg, SIDE / 2.0, y + 98.0, p.subtext1);
        small.draw_centered(cr, hint, SIDE / 2.0, y + 120.0, p.overlay1);
    }
    let rows = app.rows();
    for (i, row) in rows.iter().enumerate().skip(app.list_top).take(fits) {
        let ry = y + (i - app.list_top) as f64 * row_h;
        let (rx, rw) = (8.0, SIDE - 16.0);
        let selected = i == app.sel;
        let bh = row_h - if tree { 2.0 } else { 4.0 };
        let hover = app.mouse.0 >= rx && app.mouse.0 < rx + rw && app.mouse.1 >= ry && app.mouse.1 < ry + bh;
        if selected && active {
            x::fill_rounded(cr, rx, ry, rw, bh, if tree { 7.0 } else { 10.0 }, p.surface0);
        } else if selected || hover {
            x::fill_rounded(cr, rx, ry, rw, bh, if tree { 7.0 } else { 10.0 }, p.surface0.mix(p.mantle, 0.5));
        }
        hits.push((rx, ry, rw, bh, Hit::Row(i)));
        let ccy = ry + bh / 2.0;
        // the tree: ▸/▾ and a folder, or a note's icon; the name; the count or the day
        if tree {
            let (ind, glyph, colour, label, right, strong) = match row {
                Row::Folder(fo) => {
                    let colour = if fo.depth == 0 { p.yellow } else { p.blue };
                    let glyph = if fo.open { I_FOLDER_OPEN } else { I_FOLDER };
                    (fo.depth as f64 * 14.0, glyph, colour, fo.label.clone(), fo.count.to_string(), fo.depth == 0)
                }
                Row::Note(n) => {
                    let claude = n.claude || n.path.file_name().is_some_and(|f| f == "Overview.md");
                    let day = n.day.map(|d| d.format("%-d %b").to_string()).or_else(|| chrono::DateTime::from_timestamp(n.modified, 0).map(|t| t.with_timezone(&chrono::Local).format("%-d %b").to_string())).unwrap_or_default();
                    let depth = if n.context.is_empty() { 1.0 } else { 2.0 };
                    (depth * 14.0 + 14.0, if claude { I_CLAUDE } else { I_NOTE }, if claude { p.peach } else { p.blue }, n.title.clone(), day, false)
                }
                _ => continue,
            };
            if let Row::Folder(fo) = row {
                small.draw_centered(cr, if fo.open { "\u{f0140}" } else { "\u{f0142}" }, rx + 12.0 + ind, ccy, p.overlay1);
            }
            let ix = rx + 30.0 + ind;
            f.draw_centered(cr, glyph, ix, ccy, if selected { colour } else { colour.mix(p.overlay2, 0.25) });
            let rw2 = small.measure(cr, &right).0;
            small.draw(cr, &right, rx + rw - rw2 - 10.0, ccy, p.overlay0);
            let open_here = matches!(row, Row::Note(n) if Some(&n.path) == open_path.as_ref());
            let font = if strong || selected || open_here { bold.sized(1.0) } else { f.sized(1.0) };
            font.draw_clipped(cr, &label, ix + 14.0, ccy, rx + rw - rw2 - 20.0 - (ix + 14.0), if selected || open_here { p.text } else { p.subtext1 });
            if open_here {
                x::set(cr, p.accent);
                x::rounded(cr, rx + 1.0, ccy - 7.0, 3.0, 14.0, 1.5);
                let _ = cr.fill();
            }
            continue;
        }
        let (icon, colour, title, line2, right): (&str, Rgb, String, String, String) = match row {
            Row::Folder(_) => unreachable!(),
            Row::Note(n) => {
                let tags = n.tags.iter().take(3).map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ");
                // under a folder (or in the Class tab) where it is goes without saying: the day
                let edited = || chrono::DateTime::from_timestamp(n.modified, 0).map(|t| t.with_timezone(&chrono::Local).format("%a %-d %b %Y").to_string()).unwrap_or_default();
                let at = if !app.listing() {
                    n.place()
                } else {
                    n.day.map(|d| d.format("%a %-d %b %Y").to_string()).unwrap_or_else(edited)
                };
                let l2 = if tags.is_empty() { at } else { format!("{at} · {tags}") };
                let (icon, colour) = if n.claude || n.path.file_name().is_some_and(|f| f == "Overview.md") { (I_CLAUDE, p.peach) } else { (I_NOTE, p.blue) };
                (icon, colour, n.title.clone(), l2, String::new())
            }
            Row::Tag(t, c) => (I_TAG, p.accent, format!("#{t}"), format!("{c} note{}", if *c == 1 { "" } else { "s" }), String::new()),
            Row::Date(d) => {
                let place = app.all.iter().find(|n| n.path == d.note).map(|n| n.place()).unwrap_or_default();
                let soon = (d.date - today).num_days() <= 7;
                (I_DATE, if soon { p.peach } else { p.yellow }, d.text.clone(), format!("{} · {place}", notebook::until(d.date, today)), String::new())
            }
        };
        let open_here = matches!(row, Row::Note(n) if Some(&n.path) == open_path.as_ref());
        x::set(cr, colour.mix(p.mantle, if selected { 0.78 } else { 0.85 }));
        cr.arc(rx + 22.0, ccy, 15.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        f.sized(1.1).draw_centered(cr, icon, rx + 22.0, ccy, if selected { colour } else { colour.mix(p.overlay2, 0.35) });
        let tx = rx + 46.0;
        let mut tw = rw - 54.0;
        if !right.is_empty() {
            let rw2 = small.measure(cr, &right).0;
            small.draw(cr, &right, rx + rw - rw2 - 10.0, ccy - 9.0, if matches!(row, Row::Date(d) if (d.date - today).num_days() <= 7) { p.peach } else { p.overlay1 });
            tw -= rw2 + 10.0;
        }
        let tf = if selected || open_here { bold.sized(1.0) } else { f.sized(1.0) };
        tf.draw_clipped(cr, &title, tx, ccy - 9.0, tw, if selected { p.text } else { p.subtext1 });
        small.draw_clipped(cr, &line2, tx, ccy + 10.0, rw - 54.0, p.overlay1);
        if open_here {
            x::set(cr, p.accent);
            x::rounded(cr, rx + 1.0, ccy - 9.0, 3.0, 18.0, 1.5);
            let _ = cr.fill();
        }

    }
    app.hits.extend(hits);
    // scrollbar
    if rows_len > fits {
        let bh = (list_h * fits as f64 / rows_len as f64).max(24.0);
        let by = y + (list_h - bh) * app.list_top as f64 / (rows_len - fits) as f64;
        x::fill_rounded(cr, SIDE - 6.0, by, 3.0, bh, 1.5, p.surface2);
    }

    // footer: the keys for now
    let (l1, l2) = if app.searching {
        ("type to search", "⏎ done · Esc clear")
    } else if !active {
        ("Tab: the list", "")
    } else {
        match app.view {
            View::Class => ("jk move · hl tabs · ⏎ open · n new · / find", if app.notes.claude { "R revise · x delete · c Claude · Tab writing" } else { "R revise · x delete · Tab writing" }),
            View::Notes => ("jk move · hl tabs · ⏎ open / fold · / find", if app.notes.claude { "n new · R revise · x delete · c Claude" } else { "n new · R revise · x delete · Tab writing" }),
            View::Tags => ("jk move · hl tabs · ⏎ notes with this tag", "Tab back to writing"),
            View::Dates => ("jk move · hl tabs · ⏎ open where it's written", "Tab back to writing"),
        }
    };
    // how many cards wait in what R would revise
    let due = if active && app.listing() && !app.searching { app.due_count() } else { 0 };
    let l2 = if due > 0 { l2.replacen("R revise", &format!("R revise ({due})"), 1) } else { l2.to_string() };
    let l2 = l2.as_str();
    x::set(cr, p.surface0);
    cr.rectangle(0.0, h - foot, SIDE, 1.0);
    let _ = cr.fill();
    small.draw_clipped(cr, l1, 14.0, h - foot + 16.0, SIDE - 24.0, p.overlay0);
    small.draw_clipped(cr, l2, 14.0, h - foot + 34.0, SIDE - 24.0, p.overlay0);
}

fn draw_editor(cr: &Context, app: &mut App, w: f64, h: f64) {
    let p = app.pal.clone();
    let f = app.font.sized(1.0);
    let small = f.sized(0.88);
    let x0 = if app.shows_side() { SIDE + 1.0 } else { 0.0 };
    let ew = w - x0;
    if app.rev.is_some() {
        draw_rev(cr, app, x0, w, h);
        return;
    }
    app.hits.push((x0, 0.0, ew, h - STATUS, Hit::Editor));
    let Some(path) = app.open.as_ref().map(|o| o.path.clone()) else {
        let cx = x0 + ew / 2.0;
        f.sized(2.4).draw_centered(cr, I_NOTES, cx, h / 2.0 - 50.0, p.surface2);
        f.bold().draw_centered(cr, "Pick a note on the left, or press n to write one", cx, h / 2.0, p.subtext1);
        if app.notes.claude {
            small.draw_centered(cr, "c asks Claude to sum up the class it's from · O an overview of everything", cx, h / 2.0 + 24.0, p.overlay1);
        }
        draw_status(cr, app, x0, w, h);
        return;
    };

    // the title strip: where this note is
    let place = app.open_note().map(|n| n.place()).or_else(|| scope_of_path(&path).map(|s| s.label())).unwrap_or_else(|| short_path(path.parent().unwrap_or(&path)));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let is_claude = name == notebook::CLAUDE || name == "Overview.md";
    let top_h = 40.0;
    let mut tx = x0 + 24.0;
    if is_claude {
        f.sized(1.1).draw_centered(cr, I_CLAUDE, tx + 6.0, top_h / 2.0, p.peach);
        tx += 20.0;
    }
    tx += small.bold().draw(cr, &name, tx, top_h / 2.0, p.subtext0);
    small.draw_clipped(cr, &format!("  ·  {place}"), tx, top_h / 2.0, w - tx - 20.0, p.overlay1);
    x::set(cr, p.surface0);
    cr.rectangle(x0, top_h, ew, 1.0);
    let _ = cr.fill();

    // the text
    let pad = 28.0;
    let text_x = x0 + pad;
    let text_w = (ew - pad * 2.0).max(100.0);
    let body_y = top_h + 12.0;
    let body_h = h - STATUS - body_y - 6.0;
    let focused = app.focus == Focus::Editor;

    let (lines, row, col, mode, sel, mut top) = {
        let o = app.open.as_ref().unwrap();
        (o.ed.lines.clone(), o.ed.row, o.ed.col, o.ed.mode, o.ed.selection(), o.top)
    };
    let fences = md::fences(&lines);
    let note_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let img_w = (text_w.min(640.0)) as u32;

    // heights, for scrolling (pictures count)
    let height_of = |app: &mut App, r: usize| -> (pango::Layout, f64, Option<ImageSurface>) {
        let sel_r = sel.and_then(|(a, b)| {
            if r < a.0 || r > b.0 {
                return None;
            }
            let line = &lines[r];
            if mode == Mode::VisualLine {
                return Some((0, line.len().max(1)));
            }
            let s = if r == a.0 { byte_of(line, a.1) } else { 0 };
            let e = if r == b.0 { byte_of(line, b.1 + 1) } else { line.len().max(1) };
            Some((s, e))
        });
        let (l, kind) = line_layout(cr, app, &lines[r], fences[r], text_w, sel_r);
        let mut hh = l.pixel_size().1 as f64 + if matches!(kind, md::Kind::Heading(_)) { 8.0 } else { 3.0 };
        let img = md::image(&lines[r]).and_then(|t| {
            let p = expand(t, Some(&note_dir.join("x")));
            app.images.entry((p.clone(), img_w)).or_insert_with(|| load_image(&p, img_w, 360)).clone()
        });
        if let Some(i) = &img {
            hh += i.height() as f64 + 10.0;
        }
        (l, hh, img)
    };
    // keep the cursor's line on screen
    if row < top {
        top = row;
    }
    // (a screen never holds 200 lines: start near the cursor after a long jump)
    top = top.max(row.saturating_sub(200));
    let heights: Vec<f64> = (top..=row).map(|r| height_of(app, r).1).collect();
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
    cr.rectangle(x0, top_h + 1.0, ew, h - STATUS - top_h - 1.0);
    cr.clip();
    let mut y = body_y;
    let mut r = top;
    let mut shown = 0;
    while r < lines.len() && y < body_y + body_h {
        let (l, hh, img) = height_of(app, r);
        let (kind, _) = md::line(&lines[r], fences[r]);
        // code blocks get a sunken band; a rule a line
        if kind == md::Kind::Code {
            x::set(cr, p.mantle);
            cr.rectangle(text_x - 10.0, y - 1.5, text_w + 20.0, hh);
            let _ = cr.fill();
        }
        if kind == md::Kind::Quote {
            x::set(cr, p.accent.mix(p.base, 0.5));
            cr.rectangle(text_x - 12.0, y, 3.0, l.pixel_size().1 as f64);
            let _ = cr.fill();
        }
        if kind == md::Kind::Rule {
            x::set(cr, p.surface1);
            cr.rectangle(text_x, y + l.pixel_size().1 as f64 / 2.0, text_w, 1.0);
            let _ = cr.fill();
        }
        // the cursor (under the text, so the letter stays readable)
        if r == row && focused {
            let b = byte_of(&lines[r], col);
            let pos = l.index_to_pos(b as i32);
            let s = pango::SCALE as f64;
            let (cx, cy, ch) = (text_x + pos.x() as f64 / s, y + pos.y() as f64 / s, (pos.height() as f64 / s).max(14.0));
            let cw = if pos.width() > 0 { pos.width() as f64 / s } else { f.measure(cr, "m").0 };
            match mode {
                Mode::Insert => {
                    x::set(cr, p.accent);
                    cr.rectangle(cx, cy, 2.0, ch);
                }
                _ => {
                    x::set(cr, p.accent.mix(p.base, 0.45));
                    cr.rectangle(cx, cy, cw, ch);
                }
            }
            let _ = cr.fill();
        } else if r == row {
            x::set(cr, p.surface1);
            let pos = l.index_to_pos(byte_of(&lines[r], col) as i32);
            let s = pango::SCALE as f64;
            cr.rectangle(text_x + pos.x() as f64 / s, y + pos.y() as f64 / s, 2.0, pos.height() as f64 / s);
            let _ = cr.fill();
        }
        cr.move_to(text_x, y);
        pangocairo::functions::show_layout(cr, &l);
        let lh = l.pixel_size().1 as f64;
        app.drawn.push(Drawn { row: r, x: text_x, y, h: hh, layout: l });
        if let Some(i) = img {
            let iy = y + lh + 5.0;
            cr.save().ok();
            x::rounded(cr, text_x, iy, i.width() as f64, i.height() as f64, 8.0);
            cr.clip();
            let _ = cr.set_source_surface(&i, text_x, iy);
            let _ = cr.paint();
            cr.restore().ok();
        } else if md::image(&lines[r]).is_some() {
            small.draw(cr, "picture not found", text_x, y + lh + 6.0, p.overlay0);
        }
        y += hh;
        r += 1;
        shown += 1;
    }
    cr.restore().ok();
    if let Some(o) = &mut app.open {
        o.ed.page = shown.max(4);
    }
    // scrollbar
    if top > 0 || r < lines.len() {
        let n = lines.len() as f64;
        let bh = (body_h * shown as f64 / n).max(24.0);
        let by = body_y + (body_h - bh) * top as f64 / (n - shown as f64).max(1.0);
        x::fill_rounded(cr, w - 10.0, by, 3.0, bh, 1.5, p.surface2);
    }
    draw_status(cr, app, x0, w, h);
}

/// While Claude works: a card above the status line with what it has done and what it's on.
fn draw_job(cr: &Context, app: &App, w: f64, h: f64) {
    let Some(j) = app.job.as_ref().map(|j| &j.prog).or(app.outside.as_ref().filter(|o| o.working())) else { return };
    let p = &app.pal;
    let f = &app.font;
    let small = f.sized(0.9);
    let shown = 6;
    let n = j.steps.len();
    let first = n.saturating_sub(shown);
    let rows = n - first;
    let cw = 400.0;
    let ch = 62.0 + rows as f64 * 22.0 + 34.0;
    let (cx, cy) = (w - cw - 16.0, h - STATUS - ch - 14.0);
    // a soft shadow, then the card
    x::fill_rounded(cr, cx - 1.0, cy + 2.0, cw + 2.0, ch + 2.0, 13.0, p.crust);
    x::fill_rounded(cr, cx, cy, cw, ch, 12.0, p.mantle);
    x::set(cr, p.peach.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, cx + 0.75, cy + 0.75, cw - 1.5, ch - 1.5, 11.25);
    let _ = cr.stroke();
    // header: icon, what, the clock
    x::set(cr, p.peach.mix(p.mantle, 0.8));
    cr.arc(cx + 30.0, cy + 30.0, 16.0, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    f.sized(1.15).draw_centered(cr, I_CLAUDE, cx + 30.0, cy + 30.0, p.peach);
    let what = if j.ask.is_empty() { format!("Notes on {}", j.label) } else { format!("Answering “{}”", j.ask) };
    f.bold().draw_clipped(cr, &what, cx + 56.0, cy + 22.0, cw - 130.0, p.text);
    let reads = j.files;
    let sub = format!("{reads} file{} read so far", if reads == 1 { "" } else { "s" });
    small.draw(cr, &sub, cx + 56.0, cy + 40.0, p.overlay1);
    let s = j.seconds();
    let clock = j.clock();
    let tw = small.measure(cr, &clock).0;
    small.bold().draw(cr, &clock, cx + cw - tw - 16.0, cy + 22.0, p.peach);
    // the steps: done ones ticked, the last one going
    let mut y = cy + 62.0;
    for (i, text) in j.steps.iter().enumerate().skip(first) {
        let now = i + 1 == n;
        let ry = y + 11.0;
        if now {
            // a dot that breathes with the seconds
            let r = if s % 2 == 0 { 4.0 } else { 3.0 };
            x::set(cr, p.peach);
            cr.arc(cx + 30.0, ry, r, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        } else {
            small.draw_centered(cr, "\u{f012c}", cx + 30.0, ry, p.green.mix(p.mantle, 0.3));
        }
        let font = if now { small.bold() } else { small.sized(1.0) };
        font.draw_clipped(cr, text, cx + 44.0, ry, cw - 60.0, if now { p.text } else { p.overlay1 });
        y += 22.0;
    }
    let foot = if app.job.is_some() { ":stop stops it · you can keep writing" } else { "started from the session menu · you can keep writing" };
    small.draw(cr, foot, cx + 18.0, cy + ch - 18.0, p.overlay0);
}

/// Revising: a card in the middle, the question, then (Space) the answer, and h / l.
fn draw_rev(cr: &Context, app: &mut App, x0: f64, w: f64, h: f64) {
    let p = app.pal.clone();
    let f = app.font.sized(1.0);
    let small = f.sized(0.88);
    let bold = f.bold();
    let Some(r) = &app.rev else { return };
    let ew = w - x0;
    let cx = x0 + ew / 2.0;
    let mut hits = vec![];
    // header: what's revised, how far
    let done_n = r.knew + r.again.min(r.total.saturating_sub(r.knew));
    let left = r.queue.len();
    bold.draw(cr, &format!("{I_CARDS}  Revise · {}", r.title), x0 + 24.0, 22.0, p.text);
    let count = if left == 0 { "done".to_string() } else { format!("{left} to go") };
    let tw = small.measure(cr, &count).0;
    small.draw(cr, &count, w - tw - 24.0, 22.0, p.overlay1);
    // progress
    let (px, pw) = (x0 + 24.0, ew - 48.0);
    x::fill_rounded(cr, px, 42.0, pw, 4.0, 2.0, p.surface0);
    let frac = if r.total == 0 { 1.0 } else { (r.total - left.min(r.total)) as f64 / r.total as f64 };
    let _ = done_n;
    x::fill_rounded(cr, px, 42.0, (pw * frac).max(4.0), 4.0, 2.0, p.accent);

    let cw = (ew - 80.0).min(680.0);
    let body_h = h - STATUS;
    let measure = |font: &Font, text: &str, mw: f64| -> f64 {
        let s = ImageSurface::create(Format::ARgb32, 1, 1).ok();
        s.and_then(|s| Context::new(&s).ok()).map(|c| font.draw_wrapped(&c, text, (0.0, 0.0), (mw, 2000.0), p.text)).unwrap_or(20.0)
    };
    let Some(card) = r.queue.front() else {
        // the end of the round
        let cy = body_h / 2.0;
        x::set(cr, p.green.mix(p.base, 0.8));
        cr.arc(cx, cy - 70.0, 32.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        f.sized(1.8).draw_centered(cr, "\u{f012c}", cx, cy - 70.0, p.green);
        f.sized(1.3).bold().draw_centered(cr, "Done for now", cx, cy - 16.0, p.text);
        let sum = format!("{} knew · {} again", r.knew, r.again);
        f.draw_centered(cr, &sum, cx, cy + 14.0, p.subtext1);
        let today = chrono::Local::now().date_naive();
        let next = app.deck.next_due(&r.all, today);
        let comes = next.map(|d| {
            let n = r.all.iter().filter(|c| app.deck.seen.get(&c.id()).is_some_and(|s| s.due == d)).count();
            format!("Next: {} card{} {}", n, if n == 1 { "" } else { "s" }, notebook::until(d, today))
        });
        if let Some(t) = comes {
            small.draw_centered(cr, &t, cx, cy + 40.0, p.overlay1);
        }
        small.draw_centered(cr, "Enter or Esc: back to your notes", cx, cy + 74.0, p.overlay0);
        draw_status(cr, app, x0, w, h);
        return;
    };
    // the card
    let inner = cw - 64.0;
    let qf = f.sized(1.25).bold();
    let qh = measure(&qf, &card.question, inner);
    let ah = if r.shown { measure(&f.sized(1.05), &card.answer, inner) + 44.0 } else { 0.0 };
    let ch = (96.0 + qh + ah).max(200.0);
    let (cx0, cy0) = (cx - cw / 2.0, ((body_h - ch) / 2.0 - 30.0).max(64.0));
    x::fill_rounded(cr, cx0 - 1.0, cy0 + 3.0, cw + 2.0, ch, 18.0, p.crust);
    x::fill_rounded(cr, cx0, cy0, cw, ch, 16.0, p.mantle);
    x::set(cr, if r.shown { p.green.mix(p.mantle, 0.55) } else { p.surface1 });
    cr.set_line_width(1.5);
    x::rounded(cr, cx0 + 0.75, cy0 + 0.75, cw - 1.5, ch - 1.5, 15.25);
    let _ = cr.stroke();
    // where it's from (click: open it)
    let from = app
        .all
        .iter()
        .find(|n| n.path == card.note)
        .map(|n| match (n.context.is_empty(), n.claude) {
            (true, _) => n.title.clone(),
            (false, true) => format!("{} · Claude's notes", n.place()),
            (false, false) => format!("{} · {}", n.place(), n.title),
        })
        .unwrap_or_default();
    let new = app.deck.is_new(card);
    let lab = if new { "New card" } else { "Question" };
    small.bold().draw(cr, lab, cx0 + 32.0, cy0 + 30.0, if new { p.peach } else { p.accent });
    let lw = small.bold().measure(cr, lab).0;
    small.draw_clipped(cr, &format!("·  {from}"), cx0 + 40.0 + lw, cy0 + 30.0, inner - lw - 10.0, p.overlay1);
    hits.push((cx0 + 32.0, cy0 + 18.0, inner, 24.0, Hit::RevNote));
    qf.draw_wrapped(cr, &card.question, (cx0 + 32.0, cy0 + 56.0), (inner, qh + 4.0), p.text);
    if r.shown {
        let ly = cy0 + 56.0 + qh + 18.0;
        x::set(cr, p.surface0);
        cr.rectangle(cx0 + 32.0, ly, inner, 1.0);
        let _ = cr.fill();
        f.sized(1.05).draw_wrapped(cr, &card.answer, (cx0 + 32.0, ly + 18.0), (inner, ah), p.subtext1);
    } else {
        hits.push((cx0, cy0, cw, ch, Hit::RevShow));
    }
    // under the card: turn it over, or how it went
    let by = cy0 + ch + 34.0;
    if !r.shown {
        let t = "Space shows the answer";
        let bw = small.measure(cr, t).0 + 36.0;
        x::fill_rounded(cr, cx - bw / 2.0, by - 17.0, bw, 34.0, 17.0, p.surface0);
        small.bold().draw_centered(cr, t, cx, by, p.text);
        hits.push((cx - bw / 2.0, by - 17.0, bw, 34.0, Hit::RevShow));
    } else {
        let bw = 170.0;
        for (i, (text, key, c, hit)) in [("Again", "h", p.red, Hit::RevAgain), ("Knew it", "l", p.green, Hit::RevKnew)].into_iter().enumerate() {
            let bx = if i == 0 { cx - bw - 8.0 } else { cx + 8.0 };
            let hover = app.mouse.0 >= bx && app.mouse.0 < bx + bw && app.mouse.1 >= by - 20.0 && app.mouse.1 < by + 20.0;
            x::fill_rounded(cr, bx, by - 20.0, bw, 40.0, 20.0, c.mix(p.base, if hover { 0.6 } else { 0.78 }));
            let label = format!("{key}   {text}");
            small.bold().draw_centered(cr, &label, bx + bw / 2.0, by, c);
            hits.push((bx, by - 20.0, bw, 40.0, hit));
        }
        let when = if new { "Knew it: tomorrow · Again: once more now, and tomorrow" } else { "Knew it: later than last time · Again: once more now, and tomorrow" };
        small.draw_centered(cr, when, cx, by + 40.0, p.overlay0);
    }
    app.hits.extend(hits);
    draw_status(cr, app, x0, w, h);
}

fn draw_status(cr: &Context, app: &App, x0: f64, w: f64, h: f64) {
    let p = &app.pal;
    let f = &app.font;
    let small = f.sized(0.9);
    let y = h - STATUS;
    fill_bg(cr, p.mantle, app.alpha, x0, y, w - x0, STATUS);
    let cy = y + STATUS / 2.0;
    let mut x = x0 + 12.0;
    if app.rev.is_some() {
        let bf = small.bold();
        let (lw, _) = bf.measure(cr, "REVISE");
        x::fill_rounded(cr, x, cy - 11.0, lw + 16.0, 22.0, 11.0, p.peach);
        bf.draw(cr, "REVISE", x + 8.0, cy, p.crust);
        small.draw(cr, "Space answer · l knew it · h again · e open the note · Esc stop", x + lw + 28.0, cy, p.overlay0);
        return;
    }
    if let Some(o) = &app.open {
        // : and / typing take the whole line
        if matches!(o.ed.mode, Mode::Command | Mode::Search) {
            let lead = if o.ed.mode == Mode::Command { ":" } else { "/" };
            let t = format!("{lead}{}", o.ed.cmdline);
            let tw = f.draw(cr, &t, x, cy, p.text);
            x::set(cr, p.accent);
            cr.rectangle(x + tw + 1.0, cy - 7.0, 2.0, 14.0);
            let _ = cr.fill();
            if o.ed.mode == Mode::Command && o.ed.cmdline.is_empty() {
                let cmds = if app.notes.claude { "   sum · course · overview · ask <question> · shots · delete · stop · w · q" } else { "   shots · new · folder · delete · w · q" };
                small.draw(cr, cmds, x + tw + 8.0, cy, p.overlay0);
            }
            return;
        }
        let (label, colour) = match o.ed.mode {
            Mode::Insert => ("INSERT", p.green),
            Mode::Visual => ("VISUAL", p.mauve),
            Mode::VisualLine => ("V-LINE", p.mauve),
            _ => ("NORMAL", p.accent),
        };
        let bf = small.bold();
        let (lw, _) = bf.measure(cr, label);
        let active = app.focus == Focus::Editor;
        x::fill_rounded(cr, x, cy - 10.0, lw + 16.0, 20.0, 10.0, if active { colour } else { p.surface1 });
        bf.draw(cr, label, x + 8.0, cy, if active { p.crust } else { p.overlay1 });
        x += lw + 28.0;
        let dirty = o.ed.text() != o.saved && !(o.saved.is_empty() && o.ed.text().trim().is_empty());
        let (st, sc) = if dirty { ("● not saved yet", p.peach) } else { ("saved", p.overlay0) };
        x += small.draw(cr, st, x, cy, sc) + 14.0;
        let pend = o.ed.pending();
        if !pend.is_empty() {
            x += small.draw(cr, &pend, x, cy, p.yellow) + 14.0;
        }
        let pos = format!("{}:{}", o.ed.row + 1, o.ed.col + 1);
        let pw = small.measure(cr, &pos).0;
        small.draw(cr, &pos, w - pw - 14.0, cy, p.overlay1);
    }
    // Claude at work, or a message
    let right_end = w - 80.0;
    if let Some(j) = app.job.as_ref().map(|j| &j.prog).or(app.outside.as_ref().filter(|o| o.working())) {
        let t = format!("{I_CLAUDE}  {}… · {}", j.now(), j.clock());
        small.draw_clipped(cr, &t, x, cy, right_end - x, p.peach);
    } else if let Some((m, bad)) = &app.note {
        small.draw_clipped(cr, m, x, cy, right_end - x, if *bad { p.red } else { p.green });
    } else if app.open.is_some() && app.focus == Focus::Editor {
        let hint = match (app.notes.claude, app.shows_side()) {
            (true, true) => "Tab list · :sum Claude · :ask … · Ctrl+V picture · gx link",
            (true, false) => "Tab shows the list · :sum Claude · :ask … · Ctrl+V picture · gx link",
            (false, true) => "Tab list · Ctrl+V picture · :shots · gx link",
            (false, false) => "Tab shows the list · Ctrl+V picture · :shots · gx link",
        };
        small.draw_clipped(cr, hint, x, cy, right_end - x, p.overlay0);
    }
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
    let id = notify_id(&title, "Starting…", None);
    let mut prog = notebook::Progress::new(&scope.label(), &scope.note(), None);
    let r = claude::start(&scope, None, &Config::load().notes).and_then(|child| {
        prog.pid = child.id();
        prog.save();
        claude::follow(child, |s| {
            prog.step(&s);
            let body = format!("{s}…\n{} file{} read · {}", prog.files, if prog.files == 1 { "" } else { "s" }, prog.clock());
            notify_id(&title, &body, id);
        })
    });
    prog.finish(r.as_ref().err().cloned());
    match r {
        Ok(_) => {
            notify_id(&format!("Claude wrote its notes on {}", scope.label()), &format!("{} · open Notes (Super+Y) to read it", short_path(&scope.note())), id);
            0
        }
        Err(e) => {
            notify_id("Claude couldn't finish", &e, id);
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
    // running already: show it or hide it (Super+Y), like the dropdown terminal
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

    let mut app = App::new(pal, Font::new(&cfg.font), cfg.notes.clone());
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
            if ctx::active().is_some() {
                app.today_note();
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
            match msg {
                Msg::X(Event::Expose(e)) => redraw |= e.count == 0,
                Msg::X(Event::ConfigureNotify(e)) => {
                    if (e.width, e.height) != (w, h) {
                        w = e.width;
                        h = e.height;
                        redraw = true;
                    }
                }
                // shown again from Super+Y or the session menu: the settings again, and a note to open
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
                    app.mouse = (e.event_x as f64, e.event_y as f64);
                    redraw = true;
                }
                Msg::X(Event::ButtonPress(e)) => {
                    app.mouse = (e.event_x as f64, e.event_y as f64);
                    match e.detail {
                        1 => app.click(app.mouse.0, app.mouse.1),
                        4 => app.wheel(false),
                        5 => app.wheel(true),
                        _ => {}
                    }
                    redraw = true;
                }
                Msg::X(Event::KeyPress(e)) => {
                    let (key, ctrl) = keymap.lookup(e.detail, e.state);
                    if key != Key::Other {
                        app.key(key, ctrl, &tx);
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
        let mut app = App::new(pal, Font::new("JetBrainsMono Nerd Font 10"), Default::default());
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
}
