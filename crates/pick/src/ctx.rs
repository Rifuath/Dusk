//! Contexts and sessions (`dusk-pick ctx`; the bar's context module, mod+x).
//!
//! The menu: Normal (no session: your usual folders), your contexts (College, Work) → their
//! sessions (Mathematics) → start one; or, while one runs: End, Open today's folder, Switch. Contexts and sessions are made, edited
//! and removed here too, and "This week" lists the scheduled classes. The work (folders,
//! downloads, the PDF) is in dusk_core::ctx.
//!
//!   dusk-pick ctx                                  the menu
//!   dusk-pick ctx --mode start --cmd "College/Mathematics"
//!   dusk-pick ctx --mode end
//!   dusk-pick ctx --mode login                     ends a session left running (i3 runs it)
//!
//! Keys: j k move · ⏎ / l open or start · h back · n new · e edit · x remove · w this week ·
//! 1–9 jump · Esc / q back or close. In a form: j k move · ⏎ / i type · h l change ·
//! Ctrl+S save · Esc cancel; while typing ⏎ done, Ctrl+V paste, Ctrl+U clear.

use crate::Args;
use dusk_core::ctx::{self as c, Active, CtxSettings, SessSettings, Upcoming};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::path::Path;

const W: f64 = 460.0;
const PAD: f64 = 16.0;
/// Where the rows start (under the header).
const TOP: f64 = 72.0;
const ROW: f64 = 48.0;
const FROW: f64 = 40.0;
const FOOT: f64 = 40.0;
const MAX_ROWS: usize = 8;

const G_CTX: &str = "\u{f024b}";
const G_ADD: &str = "\u{f0415}";
const G_WEEK: &str = "\u{f00ed}";
const G_BACK: &str = "\u{f0141}";
const G_STOP: &str = "\u{f04db}";
const G_FOLDER: &str = "\u{f0770}";
const G_SWITCH: &str = "\u{f04e1}";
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
        Err(e) => notify(&format!("Couldn't start {sess}"), &e),
    }
}

fn end_and_tell() {
    match c::end() {
        Ok(Some(s)) => c::notify_summary(&s),
        Ok(None) => notify("Already in Normal", "No session was running"),
        Err(e) => notify("Couldn't end the session", &e),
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
}

#[derive(Clone)]
enum View {
    Home,
    Ctx(String),
    Running,
    Week,
    Form(Form),
    Remove { ctx: String, session: Option<String>, files: usize, back: Box<View> },
}

#[derive(Clone)]
enum FKind {
    Text { value: String, placeholder: String },
    Toggle(bool),
    /// On / off / the context's (None).
    Tri { value: Option<bool>, inherited: bool },
    Icon(usize),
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
    scroll: usize,
    hover: Option<usize>,
    editing: bool,
    armed: bool,
    note: Option<(String, Rgb)>,
    /// Clickable chips this frame (Edit / Remove on the selected row; Cancel / Save).
    chips: Vec<(f64, f64, f64, f64, Chip)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Chip {
    Edit,
    Remove,
    Cancel,
    Save,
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
    let row = |icon: &str, color: Rgb, title: String, sub: String, act: Act| Row { icon: icon.into(), color, title, sub, sub_color: None, act, item: None, tag: None };
    match &st.view {
        View::Home => {
            let week = c::upcoming(now, 7);
            // Normal: no session, your usual folders
            let mut r = match &active {
                Some(a) => row(G_NORMAL, p.green, "Normal".into(), format!("Ends {} · your usual folders", a.session), Act::Normal),
                None => row(G_NORMAL, p.green, "Normal".into(), "No session · your usual folders".into(), Act::Normal),
            };
            if active.is_none() {
                r.tag = Some(("now".into(), p.green));
            }
            v.push(r);
            if let Some(a) = &active {
                let mut r = row(&a.icon, p.accent, format!("{} › {}", a.context, a.session), format!("Running · {}", mins(a.minutes())), Act::Running);
                r.tag = Some(("running".into(), p.accent));
                v.push(r);
            }
            for (i, cx) in c::contexts().iter().enumerate() {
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
            v.push(row(G_ADD, p.green, "New context".into(), "College, Work, a hobby…".into(), Act::NewCtx));
            let n = week.len();
            v.push(row(G_NOTES, p.lavender, "Notes".into(), "Every note, #tags and what's coming up".into(), Act::Notes));
            v.push(row(G_WEEK, p.blue, "This week".into(), if n == 0 { "Nothing scheduled".into() } else { plural(n, "class", "classes") }, Act::Week));
        }
        View::Ctx(name) => {
            v.push(row(G_BACK, p.overlay1, "Back".into(), "All contexts".into(), Act::Back));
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
                let mut r = row(&cx.s.icon, colour(p, i), s.name.clone(), sub, Act::Start(cx.name.clone(), s.name.clone()));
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
            v.push(row(G_ADD, p.green, "New session".into(), "Mathematics, a weekly meeting…".into(), Act::NewSession(cx.name.clone())));
            v.push(row(G_GEAR, p.overlay2, format!("{} settings", cx.name), "Icon, downloads, screenshots, reminders".into(), Act::EditCtx(cx.name.clone())));
        }
        View::Running => {
            let Some(a) = &active else { return v };
            v.push(row(G_STOP, p.red, "End session".into(), if a.pdf { "Back to Normal · makes the PDF of the screenshots".into() } else { "Back to Normal".into() }, Act::End));
            v.push(row(G_NOTES, p.lavender, "Today's notes".into(), "Write about this class (Markdown, vim keys)".into(), Act::Notes));
            if Config::load().notes.claude_ready() {
                v.push(row(G_CLAUDE, p.peach, "Ask Claude to sum it up".into(), "Reads today's files and notes, writes Claude.md".into(), Act::Claude));
            }
            v.push(row(G_FOLDER, p.yellow, "Open today's folder".into(), tilde(&a.day), Act::OpenFolder));
            v.push(row(G_SWITCH, p.sky, "Switch session".into(), "This one ends when you start another".into(), Act::Switch));
        }
        View::Week => {
            v.push(row(G_BACK, p.overlay1, "Back".into(), "All contexts".into(), Act::Back));
            let ctxs = c::contexts();
            for u in c::upcoming(now, 7) {
                let i = ctxs.iter().position(|x| x.name == u.ctx).unwrap_or(0);
                let mut r = row(&u.icon, colour(p, i), u.session.clone(), format!("{} · {}", when_slot(&u, now), u.ctx), Act::Start(u.ctx.clone(), u.session.clone()));
                if active.as_ref().is_some_and(|a| a.context == u.ctx && a.session == u.session) {
                    r.tag = Some(("running".into(), p.accent));
                    r.act = Act::Running;
                } else if c::is_due(&u, now) {
                    r.tag = Some(("now".into(), p.peach));
                }
                v.push(r);
            }
        }
        View::Remove { files, .. } => {
            v.push(row(G_ARCHIVE, p.yellow, "Move to the archive".into(), "Off the menu · the files stay in ~/Context/.archive".into(), Act::Archive));
            let mut r = row(G_TRASH, p.red, "Delete for good".into(), format!("Removes the folder and its {}", plural(*files, "file", "files")), Act::Forever);
            if st.armed {
                r.sub = "Press again to delete it — this can't be undone".into();
                r.sub_color = Some(p.red);
            }
            v.push(r);
            v.push(row(G_BACK, p.overlay1, "Back".into(), "Keep it".into(), Act::Back));
        }
        View::Form(_) => {}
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
            Field { label: "Icon", hint: "In the bar while a session runs · h l to choose", kind: FKind::Icon(icon) },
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
            text("Schedule", "Like “Mon Wed 9:00-10:30; Fri 14-15” · empty: none", &s.schedule, "Wed 9:00-10:30"),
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
            let s = SessSettings { schedule: field_text(f, 1), shot_label: field_tri(f, 2), pdf: field_tri(f, 3) };
            c::save_session(ctx, f.old.as_deref(), &name, &s)?;
            Ok((*f.back).clone())
        }
    }
}

// ------------------------------------------------------------------ drawing

struct Fonts {
    font: Font,
    bold: Font,
    small: Font,
    icon: Font,
    big: Font,
}

fn header(cr: &cairo::Context, fx: &Fonts, p: &Palette, icon: &str, solid: Option<Rgb>, title: &str, sub: &str) {
    let (ix, iy) = (PAD + 22.0, PAD + 22.0);
    let col = solid.unwrap_or(p.accent);
    x::set(cr, if solid.is_some() { col } else { col.mix(p.base, 0.8) });
    cr.arc(ix, iy, 22.0, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
    fx.big.draw_centered(cr, icon, ix, iy, if solid.is_some() { p.crust } else { col });
    // the Esc chip
    let (ew, _) = fx.small.measure(cr, "Esc");
    let (cw, _) = fx.small.measure(cr, "close");
    let cx = W - PAD - cw;
    fx.small.draw(cr, "close", cx, iy, p.overlay1);
    fill_rounded(cr, cx - ew - 18.0, iy - 10.0, ew + 12.0, 20.0, 5.0, p.surface0);
    fx.small.draw(cr, "Esc", cx - ew - 12.0, iy, p.subtext1);
    let tx = ix + 34.0;
    let room = cx - ew - 26.0 - tx;
    fx.bold.draw_clipped(cr, title, tx, iy - 9.0, room, p.text);
    fx.small.draw_clipped(cr, sub, tx, iy + 10.0, room, p.overlay1);
}

fn list_h(n: usize) -> f64 {
    TOP + n.clamp(1, MAX_ROWS) as f64 * ROW + 8.0 + FOOT
}

fn form_h(n: usize) -> f64 {
    TOP + n as f64 * FROW + 34.0 + 34.0 + 10.0 + FOOT
}

fn height(st: &St, p: &Palette) -> f64 {
    match &st.view {
        View::Form(f) => form_h(f.fields.len()),
        _ => list_h(rows(st, p).len()),
    }
}

fn head_of(st: &St, p: &Palette) -> (String, Option<Rgb>, String, String) {
    let now = c::now();
    match &st.view {
        View::Home => {
            let n = c::contexts().len();
            let sub = match c::active() {
                Some(a) => format!("{} running · {}", a.session, mins(a.minutes())),
                None if n == 0 => "In Normal · make a context for each part of your day".into(),
                None => format!("In Normal · {}", plural(n, "context", "contexts")),
            };
            (G_CTX.into(), Some(p.accent), "Contexts".into(), sub)
        }
        View::Ctx(name) => {
            let cx = c::context(name);
            let n = cx.as_ref().map(|x| c::sessions(x).len()).unwrap_or(0);
            let icon = cx.map(|x| x.s.icon).unwrap_or_else(|| G_CTX.into());
            (icon, None, name.clone(), format!("{} · ⏎ starts one", plural(n, "session", "sessions")))
        }
        View::Running => match c::active() {
            Some(a) => {
                let (d, s) = counts(&a);
                let since = chrono::DateTime::from_timestamp(a.started, 0).map(|t| t.with_timezone(&chrono::Local).format("%-H:%M").to_string()).unwrap_or_default();
                (a.icon.clone(), Some(p.accent), format!("{} › {}", a.context, a.session), format!("since {since} · {} · {}", plural(d, "download", "downloads"), plural(s, "screenshot", "screenshots")))
            }
            None => (G_CTX.into(), Some(p.accent), "No session".into(), String::new()),
        },
        View::Week => {
            let n = c::upcoming(now, 7).len();
            (G_WEEK.into(), None, "This week".into(), if n == 0 { "Give a session a schedule to see it here".into() } else { format!("{} · ⏎ starts one", plural(n, "class", "classes")) })
        }
        View::Form(f) => {
            let what = match (&f.ctx, &f.old) {
                (None, None) => "New context".to_string(),
                (None, Some(o)) => format!("{o} settings"),
                (Some(cx), None) => format!("New session in {cx}"),
                (Some(_), Some(o)) => format!("{o} settings"),
            };
            let sub = if f.ctx.is_some() { "Left empty: the context's" } else { "Sessions here start with these" };
            (if f.ctx.is_some() { G_PLAY.into() } else { G_GEAR.into() }, None, what, sub.into())
        }
        View::Remove { ctx, session, .. } => {
            let (title, sub) = match session {
                Some(s) => (format!("Remove {s}?"), format!("A session in {ctx}")),
                None => (format!("Remove {ctx}?"), "A context, with all its sessions".to_string()),
            };
            (G_TRASH.into(), None, title, sub)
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

fn draw(xc: &Xc, win: u32, gc: u32, st: &mut St, p: &Palette, fx: &Fonts, h: f64) -> Res<()> {
    let surf = render(st, p, fx, h)?;
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn render(st: &mut St, p: &Palette, fx: &Fonts, h: f64) -> Res<cairo::ImageSurface> {
    let surf = x::new_surface(W as u16, h as u16);
    st.chips.clear();
    {
        let cr = cairo::Context::new(&surf)?;
        x::panel_bg(&cr, W, h, p.base, p.surface1);
        x::set(&cr, p.lavender.mix(p.base, 0.35));
        cr.set_line_width(1.5);
        x::rounded(&cr, 0.75, 0.75, W - 1.5, h - 1.5, 12.0);
        cr.stroke()?;
        let (icon, solid, title, sub) = head_of(st, p);
        let is_remove = matches!(st.view, View::Remove { .. });
        header(&cr, fx, p, &icon, if is_remove { None } else { solid }, &title, &sub);
        let footer;
        if let View::Form(f) = &st.view {
            let f = f.clone();
            footer = draw_form(&cr, st, &f, p, fx, h);
        } else {
            let rs = rows(st, p);
            footer = draw_rows(&cr, st, &rs, p, fx);
        }
        let (text, col) = match &st.note {
            Some((t, c)) => (t.clone(), *c),
            None => (footer, p.overlay0),
        };
        let (tw, _) = fx.small.measure(&cr, &text);
        fx.small.draw_clipped(&cr, &text, ((W - tw) / 2.0).max(PAD), h - FOOT / 2.0 - 2.0, W - PAD * 2.0, col);
    }
    Ok(surf)
}

fn draw_rows(cr: &cairo::Context, st: &mut St, rs: &[Row], p: &Palette, fx: &Fonts) -> String {
    if rs.is_empty() {
        return "Esc close".into();
    }
    for (vi, (i, r)) in rs.iter().enumerate().skip(st.scroll).take(MAX_ROWS).enumerate() {
        let y = TOP + vi as f64 * ROW;
        let (x0, w) = (PAD - 6.0, W - PAD * 2.0 + 12.0);
        let on = i == st.sel;
        let hov = st.hover == Some(i);
        let danger = r.act == Act::Forever && st.armed && on;
        if danger {
            fill_rounded(cr, x0, y + 2.0, w, ROW - 4.0, 10.0, p.red.mix(p.base, 0.2));
        } else if on {
            fill_rounded(cr, x0, y + 2.0, w, ROW - 4.0, 10.0, p.surface0);
        } else if hov {
            fill_rounded(cr, x0, y + 2.0, w, ROW - 4.0, 10.0, p.surface0.mix(p.base, 0.5));
        }
        let (ix, iy) = (PAD + 16.0, y + ROW / 2.0);
        x::set(cr, r.color.mix(p.base, if on { 0.78 } else { 0.85 }));
        cr.arc(ix, iy, 16.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        fx.icon.draw_centered(cr, &r.icon, ix, iy, if on || hov { r.color } else { r.color.mix(p.overlay2, 0.35) });
        // number keys
        if vi < 9 {
            let d = (vi + 1).to_string();
            let (dw, _) = fx.small.measure(cr, &d);
            fx.small.draw(cr, &d, W - PAD - dw, iy, p.overlay0);
        }
        let mut right = W - PAD - 22.0;
        // Edit / Remove on the lit row
        if on && r.item.is_some() && !matches!(st.view, View::Remove { .. }) {
            for (label, chip) in [("Remove", Chip::Remove), ("Edit", Chip::Edit)] {
                let (lw, _) = fx.small.measure(cr, label);
                let cw = lw + 16.0;
                let cx = right - cw;
                let hot = st.hover == Some(i);
                fill_rounded(cr, cx, iy - 11.0, cw, 22.0, 9.0, if hot { p.surface1 } else { p.surface1.mix(p.surface0, 0.5) });
                fx.small.draw(cr, label, cx + 8.0, iy, if chip == Chip::Remove { p.red.mix(p.subtext1, 0.4) } else { p.subtext1 });
                st.chips.push((cx, iy - 11.0, cw, 22.0, chip));
                right = cx - 6.0;
            }
        } else if let Some((t, col)) = &r.tag {
            let (tw, _) = fx.small.measure(cr, t);
            fill_rounded(cr, right - tw - 14.0, iy - 10.0, tw + 14.0, 20.0, 10.0, col.mix(p.base, 0.75));
            fx.small.draw(cr, t, right - tw - 7.0, iy, *col);
            right -= tw + 20.0;
        }
        let tx = ix + 28.0;
        let room = right - tx - 6.0;
        let (tc, sc) = if danger { (p.crust, p.crust) } else { (if on { p.text } else { p.subtext1 }, r.sub_color.unwrap_or(p.overlay1)) };
        (if on { &fx.bold } else { &fx.font }).draw_clipped(cr, &r.title, tx, iy - 8.0, room, tc);
        fx.small.draw_clipped(cr, &r.sub, tx, iy + 10.0, room, sc);
    }
    // a scrollbar when it doesn't fit
    if rs.len() > MAX_ROWS {
        let track = MAX_ROWS as f64 * ROW;
        let bh = (track * MAX_ROWS as f64 / rs.len() as f64).max(24.0);
        let by = TOP + (track - bh) * st.scroll as f64 / (rs.len() - MAX_ROWS) as f64;
        fill_rounded(cr, W - 7.0 - 3.0, by, 3.0, bh, 1.5, p.surface2);
    }
    let sel = rs.get(st.sel);
    match &st.view {
        View::Home => "j k · ⏎ open · n new · e edit · x remove · w week · q close".into(),
        View::Ctx(_) => match sel.map(|r| &r.act) {
            Some(Act::Start(..)) => "⏎ start · n new · e edit · x remove · h back".into(),
            _ => "j k · ⏎ choose · n new session · h back".into(),
        },
        View::Running => "⏎ choose · e end · n notes · c Claude · o folder · s switch · q".into(),
        View::Week => if rs.len() > 1 { "j k · ⏎ start · h back".into() } else { "Nothing scheduled · h back".into() },
        View::Remove { .. } => if st.armed { "⏎ again deletes it · Esc keeps it".into() } else { "⏎ choose · Esc back".into() },
        View::Form(_) => String::new(),
    }
}

fn draw_form(cr: &cairo::Context, st: &mut St, f: &Form, p: &Palette, fx: &Fonts, h: f64) -> String {
    let label_w = 170.0;
    let vx = PAD + label_w;
    let vw = W - PAD - vx;
    for (i, fl) in f.fields.iter().enumerate() {
        let y = TOP + i as f64 * FROW;
        let cy = y + FROW / 2.0;
        let on = i == st.sel;
        if on {
            fill_rounded(cr, PAD - 6.0, y + 1.0, W - PAD * 2.0 + 12.0, FROW - 2.0, 10.0, p.surface0);
        } else if st.hover == Some(i) {
            fill_rounded(cr, PAD - 6.0, y + 1.0, W - PAD * 2.0 + 12.0, FROW - 2.0, 10.0, p.surface0.mix(p.base, 0.5));
        }
        (if on { &fx.bold } else { &fx.font }).draw_clipped(cr, fl.label, PAD + 4.0, cy, label_w - 12.0, if on { p.text } else { p.subtext1 });
        match &fl.kind {
            FKind::Text { value, placeholder } => {
                let editing = on && st.editing;
                let fh = 28.0;
                fill_rounded(cr, vx, cy - fh / 2.0, vw, fh, fh / 2.0, p.mantle);
                // the edge: accent while typing, a quiet line otherwise
                x::set(cr, if editing { p.accent } else { p.surface1 });
                cr.set_line_width(if editing { 1.5 } else { 1.0 });
                x::rounded(cr, vx + 0.75, cy - fh / 2.0 + 0.75, vw - 1.5, fh - 1.5, fh / 2.0 - 0.75);
                let _ = cr.stroke();
                if value.is_empty() && !editing {
                    fx.font.draw_clipped(cr, placeholder, vx + 12.0, cy, vw - 24.0, p.overlay0);
                } else {
                    // the end of a long value stays in sight while typing
                    let (tw, _) = fx.font.measure(cr, value);
                    let room = vw - 26.0;
                    cr.save().ok();
                    cr.rectangle(vx + 10.0, cy - fh / 2.0, room + 2.0, fh);
                    cr.clip();
                    let x0 = if editing && tw > room { vx + 12.0 - (tw - room) } else { vx + 12.0 };
                    if editing || tw <= room {
                        fx.font.draw(cr, value, x0, cy, p.text);
                    } else {
                        fx.font.draw_clipped(cr, value, x0, cy, room, p.text);
                    }
                    cr.restore().ok();
                    if editing {
                        fill_rounded(cr, (x0 + tw + 1.0).min(vx + vw - 12.0), cy - 8.0, 2.0, 16.0, 1.0, p.accent);
                    }
                }
            }
            FKind::Toggle(v) => {
                let label = if *v { "On" } else { "Off" };
                let (tw, th) = (36.0, 20.0);
                let tx = vx + vw - tw;
                fill_rounded(cr, tx, cy - th / 2.0, tw, th, th / 2.0, if *v { p.accent } else { p.surface1 });
                x::set(cr, if *v { p.crust } else { p.overlay2 });
                cr.arc(if *v { tx + tw - th / 2.0 } else { tx + th / 2.0 }, cy, th / 2.0 - 3.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                fx.small.draw(cr, label, tx - fx.small.measure(cr, label).0 - 10.0, cy, p.overlay1);
            }
            FKind::Tri { value, inherited } => {
                let ctxs = format!("Context's ({})", if *inherited { "on" } else { "off" });
                let i = match value {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                segmented(cr, fx, p, &[&ctxs, "On", "Off"], i, vx, vw, cy);
            }
            FKind::Icon(sel) => {
                let n = c::ICONS.len();
                let step = vw / n as f64;
                for (k, (g, _)) in c::ICONS.iter().enumerate() {
                    let gx = vx + step * k as f64 + step / 2.0;
                    if k == *sel {
                        x::set(cr, p.accent.mix(p.base, 0.7));
                        cr.arc(gx, cy, step / 2.0 + 1.0, 0.0, std::f64::consts::TAU);
                        let _ = cr.fill();
                    }
                    fx.font.draw_centered(cr, g, gx, cy, if k == *sel { p.accent } else { p.overlay1 });
                }
            }
        }
    }
    // Cancel · Save
    // the lit field's hint, full width, then the buttons
    let hint = f.fields.get(st.sel).map(|fl| fl.hint).unwrap_or("");
    fx.small.draw_clipped(cr, hint, PAD + 4.0, TOP + f.fields.len() as f64 * FROW + 14.0, W - PAD * 2.0 - 8.0, p.overlay1);
    let by = TOP + f.fields.len() as f64 * FROW + 34.0;
    let bw = 100.0;
    let n = f.fields.len();
    for (k, (label, chip)) in [("Cancel", Chip::Cancel), ("Save", Chip::Save)].into_iter().enumerate() {
        let bx = W - PAD - bw * (2 - k) as f64 - 8.0 * (1 - k) as f64;
        let focused = st.sel == n + k;
        let primary = chip == Chip::Save;
        let (bg, fg) = match (primary, focused) {
            (true, true) => (p.accent.mix(p.text, 0.12), p.crust),
            (true, false) => (p.accent, p.crust),
            (false, true) => (p.surface1, p.text),
            (false, false) => (p.surface0, p.subtext0),
        };
        fill_rounded(cr, bx, by, bw, 34.0, 10.0, bg);
        if focused {
            x::set(cr, if primary { p.accent } else { p.overlay1 });
            cr.set_line_width(1.5);
            x::rounded(cr, bx - 3.0, by - 3.0, bw + 6.0, 40.0, 13.0);
            let _ = cr.stroke();
        }
        let ff = if primary { &fx.bold } else { &fx.font };
        let (lw, _) = ff.measure(cr, label);
        ff.draw(cr, label, bx + (bw - lw) / 2.0, by + 17.0, fg);
        st.chips.push((bx, by, bw, 34.0, chip));
    }
    let _ = h;
    match f.fields.get(st.sel).map(|fl| &fl.kind) {
        Some(FKind::Text { .. }) if st.editing => "typing · ⏎ done · Ctrl+V paste · Ctrl+U clear".into(),
        Some(FKind::Text { .. }) => "j k · ⏎ or i type · Ctrl+S save · Esc cancel".into(),
        Some(_) => "j k · h l or ⏎ change · Ctrl+S save · Esc cancel".into(),
        None => "h l · ⏎ press · Esc cancel".into(),
    }
}

fn segmented(cr: &cairo::Context, fx: &Fonts, p: &Palette, opts: &[&str], sel: usize, vx: f64, vw: f64, cy: f64) {
    let widths: Vec<f64> = opts.iter().map(|o| fx.small.measure(cr, o).0 + 18.0).collect();
    let total: f64 = widths.iter().sum::<f64>() + 4.0;
    let mut x0 = vx + vw - total;
    fill_rounded(cr, x0, cy - 13.0, total, 26.0, 9.0, p.mantle);
    x0 += 2.0;
    for (k, (o, w)) in opts.iter().zip(&widths).enumerate() {
        if k == sel {
            fill_rounded(cr, x0, cy - 11.0, *w, 22.0, 7.0, p.accent);
        }
        fx.small.draw(cr, o, x0 + 9.0, cy, if k == sel { p.crust } else { p.subtext0 });
        x0 += w;
    }
}

// ------------------------------------------------------------------ running it

enum Out {
    Stay,
    Close,
    /// Close the menu, then do this.
    Then(Box<dyn FnOnce()>),
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let fx = Fonts { bold: font.bold(), small: font.sized(0.88), icon: font.sized(1.2), big: font.sized(1.5), font };
    let mut st = St { view: if c::active().is_some() { View::Running } else { View::Home }, sel: 0, scroll: 0, hover: None, editing: false, armed: false, note: None, chips: vec![] };
    let _ = std::fs::create_dir_all(c::root());
    let mut h = height(&st, &p);
    let mut rect = crate::place(&xc, args, W as u16, h as u16);
    let (win, gc) = xc.popup(rect, "dusk contexts")?;
    let keymap = Keymap::load(&xc)?;
    draw(&xc, win, gc, &mut st, &p, &fx, h)?;
    let mut then: Option<Box<dyn FnOnce()>> = None;
    loop {
        let ev = xc.conn.wait_for_event()?;
        let out = match ev {
            Event::Expose(_) => Out::Stay,
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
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
                let hv = hit(&st, &p, e.event_x as f64, e.event_y as f64);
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
        draw(&xc, win, gc, &mut st, &p, &fx, h)?;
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
    if !(0.0..=W).contains(&x) || y < TOP {
        return None;
    }
    match &st.view {
        View::Form(f) => {
            let i = ((y - TOP) / FROW).floor() as usize;
            (i < f.fields.len()).then_some(i)
        }
        _ => {
            let i = ((y - TOP) / ROW).floor() as usize;
            let n = rows(st, p).len();
            (i < MAX_ROWS && st.scroll + i < n).then_some(st.scroll + i)
        }
    }
}

fn go(st: &mut St, v: View) {
    st.view = v;
    st.sel = 0;
    st.scroll = 0;
    st.hover = None;
    st.editing = false;
    st.armed = false;
}

/// One level up.
fn back(st: &mut St) -> Out {
    let up = match &st.view {
        View::Home if c::active().is_some() => Some(View::Running),
        View::Home | View::Running => None,
        View::Ctx(_) | View::Week => Some(View::Home),
        View::Form(f) => Some((*f.back).clone()),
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
                st.sel = c::contexts().iter().position(|x| x.name == n).map_or(0, |i| i + 1 + c::active().is_some() as usize);
            }
            Out::Stay
        }
        None => Out::Close,
    }
}

fn clamp(st: &mut St, n: usize) {
    st.sel = st.sel.min(n.saturating_sub(1));
    if st.sel < st.scroll {
        st.scroll = st.sel;
    } else if st.sel >= st.scroll + MAX_ROWS {
        st.scroll = st.sel + 1 - MAX_ROWS;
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
        Act::Back => return back(st),
        Act::Running => go(st, View::Running),
        Act::Switch => go(st, View::Home),
        Act::Start(cx, s) => return Out::Then(Box::new(move || start_and_tell(&cx, &s))),
        Act::End => return Out::Then(Box::new(end_and_tell)),
        Act::Notes => return Out::Then(Box::new(|| dusk_core::sys::spawn("dusk-notes"))),
        Act::Claude => {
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
fn edit_or_remove(st: &mut St, p: &Palette, chip: Chip) -> Out {
    let rs = rows(st, p);
    let Some((cx, sess)) = rs.get(st.sel).and_then(|r| r.item.clone()) else { return Out::Stay };
    let here = st.view.clone();
    match chip {
        Chip::Edit => match &sess {
            Some(s) => go(st, View::Form(session_form(&cx, Some(s), here))),
            None => go(st, View::Form(ctx_form(Some(&cx), here))),
        },
        _ => {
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
    let rs = rows(st, p);
    let n = rs.len();
    let in_list = matches!(st.view, View::Home | View::Ctx(_));
    if !matches!(k, Key::Enter | Key::Char(' ' | 'l') | Key::Right) {
        st.armed = false;
    }
    match k {
        Key::Escape | Key::Char('q') => return back(st),
        Key::Char('h') | Key::Left | Key::Backspace => {
            if !matches!(st.view, View::Home | View::Running) {
                return back(st);
            }
        }
        Key::Char('j') | Key::Down | Key::Tab => st.sel = (st.sel + 1) % n.max(1),
        Key::Char('k') | Key::Up => st.sel = (st.sel + n.max(1) - 1) % n.max(1),
        Key::Char('g') | Key::Home => st.sel = 0,
        Key::Char('G') | Key::End => st.sel = n.saturating_sub(1),
        Key::Char('d') if ctrl => st.sel = (st.sel + MAX_ROWS / 2).min(n.saturating_sub(1)),
        Key::Char('u') if ctrl => st.sel = st.sel.saturating_sub(MAX_ROWS / 2),
        Key::PageDown => st.sel = (st.sel + MAX_ROWS / 2).min(n.saturating_sub(1)),
        Key::PageUp => st.sel = st.sel.saturating_sub(MAX_ROWS / 2),
        Key::Enter | Key::Char(' ' | 'l') | Key::Right => {
            if let Some(r) = rs.get(st.sel) {
                return act(st, p, r.act.clone());
            }
        }
        Key::Char(d @ '1'..='9') => {
            let i = st.scroll + (d as usize - '1' as usize);
            if let Some(r) = rs.get(i) {
                st.sel = i;
                return act(st, p, r.act.clone());
            }
        }
        Key::Char('n') if in_list => {
            let a = match &st.view {
                View::Ctx(cx) => Act::NewSession(cx.clone()),
                _ => Act::NewCtx,
            };
            return act(st, p, a);
        }
        Key::Char('w') if matches!(st.view, View::Home) => return act(st, p, Act::Week),
        Key::Char('e') if in_list => return edit_or_remove(st, p, Chip::Edit),
        Key::Char('x') if in_list => return edit_or_remove(st, p, Chip::Remove),
        // the running session's own letters
        Key::Char('e') if matches!(st.view, View::Running) => return act(st, p, Act::End),
        Key::Char('o') if matches!(st.view, View::Running) => return act(st, p, Act::OpenFolder),
        Key::Char('s') if matches!(st.view, View::Running) => return act(st, p, Act::Switch),
        Key::Char('n') if matches!(st.view, View::Running) => return act(st, p, Act::Notes),
        Key::Char('c') if matches!(st.view, View::Running) && Config::load().notes.claude_ready() => return act(st, p, Act::Claude),
        _ => return Out::Stay,
    }
    clamp(st, n);
    Out::Stay
}

fn click(st: &mut St, p: &Palette, x: f64, y: f64, button: u8) -> Out {
    // chips first (Edit / Remove on a row, Cancel / Save)
    let chip = st.chips.iter().find(|(cx, cy, cw, ch, _)| x >= *cx && x <= cx + cw && y >= *cy && y <= cy + ch).map(|c| c.4);
    if button == 1 {
        match chip {
            Some(Chip::Edit | Chip::Remove) => return edit_or_remove(st, p, chip.unwrap()),
            Some(Chip::Cancel) => return back(st),
            Some(Chip::Save) => return form_save(st, p),
            None => {}
        }
    }
    let Some(i) = hit(st, p, x, y) else { return Out::Stay };
    if let View::Form(_) = st.view {
        st.sel = i;
        st.editing = false;
        if button == 1 {
            return form_change(st, p, true);
        }
        if button == 3 {
            return form_change(st, p, false);
        }
        return Out::Stay;
    }
    st.sel = i;
    let rs = rows(st, p);
    match button {
        1 => rs.get(i).map(|r| r.act.clone()).map_or(Out::Stay, |a| act(st, p, a)),
        // right-click: edit it
        3 => edit_or_remove(st, p, Chip::Edit),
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
        return back(st);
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
        Key::Escape | Key::Char('q') => return back(st),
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

// ------------------------------------------------------------------ naming a screenshot

/// "Name this screenshot": a small box over the screen with the picture in it. The name
/// typed (None: Esc or nothing typed, the time is used).
pub fn ask_label(xc: &Xc, cfg: &Config, session: &str, shot: &cairo::ImageSurface) -> Res<Option<String>> {
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let fx = Fonts { bold: font.bold(), small: font.sized(0.88), icon: font.sized(1.2), big: font.sized(1.5), font };
    let (sw, sh) = (shot.width() as f64, shot.height() as f64);
    let tw = W - PAD * 2.0;
    let th = (tw * sh / sw.max(1.0)).min(220.0);
    let h = TOP + th + 14.0 + 40.0 + FOOT;
    let mon = xc.primary_monitor();
    let rect = x::Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.6) as i16, w: W as u16, h: h as u16 };
    let (win, gc) = xc.popup(rect, "dusk screenshot name")?;
    let keymap = Keymap::load(xc)?;
    let mut typed = String::new();
    let draw = |typed: &str| -> Res<()> {
        let surf = x::new_surface(W as u16, h as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            x::panel_bg(&cr, W, h, p.base, p.surface1);
            x::set(&cr, p.lavender.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, W - 1.5, h - 1.5, 12.0);
            cr.stroke()?;
            header(&cr, &fx, &p, G_CAMERA, Some(p.accent), "Name this screenshot", &format!("{session} · copied to the clipboard"));
            // the picture, fitted
            let s = (tw / sw).min(th / sh);
            let (dw, dh) = (sw * s, sh * s);
            let (dx, dy) = (PAD + (tw - dw) / 2.0, TOP);
            fill_rounded(&cr, PAD, TOP, tw, th, 10.0, p.mantle);
            cr.save()?;
            x::rounded(&cr, dx, dy, dw, dh, 8.0);
            cr.clip();
            cr.translate(dx, dy);
            cr.scale(s, s);
            cr.set_source_surface(shot, 0.0, 0.0)?;
            cr.source().set_filter(cairo::Filter::Good);
            cr.paint()?;
            cr.restore()?;
            // the name
            let fy = TOP + th + 14.0;
            let fh = 38.0;
            fill_rounded(&cr, PAD, fy, tw, fh, fh / 2.0, p.mantle);
            x::set(&cr, p.accent);
            cr.set_line_width(1.5);
            x::rounded(&cr, PAD + 0.75, fy + 0.75, tw - 1.5, fh - 1.5, fh / 2.0 - 0.75);
            cr.stroke()?;
            if typed.is_empty() {
                fx.font.draw(&cr, &c::shot_name(session), PAD + 18.0, fy + fh / 2.0, p.overlay0);
            }
            let w = fx.font.draw_clipped(&cr, typed, PAD + 18.0, fy + fh / 2.0, tw - 40.0, p.text);
            fill_rounded(&cr, PAD + 19.0 + w, fy + fh / 2.0 - 9.0, 2.0, 18.0, 1.0, p.accent);
            let keys = "type a name · ⏎ save · Esc: the time as its name";
            let (kw, _) = fx.small.measure(&cr, keys);
            fx.small.draw(&cr, keys, (W - kw) / 2.0, h - FOOT / 2.0 - 2.0, p.overlay0);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    draw(&typed)?;
    let mut name = None;
    loop {
        match xc.conn.wait_for_event()? {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                match k {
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
        let p = cfg.palette();
        let font = Font::new(&cfg.font);
        let fx = Fonts { bold: font.bold(), small: font.sized(0.88), icon: font.sized(1.2), big: font.sized(1.5), font };
        let mut st = St { view: View::Home, sel: 0, scroll: 0, hover: None, editing: false, armed: false, note: None, chips: vec![] };
        let mut snap = |st: &mut St, name: &str| {
            let h = height(st, &p);
            let s = render(st, &p, &fx, h).unwrap();
            s.write_to_png(&mut std::fs::File::create(dir.join(format!("{name}.png"))).unwrap()).unwrap();
        };
        snap(&mut st, "1-home");
        go(&mut st, View::Ctx("College".into()));
        snap(&mut st, "2-context");
        key(&mut st, &p, Key::Char('j'), false);
        snap(&mut st, "3-context-sel");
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
        st.sel = 1;
        key(&mut st, &p, Key::Char('x'), false);
        key(&mut st, &p, Key::Char('j'), false);
        key(&mut st, &p, Key::Enter, false);
        snap(&mut st, "8-remove-armed");
        if c::active().is_some() {
            go(&mut st, View::Running);
            snap(&mut st, "9-running");
        }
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
        let mut st = St { view: View::Form(Form { ctx: Some("C".into()), old: None, fields: vec![Field { label: "x", hint: "", kind: FKind::Tri { value: None, inherited: false } }], back: Box::new(View::Home) }), sel: 0, scroll: 0, hover: None, editing: false, armed: false, note: None, chips: vec![] };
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
