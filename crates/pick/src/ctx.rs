//! Contexts and sessions (`dusk-pick ctx`; the bar's context module, mod+x).
//!
//! The menu, on one screen: the running session's card (Folder, Switch, End) with today's notes
//! and Claude; Normal (no session: your usual folders) and your contexts (College, Work) → their
//! sessions (Mathematics) → start one; and the next classes of the week. Contexts and sessions
//! are made, edited and removed here too. The work (folders, downloads, the PDF) is in
//! dusk_core::ctx.
//!
//!   dusk-pick ctx                                  the menu
//!   dusk-pick ctx --mode start --cmd "College/Mathematics"
//!   dusk-pick ctx --mode end
//!   dusk-pick ctx --mode login                     ends a session left running (i3 runs it)
//!
//! Keys: j k move · ⏎ / l open or start · h back · n new · e edit · x remove · w this week ·
//! 1–9 jump · Esc / q back or close. While a session runs: ⏎ / e on its card end it, o today's
//! folder, s switch, n today's notes (on its rows), c ask Claude. In a form: j k move · ⏎ / i type (⏎ on Schedule opens the
//! picker: h l days and times, space a day, w a e weekdays / all / weekend, n x add / remove) · h l change ·
//! Ctrl+S save · ? every key · Esc cancel; while typing ⏎ done, Ctrl+V paste, Ctrl+U clear.

use crate::Args;
use dusk_core::ctx::{self as c, Active, CtxSettings, SessSettings, Upcoming};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, FieldState, Kit, Moment, RowState, BTN, EDGE, FOOT, HERO, INSET, ROW, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::path::Path;

const W: f64 = 460.0;
/// A form's fields: their height, where they start, and where their values do.
const FROW: f64 = 44.0;
const FORM_Y: f64 = 78.0;
const VX: f64 = 180.0;
const VW: f64 = W - EDGE - VX;
/// The three answers of a choice: the context's, on, off.
const TRI: [f64; 3] = [132.0, 64.0, 64.0];

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("h", "back"), ("1-9", "that one")]),
    ("Contexts", &[("⏎", "open or start"), ("n", "a new one"), ("e", "edit it"), ("x", "remove it"), ("w", "this week")]),
    ("This session", &[("e", "end it"), ("o", "today's folder"), ("s", "switch"), ("n", "today's notes"), ("c", "ask Claude")]),
    ("Anywhere", ui::ANYWHERE),
];
const FORM_KEYS: &[ui::Keys] = &[
    ("Fields", &[("j/k", "down, up"), ("g/G", "first, buttons"), ("h/l", "change it"), ("⏎", "type or change"), ("i", "type"), ("c", "clear and type"), ("C-s", "save")]),
    ("Typing", &[("⏎", "done"), ("Tab", "next field"), ("C-v", "paste"), ("C-u", "clear"), ("C-w", "a word back")]),
    ("Anywhere", &[("?", "this list"), ("Esc", "cancel")]),
];
const SCHED_KEYS: &[ui::Keys] = &[
    ("Days", &[("h/l", "left, right"), ("Space", "on or off"), ("1-7", "that day"), ("w", "weekdays"), ("e", "weekend"), ("a", "every day")]),
    ("Times", &[("h/l", "15 minutes"), ("H/L", "an hour"), ("0-9", "type it: 930"), ("n", "another time"), ("x", "remove it")]),
    ("Anywhere", &[("j/k", "down, up"), ("C-s", "save"), ("?", "this list"), ("Esc", "done")]),
];

/// The most of the list shown before it scrolls, a caption's height, and how far a page goes.
const LIST: f64 = 520.0;
const CAP: f64 = 30.0;
const PAGE: usize = 4;

const G_CTX: &str = "\u{f024b}";
const G_ADD: &str = "\u{f0415}";
const G_WEEK: &str = "\u{f00ed}";
const G_BACK: &str = "\u{f0141}";
const G_GEAR: &str = "\u{f0493}";
const G_ARCHIVE: &str = "\u{f003c}";
const G_TRASH: &str = "\u{f0a7a}";
const G_PLAY: &str = "\u{f040a}";
const G_CAMERA: &str = "\u{f0100}";
const G_NORMAL: &str = "\u{f02dc}";
const G_NOTES: &str = "\u{f082e}";
const G_CLAUDE: &str = "\u{f0674}";

// ------------------------------------------------------------------ headless

/// `--mode start|end|login`: no menu.
pub fn headless(args: &Args) -> Res<()> {
    match args.mode.as_deref() {
        Some("start") => {
            let what = args.cmd.clone().unwrap_or_default();
            let Some((ctx, sess)) = what.split_once('/') else { return Err("--cmd needs “Context/Session”".into()) };
            start_and_tell(ctx, sess);
        }
        Some("end") => end_and_tell(),
        Some("login") => {
            if let Some(s) = c::recover() {
                let mut s = s;
                s.problems.insert(0, "It was still running when you logged in".into());
                c::notify_summary(&s);
            }
        }
        m => return Err(format!("unknown --mode {m:?} (start, end, login)").into()),
    }
    Ok(())
}

fn notify(title: &str, body: &str) {
    let _ = std::process::Command::new("notify-send").args(["-a", "Context", "-i", "folder", title, body]).status();
}

fn failed(title: &str, body: &str) {
    let _ = std::process::Command::new("notify-send").args(["-a", "Context", "-i", "folder", "-h", dusk_core::volume::ERROR_HINT, title, body]).status();
}

fn start_and_tell(ctx: &str, sess: &str) {
    match c::start(ctx, sess) {
        Ok(notes) => {
            let a = c::active();
            let mut body = match &a {
                Some(a) if a.downloads && a.screenshots => format!("New downloads and screenshots go to {}", tilde(&a.day)),
                Some(a) if a.screenshots => format!("Screenshots go to {}", tilde(&a.day)),
                Some(a) if a.downloads => format!("New downloads go to {}", tilde(&a.day)),
                Some(a) => tilde(&a.day),
                None => String::new(),
            };
            for n in notes {
                body.push_str(&format!("\n{n}"));
            }
            notify(&format!("{sess} started"), &body);
        }
        Err(e) => failed(&format!("Couldn't start {sess}"), &e),
    }
}

fn end_and_tell() {
    match c::end() {
        Ok(Some(s)) => c::notify_summary(&s),
        Ok(None) => notify("Already in Normal", "No session was running"),
        Err(e) => failed("Couldn't end the session", &e),
    }
}

fn tilde(p: &Path) -> String {
    let home = dusk_core::config::home();
    match p.strip_prefix(&home) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

// ------------------------------------------------------------------ the menu

#[derive(Clone, Debug, PartialEq)]
enum Act {
    /// No session: your usual folders (ends the running one).
    Normal,
    OpenCtx(String),
    NewCtx,
    EditCtx(String),
    Week,
    Back,
    Start(String, String),
    NewSession(String),
    End,
    OpenFolder,
    Switch,
    Running,
    Archive,
    Forever,
    /// dusk-notes (today's note while a session runs).
    Notes,
    /// Claude sums up today's class.
    Claude,
    /// Open this note in Notes (Claude's, once it's written).
    OpenNote(std::path::PathBuf),
}

struct Row {
    icon: String,
    color: Rgb,
    title: String,
    sub: String,
    sub_color: Option<Rgb>,
    act: Act,
    /// What `e` / `x` work on: (context, session).
    item: Option<(String, Option<String>)>,
    /// A small tag on the right ("running", "now").
    tag: Option<(String, Rgb)>,
    shape: Shape,
    /// The name of the group that starts here.
    cap: Option<&'static str>,
}

enum Shape {
    Plain,
    /// The running session's card: how far through (None: no end) and the big line.
    Hero { frac: Option<f64>, big: String },
    /// A class on the timeline, with its time.
    Moment(String),
}

#[derive(Clone)]
enum View {
    Home,
    Ctx(String),
    Week,
    Form(Form),
    /// The schedule picker of a session form.
    Sched(Box<Sched>),
    Remove { ctx: String, session: Option<String>, files: usize, back: Box<View> },
}

/// The schedule picker: one card per class time (its days and hours). It edits a copy and
/// hands it back to the form, which saves it.
#[derive(Clone)]
struct Sched {
    form: Form,
    times: Vec<c::Times>,
    /// What's lit: card i's days (3i), start (3i+1), end (3i+2); then Add, then Done.
    focus: usize,
    /// The lit day in a card's row of days (0 = Monday).
    day: usize,
    /// Digits typed into a time ("930" → 9:30).
    typed: String,
}

impl Sched {
    fn add_at(&self) -> usize {
        self.times.len() * 3
    }
    fn done_at(&self) -> usize {
        self.add_at() + 1
    }
    /// (card, part): part 0 days, 1 start, 2 end.
    fn part(&self) -> Option<(usize, usize)> {
        (self.focus < self.add_at()).then(|| (self.focus / 3, self.focus % 3))
    }
}

#[derive(Clone)]
enum FKind {
    Text { value: String, placeholder: String },
    Toggle(bool),
    /// On / off / the context's (None).
    Tri { value: Option<bool>, inherited: bool },
    Icon(usize),
    /// Class times (the picker opens on Enter).
    Schedule(Vec<c::Times>),
}

#[derive(Clone)]
struct Field {
    label: &'static str,
    hint: &'static str,
    kind: FKind,
}

#[derive(Clone)]
struct Form {
    /// None: a context; Some(context): a session in it.
    ctx: Option<String>,
    /// The name it had (None: a new one).
    old: Option<String>,
    fields: Vec<Field>,
    back: Box<View>,
}

struct St {
    view: View,
    sel: usize,
    /// How far the list is scrolled, in pixels.
    scroll: f64,
    hover: Option<usize>,
    /// The card's button under the pointer.
    hot: Option<usize>,
    editing: bool,
    armed: bool,
    note: Option<(String, Rgb)>,
    /// Clickable chips this frame (Cancel / Save, the picker's days and times).
    chips: Vec<(f64, f64, f64, f64, Chip)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Chip {
    Cancel,
    Save,
    /// The picker: a day of a card, a time of a card (1 start, 2 end), Add, Done, remove a card.
    Day(usize, usize),
    Time(usize, usize),
    AddTime,
    Done,
    Drop(usize),
    /// A button of the running session's card: Folder, Switch, End.
    Hero(usize),
}

const COLOURS: usize = 5;
fn colour(p: &Palette, i: usize) -> Rgb {
    [p.sky, p.lavender, p.peach, p.yellow, p.pink][i % COLOURS]
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn rows(st: &St, p: &Palette) -> Vec<Row> {
    let now = c::now();
    let today = now.date();
    let active = c::active();
    let mut v = vec![];
    let row = |icon: &str, color: Rgb, title: String, sub: String, act: Act| Row { icon: icon.into(), color, title, sub, sub_color: None, act, item: None, tag: None, shape: Shape::Plain, cap: None };
    // a class on the timeline
    let class = |u: &Upcoming, color: Rgb| {
        use chrono::Timelike;
        let (day, t) = (u.start.date(), |d: &chrono::NaiveDateTime| c::fmt_time((d.hour() * 60 + d.minute()) as u16));
        let time = match () {
            _ if now >= u.start => "now".into(),
            _ if day == today => t(&u.start),
            _ => format!("{} {}", day.format("%a"), t(&u.start)),
        };
        let sub = if now >= u.start { format!("{} · until {}", u.ctx, t(&u.end)) } else { format!("{} · {}–{}", u.ctx, t(&u.start), t(&u.end)) };
        let mut r = row(&u.icon, color, u.session.clone(), sub, Act::Start(u.ctx.clone(), u.session.clone()));
        r.shape = Shape::Moment(time);
        if active.as_ref().is_some_and(|a| a.context == u.ctx && a.session == u.session) {
            // its later days don't start it again either, but only today's is running
            r.tag = c::is_due(u, now).then(|| ("running".into(), p.accent));
            r.act = Act::Running;
        } else if c::is_due(u, now) {
            r.tag = Some(("now".into(), p.peach));
        }
        r
    };
    match &st.view {
        View::Home => {
            let week = c::upcoming(now, 7);
            let ctxs = c::contexts();
            // the running session: its card, and what belongs to today's class
            if let Some(a) = &active {
                let due = week.iter().find(|u| u.ctx == a.context && u.session == a.session && c::is_due(u, now));
                let (frac, big) = match due {
                    Some(u) => {
                        let total = (u.end - u.start).num_seconds().max(1);
                        let gone = (now - u.start).num_seconds().clamp(0, total);
                        (Some(gone as f64 / total as f64), format!("{} left", mins(((u.end - now).num_seconds() + 59) / 60)))
                    }
                    None => (None, mins(a.minutes())),
                };
                let since = chrono::DateTime::from_timestamp(a.started, 0).map(|t| t.with_timezone(&chrono::Local).format("%-H:%M").to_string()).unwrap_or_default();
                let mut r = row(&a.icon, p.accent, a.session.clone(), format!("{} · since {since}", a.context), Act::End);
                r.shape = Shape::Hero { frac, big };
                v.push(r);
                v.push(row(G_NOTES, p.lavender, "Today's notes".into(), "Write about this class (Markdown, vim keys)".into(), Act::Notes));
                // Claude: working (its step, live), just done, or ready to ask
                match dusk_core::notebook::progress() {
                    Some(pr) if pr.working() => {
                        let mut r = row(G_CLAUDE, p.peach, "Claude is writing its notes".to_string(), format!("{}… · {} file{} read", pr.now(), pr.files, if pr.files == 1 { "" } else { "s" }), Act::Notes);
                        r.sub_color = Some(p.peach);
                        r.tag = Some((pr.clock(), p.peach));
                        v.push(r);
                    }
                    Some(pr) if pr.error.is_empty() => {
                        let mut r = row(G_CLAUDE, p.green, "Claude's notes are ready".into(), format!("{} · took {} · ⏎ opens them", pr.label, pr.clock()), Act::OpenNote(pr.note.clone()));
                        r.tag = Some(("done".into(), p.green));
                        v.push(r);
                    }
                    Some(pr) if Config::load().notes.claude_ready() => {
                        let mut r = row(G_CLAUDE, p.red, "Ask Claude to sum it up".into(), format!("Last time: {} · ⏎ tries again", pr.error), Act::Claude);
                        r.sub_color = Some(p.red);
                        v.push(r);
                    }
                    _ if Config::load().notes.claude_ready() => {
                        v.push(row(G_CLAUDE, p.peach, "Ask Claude to sum it up".into(), "Reads today's files and notes, writes Claude.md".into(), Act::Claude));
                    }
                    _ => {}
                }
            }
            // Normal: no session, your usual folders
            let mut r = match &active {
                Some(a) => row(G_NORMAL, p.green, "Normal".into(), format!("Ends {} · your usual folders", a.session), Act::Normal),
                None => row(G_NORMAL, p.green, "Normal".into(), "No session · your usual folders".into(), Act::Normal),
            };
            if active.is_none() {
                r.tag = Some(("now".into(), p.green));
            }
            r.cap = Some("Contexts");
            v.push(r);
            for (i, cx) in ctxs.iter().enumerate() {
                let ss = c::sessions(cx);
                let next = week.iter().find(|u| u.ctx == cx.name);
                let mut sub = if ss.is_empty() { "No sessions yet".to_string() } else { plural(ss.len(), "session", "sessions") };
                let mut sub_color = None;
                if let Some(u) = next {
                    let on = c::is_due(u, now);
                    sub.push_str(&format!(" · {} {}", u.session, when_slot(u, now)));
                    if on {
                        sub_color = Some(p.peach);
                    }
                }
                let mut r = row(&cx.s.icon, colour(p, i), cx.name.clone(), sub, Act::OpenCtx(cx.name.clone()));
                r.sub_color = sub_color;
                r.item = Some((cx.name.clone(), None));
                v.push(r);
            }
            v.push(row(G_ADD, p.overlay2, "New context".into(), "College, Work, a hobby…".into(), Act::NewCtx));
            // while a session runs, "Today's notes" above is this row
            if active.is_none() {
                v.push(row(G_NOTES, p.lavender, "Notes".into(), "Every note, #tags and what's coming up".into(), Act::Notes));
            }
            // the next classes (the one on the card isn't said twice)
            let coming: Vec<&Upcoming> = week.iter().filter(|u| !active.as_ref().is_some_and(|a| a.context == u.ctx && a.session == u.session && c::is_due(u, now))).collect();
            for (n, u) in coming.iter().take(3).enumerate() {
                let i = ctxs.iter().position(|x| x.name == u.ctx).unwrap_or(0);
                let mut r = class(u, colour(p, i));
                r.cap = (n == 0).then_some("This week");
                v.push(r);
            }
            if coming.len() > 3 {
                v.push(row(G_WEEK, p.blue, format!("All {}", plural(week.len(), "class", "classes")), "The next seven days".into(), Act::Week));
            }
        }
        View::Ctx(name) => {
            let Some(cx) = c::context(name) else { return v };
            let week = c::upcoming(now, 7);
            let mut ss = c::sessions(&cx);
            // the one on now first
            let due = |s: &c::Session| week.iter().any(|u| u.ctx == cx.name && u.session == s.name && c::is_due(u, now));
            ss.sort_by_key(|s| !due(s));
            for (i, s) in ss.iter().enumerate() {
                let slots = s.slots();
                let mut sub = if slots.is_empty() { "No schedule".to_string() } else { c::fmt_slots(&slots) };
                if let Some(d) = s.days().first() {
                    sub.push_str(&format!(" · last {}", c::when(*d, today)));
                }
                let mut r = row(G_PLAY, colour(p, i), s.name.clone(), sub, Act::Start(cx.name.clone(), s.name.clone()));
                r.item = Some((cx.name.clone(), Some(s.name.clone())));
                let running = active.as_ref().is_some_and(|a| a.context == cx.name && a.session == s.name);
                if running {
                    r.tag = Some(("running".into(), p.accent));
                    r.act = Act::Running;
                } else if due(s) {
                    r.tag = Some(("now".into(), p.peach));
                }
                v.push(r);
            }
            v.push(row(G_ADD, p.overlay2, "New session".into(), "Mathematics, a weekly meeting…".into(), Act::NewSession(cx.name.clone())));
            v.push(row(G_GEAR, p.overlay2, format!("{} settings", cx.name), "Icon, downloads, screenshots, reminders".into(), Act::EditCtx(cx.name.clone())));
        }
        View::Week => {
            let ctxs = c::contexts();
            for u in c::upcoming(now, 7) {
                let i = ctxs.iter().position(|x| x.name == u.ctx).unwrap_or(0);
                v.push(class(&u, colour(p, i)));
            }
        }
        View::Remove { files, .. } => {
            v.push(row(G_ARCHIVE, p.yellow, "Move to the archive".into(), "Off the menu · the files stay in ~/Context/.archive".into(), Act::Archive));
            let mut r = row(G_TRASH, p.red, "Delete for good".into(), format!("Removes the folder and its {}", plural(*files, "file", "files")), Act::Forever);
            if st.armed {
                r.sub = "This can't be undone".into();
                r.sub_color = Some(p.red);
            }
            v.push(r);
            v.push(row(G_BACK, p.overlay2, "Keep it".into(), "Nothing changes".into(), Act::Back));
        }
        View::Form(_) | View::Sched(_) => {}
    }
    v
}

fn mins(m: i64) -> String {
    if m < 60 { format!("{m} min") } else { format!("{} h {} min", m / 60, m % 60) }
}

/// "today 9:00–10:30", "now, until 10:30", "Fri 14:00–15:00"
fn when_slot(u: &Upcoming, now: chrono::NaiveDateTime) -> String {
    use chrono::Timelike;
    let t = |d: &chrono::NaiveDateTime| c::fmt_time((d.hour() * 60 + d.minute()) as u16);
    if now >= u.start {
        return format!("now, until {}", t(&u.end));
    }
    let day = c::when(u.start.date(), now.date());
    format!("{day} {}–{}", t(&u.start), t(&u.end))
}

fn count_files(dir: &Path) -> usize {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| if e.path().is_dir() { count_files(&e.path()) } else { 1 }).sum()
}

// ------------------------------------------------------------------ forms

fn text(label: &'static str, hint: &'static str, value: &str, placeholder: &str) -> Field {
    Field { label, hint, kind: FKind::Text { value: value.into(), placeholder: placeholder.into() } }
}

fn ctx_form(old: Option<&str>, back: View) -> Form {
    let s = old.and_then(c::context).map(|x| x.s).unwrap_or_default();
    let icon = c::ICONS.iter().position(|(g, _)| *g == s.icon).unwrap_or(0);
    let t = |label, hint, v| Field { label, hint, kind: FKind::Toggle(v) };
    Form {
        ctx: None,
        old: old.map(String::from),
        fields: vec![
            text("Name", "Its folder: ~/Context/<name>", old.unwrap_or(""), "College"),
            Field { label: "Icon", hint: "In the bar while a session runs", kind: FKind::Icon(icon) },
            t("Name screenshots", "Asks for a name after each one (new sessions)", s.shot_label),
            t("PDF at the end", "The day's screenshots in one PDF (new sessions)", s.pdf),
            t("Move downloads", "New downloads and saved pictures move to the day's folder", s.downloads),
            t("Screenshots here", "Screenshots go to the day's Screenshots folder", s.screenshots),
            t("Reminders", "5 minutes before a class, and “End it?” after", s.reminders),
        ],
        back: Box::new(back),
    }
}

fn session_form(ctx: &str, old: Option<&str>, back: View) -> Form {
    let cs = c::context(ctx).map(|x| x.s).unwrap_or_default();
    let s = old.and_then(|o| c::session(ctx, o)).map(|(_, s)| s.s).unwrap_or_default();
    Form {
        ctx: Some(ctx.into()),
        old: old.map(String::from),
        fields: vec![
            text("Name", leak(format!("Its folder: ~/Context/{ctx}/<name>")), old.unwrap_or(""), "Mathematics"),
            Field { label: "Schedule", hint: "The days and times of the class", kind: FKind::Schedule(c::group_slots(&c::parse_schedule(&s.schedule).unwrap_or_default())) },
            Field { label: "Name screenshots", hint: "Asks for a name after each one", kind: FKind::Tri { value: s.shot_label, inherited: cs.shot_label } },
            Field { label: "PDF at the end", hint: "The day's screenshots in one PDF", kind: FKind::Tri { value: s.pdf, inherited: cs.pdf } },
        ],
        back: Box::new(back),
    }
}

/// A hint made at run time (a handful per popup, so leaking is fine).
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn field_text(f: &Form, i: usize) -> String {
    match &f.fields[i].kind {
        FKind::Text { value, .. } => value.trim().to_string(),
        _ => String::new(),
    }
}

fn field_bool(f: &Form, i: usize) -> bool {
    matches!(f.fields[i].kind, FKind::Toggle(true))
}

fn field_tri(f: &Form, i: usize) -> Option<bool> {
    match f.fields[i].kind {
        FKind::Tri { value, .. } => value,
        _ => None,
    }
}

/// Save the form; the view to go back to.
fn save(f: &Form) -> Result<View, String> {
    let name = field_text(f, 0);
    match &f.ctx {
        None => {
            let icon = match f.fields[1].kind {
                FKind::Icon(i) => c::ICONS[i].0.to_string(),
                _ => c::ICONS[0].0.to_string(),
            };
            let s = CtxSettings { icon, shot_label: field_bool(f, 2), pdf: field_bool(f, 3), downloads: field_bool(f, 4), screenshots: field_bool(f, 5), reminders: field_bool(f, 6) };
            c::save_context(f.old.as_deref(), &name, &s)?;
            // renamed: the context's page has the new name
            Ok(match &*f.back {
                View::Ctx(_) => View::Ctx(c::check_name(&name)?),
                b => b.clone(),
            })
        }
        Some(ctx) => {
            let schedule = match &f.fields[1].kind {
                FKind::Schedule(t) => c::schedule_text(t),
                _ => field_text(f, 1),
            };
            let s = SessSettings { schedule, shot_label: field_tri(f, 2), pdf: field_tri(f, 3) };
            c::save_session(ctx, f.old.as_deref(), &name, &s)?;
            Ok((*f.back).clone())
        }
    }
}

// ------------------------------------------------------------------ drawing

fn cap_h(r: &Row) -> f64 {
    r.cap.map_or(0.0, |_| CAP)
}

/// Where each row starts (from the list's top) and how tall it is, its caption included.
fn spans(rs: &[Row]) -> Vec<(f64, f64)> {
    let mut y = 0.0;
    rs.iter()
        .map(|r| {
            let h = cap_h(r)
                + match r.shape {
                    Shape::Hero { .. } => HERO + 8.0,
                    Shape::Moment(_) => ROW + 4.0,
                    Shape::Plain => ROW,
                };
            y += h;
            (y - h, h)
        })
        .collect()
}

/// The whole list's height.
fn content(rs: &[Row]) -> f64 {
    spans(rs).last().map_or(0.0, |(y, h)| y + h)
}

/// The list's height on screen (empty: room to say there is nothing).
fn body(rs: &[Row]) -> f64 {
    if rs.is_empty() {
        4.0 * ROW
    } else {
        content(rs).min(LIST)
    }
}

/// The rows that get a digit: the first nine plain ones wholly in view.
fn numbered(rs: &[Row], scroll: f64) -> Vec<usize> {
    spans(rs)
        .iter()
        .zip(rs)
        .enumerate()
        .filter(|(_, ((y, h), r))| matches!(r.shape, Shape::Plain) && y + cap_h(r) >= scroll && y + h <= scroll + LIST)
        .map(|(i, _)| i)
        .take(9)
        .collect()
}

fn form_btn_y(n: usize) -> f64 {
    FORM_Y + n as f64 * FROW + 10.0
}

fn form_h(n: usize) -> f64 {
    form_btn_y(n) + BTN + 16.0 + FOOT
}

fn height(st: &St, p: &Palette) -> f64 {
    match &st.view {
        View::Form(f) => form_h(f.fields.len()),
        View::Sched(sc) => sched_h(sc.times.len()),
        _ => TOP + body(&rows(st, p)) + 8.0 + FOOT,
    }
}

fn head_of(st: &St, p: &Palette) -> (String, Rgb, String, String) {
    let now = c::now();
    match &st.view {
        View::Home => {
            let n = c::contexts().len();
            let sub = match c::active() {
                Some(a) => {
                    let (d, s) = counts(&a);
                    format!("{} · {} so far", plural(d, "download", "downloads"), plural(s, "screenshot", "screenshots"))
                }
                None if n == 0 => "In Normal · make a context for each part of your day".into(),
                None => format!("In Normal · {}", plural(n, "context", "contexts")),
            };
            (G_CTX.into(), p.accent, "Contexts".into(), sub)
        }
        View::Ctx(name) => {
            let cx = c::context(name);
            let n = cx.as_ref().map(|x| c::sessions(x).len()).unwrap_or(0);
            let icon = cx.map(|x| x.s.icon).unwrap_or_else(|| G_CTX.into());
            let c = c::contexts().iter().position(|x| x.name == *name).map_or(p.accent, |i| colour(p, i));
            (icon, c, name.clone(), format!("{}", plural(n, "session", "sessions")))
        }
        View::Week => {
            let n = c::upcoming(now, 7).len();
            (G_WEEK.into(), p.blue, "This week".into(), if n == 0 { "The next seven days".into() } else { format!("{} in the next seven days", plural(n, "class", "classes")) })
        }
        View::Form(f) => {
            let what = match (&f.ctx, &f.old) {
                (None, None) => "New context".to_string(),
                (None, Some(o)) => format!("{o} settings"),
                (Some(cx), None) => format!("New session in {cx}"),
                (Some(_), Some(o)) => format!("{o} settings"),
            };
            // what the lit field is for
            let sub = match f.fields.get(st.sel) {
                Some(fl) => fl.hint.to_string(),
                None if f.ctx.is_some() => format!("Empty fields follow {}", f.ctx.as_deref().unwrap_or("")),
                None => "Sessions here start with these".to_string(),
            };
            (if f.ctx.is_some() { G_PLAY.into() } else { G_GEAR.into() }, p.accent, what, sub)
        }
        View::Sched(sc) => {
            let name = field_text(&sc.form, 0);
            let title = if name.is_empty() { "Schedule".to_string() } else { format!("{name} · schedule") };
            let slots: Vec<c::Slot> = c::parse_schedule(&c::schedule_text(&sc.times)).unwrap_or_default();
            let sub = if slots.is_empty() { "No class times yet".to_string() } else { c::fmt_slots(&slots) };
            (G_WEEK.into(), p.blue, title, sub)
        }
        View::Remove { ctx, session, .. } => {
            let (title, sub) = match session {
                Some(s) => (format!("Remove {s}?"), format!("A session in {ctx}")),
                None => (format!("Remove {ctx}?"), "A context, with all its sessions".to_string()),
            };
            (G_TRASH.into(), p.red, title, sub)
        }
    }
}

/// Downloads and screenshots so far.
fn counts(a: &Active) -> (usize, usize) {
    let n = |d: &Path| {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|t| t.as_secs() as i64 >= a.started))
            .count()
    };
    (n(&a.day.join("Download")), n(&a.day.join("Screenshots")))
}

fn draw(xc: &Xc, win: u32, gc: u32, st: &mut St, k: &Kit, h: f64) -> Res<()> {
    let surf = render(st, k, h)?;
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn render(st: &mut St, k: &Kit, h: f64) -> Res<cairo::ImageSurface> {
    let surf = x::new_surface(W as u16, h as u16);
    st.chips.clear();
    let cr = cairo::Context::new(&surf)?;
    let danger = matches!(st.view, View::Remove { .. });
    k.frame_in(&cr, W, h, if danger { k.p.red.mix(k.p.base, 0.35) } else { k.p.lavender.mix(k.p.base, 0.35) });
    let (icon, c, title, sub) = head_of(st, &k.p);
    let date = if matches!(st.view, View::Home) { c::now().format("%a %-d").to_string() } else { String::new() };
    k.head(&cr, W, &icon, c, &title, &sub, &date);
    let (left, c, keys) = if let View::Form(f) = &st.view {
        let f = f.clone();
        draw_form(&cr, st, &f, k)
    } else if let View::Sched(sc) = &st.view {
        let sc = (**sc).clone();
        draw_sched(&cr, st, &sc, k)
    } else {
        let rs = rows(st, &k.p);
        draw_rows(&cr, st, &rs, k)
    };
    match &st.note {
        Some((t, c)) => k.foot(&cr, W, h, t, *c, &[("?", "all keys")]),
        None => k.foot(&cr, W, h, &left, c, &keys),
    }
    drop(cr);
    Ok(surf)
}

/// What the key line says: what's lit, its colour, and the keys.
type Foot = (String, Rgb, Vec<(&'static str, &'static str)>);

fn draw_rows(cr: &cairo::Context, st: &mut St, rs: &[Row], k: &Kit) -> Foot {
    let p = &k.p;
    if rs.is_empty() {
        k.empty(cr, W, TOP + 2.0 * ROW + 8.0, G_WEEK, "Nothing scheduled", "Give a session its days and times,\nand its classes show up here.");
    }
    let (list, digits) = (body(rs), numbered(rs, st.scroll));
    let _ = cr.save();
    cr.rectangle(0.0, TOP, W, list);
    cr.clip();
    for (i, (r, (at, rh))) in rs.iter().zip(spans(rs)).enumerate() {
        if at + rh <= st.scroll || at >= st.scroll + list {
            continue;
        }
        let top = TOP + at - st.scroll;
        if let Some(cap) = r.cap {
            k.caption(cr, EDGE, top + CAP / 2.0, cap);
        }
        let y = top + cap_h(r);
        let s = RowState::of(i == st.sel, st.hover == Some(i));
        match &r.shape {
            Shape::Hero { frac, big } => {
                k.hero(cr, W, y, &r.icon, r.color, *frac, &r.title, big, &r.sub, s.lit());
                for (n, (label, kind)) in [("Folder", BtnKind::Plain), ("Switch", BtnKind::Plain), ("End", BtnKind::Main)].into_iter().enumerate() {
                    let b = Kit::hero_btn(W, y, n, 3);
                    k.btn(cr, b, label, kind, st.hot == Some(n), false);
                    // one scrolled out of the list can't be clicked
                    if (TOP..TOP + list).contains(&(b.1 + b.3 / 2.0)) {
                        st.chips.push((b.0, b.1, b.2, b.3, Chip::Hero(n)));
                    }
                }
            }
            Shape::Moment(time) => {
                let moment = |i: usize| rs.get(i).is_some_and(|r| matches!(r.shape, Shape::Moment(_)));
                let value = r.tag.as_ref().map_or(("", p.text), |(t, c)| (t.as_str(), *c));
                let m = Moment { time, icon: &r.icon, c: r.color, frac: None, title: &r.title, sub: &r.sub, value };
                k.moment(cr, W, y, &m, s, (i == 0 || !moment(i - 1), !moment(i + 1)));
            }
            Shape::Plain => {
                let cy = y + ROW / 2.0;
                let armed = r.act == Act::Forever && st.armed && s.lit();
                let bg = if armed {
                    let c = p.red.mix(p.base, 0.75);
                    fill_rounded(cr, INSET, y, W - INSET * 2.0, ROW, 8.0, c);
                    fill_rounded(cr, INSET, cy - 9.0, 3.0, 18.0, 1.5, p.red);
                    c
                } else {
                    k.row(cr, INSET, y, W - INSET * 2.0, ROW, s)
                };
                k.circle(cr, (EDGE + 16.0, cy, 16.0), &r.icon, r.color, bg);
                // what it is now, or the number that picks it
                let rw = match (&r.tag, digits.iter().position(|d| *d == i)) {
                    (Some((t, c)), _) => k.right(cr, t, W - EDGE, cy, *c),
                    (None, Some(n)) => k.right(cr, &(n + 1).to_string(), W - EDGE, cy, k.quiet_on(s)),
                    _ => 0.0,
                };
                let room = W - EDGE - rw - 12.0 - 64.0;
                k.b.draw_clipped(cr, if armed { "Delete it for good?" } else { &r.title }, 64.0, cy - 8.0, room, p.text);
                k.s.draw_clipped(cr, &r.sub, 64.0, cy + 9.0, room, r.sub_color.unwrap_or(k.quiet_on(s)));
            }
        }
    }
    let _ = cr.restore();
    k.scroll_px(cr, W, TOP, list, st.scroll, content(rs));
    let sel = rs.get(st.sel);
    let name = sel.map(|r| r.title.clone()).unwrap_or_default();
    let mut keys: Vec<(&'static str, &'static str)> = vec![];
    let mut c = sel.and_then(|r| r.tag.as_ref()).map_or(p.subtext0, |t| t.1);
    let left = match &st.view {
        View::Home => match sel {
            Some(r) if matches!(r.shape, Shape::Hero { .. }) => {
                keys.extend([("⏎", "end"), ("o", "folder"), ("s", "switch")]);
                c = p.accent;
                format!("End {name}")
            }
            Some(r) if matches!(r.shape, Shape::Moment(_)) => {
                keys.extend([("⏎", "start"), ("w", "week")]);
                name
            }
            _ => {
                keys.push(("⏎", "open"));
                if sel.is_some_and(|r| r.item.is_some()) {
                    keys.extend([("e", "edit"), ("x", "remove")]);
                } else {
                    keys.extend([("n", "new"), ("w", "week")]);
                }
                if sel.is_some_and(|r| r.act == Act::Normal && r.tag.is_some()) { "You are here".into() } else { name }
            }
        },
        View::Ctx(_) => {
            match sel.map(|r| &r.act) {
                Some(Act::Start(..)) => keys.extend([("⏎", "start"), ("e", "edit"), ("x", "remove")]),
                _ => keys.push(("⏎", "open")),
            }
            keys.push(("h", "back"));
            return (name, c, keys);
        }
        View::Week => {
            if sel.is_some() {
                keys.push(("⏎", "start"));
            }
            keys.push(("h", "back"));
            name
        }
        View::Remove { .. } if st.armed => {
            return ("Everything in it goes".into(), p.red, vec![("⏎", "delete it"), ("Esc", "keep it")]);
        }
        View::Remove { .. } => {
            keys.extend([("⏎", "choose"), ("Esc", "keep it")]);
            c = p.subtext0;
            return (name, c, keys);
        }
        View::Form(_) | View::Sched(_) => String::new(),
    };
    keys.push(("?", "all keys"));
    (left, c, keys)
}

fn draw_form(cr: &cairo::Context, st: &mut St, f: &Form, k: &Kit) -> Foot {
    let p = &k.p;
    for (i, fl) in f.fields.iter().enumerate() {
        let y = FORM_Y + i as f64 * FROW;
        let cy = y + FROW / 2.0;
        let s = RowState::of(i == st.sel, st.hover == Some(i));
        let bg = k.row(cr, INSET, y, W - INSET * 2.0, FROW, s);
        k.one(cr, EDGE, cy, VX - EDGE - 8.0, fl.label, s);
        match &fl.kind {
            FKind::Text { value, placeholder } => {
                let typing = s.lit() && st.editing;
                k.field(cr, VX, y + 4.0, VW, "", value, placeholder, if typing { FieldState::Typing } else { FieldState::Rest });
            }
            FKind::Toggle(v) => {
                k.switch(cr, W - EDGE - 36.0, cy - 10.0, *v);
                k.right(cr, if *v { "On" } else { "Off" }, W - EDGE - 46.0, cy, if *v { p.text } else { k.quiet_on(s) });
            }
            FKind::Tri { value, inherited } => {
                let on = match value {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                fill_rounded(cr, VX, cy - 16.0, VW, 32.0, 8.0, if bg == p.base { k.card } else { p.crust });
                let mut x0 = VX;
                let same = format!("Same: {}", if *inherited { "on" } else { "off" });
                for (n, (w, t)) in TRI.iter().zip([same.as_str(), "On", "Off"]).enumerate() {
                    if n == on {
                        fill_rounded(cr, x0 + 2.0, cy - 14.0, w - 4.0, 28.0, 6.0, p.surface1);
                    }
                    k.centred(cr, if n == on { &k.sb } else { &k.s }, t, x0 + w / 2.0, cy, if n == on { p.text } else { p.subtext0 });
                    x0 += w;
                }
            }
            FKind::Schedule(t) => {
                let slots: Vec<c::Slot> = c::parse_schedule(&c::schedule_text(t)).unwrap_or_default();
                k.field(cr, VX, y + 4.0, VW, G_WEEK, &if slots.is_empty() { String::new() } else { fit(cr, k, &c::fmt_slots(&slots), VW - 62.0) }, "None", FieldState::Rest);
                k.i.draw_centered(cr, ui::G_MORE, VX + VW - 16.0, cy, k.quiet);
            }
            FKind::Icon(sel) => {
                let step = VW / c::ICONS.len() as f64;
                for (n, (g, _)) in c::ICONS.iter().enumerate() {
                    let gx = VX + step * (n as f64 + 0.5);
                    if n == *sel {
                        x::set(cr, p.accent.mix(bg, 0.75));
                        cr.arc(gx, cy, 13.0, 0.0, std::f64::consts::TAU);
                        let _ = cr.fill();
                    }
                    k.f.draw_centered(cr, g, gx, cy, if n == *sel { p.accent } else { k.quiet_on(s) });
                }
            }
        }
    }
    let n = f.fields.len();
    let by = form_btn_y(n);
    for (i, (label, chip)) in [("Cancel", Chip::Cancel), ("Save", Chip::Save)].into_iter().enumerate() {
        let r = (224.0 + 112.0 * i as f64, by, 104.0, BTN);
        k.btn(cr, r, label, if chip == Chip::Save { BtnKind::Main } else { BtnKind::Plain }, false, st.sel == n + i);
        st.chips.push((r.0, r.1, r.2, r.3, chip));
    }
    let fl = f.fields.get(st.sel);
    let keys = match fl.map(|fl| &fl.kind) {
        Some(FKind::Text { .. }) if st.editing => vec![("Tab", "next"), ("C-s", "save"), ("Esc", "stop typing")],
        Some(FKind::Text { .. }) => vec![("⏎", "type"), ("C-s", "save"), ("Esc", "cancel"), ("?", "keys")],
        Some(FKind::Schedule(_)) => vec![("⏎", "pick"), ("C-s", "save"), ("Esc", "cancel"), ("?", "keys")],
        Some(_) => vec![("l", "change"), ("C-s", "save"), ("Esc", "cancel"), ("?", "keys")],
        None => vec![("⏎", if st.sel == n { "cancel" } else { "save" }), ("?", "all keys")],
    };
    (fl.map_or(String::new(), |fl| fl.label.into()), p.subtext0, keys)
}

/// The start of a long text, with "…" where it stops.
fn fit(cr: &cairo::Context, k: &Kit, t: &str, w: f64) -> String {
    let mut s = t.to_string();
    while k.f.measure(cr, &s).0 > w && s.chars().count() > 2 {
        s = format!("{}…", s.chars().take(s.chars().count() - 2).collect::<String>().trim_end());
    }
    s
}

// ------------------------------------------------------------------ running it

enum Out {
    Stay,
    Close,
    /// Close the menu, then do this.
    Then(Box<dyn FnOnce()>),
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let kit = Kit::new(cfg);
    let p = kit.p.clone();
    let mut st = St { view: View::Home, sel: 0, scroll: 0.0, hover: None, hot: None, editing: false, armed: false, note: None, chips: vec![] };
    let _ = std::fs::create_dir_all(c::root());
    let mut h = height(&st, &p);
    let mut rect = crate::place(&xc, args, W as u16, h as u16);
    let (win, gc) = xc.popup(rect, "dusk contexts")?;
    let keymap = Keymap::load(&xc)?;
    draw(&xc, win, gc, &mut st, &kit, h)?;
    let mut then: Option<Box<dyn FnOnce()>> = None;
    loop {
        // while Claude works, the menu shows its steps: look again every second
        let busy = matches!(st.view, View::Home) && c::active().is_some() && dusk_core::notebook::progress().is_some_and(|p| p.working());
        let ev = if busy {
            let t = std::time::Instant::now();
            loop {
                if let Some(e) = xc.conn.poll_for_event()? {
                    break Some(e);
                }
                if t.elapsed() >= std::time::Duration::from_secs(1) {
                    break None;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        } else {
            Some(xc.conn.wait_for_event()?)
        };
        let Some(ev) = ev else {
            draw(&xc, win, gc, &mut st, &kit, h)?;
            continue;
        };
        let Some(ev) = kit.event(&xc, &keymap, ev) else { continue };
        let out = match ev {
            Event::Expose(_) => Out::Stay,
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if k == Key::Char('?') && !st.editing {
                    let (name, keys) = match &st.view {
                        View::Form(_) => ("Settings", FORM_KEYS),
                        View::Sched(_) => ("the schedule", SCHED_KEYS),
                        _ => ("Contexts", KEYS),
                    };
                    kit.open_help(&xc, win, name, keys)?;
                    continue;
                }
                st.note = None;
                key(&mut st, &p, k, ctrl)
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > h {
                    Out::Close // a click outside closes
                } else {
                    st.note = None;
                    click(&mut st, &p, x, y, e.detail)
                }
            }
            Event::MotionNotify(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                st.hot = st.chips.iter().find_map(|&(cx, cy, cw, ch, c)| match c {
                    Chip::Hero(n) if x >= cx && x <= cx + cw && y >= cy && y <= cy + ch => Some(n),
                    _ => None,
                });
                let hv = hit(&st, &p, x, y);
                if hv != st.hover {
                    st.hover = hv;
                    // in lists the pointer moves the selection, so keys and mouse agree
                    if let Some(i) = hv {
                        if !matches!(st.view, View::Form(_)) && st.sel != i {
                            st.sel = i;
                            st.armed = false;
                        }
                    }
                }
                Out::Stay
            }
            _ => continue,
        };
        match out {
            Out::Stay => {}
            Out::Close => break,
            Out::Then(f) => {
                then = Some(f);
                break;
            }
        }
        let nh = height(&st, &p);
        if nh != h {
            h = nh;
            if args.up {
                rect = crate::place(&xc, args, W as u16, h as u16);
            }
            xc.conn.configure_window(win, &ConfigureWindowAux::new().y(rect.y as i32).height(h as u32))?;
            let _ = xc.round_corners(win, W as u16, h as u16, 12);
        }
        draw(&xc, win, gc, &mut st, &kit, h)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if let Some(f) = then {
        f();
    }
    Ok(())
}

/// The row (or field) under the pointer.
fn hit(st: &St, p: &Palette, x: f64, y: f64) -> Option<usize> {
    if !(INSET..W - INSET).contains(&x) || y < TOP {
        return None;
    }
    match &st.view {
        View::Form(f) => {
            let i = ((y - FORM_Y) / FROW).floor() as usize;
            (i < f.fields.len()).then_some(i)
        }
        _ => {
            let rs = rows(st, p);
            if y - TOP >= body(&rs) {
                return None;
            }
            let at = y - TOP + st.scroll;
            spans(&rs).iter().zip(&rs).position(|(&(ry, h), r)| at >= ry + cap_h(r) && at < ry + h)
        }
    }
}

fn go(st: &mut St, v: View) {
    st.view = v;
    st.sel = 0;
    st.scroll = 0.0;
    st.hover = None;
    st.hot = None;
    st.editing = false;
    st.armed = false;
}

/// One level up.
fn back(st: &mut St, p: &Palette) -> Out {
    let up = match &st.view {
        View::Home => None,
        View::Ctx(_) | View::Week => Some(View::Home),
        View::Form(f) => Some((*f.back).clone()),
        View::Sched(_) => return sched_close(st),
        View::Remove { back, .. } => Some((**back).clone()),
    };
    match up {
        Some(v) => {
            // back on the row it came from
            let from = match &st.view {
                View::Ctx(n) => Some(n.clone()),
                _ => None,
            };
            go(st, v);
            if let Some(n) = from {
                let rs = rows(st, p);
                st.sel = rs.iter().position(|r| matches!(&r.act, Act::OpenCtx(x) if *x == n)).unwrap_or(0);
                clamp(st, &rs);
            }
            Out::Stay
        }
        None => Out::Close,
    }
}

/// Keep the lit row, and its caption, in view.
fn clamp(st: &mut St, rs: &[Row]) {
    st.sel = st.sel.min(rs.len().saturating_sub(1));
    if let Some(&(y, h)) = spans(rs).get(st.sel) {
        st.scroll = st.scroll.min((content(rs) - LIST).max(0.0)).min(y).max(y + h - LIST).max(0.0);
    }
}

fn act(st: &mut St, p: &Palette, a: Act) -> Out {
    let here = st.view.clone();
    match a {
        Act::Normal => {
            return if c::active().is_some() { Out::Then(Box::new(end_and_tell)) } else { Out::Close };
        }
        Act::OpenCtx(n) => go(st, View::Ctx(n)),
        Act::NewCtx => go(st, View::Form(ctx_form(None, here))),
        Act::EditCtx(n) => go(st, View::Form(ctx_form(Some(&n), here))),
        Act::NewSession(cx) => go(st, View::Form(session_form(&cx, None, here))),
        Act::Week => go(st, View::Week),
        Act::Back => return back(st, p),
        // the running session's card is at the top
        Act::Running => go(st, View::Home),
        // on to the contexts, to start another
        Act::Switch => {
            let rs = rows(st, p);
            st.sel = rs.iter().position(|r| matches!(r.act, Act::OpenCtx(_))).unwrap_or(st.sel);
            clamp(st, &rs);
            st.note = Some(("Start another and this one ends".into(), p.sky));
        }
        Act::Start(cx, s) => return Out::Then(Box::new(move || start_and_tell(&cx, &s))),
        Act::End => return Out::Then(Box::new(end_and_tell)),
        Act::Notes => return Out::Then(Box::new(|| dusk_core::sys::spawn("dusk-notes --show"))),
        Act::OpenNote(n) => return Out::Then(Box::new(move || dusk_core::sys::spawn(&format!("dusk-notes {}", c::sh_quote(&n.display().to_string()))))),
        Act::Claude => {
            if dusk_core::notebook::progress().is_some_and(|p| p.working()) {
                return Out::Then(Box::new(|| dusk_core::sys::spawn("dusk-notes --show")));
            }
            if let Some(a) = c::active() {
                return Out::Then(Box::new(move || dusk_core::sys::spawn(&format!("dusk-notes --claude day {}", c::sh_quote(&a.day.display().to_string())))));
            }
        }
        Act::OpenFolder => {
            if let Some(a) = c::active() {
                return Out::Then(Box::new(move || dusk_core::sys::spawn(&format!("xdg-open {}", c::sh_quote(&a.day.display().to_string())))));
            }
        }
        Act::Archive | Act::Forever => {
            let View::Remove { ctx, session, back, .. } = here else { return Out::Stay };
            if a == Act::Forever && !st.armed {
                st.armed = true;
                return Out::Stay;
            }
            match c::remove(&ctx, session.as_deref(), a == Act::Forever) {
                Ok(()) => {
                    let what = session.clone().unwrap_or(ctx.clone());
                    // a removed context's page is gone too
                    let to = match (*back, session.is_none()) {
                        (View::Ctx(_), true) => View::Home,
                        (b, _) => b,
                    };
                    go(st, to);
                    st.note = Some((if a == Act::Forever { format!("{what} deleted") } else { format!("{what} moved to the archive") }, p.green));
                }
                Err(e) => {
                    st.armed = false;
                    st.note = Some((e, p.red));
                }
            }
        }
    }
    Out::Stay
}

/// `e` / `x` on the lit row.
fn edit_or_remove(st: &mut St, p: &Palette, edit: bool) -> Out {
    let rs = rows(st, p);
    let Some((cx, sess)) = rs.get(st.sel).and_then(|r| r.item.clone()) else { return Out::Stay };
    let here = st.view.clone();
    match edit {
        true => match &sess {
            Some(s) => go(st, View::Form(session_form(&cx, Some(s), here))),
            None => go(st, View::Form(ctx_form(Some(&cx), here))),
        },
        false => {
            let dir = match &sess {
                Some(s) => c::root().join(&cx).join(s),
                None => c::root().join(&cx),
            };
            go(st, View::Remove { ctx: cx, session: sess, files: count_files(&dir), back: Box::new(here) });
        }
    }
    Out::Stay
}

fn key(st: &mut St, p: &Palette, k: Key, ctrl: bool) -> Out {
    if matches!(k, Key::Char('c' | '[')) && ctrl {
        return Out::Close;
    }
    if let View::Form(_) = st.view {
        return form_key(st, p, k, ctrl);
    }
    if let View::Sched(_) = st.view {
        return sched_key(st, p, k, ctrl);
    }
    let rs = rows(st, p);
    let n = rs.len();
    let in_list = matches!(st.view, View::Home | View::Ctx(_));
    let running = matches!(st.view, View::Home) && c::active().is_some();
    // on the card or one of today's rows under it
    let today = running && rs.get(st.sel).is_some_and(|r| matches!(r.act, Act::End | Act::Notes | Act::Claude | Act::OpenNote(_)));
    let asking = st.armed;
    if !matches!(k, Key::Enter | Key::Char(' ' | 'l') | Key::Right) {
        st.armed = false;
    }
    match k {
        // asked to delete: Esc keeps it
        Key::Escape if asking => return Out::Stay,
        Key::Escape | Key::Char('q') => return back(st, p),
        Key::Char('h') | Key::Left | Key::Backspace => {
            if !matches!(st.view, View::Home) {
                return back(st, p);
            }
        }
        Key::Char('j') | Key::Down | Key::Tab => st.sel = (st.sel + 1) % n.max(1),
        Key::Char('k') | Key::Up => st.sel = (st.sel + n.max(1) - 1) % n.max(1),
        Key::Char('g') | Key::Home => st.sel = 0,
        Key::Char('G') | Key::End => st.sel = n.saturating_sub(1),
        Key::Char('d') if ctrl => st.sel = (st.sel + PAGE).min(n.saturating_sub(1)),
        Key::Char('u') if ctrl => st.sel = st.sel.saturating_sub(PAGE),
        Key::PageDown => st.sel = (st.sel + PAGE).min(n.saturating_sub(1)),
        Key::PageUp => st.sel = st.sel.saturating_sub(PAGE),
        Key::Enter | Key::Char(' ' | 'l') | Key::Right => {
            if let Some(r) = rs.get(st.sel) {
                return act(st, p, r.act.clone());
            }
        }
        Key::Char(d @ '1'..='9') => {
            if let Some(&i) = numbered(&rs, st.scroll).get(d as usize - '1' as usize) {
                st.sel = i;
                return act(st, p, rs[i].act.clone());
            }
        }
        Key::Char('n') if today => return act(st, p, Act::Notes),
        Key::Char('n') if in_list => {
            let a = match &st.view {
                View::Ctx(cx) => Act::NewSession(cx.clone()),
                _ => Act::NewCtx,
            };
            return act(st, p, a);
        }
        Key::Char('w') if matches!(st.view, View::Home) => return act(st, p, Act::Week),
        // the running session's own letters
        Key::Char('e') if today => return act(st, p, Act::End),
        Key::Char('o') if running => return act(st, p, Act::OpenFolder),
        Key::Char('s') if running => return act(st, p, Act::Switch),
        Key::Char('c') if running && Config::load().notes.claude_ready() => return act(st, p, Act::Claude),
        Key::Char('e') if in_list => return edit_or_remove(st, p, true),
        Key::Char('x') if in_list => return edit_or_remove(st, p, false),
        _ => return Out::Stay,
    }
    clamp(st, &rs);
    Out::Stay
}

fn click(st: &mut St, p: &Palette, x: f64, y: f64, button: u8) -> Out {
    // chips first (Cancel / Save)
    let chip = st.chips.iter().find(|(cx, cy, cw, ch, _)| x >= *cx && x <= cx + cw && y >= *cy && y <= cy + ch).map(|c| c.4);
    if let View::Sched(_) = st.view {
        return sched_click(st, p, chip, button);
    }
    if button == 1 {
        match chip {
            Some(Chip::Cancel) => return back(st, p),
            Some(Chip::Save) => return form_save(st, p),
            Some(Chip::Hero(n)) => return act(st, p, [Act::OpenFolder, Act::Switch, Act::End][n].clone()),
            _ => {}
        }
    }
    // the wheel scrolls a long list
    if matches!(button, 4 | 5) && !matches!(st.view, View::Form(_)) {
        let most = (content(&rows(st, p)) - LIST).max(0.0);
        st.scroll = (st.scroll + if button == 4 { -ROW } else { ROW }).clamp(0.0, most);
        return Out::Stay;
    }
    let Some(i) = hit(st, p, x, y) else { return Out::Stay };
    if let View::Form(_) = st.view {
        st.sel = i;
        st.editing = false;
        if button == 1 {
            // a click on one of the answers (or icons) takes that one
            let View::Form(f) = &mut st.view else { return Out::Stay };
            match &mut f.fields[i].kind {
                FKind::Tri { value, .. } if x >= VX => {
                    *value = match x - VX {
                        d if d < TRI[0] => None,
                        d if d < TRI[0] + TRI[1] => Some(true),
                        _ => Some(false),
                    };
                    return Out::Stay;
                }
                FKind::Icon(n) if x >= VX => {
                    *n = (((x - VX) / (VW / c::ICONS.len() as f64)) as usize).min(c::ICONS.len() - 1);
                    return Out::Stay;
                }
                _ => {}
            }
            return form_change(st, p, true);
        }
        if button == 3 {
            return form_change(st, p, false);
        }
        return Out::Stay;
    }
    st.sel = i;
    let rs = rows(st, p);
    // the card's buttons act; the card itself is only lit
    if rs.get(i).is_some_and(|r| matches!(r.shape, Shape::Hero { .. })) {
        return Out::Stay;
    }
    match button {
        1 => rs.get(i).map(|r| r.act.clone()).map_or(Out::Stay, |a| act(st, p, a)),
        // right-click: edit it
        3 => edit_or_remove(st, p, true),
        _ => Out::Stay,
    }
}

fn form_save(st: &mut St, p: &Palette) -> Out {
    let View::Form(f) = &st.view else { return Out::Stay };
    let new = f.old.is_none();
    let kind = if f.ctx.is_some() { "Session" } else { "Context" };
    match save(f) {
        Ok(v) => {
            go(st, v);
            st.note = Some((format!("{kind} {}", if new { "made" } else { "saved" }), p.green));
        }
        Err(e) => {
            st.editing = false;
            st.note = Some((e, p.red));
        }
    }
    Out::Stay
}

/// Change the lit field: a toggle flips, a choice moves on (`fwd`), a text field starts typing.
fn form_change(st: &mut St, p: &Palette, fwd: bool) -> Out {
    let sel = st.sel;
    let View::Form(f) = &mut st.view else { return Out::Stay };
    let n = f.fields.len();
    if sel == n {
        return back(st, p);
    }
    if sel == n + 1 {
        return form_save(st, p);
    }
    match &mut f.fields[sel].kind {
        FKind::Text { .. } => st.editing = true,
        FKind::Toggle(v) => *v = !*v,
        FKind::Tri { value, .. } => {
            *value = match (*value, fwd) {
                (None, true) | (Some(false), false) => Some(true),
                (Some(true), true) | (None, false) => Some(false),
                (Some(false), true) | (Some(true), false) => None,
            }
        }
        FKind::Icon(i) => *i = if fwd { (*i + 1) % c::ICONS.len() } else { (*i + c::ICONS.len() - 1) % c::ICONS.len() },
        FKind::Schedule(t) => {
            let times = if t.is_empty() { vec![c::Times::default()] } else { t.clone() };
            let new = t.is_empty();
            let form = f.clone();
            go(st, View::Sched(Box::new(Sched { form, times, focus: 0, day: 0, typed: String::new() })));
            if new {
                st.note = Some(("Pick its days, then its times".into(), p.peach));
            }
        }
    }
    Out::Stay
}

fn form_key(st: &mut St, p: &Palette, k: Key, ctrl: bool) -> Out {
    let sel = st.sel;
    let View::Form(f) = &mut st.view else { return Out::Stay };
    let n = f.fields.len();
    // typing
    if st.editing {
        let FKind::Text { value, .. } = &mut f.fields[sel].kind else {
            st.editing = false;
            return Out::Stay;
        };
        match k {
            Key::Enter | Key::Escape => st.editing = false,
            Key::Tab => {
                st.editing = false;
                st.sel = (sel + 1).min(n + 1);
            }
            Key::Backspace => {
                value.pop();
            }
            Key::Char('u') if ctrl => value.clear(),
            Key::Char('w') if ctrl => {
                let t = value.trim_end().to_string();
                let cut = t.rfind([' ', ',', '/']).map_or(0, |i| i + 1);
                value.truncate(cut);
            }
            Key::Char('v') if ctrl => {
                let clip = dusk_core::sys::output("xclip", &["-o", "-selection", "clipboard"]);
                value.push_str(clip.lines().next().unwrap_or("").trim());
            }
            Key::Char('s') if ctrl => {
                st.editing = false;
                return form_save(st, p);
            }
            Key::Char(ch) if !ctrl && value.chars().count() < 300 => value.push(ch),
            _ => {}
        }
        return Out::Stay;
    }
    match k {
        Key::Escape | Key::Char('q') => return back(st, p),
        Key::Char('s') if ctrl => return form_save(st, p),
        Key::Char('j') | Key::Down | Key::Tab => st.sel = (sel + 1).min(n + 1),
        Key::Char('k') | Key::Up => st.sel = sel.saturating_sub(1),
        Key::Char('g') | Key::Home => st.sel = 0,
        Key::Char('G') | Key::End => st.sel = n + 1,
        // on the buttons h / l move between them
        Key::Char('h') | Key::Left if sel >= n => st.sel = n,
        Key::Char('l') | Key::Right if sel >= n => st.sel = n + 1,
        Key::Char('h') | Key::Left => {
            if !matches!(f.fields[sel].kind, FKind::Text { .. }) {
                return form_change(st, p, false);
            }
        }
        Key::Char('l') | Key::Right => {
            if !matches!(f.fields[sel].kind, FKind::Text { .. }) {
                return form_change(st, p, true);
            }
        }
        Key::Enter | Key::Char(' ') => return form_change(st, p, true),
        Key::Char('i' | 'a') if sel < n && matches!(f.fields[sel].kind, FKind::Text { .. }) => st.editing = true,
        // `c` clears a text field and starts typing (like vim's cc)
        Key::Char('c') if sel < n => {
            if let FKind::Text { value, .. } = &mut f.fields[sel].kind {
                value.clear();
                st.editing = true;
            }
        }
        _ => {}
    }
    Out::Stay
}

// ------------------------------------------------------------------ the schedule picker

const CARD: f64 = 92.0;
const CHIP: f64 = 36.0;

fn sched_h(n: usize) -> f64 {
    TOP + n as f64 * (CARD + 8.0) + 4.0 + BTN + 16.0 + FOOT
}

/// Back to the form with the times (ones without a day are dropped).
fn sched_close(st: &mut St) -> Out {
    let View::Sched(sc) = &st.view else { return Out::Stay };
    let mut form = sc.form.clone();
    let times: Vec<c::Times> = sc.times.iter().filter(|t| t.days.iter().any(|d| *d)).cloned().collect();
    let dropped = sc.times.len() - times.len();
    form.fields[1].kind = FKind::Schedule(times);
    go(st, View::Form(form));
    st.sel = 1;
    let _ = dropped;
    Out::Stay
}

/// "1 h 30 min"
fn length(a: u16, b: u16) -> String {
    let m = b.saturating_sub(a);
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Typed digits as a time: "9" 9:00, "93" 9:30, "930" 9:30, "1415" 14:15.
fn typed_time(s: &str) -> Option<u16> {
    let d: Vec<u16> = s.chars().filter_map(|c| c.to_digit(10).map(|d| d as u16)).collect();
    let (h, m) = match d.as_slice() {
        [h] => (*h, 0),
        [a, b] if a * 10 + b < 24 => (a * 10 + b, 0),
        [h, m] => (*h, m * 10),
        [h, a, b] => (*h, a * 10 + b),
        [a, b, c2, d2] => (a * 10 + b, c2 * 10 + d2),
        _ => return None,
    };
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Set a card's start (the class keeps its length) or end (after the start).
fn set_time(t: &mut c::Times, part: usize, v: u16) {
    const LAST: u16 = 23 * 60 + 59;
    if part == 1 {
        let len = t.end.saturating_sub(t.start).max(5);
        let v = v.min(LAST - 5);
        t.start = v;
        t.end = (v + len).min(LAST);
    } else {
        t.end = v.clamp(t.start + 5, LAST);
    }
}

fn draw_sched(cr: &cairo::Context, st: &mut St, sc: &Sched, k: &Kit) -> Foot {
    let p = &k.p;
    let focus = sc.part();
    for (i, t) in sc.times.iter().enumerate() {
        let y = TOP + i as f64 * (CARD + 8.0);
        let s = RowState::of(focus.is_some_and(|(g, _)| g == i), false);
        if s.lit() {
            k.row(cr, INSET, y, W - INSET * 2.0, CARD, s);
        } else {
            k.card(cr, INSET, y, W - INSET * 2.0, CARD);
        }
        // the days: Mo Tu We Th Fr Sa Su
        let dy = y + 26.0;
        for d in 0..7 {
            let cx = EDGE + d as f64 * (CHIP + 8.0);
            let on = t.days[d];
            fill_rounded(cr, cx, dy - 14.0, CHIP, 28.0, 8.0, if on { p.accent } else { p.crust });
            if focus == Some((i, 0)) && sc.day == d {
                k.ring(cr, cx, dy - 14.0, CHIP, 28.0, 8.0);
            }
            k.centred(cr, if on { &k.sb } else { &k.s }, &c::DAYS[d][..2], cx + CHIP / 2.0, dy, if on { p.crust } else { p.subtext0 });
            st.chips.push((cx, dy - 14.0, CHIP, 28.0, Chip::Day(i, d)));
        }
        let any = t.days.iter().any(|d| *d);
        k.right(cr, &t.days_text(), W - EDGE, dy, if any { k.quiet_on(s) } else { p.peach });
        // the hours: from [9:00] to [10:30] · 1 h 30 min
        let ty = y + 66.0;
        let mut tx = EDGE;
        tx += k.s.draw(cr, "From", tx, ty, k.quiet_on(s)) + 8.0;
        for part in [1usize, 2] {
            let cur = focus == Some((i, part));
            let typing = cur && !sc.typed.is_empty();
            let v = if part == 1 { t.start } else { t.end };
            let text = if typing { sc.typed.clone() } else { c::fmt_time(v) };
            let fw = 76.0;
            fill_rounded(cr, tx, ty - 14.0, fw, 28.0, 14.0, p.crust);
            k.edge(cr, tx, ty - 14.0, fw, 28.0, 14.0, if cur { p.accent } else { p.overlay0 }, if cur { 2.0 } else { 1.0 });
            let tw = k.f.measure(cr, &text).0;
            k.centred(cr, &k.f, &text, tx + fw / 2.0, ty, p.text);
            if typing {
                k.caret(cr, tx + (fw + tw) / 2.0 + 1.0, ty);
            }
            st.chips.push((tx, ty - 14.0, fw, 28.0, Chip::Time(i, part)));
            tx += fw + 8.0;
            if part == 1 {
                tx += k.s.draw(cr, "to", tx, ty, k.quiet_on(s)) + 8.0;
            }
        }
        k.s.draw(cr, &length(t.start, t.end), tx + 4.0, ty, k.quiet_on(s));
        // remove this time (a small × on the right)
        if sc.times.len() > 1 || any {
            let bx = W - EDGE - 24.0;
            k.i.draw_centered(cr, "\u{f0156}", bx + 17.0, ty, k.quiet_on(s));
            st.chips.push((bx, ty - 14.0, 32.0, 28.0, Chip::Drop(i)));
        }
    }
    // + Add another time · Done
    let ay = TOP + sc.times.len() as f64 * (CARD + 8.0) + 4.0;
    let add = (EDGE, ay, 164.0, BTN);
    let done = (W - EDGE - 104.0, ay, 104.0, BTN);
    k.btn(cr, add, "Add another time", BtnKind::Plain, false, sc.focus == sc.add_at());
    k.btn(cr, done, "Done", BtnKind::Main, false, sc.focus == sc.done_at());
    st.chips.push((add.0, add.1, add.2, add.3, Chip::AddTime));
    st.chips.push((done.0, done.1, done.2, done.3, Chip::Done));
    // what the keys do right now
    let (left, keys): (&str, Vec<_>) = match focus {
        Some((_, 0)) => ("Days", vec![("h/l", "day"), ("Space", "on or off"), ("w", "weekdays"), ("?", "keys")]),
        Some(_) if !sc.typed.is_empty() => ("930 is 9:30", vec![("⏎", "set it"), ("Esc", "never mind")]),
        Some((_, part)) => (if part == 1 { "Starts" } else { "Ends" }, vec![("h/l", "15 min"), ("0-9", "type it"), ("x", "remove"), ("?", "keys")]),
        None => ("", vec![("⏎", if sc.focus == sc.add_at() { "add" } else { "done" }), ("C-s", "save"), ("?", "all keys")]),
    };
    (left.into(), p.subtext0, keys)
}

fn sched_key(st: &mut St, p: &Palette, k: Key, ctrl: bool) -> Out {
    if ctrl && k == Key::Char('s') {
        sched_close(st);
        return form_save(st, p);
    }
    let View::Sched(sc) = &mut st.view else { return Out::Stay };
    let last = sc.done_at();
    // typing a time
    if let Some((g, part)) = sc.part().filter(|(_, part)| *part > 0) {
        match k {
            Key::Char(d) if d.is_ascii_digit() && sc.typed.len() < 4 => {
                sc.typed.push(d);
                return Out::Stay;
            }
            Key::Backspace if !sc.typed.is_empty() => {
                sc.typed.pop();
                return Out::Stay;
            }
            Key::Escape if !sc.typed.is_empty() => {
                sc.typed.clear();
                return Out::Stay;
            }
            _ => {}
        }
        // anything else first takes what was typed
        if !sc.typed.is_empty() {
            match typed_time(&sc.typed) {
                Some(v) => set_time(&mut sc.times[g], part, v),
                None => st.note = Some((format!("“{}” isn't a time", sc.typed), p.red)),
            }
            let View::Sched(sc) = &mut st.view else { return Out::Stay };
            sc.typed.clear();
            if k == Key::Enter {
                return Out::Stay;
            }
        }
    }
    let View::Sched(sc) = &mut st.view else { return Out::Stay };
    let focus = sc.part();
    match k {
        Key::Escape | Key::Char('q') => return sched_close(st),
        Key::Char('j') | Key::Down | Key::Tab => sc.focus = (sc.focus + 1).min(last),
        Key::Char('k') | Key::Up => sc.focus = sc.focus.saturating_sub(1),
        Key::Char('g') | Key::Home => sc.focus = 0,
        Key::Char('G') | Key::End => sc.focus = last,
        Key::Char('n' | 'o') => {
            let mut t = sc.times.last().cloned().unwrap_or_default();
            t.days = [false; 7];
            sc.times.push(t);
            sc.focus = (sc.times.len() - 1) * 3;
            sc.day = 0;
        }
        Key::Char('x') | Key::Char('d') | Key::Delete => {
            if let Some((g, _)) = focus {
                sc.times.remove(g);
                if sc.times.is_empty() {
                    sc.times.push(c::Times::default());
                }
                sc.focus = (g.min(sc.times.len() - 1)) * 3;
            }
        }
        _ => match focus {
            // the days
            Some((g, 0)) => {
                let t = &mut sc.times[g];
                match k {
                    Key::Char('h') | Key::Left => sc.day = (sc.day + 6) % 7,
                    Key::Char('l') | Key::Right => sc.day = (sc.day + 1) % 7,
                    Key::Char('0' | '^') => sc.day = 0,
                    Key::Char('$') => sc.day = 6,
                    Key::Char(' ') | Key::Enter => t.days[sc.day] = !t.days[sc.day],
                    Key::Char(d @ '1'..='7') => {
                        let i = d as usize - '1' as usize;
                        t.days[i] = !t.days[i];
                        sc.day = i;
                    }
                    Key::Char('w') => t.days = [true, true, true, true, true, false, false],
                    Key::Char('e') => t.days = [false, false, false, false, false, true, true],
                    Key::Char('a') => t.days = if t.days.iter().all(|d| *d) { [false; 7] } else { [true; 7] },
                    _ => {}
                }
            }
            // a time
            Some((g, part)) => {
                let t = &mut sc.times[g];
                let v = if part == 1 { t.start } else { t.end };
                let step = |v: u16, by: i32| -> u16 {
                    // to the next quarter hour first, then by steps
                    let v = v as i32;
                    let n = if by > 0 { (v / by.abs() + 1) * by.abs() } else { ((v + by.abs() - 1) / by.abs() - 1) * by.abs() };
                    n.clamp(0, 23 * 60 + 59) as u16
                };
                match k {
                    Key::Char('h') | Key::Left | Key::Char('-') => set_time(t, part, step(v, -15)),
                    Key::Char('l') | Key::Right | Key::Char('+' | '=') => set_time(t, part, step(v, 15)),
                    Key::Char('H') => set_time(t, part, v.saturating_sub(60)),
                    Key::Char('L') => set_time(t, part, (v + 60).min(23 * 60 + 59)),
                    Key::Enter | Key::Char(' ') => sc.focus += 1,
                    _ => {}
                }
            }
            // Add / Done
            None => match k {
                Key::Enter | Key::Char(' ' | 'l') if sc.focus == sc.add_at() => {
                    let mut t = sc.times.last().cloned().unwrap_or_default();
                    t.days = [false; 7];
                    sc.times.push(t);
                    sc.focus = (sc.times.len() - 1) * 3;
                    sc.day = 0;
                }
                Key::Char('h') | Key::Left => sc.focus = sc.add_at(),
                Key::Char('l') | Key::Right => sc.focus = sc.done_at(),
                Key::Enter | Key::Char(' ') => return sched_close(st),
                _ => {}
            },
        },
    }
    Out::Stay
}

fn sched_click(st: &mut St, p: &Palette, chip: Option<Chip>, button: u8) -> Out {
    let View::Sched(sc) = &mut st.view else { return Out::Stay };
    sc.typed.clear();
    match (chip, button) {
        (Some(Chip::Day(g, d)), 1) => {
            sc.focus = g * 3;
            sc.day = d;
            sc.times[g].days[d] = !sc.times[g].days[d];
        }
        // a time: click to light it, the wheel (or right-click) changes it
        (Some(Chip::Time(g, part)), b) => {
            sc.focus = g * 3 + part;
            let k = match b {
                4 => Some(Key::Char('l')),
                5 | 3 => Some(Key::Char('h')),
                _ => None,
            };
            if let Some(k) = k {
                return sched_key(st, p, k, false);
            }
        }
        (Some(Chip::Drop(g)), 1) => {
            sc.focus = g * 3;
            return sched_key(st, p, Key::Char('x'), false);
        }
        (Some(Chip::AddTime), 1) => return sched_key(st, p, Key::Char('n'), false),
        (Some(Chip::Done), 1) => return sched_close(st),
        _ => {}
    }
    Out::Stay
}

// ------------------------------------------------------------------ naming a screenshot

/// "Name this screenshot": a small box over the screen with the picture in it. The name
/// typed (None: Esc or nothing typed, the time is used).
pub fn ask_label(xc: &Xc, cfg: &Config, session: &str, shot: &cairo::ImageSurface) -> Res<Option<String>> {
    let k = Kit::new(cfg);
    let (sw, sh) = (shot.width() as f64, shot.height() as f64);
    let tw = W - EDGE * 2.0;
    let th = (tw * sh / sw.max(1.0)).min(220.0);
    let h = TOP + th + 12.0 + ui::FIELD + 16.0 + FOOT;
    let mon = xc.primary_monitor();
    let rect = x::Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.6) as i16, w: W as u16, h: h as u16 };
    let (win, gc) = xc.popup(rect, "dusk screenshot name")?;
    let keymap = Keymap::load(xc)?;
    let mut typed = String::new();
    let draw = |typed: &str| -> Res<()> {
        let surf = x::new_surface(W as u16, h as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            k.frame(&cr, W, h);
            k.head(&cr, W, G_CAMERA, k.p.accent, "Name this screenshot", &format!("{session} · copied to the clipboard"), "");
            // the picture, fitted
            let s = (tw / sw).min(th / sh);
            let (dw, dh) = (sw * s, sh * s);
            let (dx, dy) = (EDGE + (tw - dw) / 2.0, TOP);
            fill_rounded(&cr, EDGE, TOP, tw, th, 8.0, k.card);
            cr.save()?;
            x::rounded(&cr, dx, dy, dw, dh, 8.0);
            cr.clip();
            cr.translate(dx, dy);
            cr.scale(s, s);
            cr.set_source_surface(shot, 0.0, 0.0)?;
            cr.source().set_filter(cairo::Filter::Good);
            cr.paint()?;
            cr.restore()?;
            k.field(&cr, EDGE, TOP + th + 12.0, tw, "", typed, &c::shot_name(session), FieldState::Typing);
            let left = if typed.is_empty() { "Named by its time" } else { "" };
            k.foot(&cr, W, h, left, k.p.subtext0, &[("⏎", "save"), ("Esc", "skip the name")]);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    draw(&typed)?;
    let mut name = None;
    loop {
        let Some(ev) = k.event(xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        match ev {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                match key {
                    Key::Escape => break,
                    Key::Char('c' | '[') if ctrl => break,
                    Key::Enter => {
                        name = Some(typed.clone());
                        break;
                    }
                    Key::Backspace => {
                        typed.pop();
                    }
                    Key::Char('u') if ctrl => typed.clear(),
                    Key::Char(ch) if !ctrl && typed.chars().count() < 120 => typed.push(ch),
                    _ => continue,
                }
            }
            _ => continue,
        }
        draw(&typed)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    Ok(name.map(|n| clean_name(&n)).filter(|n| !n.is_empty()))
}

/// A name that works as a file name: no "/", not hidden.
fn clean_name(s: &str) -> String {
    s.replace('/', "-").chars().filter(|c| !c.is_control()).collect::<String>().trim().trim_start_matches('.').trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures of every view, for looking at: DUSK_CTX_PNG=dir HOME=a-home-with-~/Context
    /// cargo test -p dusk-pick ctx::tests::pictures -- --nocapture
    #[test]
    fn pictures() {
        let Some(dir) = std::env::var_os("DUSK_CTX_PNG") else { return };
        let dir = std::path::PathBuf::from(dir);
        let cfg = Config::load();
        let kit = Kit::new(&cfg);
        let p = kit.p.clone();
        let mut st = St { view: View::Home, sel: 0, scroll: 0.0, hover: None, hot: None, editing: false, armed: false, note: None, chips: vec![] };
        let snap = |st: &mut St, name: &str| {
            let h = height(st, &p);
            let s = render(st, &kit, h).unwrap();
            s.write_to_png(&mut std::fs::File::create(dir.join(format!("{name}.png"))).unwrap()).unwrap();
        };
        snap(&mut st, "1-home");
        go(&mut st, View::Ctx("College".into()));
        snap(&mut st, "2-context");
        key(&mut st, &p, Key::Char('e'), false);
        key(&mut st, &p, Key::Char('j'), false);
        key(&mut st, &p, Key::Char('j'), false);
        key(&mut st, &p, Key::Char('j'), false);
        key(&mut st, &p, Key::Char('j'), false);
        snap(&mut st, "4-session-form");
        key(&mut st, &p, Key::Char('i'), false);
        snap(&mut st, "5-typing");
        go(&mut st, View::Form(ctx_form(Some("College"), View::Home)));
        key(&mut st, &p, Key::Char('j'), false);
        snap(&mut st, "6-context-form");
        go(&mut st, View::Week);
        snap(&mut st, "7-week");
        go(&mut st, View::Ctx("College".into()));
        st.sel = 0;
        key(&mut st, &p, Key::Char('x'), false);
        key(&mut st, &p, Key::Char('j'), false);
        key(&mut st, &p, Key::Enter, false);
        snap(&mut st, "8-remove-armed");
        if c::active().is_some() {
            go(&mut st, View::Home);
            snap(&mut st, "9-running");
            // the card's three buttons can be clicked, and the last row can be reached
            assert_eq!(st.chips.iter().filter(|c| matches!(c.4, Chip::Hero(_))).count(), 3);
            key(&mut st, &p, Key::Char('G'), false);
            let (rs, at) = (rows(&st, &p), st.sel);
            let (y, h) = spans(&rs)[at];
            assert!(at + 1 == rs.len() && y >= st.scroll && y + h <= st.scroll + LIST);
            snap(&mut st, "a-running-end");
        }
        // the schedule picker: a new session, Mon + Wed 9:00–10:30, then Fri 14:15–15:45
        go(&mut st, View::Form(session_form("College", None, View::Home)));
        let ty = |st: &mut St, keys: &str| {
            for ch in keys.chars() {
                let k = match ch {
                    '\n' => Key::Enter,
                    '\u{1b}' => Key::Escape,
                    c => Key::Char(c),
                };
                key(st, &p, k, false);
            }
        };
        ty(&mut st, "j\n");
        snap(&mut st, "a-sched-new");
        ty(&mut st, " ll ");
        snap(&mut st, "b-sched-days");
        ty(&mut st, "n5j1415\nj");
        snap(&mut st, "c-sched-two");
        ty(&mut st, "kkkkH");
        snap(&mut st, "d-sched-time");
        ty(&mut st, "\u{1b}");
        snap(&mut st, "e-form");
        let View::Form(f) = &st.view else { panic!("back on the form") };
        let FKind::Schedule(t) = &f.fields[1].kind else { panic!() };
        assert_eq!(c::schedule_text(t), "Mon Wed 8:00-9:30; Fri 14:15-15:45");
    }

    #[test]
    fn screenshot_names_are_safe_file_names() {
        assert_eq!(clean_name("  integration by parts formula "), "integration by parts formula");
        assert_eq!(clean_name("a/b"), "a-b");
        assert_eq!(clean_name("..hidden"), "hidden");
        assert_eq!(clean_name("   "), "");
    }

    #[test]
    fn tri_cycles_both_ways() {
        let mut st = St { view: View::Form(Form { ctx: Some("C".into()), old: None, fields: vec![Field { label: "x", hint: "", kind: FKind::Tri { value: None, inherited: false } }], back: Box::new(View::Home) }), sel: 0, scroll: 0.0, hover: None, hot: None, editing: false, armed: false, note: None, chips: vec![] };
        let p = Config::default().palette();
        let get = |st: &St| match &st.view {
            View::Form(f) => match f.fields[0].kind {
                FKind::Tri { value, .. } => value,
                _ => unreachable!(),
            },
            _ => unreachable!(),
        };
        form_change(&mut st, &p, true);
        assert_eq!(get(&st), Some(true));
        form_change(&mut st, &p, true);
        assert_eq!(get(&st), Some(false));
        form_change(&mut st, &p, true);
        assert_eq!(get(&st), None);
        form_change(&mut st, &p, false);
        assert_eq!(get(&st), Some(false));
    }
}
