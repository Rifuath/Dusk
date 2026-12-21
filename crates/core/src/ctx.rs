//! Contexts and sessions (`dusk-pick ctx`, the bar's context module, screenshots).
//!
//! A **context** is a folder in ~/Context (College, Work); a **session** is a folder inside
//! it (Mathematics), started again every class. With no session running you're in
//! **Normal**: your usual folders, nothing moved. Starting a session makes today's folder
//! (`09_Dec_2026/`); ending it makes a PDF of the day's screenshots. Workspaces are left as
//! they are. The folders are the list; each keeps its settings in a hidden file
//! (`.context`, `.session`).
//!
//! Files: your folders stay as they are. While a session runs, a new file saved into your
//! home, Downloads, Desktop, Documents, Pictures, Videos or Music (a download, a browser's
//! “Save image as”, wherever its dialog was) moves into today's folder; screenshots other
//! tools put in ~/Pictures/Screenshots go to its `Screenshots/` (`watch`, run by the bar).
//! Only files made during the session move: a name that was already there when it started
//! stays, even when an editor saves it as a new file. Files saved in a subfolder of those
//! folders (home: only its top) move too, into the same subfolder of today's folder; a
//! folder made during the session is removed once its files have moved. Hidden folders,
//! projects (a folder holding `.git`), ~/Context and ~/Dev are never touched.
//! Dusk's own screenshots go straight to `Screenshots/`. Nothing moves back at the end. A
//! session left running (a crash, a reboot) is ended at login.

use crate::config::home;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Icons a context can have in the bar (Nerd Font glyphs) and what they're called.
pub const ICONS: &[(&str, &str)] = &[
    ("\u{f0474}", "school"),
    ("\u{f00d6}", "work"),
    ("\u{f00ba}", "book"),
    ("\u{f0169}", "code"),
    ("\u{f02dc}", "home"),
    ("\u{f0093}", "lab"),
    ("\u{f0387}", "music"),
    ("\u{f03d8}", "art"),
    ("\u{f0100}", "camera"),
    ("\u{f05ca}", "language"),
    ("\u{f01e7}", "world"),
    ("\u{f0849}", "people"),
    ("\u{f0128}", "numbers"),
    ("\u{f02d1}", "heart"),
];

pub fn root() -> PathBuf {
    home().join("Context")
}

/// Where removed contexts and sessions go (hidden, so it's not a context itself).
pub fn archive_dir() -> PathBuf {
    root().join(".archive")
}

// ------------------------------------------------------------------ settings

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CtxSettings {
    /// A Nerd Font glyph from ICONS (or any text, an emoji).
    pub icon: String,
    /// New sessions: ask for a name after each screenshot.
    pub shot_label: bool,
    /// New sessions: a PDF of the day's screenshots when a session ends.
    pub pdf: bool,
    /// New downloads move into the day's folder (sorted by kind) while a session runs.
    pub downloads: bool,
    /// Screenshots go to the day's folder while a session runs.
    pub screenshots: bool,
    /// A reminder 5 minutes before a scheduled session, and "End it?" when it's over.
    pub reminders: bool,
}

impl Default for CtxSettings {
    fn default() -> Self {
        CtxSettings { icon: ICONS[0].0.into(), shot_label: false, pdf: true, downloads: true, screenshots: true, reminders: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessSettings {
    /// "Mon Wed 9:00-10:30; Fri 14:00-15:00" (see `parse_schedule`).
    pub schedule: String,
    /// Unset = the context's.
    pub shot_label: Option<bool>,
    pub pdf: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub name: String,
    pub dir: PathBuf,
    pub s: CtxSettings,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub ctx: String,
    pub name: String,
    pub dir: PathBuf,
    pub s: SessSettings,
}

impl Session {
    pub fn slots(&self) -> Vec<Slot> {
        parse_schedule(&self.s.schedule).unwrap_or_default()
    }
    pub fn shot_label(&self, c: &Context) -> bool {
        self.s.shot_label.unwrap_or(c.s.shot_label)
    }
    pub fn pdf(&self, c: &Context) -> bool {
        self.s.pdf.unwrap_or(c.s.pdf)
    }
    /// The days it was started, newest first.
    pub fn days(&self) -> Vec<NaiveDate> {
        let mut v: Vec<NaiveDate> = subdirs(&self.dir).iter().filter_map(|d| parse_day(&file_name(d))).collect();
        v.sort_by(|a, b| b.cmp(a));
        v
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Folders in `dir`, not hidden, by name.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir() && !file_name(p).starts_with('.')).collect();
    v.sort_by_key(|p| file_name(p).to_lowercase());
    v
}

fn read_toml<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    fs::read_to_string(p).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
}

fn write_toml<T: Serialize>(p: &Path, v: &T) -> Result<(), String> {
    let s = toml::to_string_pretty(v).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("new");
    fs::write(&tmp, s).and_then(|_| fs::rename(&tmp, p)).map_err(|e| format!("Couldn't save {}: {e}", p.display()))
}

/// ~/Context/Notes: notes written in Normal (not a context).
pub const NOTES_DIR: &str = "Notes";

pub fn contexts() -> Vec<Context> {
    subdirs(&root()).into_iter().filter(|d| file_name(d) != NOTES_DIR).map(|dir| Context { name: file_name(&dir), s: read_toml(&dir.join(".context")), dir }).collect()
}

pub fn context(name: &str) -> Option<Context> {
    contexts().into_iter().find(|c| c.name == name)
}

pub fn sessions(c: &Context) -> Vec<Session> {
    subdirs(&c.dir).into_iter().map(|dir| Session { ctx: c.name.clone(), name: file_name(&dir), s: read_toml(&dir.join(".session")), dir }).collect()
}

pub fn session(ctx: &str, name: &str) -> Option<(Context, Session)> {
    let c = context(ctx)?;
    let s = sessions(&c).into_iter().find(|s| s.name == name)?;
    Some((c, s))
}

/// A name for a folder: not empty, no "/", not hidden.
pub fn check_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Give it a name".into());
    }
    if n.contains('/') || n.starts_with('.') || n.chars().any(|c| c.is_control()) {
        return Err("A name can't have “/” or start with “.”".into());
    }
    if n == NOTES_DIR {
        return Err("“Notes” is where Normal's notes live; pick another name".into());
    }
    if n.chars().count() > 60 {
        return Err("That name is too long (60 letters at most)".into());
    }
    Ok(n.to_string())
}

/// Save a context: a new one (`old` None) or one renamed and/or changed.
pub fn save_context(old: Option<&str>, name: &str, s: &CtxSettings) -> Result<(), String> {
    let name = check_name(name)?;
    let dir = root().join(&name);
    move_folder(old.map(|o| root().join(o)), &dir, active().is_some_and(|a| Some(a.context.as_str()) == old && old != Some(&name)))?;
    write_toml(&dir.join(".context"), s)
}

pub fn save_session(ctx: &str, old: Option<&str>, name: &str, s: &SessSettings) -> Result<(), String> {
    let name = check_name(name)?;
    if !s.schedule.trim().is_empty() {
        parse_schedule(&s.schedule)?;
    }
    let cdir = root().join(ctx);
    let dir = cdir.join(&name);
    let running = active().is_some_and(|a| a.context == ctx && Some(a.session.as_str()) == old && old != Some(&name));
    move_folder(old.map(|o| cdir.join(o)), &dir, running)?;
    write_toml(&dir.join(".session"), s)
}

/// Make `to` (new) or rename `from` to it.
fn move_folder(from: Option<PathBuf>, to: &Path, running: bool) -> Result<(), String> {
    match from {
        Some(f) if f == to => Ok(()),
        Some(_) if running => Err("End the session before renaming it".into()),
        Some(_) if to.exists() => Err(format!("“{}” is already there", file_name(to))),
        Some(f) => fs::rename(&f, to).map_err(|e| format!("Couldn't rename: {e}")),
        None if to.exists() => Err(format!("“{}” is already there", file_name(to))),
        None => fs::create_dir_all(to).map_err(|e| format!("Couldn't make {}: {e}", to.display())),
    }
}

/// Remove a context (`session` None) or a session: to the archive (kept) or for good.
pub fn remove(ctx: &str, session: Option<&str>, forever: bool) -> Result<(), String> {
    if let Some(a) = active() {
        if a.context == ctx && session.is_none_or(|s| s == a.session) {
            return Err("End the session first".into());
        }
    }
    let rel = match session {
        Some(s) => Path::new(ctx).join(s),
        None => PathBuf::from(ctx),
    };
    let dir = root().join(&rel);
    if !dir.is_dir() {
        return Err("It's not there any more".into());
    }
    if forever {
        return fs::remove_dir_all(&dir).map_err(|e| format!("Couldn't delete it: {e}"));
    }
    let mut to = archive_dir().join(&rel);
    let mut n = 2;
    while to.exists() {
        to = archive_dir().join(format!("{} ({n})", rel.display()));
        n += 1;
    }
    fs::create_dir_all(to.parent().unwrap_or(&archive_dir())).map_err(|e| e.to_string())?;
    fs::rename(&dir, &to).map_err(|e| format!("Couldn't move it to the archive: {e}"))
}

// ------------------------------------------------------------------ schedule

/// One class a week: `day` 0 = Monday, times in minutes after midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub day: u8,
    pub start: u16,
    pub end: u16,
}

pub const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn parse_time(s: &str) -> Option<u16> {
    let s = s.trim().to_lowercase();
    let (s, pm) = match (s.strip_suffix("pm"), s.strip_suffix("am")) {
        (Some(t), _) => (t.trim().to_string(), Some(true)),
        (_, Some(t)) => (t.trim().to_string(), Some(false)),
        _ => (s, None),
    };
    let (h, m) = match s.split_once([':', '.']) {
        Some((h, m)) => (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?),
        None => (s.parse::<u16>().ok()?, 0),
    };
    let h = match pm {
        Some(true) if h < 12 => h + 12,
        Some(false) if h == 12 => 0,
        _ => h,
    };
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// "Mon Wed 9:00-10:30; Fri 14:00-15:00", "weekdays 8-9", "every day 7pm-8pm", "Tuesday 9.15–10".
pub fn parse_schedule(s: &str) -> Result<Vec<Slot>, String> {
    let mut out = vec![];
    for part in s.split([';', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let mut days: Vec<u8> = vec![];
        let mut times = None;
        for w in part.split([' ', ',']).map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()) {
            let w = w.as_str();
            if let Some((a, b)) = w.split_once(['-', '–', '—']) {
                let (Some(a), Some(b)) = (parse_time(a), parse_time(b)) else { return Err(format!("“{w}” isn't a time like 9:00-10:30")) };
                if b <= a {
                    return Err(format!("“{w}” ends before it starts"));
                }
                times = Some((a, b));
            } else if matches!(w, "every" | "and" | "&" | "on" | "at") {
            } else if matches!(w, "daily" | "everyday" | "day" | "days") {
                days.extend(0..7);
            } else if w == "weekdays" {
                days.extend(0..5);
            } else if matches!(w, "weekends" | "weekend") {
                days.extend(5..7);
            } else if let Some(d) = DAYS.iter().position(|d| w.len() >= 2 && (d.to_lowercase().starts_with(w) || w.starts_with(&d.to_lowercase()))) {
                days.push(d as u8);
            } else {
                return Err(format!("“{w}” isn't a day or a time (try “Wed 9:00-10:30”)"));
            }
        }
        let Some((start, end)) = times else { return Err(format!("“{part}” needs a time, like 9:00-10:30")) };
        if days.is_empty() {
            return Err(format!("“{part}” needs a day, like Wed"));
        }
        days.sort();
        days.dedup();
        out.extend(days.into_iter().map(|day| Slot { day, start, end }));
    }
    Ok(out)
}

pub fn fmt_time(m: u16) -> String {
    format!("{}:{:02}", m / 60, m % 60)
}

/// "Mon, Wed 9:00–10:30 · Fri 14:00–15:00"
pub fn fmt_slots(slots: &[Slot]) -> String {
    let mut groups: Vec<(u16, u16, Vec<u8>)> = vec![];
    for s in slots {
        match groups.iter_mut().find(|g| g.0 == s.start && g.1 == s.end) {
            Some(g) => g.2.push(s.day),
            None => groups.push((s.start, s.end, vec![s.day])),
        }
    }
    groups
        .iter()
        .map(|(a, b, d)| {
            let days = if d.len() == 7 { "Every day".to_string() } else if *d == [0, 1, 2, 3, 4] { "Weekdays".to_string() } else { d.iter().map(|d| DAYS[*d as usize]).collect::<Vec<_>>().join(", ") };
            format!("{days} {}–{}", fmt_time(*a), fmt_time(*b))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One class time as the schedule picker shows it: the days it's on and its hours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Times {
    pub days: [bool; 7],
    pub start: u16,
    pub end: u16,
}

impl Default for Times {
    fn default() -> Self {
        Times { days: [false; 7], start: 9 * 60, end: 10 * 60 + 30 }
    }
}

impl Times {
    /// "Weekdays", "Every day", "Mon, Wed", "No day yet"
    pub fn days_text(&self) -> String {
        let on: Vec<usize> = (0..7).filter(|d| self.days[*d]).collect();
        match on.as_slice() {
            [] => "No day yet".into(),
            [0, 1, 2, 3, 4, 5, 6] => "Every day".into(),
            [0, 1, 2, 3, 4] => "Weekdays".into(),
            [5, 6] => "Weekends".into(),
            d => d.iter().map(|d| DAYS[*d]).collect::<Vec<_>>().join(", "),
        }
    }
}

/// Slots grouped by their hours (one card each in the picker).
pub fn group_slots(slots: &[Slot]) -> Vec<Times> {
    let mut out: Vec<Times> = vec![];
    for s in slots {
        match out.iter_mut().find(|t| t.start == s.start && t.end == s.end) {
            Some(t) => t.days[s.day as usize] = true,
            None => {
                let mut t = Times { days: [false; 7], start: s.start, end: s.end };
                t.days[s.day as usize] = true;
                out.push(t);
            }
        }
    }
    out
}

/// The picker's class times as the schedule text ("Mon Wed 9:00-10:30; Fri 14:00-15:00").
/// Times without a day are left out.
pub fn schedule_text(times: &[Times]) -> String {
    times
        .iter()
        .filter(|t| t.days.iter().any(|d| *d))
        .map(|t| {
            let days = match t.days_text().as_str() {
                "Every day" => "daily".to_string(),
                "Weekdays" => "weekdays".to_string(),
                "Weekends" => "weekends".to_string(),
                _ => (0..7).filter(|d| t.days[*d]).map(|d| DAYS[d]).collect::<Vec<_>>().join(" "),
            };
            format!("{days} {}-{}", fmt_time(t.start), fmt_time(t.end))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// A scheduled class on a date.
#[derive(Clone, Debug, PartialEq)]
pub struct Upcoming {
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub ctx: String,
    pub session: String,
    pub icon: String,
    pub reminders: bool,
}

/// Scheduled classes that haven't ended yet, from `now` over the next `days` days, soonest first.
pub fn upcoming(now: NaiveDateTime, days: i64) -> Vec<Upcoming> {
    let mut v = vec![];
    for c in contexts() {
        for s in sessions(&c) {
            for slot in s.slots() {
                for i in 0..=days {
                    let date = now.date() + chrono::Duration::days(i);
                    if date.weekday().num_days_from_monday() as u8 != slot.day {
                        continue;
                    }
                    let at = |m: u16| date.and_hms_opt((m / 60) as u32, (m % 60) as u32, 0).unwrap_or_default();
                    let (start, end) = (at(slot.start), at(slot.end));
                    if end > now && start < now + chrono::Duration::days(days) {
                        v.push(Upcoming { start, end, ctx: c.name.clone(), session: s.name.clone(), icon: c.s.icon.clone(), reminders: c.s.reminders });
                    }
                }
            }
        }
    }
    v.sort_by(|a, b| a.start.cmp(&b.start).then(a.session.cmp(&b.session)));
    v
}

/// Its class is on now (or starts within 30 minutes).
pub fn is_due(u: &Upcoming, now: NaiveDateTime) -> bool {
    now >= u.start - chrono::Duration::minutes(30) && now < u.end
}

pub fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

// ------------------------------------------------------------------ days

/// "09_Dec_2026"
pub fn day_name(d: NaiveDate) -> String {
    d.format("%d_%b_%Y").to_string()
}

/// A day folder's date ("09_Dec_2026"; "9 Dec 2026" from before).
pub fn parse_day(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%d_%b_%Y").or_else(|_| NaiveDate::parse_from_str(s, "%d %b %Y")).ok()
}

/// "today", "yesterday", "Mon 8 Dec", "8 Dec 2025"
pub fn when(d: NaiveDate, today: NaiveDate) -> String {
    let ago = (today - d).num_days();
    match ago {
        0 => "today".into(),
        1 => "yesterday".into(),
        -1 => "tomorrow".into(),
        -6..=6 => d.format("%a %-d %b").to_string(),
        _ if d.year() == today.year() => d.format("%-d %b").to_string(),
        _ => day_name(d),
    }
}

// ------------------------------------------------------------------ the running session

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Active {
    pub context: String,
    pub session: String,
    pub icon: String,
    /// Today's folder.
    pub day: PathBuf,
    /// Unix time it started.
    pub started: i64,
    /// New downloads move into `day`.
    pub downloads: bool,
    pub screenshots: bool,
    pub shot_label: bool,
    pub pdf: bool,
    /// The files already in the watched folders when it started: these never move.
    pub before: Vec<PathBuf>,
}

impl Active {
    pub fn minutes(&self) -> i64 {
        ((Local::now().timestamp() - self.started) / 60).max(0)
    }
    /// "College › Mathematics · 42 min"
    pub fn label(&self) -> String {
        let m = self.minutes();
        let t = if m < 60 { format!("{m} min") } else { format!("{} h {} min", m / 60, m % 60) };
        format!("{} › {} · {t}", self.context, self.session)
    }
}

fn state_file() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("dusk/context.toml")
}

pub fn active() -> Option<Active> {
    let s = fs::read_to_string(state_file()).ok()?;
    toml::from_str(&s).ok()
}

/// Where a screenshot goes during a session: the day's folder, the session's name, and whether
/// to ask for a name.
pub fn shot_target() -> Option<(PathBuf, String, bool)> {
    let a = active().filter(|a| a.screenshots)?;
    Some((a.day.join("Screenshots"), a.session.clone(), a.shot_label))
}

/// "Mathematics - 09_Dec_2026 - 10-42-15"
pub fn shot_name(session: &str) -> String {
    let n = Local::now();
    format!("{session} - {} - {}", day_name(n.date_naive()), n.format("%H-%M-%S"))
}

/// A folder from user-dirs.dirs (`XDG_DOWNLOAD_DIR`), else ~/`fallback`.
fn xdg_dir(key: &str, fallback: &str) -> PathBuf {
    let home = home();
    fs::read_to_string(crate::config::config_dir().join("user-dirs.dirs"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                let v = l.strip_prefix(&format!("{key}="))?.trim().trim_matches('"');
                Some(PathBuf::from(v.replace("$HOME", &home.to_string_lossy())))
            })
        })
        .filter(|p| *p != home)
        .unwrap_or_else(|| home.join(fallback))
}

/// The downloads folder (XDG_DOWNLOAD_DIR, else ~/Downloads).
pub fn downloads_dir() -> PathBuf {
    xdg_dir("XDG_DOWNLOAD_DIR", "Downloads")
}

/// Where other screenshot tools save (~/Pictures/Screenshots).
pub fn screenshots_dir() -> PathBuf {
    xdg_dir("XDG_PICTURES_DIR", "Pictures").join("Screenshots")
}

/// Still being written: a browser's part file, a hidden file.
fn unfinished(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with('.') || [".part", ".crdownload", ".download", ".partial", ".tmp", ".opdownload"].iter().any(|e| n.ends_with(e))
}

/// `dir/name`, or `dir/name (2).ext`… when taken.
pub(crate) fn free_name(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if fs::symlink_metadata(&p).is_err() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")),
        _ => (name.to_string(), String::new()),
    };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| fs::symlink_metadata(p).is_err()).unwrap_or(p)
}

/// Move `file` into `dir` (a rename; a copy when it's on another disk). Where it went.
fn move_into(file: &Path, dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = free_name(dir, &file_name(file));
    if fs::rename(file, &to).is_err() {
        fs::copy(file, &to).map_err(|e| e.to_string())?;
        fs::remove_file(file).map_err(|e| e.to_string())?;
    }
    Ok(to)
}

/// The folders watched during a session, and what they're for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Src {
    /// Downloads, Pictures, at any depth: into the day's folder (the context's “Move downloads”).
    Sorted,
    /// Home: like Sorted, but only its top (its subfolders are app data and the others).
    Home,
    /// Other tools' screenshots: into Screenshots (“Screenshots here”).
    Shots,
}

fn sources() -> Vec<(PathBuf, Src)> {
    let mut v: Vec<(PathBuf, Src)> = vec![(home(), Src::Home)];
    for (key, fallback) in [("XDG_DOWNLOAD_DIR", "Downloads"), ("XDG_DESKTOP_DIR", "Desktop"), ("XDG_DOCUMENTS_DIR", "Documents"), ("XDG_PICTURES_DIR", "Pictures"), ("XDG_VIDEOS_DIR", "Videos"), ("XDG_MUSIC_DIR", "Music")] {
        let d = xdg_dir(key, fallback);
        if !v.iter().any(|(x, _)| *x == d) {
            v.push((d, Src::Sorted));
        }
    }
    v.push((screenshots_dir(), Src::Shots));
    // only the top of each folder is watched; ~/Context and ~/Dev never
    v.retain(|(d, _)| !off_limits(d));
    v
}

/// Folders whose files never move, wherever they are: ~/Context (the sessions' own) and
/// ~/Dev (projects).
fn off_limits(p: &Path) -> bool {
    let h = home();
    p.starts_with(root()) || p.starts_with(h.join("Dev"))
}

/// The watched folder `from` is in (the deepest, so Screenshots wins over Pictures), and its
/// kind. None below a hidden folder or a project (a folder holding `.git`), or below home.
fn source_of<'a>(from: &Path, srcs: &'a [(PathBuf, Src)]) -> Option<(&'a Path, Src)> {
    let (d, k) = srcs.iter().filter(|(d, k)| from == d || (*k != Src::Home && from.starts_with(d))).max_by_key(|(d, _)| d.components().count())?;
    let rel = from.strip_prefix(d).ok()?;
    if rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')) {
        return None;
    }
    if from.ancestors().take(rel.components().count() + 1).any(|p| p.join(".git").exists()) {
        return None;
    }
    Some((d, *k))
}

/// `dir` and the folders below it that are watched, not those of another source (they're
/// walked on their own). No symlinks followed.
fn tree(dir: &Path, srcs: &[(PathBuf, Src)]) -> Vec<PathBuf> {
    let (mut out, mut todo) = (vec![], vec![dir.to_path_buf()]);
    while let Some(d) = todo.pop() {
        let Some((_, k)) = source_of(&d, srcs) else { continue };
        if off_limits(&d) {
            continue;
        }
        if k != Src::Home {
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) && !srcs.iter().any(|(s, _)| *s == e.path()) {
                    todo.push(e.path());
                }
            }
        }
        out.push(d);
    }
    out
}

/// The files in the folders sorted from (not screenshots): what's there before a session.
fn existing(srcs: &[(PathBuf, Src)]) -> Vec<PathBuf> {
    srcs.iter()
        .filter(|(_, k)| *k != Src::Shots)
        .flat_map(|(d, _)| tree(d, srcs))
        .flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten().filter(|e| !e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()))
        .collect()
}

/// Where a finished file found in `from` goes now, if anywhere: the day's folder, under the
/// same subfolders it was saved in.
fn destination(a: &Active, from: &Path, name: &str, srcs: &[(PathBuf, Src)]) -> Option<PathBuf> {
    if unfinished(name) {
        return None;
    }
    let (src, k) = source_of(from, srcs)?;
    let rel = from.strip_prefix(src).ok()?;
    match k {
        Src::Shots if a.screenshots => Some(a.day.join("Screenshots").join(rel)),
        Src::Sorted | Src::Home if a.downloads => Some(a.day.join(rel)),
        _ => None,
    }
}

/// When a file was made (its birth time; the last change where the disk doesn't keep that).
fn made(m: &fs::Metadata) -> Option<i64> {
    let t = m.created().or_else(|_| m.modified()).ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// Move a finished file of `from` into the running session, if it should go. A file with a
/// part file next to it (Firefox makes the final name first) is still downloading; a file
/// made before the session (one you edit now) stays.
fn sort_file(a: &Active, from: &Path, name: &str, srcs: &[(PathBuf, Src)]) -> Option<PathBuf> {
    if off_limits(from) {
        return None;
    }
    let dir = destination(a, from, name, srcs)?;
    let file = from.join(name);
    let meta = fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() {
        return None;
    }
    if [".part", ".crdownload"].iter().any(|e| from.join(format!("{name}{e}")).exists()) {
        return None;
    }
    if made(&meta)? < a.started || a.before.contains(&file) {
        return None;
    }
    let to = move_into(&file, &dir).ok()?;
    // a folder made during the session goes once its files have all moved
    if let Some((src, _)) = source_of(from, srcs) {
        let mut d = from.to_path_buf();
        while d != src && d.starts_with(src) && fs::metadata(&d).ok().and_then(|m| made(&m)).is_some_and(|t| t >= a.started) && fs::remove_dir(&d).is_ok() {
            d.pop();
        }
    }
    Some(to)
}

/// Everything new in the watched folders that hasn't moved yet: at the end of a session, in
/// case the bar wasn't running to move it as it came.
fn sweep(a: &Active) {
    let srcs = sources();
    for (src, _) in &srcs {
        for dir in tree(src, &srcs) {
            for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
                sort_file(a, &dir, &file_name(&e.path()), &srcs);
            }
        }
    }
}

/// Watch Downloads, Pictures and Screenshots and move what arrives into the running session,
/// as it arrives. Blocks for ever (the bar runs it on a thread); asleep until a file appears.
pub fn watch() {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    let srcs = sources();
    // SAFETY: plain inotify calls on our own fd; the buffer outlives every read.
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if fd < 0 {
        return;
    }
    let mut wds: HashMap<i32, PathBuf> = HashMap::new();
    let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_CREATE;
    let add = |wds: &mut HashMap<i32, PathBuf>, d: &Path| {
        if wds.values().any(|w| w == d) {
            return;
        }
        let Ok(c) = std::ffi::CString::new(d.as_os_str().as_encoded_bytes()) else { return };
        let wd = unsafe { libc::inotify_add_watch(fd, c.as_ptr(), mask) };
        if wd >= 0 {
            wds.insert(wd, d.to_path_buf());
        }
    };
    for (s, _) in &srcs {
        for d in tree(s, &srcs) {
            add(&mut wds, &d);
        }
    }
    let missing = |wds: &HashMap<i32, PathBuf>| srcs.iter().any(|(d, _)| !wds.values().any(|w| w == d));
    // files seen, moved a moment later (a browser renames its part file into place; give it time)
    let mut pending: HashMap<(PathBuf, String), Instant> = HashMap::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        // a folder made later (Screenshots, the first time) is watched from the next look
        if missing(&wds) {
            for (s, _) in &srcs {
                if !wds.values().any(|w| w == s) {
                    for d in tree(s, &srcs) {
                        add(&mut wds, &d);
                    }
                }
            }
        }
        let wait = match pending.values().min() {
            Some(t) => t.saturating_duration_since(Instant::now()).as_millis() as i32,
            None if missing(&wds) => 60_000,
            None => -1,
        };
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let r = unsafe { libc::poll(&mut pfd, 1, wait) };
        if r > 0 {
            let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n <= 0 {
                continue;
            }
            let mut off = 0usize;
            let head = std::mem::size_of::<libc::inotify_event>();
            while off + head <= n as usize {
                let ev = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const libc::inotify_event) };
                let name_bytes = &buf[off + head..off + head + ev.len as usize];
                let name = String::from_utf8_lossy(name_bytes.split(|b| *b == 0).next().unwrap_or(&[])).into_owned();
                off += head + ev.len as usize;
                // a folder gone (emptied and removed): its name may come back as a new folder
                if ev.mask & libc::IN_IGNORED != 0 {
                    wds.remove(&ev.wd);
                    continue;
                }
                if name.is_empty() || unfinished(&name) {
                    continue;
                }
                let Some(dir) = wds.get(&ev.wd).cloned() else { continue };
                let soon = Instant::now() + Duration::from_millis(1500);
                if ev.mask & libc::IN_ISDIR != 0 {
                    // a new folder (made, moved in, an archive unpacked): watch it, and take
                    // the files already in it before its watch began
                    for d in tree(&dir.join(&name), &srcs) {
                        add(&mut wds, &d);
                        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                                pending.insert((d.clone(), file_name(&e.path())), soon);
                            }
                        }
                    }
                } else if ev.mask & (libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO) != 0 {
                    // a file only once written (IN_CREATE is for folders)
                    pending.insert((dir, name), soon);
                }
            }
        }
        let now = Instant::now();
        let due: Vec<(PathBuf, String)> = pending.iter().filter(|(_, t)| **t <= now).map(|(k, _)| k.clone()).collect();
        if due.is_empty() {
            continue;
        }
        let a = active();
        for (dir, name) in due {
            pending.remove(&(dir.clone(), name.clone()));
            let Some(a) = &a else { continue };
            // still downloading: look again later
            if [".part", ".crdownload"].iter().any(|e| dir.join(format!("{name}{e}")).exists()) {
                pending.insert((dir, name), now + Duration::from_secs(2));
                continue;
            }
            sort_file(a, &dir, &name, &srcs);
        }
    }
}

/// Start a session (ending the one running first). Returns what it couldn't do, if anything.
pub fn start(ctx: &str, name: &str) -> Result<Vec<String>, String> {
    let (c, s) = session(ctx, name).ok_or_else(|| format!("There's no session “{name}” in {ctx}"))?;
    // one at a time: the running one ends cleanly first
    if let Some(sum) = end()? {
        notify_summary(&sum);
    }
    let day = s.dir.join(day_name(Local::now().date_naive()));
    fs::create_dir_all(&day).map_err(|e| format!("Couldn't make {}: {e}", day.display()))?;
    if c.s.screenshots {
        let _ = fs::create_dir_all(day.join("Screenshots"));
    }
    let a = Active {
        context: c.name.clone(),
        session: s.name.clone(),
        icon: c.s.icon.clone(),
        day,
        started: Local::now().timestamp(),
        downloads: c.s.downloads,
        screenshots: c.s.screenshots,
        shot_label: s.shot_label(&c),
        pdf: s.pdf(&c),
        before: existing(&sources()),
    };
    if let Some(dir) = state_file().parent() {
        let _ = fs::create_dir_all(dir);
    }
    write_toml(&state_file(), &a)?;
    crate::sys::poke_bar();
    Ok(vec![])
}

pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub session: String,
    pub day: PathBuf,
    pub downloads: usize,
    pub shots: usize,
    pub pdf: Option<PathBuf>,
    pub problems: Vec<String>,
}

/// What the session saved: (downloads, screenshots) in its day folder since it started.
pub fn counts(a: &Active) -> (usize, usize) {
    let since = |p: &Path| fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|d| d.as_secs() as i64 >= a.started);
    // new files in `d` and its subfolders, but not those in `skip`
    fn files(d: &Path, skip: &Path, since: &dyn Fn(&Path) -> bool) -> usize {
        let shown = fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p != skip && !file_name(p).starts_with('.'));
        shown.map(|p| if p.is_dir() { files(&p, skip, since) } else { (p.is_file() && since(&p)) as usize }).sum()
    }
    let shots_dir = a.day.join("Screenshots");
    (files(&a.day, &shots_dir, &since), files(&shots_dir, Path::new(""), &since))
}

/// Pictures in `dir`, oldest first.
fn pictures_in_order(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

/// One page per picture, each the picture's own size.
pub fn make_pdf(pics: &[PathBuf], out: &Path) -> Result<(), String> {
    let load = |p: &Path| fs::File::open(p).ok().and_then(|mut f| cairo::ImageSurface::create_from_png(&mut f).ok());
    let images: Vec<cairo::ImageSurface> = pics.iter().filter_map(|p| load(p)).collect();
    let Some(first) = images.first() else { return Err("No pictures to put in it".into()) };
    // 96 dpi pictures on 72 dpi pages
    let k = 0.75;
    let tmp = out.with_extension("pdf.new");
    {
        let surf = cairo::PdfSurface::new(first.width() as f64 * k, first.height() as f64 * k, &tmp).map_err(|e| e.to_string())?;
        let cr = cairo::Context::new(&surf).map_err(|e| e.to_string())?;
        for img in &images {
            surf.set_size(img.width() as f64 * k, img.height() as f64 * k).map_err(|e| e.to_string())?;
            cr.save().ok();
            cr.scale(k, k);
            cr.set_source_surface(img, 0.0, 0.0).map_err(|e| e.to_string())?;
            cr.paint().map_err(|e| e.to_string())?;
            cr.restore().ok();
            cr.show_page().map_err(|e| e.to_string())?;
        }
        surf.finish();
    }
    fs::rename(&tmp, out).map_err(|e| e.to_string())
}

/// End the running session (back to Normal): make the PDF. None when nothing was running.
pub fn end() -> Result<Option<Summary>, String> {
    let Some(a) = active() else { return Ok(None) };
    let mut problems = vec![];
    // anything that came while nothing was watching
    sweep(&a);
    let (downloads, shots) = counts(&a);
    let mut pdf = None;
    if a.pdf {
        let pics = pictures_in_order(&a.day.join("Screenshots"));
        if !pics.is_empty() {
            let out = a.day.join(format!("{} - {}.pdf", file_name(&a.day), a.session));
            match make_pdf(&pics, &out) {
                Ok(()) => pdf = Some(out),
                Err(e) => problems.push(format!("No PDF: {e}")),
            }
        }
    }
    fs::remove_file(state_file()).map_err(|e| format!("Couldn't end it: {e}"))?;
    crate::sys::poke_bar();
    Ok(Some(Summary { session: a.session, day: a.day, downloads, shots, pdf, problems }))
}

/// "4 downloads, 12 screenshots saved"
pub fn summary_line(s: &Summary) -> String {
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    match (s.downloads, s.shots) {
        (0, 0) => "Nothing downloaded or captured".into(),
        (d, 0) => format!("{} saved", n(d, "download", "downloads")),
        (0, sh) => format!("{} saved", n(sh, "screenshot", "screenshots")),
        (d, sh) => format!("{}, {} saved", n(d, "download", "downloads"), n(sh, "screenshot", "screenshots")),
    }
}

pub fn notify_summary(s: &Summary) {
    let mut body = summary_line(s);
    if let Some(p) = &s.pdf {
        body.push_str(&format!("\nPDF: {}", file_name(p)));
    }
    for p in &s.problems {
        body.push_str(&format!("\n{p}"));
    }
    let _ = std::process::Command::new("notify-send").args(["-a", "Context", "-i", "folder", &format!("{} ended", s.session), &body]).status();
}

/// At login: a session still marked running (the laptop was switched off) is ended.
pub fn recover() -> Option<Summary> {
    end().ok().flatten()
}

/// For the bar while nothing runs: the next class today ("Mathematics 9:00"), and whether
/// it's on now.
pub fn next_today(now: NaiveDateTime) -> Option<(String, bool)> {
    let u = upcoming(now, 1).into_iter().find(|u| u.start.date() == now.date())?;
    let on = is_due(&u, now);
    Some((if now >= u.start { format!("{} now", u.session) } else { format!("{} {}", u.session, fmt_time((u.start.hour() * 60 + u.start.minute()) as u16)) }, on))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_round_trips() {
        for text in ["Mon Wed 9:00-10:30; Fri 14:00-15:00", "weekdays 8-9", "daily 19:00-20:00; Sat 10-12", "weekends 10:15-11"] {
            let slots = parse_schedule(text).unwrap();
            let again = parse_schedule(&schedule_text(&group_slots(&slots))).unwrap();
            assert_eq!(again, slots, "{text}");
        }
        let mut t = Times::default();
        assert_eq!(schedule_text(&[t.clone()]), "");
        t.days[0] = true;
        t.days[2] = true;
        assert_eq!(schedule_text(&[t.clone()]), "Mon Wed 9:00-10:30");
        assert_eq!(t.days_text(), "Mon, Wed");
    }

    #[test]
    fn schedules_read_like_people_write_them() {
        let s = parse_schedule("Mon Wed 9:00-10:30; Fri 14:00–15:00").unwrap();
        assert_eq!(s, vec![Slot { day: 0, start: 540, end: 630 }, Slot { day: 2, start: 540, end: 630 }, Slot { day: 4, start: 840, end: 900 }]);
        assert_eq!(parse_schedule("every Wednesday 9-10:30").unwrap(), vec![Slot { day: 2, start: 540, end: 630 }]);
        assert_eq!(parse_schedule("weekdays 7pm-8pm").unwrap().len(), 5);
        assert_eq!(parse_schedule("tue, thu 9.15-10").unwrap()[1], Slot { day: 3, start: 555, end: 600 });
        assert!(parse_schedule("Wed").is_err());
        assert!(parse_schedule("9:00-10:00").is_err());
        assert!(parse_schedule("Wed 10:00-9:00").is_err());
        assert!(parse_schedule("Blursday 9-10").is_err());
        assert_eq!(fmt_slots(&parse_schedule("Mon Wed 9:00-10:30; Fri 14:00-15:00").unwrap()), "Mon, Wed 9:00–10:30 · Fri 14:00–15:00");
        assert_eq!(fmt_slots(&parse_schedule("weekdays 8-9").unwrap()), "Weekdays 8:00–9:00");
    }

    #[test]
    fn day_folders_round_trip() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        assert_eq!(day_name(d), "09_Dec_2026");
        assert_eq!(parse_day("09_Dec_2026"), Some(d));
        assert_eq!(parse_day("9 Dec 2026"), Some(d));
        assert_eq!(parse_day("16_Dec_2026"), NaiveDate::from_ymd_opt(2026, 12, 16));
        assert_eq!(parse_day("Download"), None);
    }

    #[test]
    fn new_downloads_move_into_the_day_sorted() {
        let t = std::env::temp_dir().join(format!("dusk-ctx-dl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (dl, sh) = (t.join("Downloads"), t.join("Pictures/Screenshots"));
        let pics = t.join("Pictures");
        let srcs = vec![(t.clone(), Src::Home), (dl.clone(), Src::Sorted), (pics.clone(), Src::Sorted), (sh.clone(), Src::Shots)];
        let day = t.join("Context/College/Maths/09_Dec_2026");
        fs::create_dir_all(&dl).unwrap();
        fs::create_dir_all(&sh).unwrap();
        fs::write(dl.join("old.pdf"), "x").unwrap();
        let a = Active { day: day.clone(), started: Local::now().timestamp() + 0, downloads: true, screenshots: true, ..Default::default() };
        // made before the session (even if changed since): stays
        let b = Active { started: a.started + 2, ..a.clone() };
        assert_eq!(sort_file(&b, &dl, "old.pdf", &srcs), None);
        // a note that was there before, saved again by an editor (a new file, same name): stays
        fs::write(t.join("notes.txt"), "old").unwrap();
        let mut a = a.clone();
        a.before = existing(&srcs);
        fs::remove_file(t.join("notes.txt")).unwrap();
        fs::write(t.join("notes.txt"), "edited").unwrap();
        assert_eq!(sort_file(&a, &t, "notes.txt", &srcs), None);
        // a save dialog left at home
        fs::write(t.join("horizon.jpg"), "h").unwrap();
        assert_eq!(sort_file(&a, &t, "horizon.jpg", &srcs), Some(day.join("horizon.jpg")));
        // a browser's “Save image as” into ~/Pictures
        fs::write(pics.join("cat.webp"), "c").unwrap();
        assert_eq!(sort_file(&a, &pics, "cat.webp", &srcs), Some(day.join("cat.webp")));
        fs::write(dl.join("notes.pdf"), "y").unwrap();
        fs::write(dl.join("photo.JPG"), "z").unwrap();
        fs::write(dl.join("weird.thing"), "w").unwrap();
        fs::write(sh.join("Screenshot 1.png"), "s").unwrap();
        // Firefox: the final name exists while its part file is still being written
        fs::write(dl.join("big.zip"), "").unwrap();
        fs::write(dl.join("big.zip.part"), "...").unwrap();
        assert_eq!(sort_file(&a, &dl, "notes.pdf", &srcs), Some(day.join("notes.pdf")));
        assert_eq!(sort_file(&a, &dl, "photo.JPG", &srcs), Some(day.join("photo.JPG")));
        assert_eq!(sort_file(&a, &dl, "weird.thing", &srcs), Some(day.join("weird.thing")));
        assert_eq!(sort_file(&a, &sh, "Screenshot 1.png", &srcs), Some(day.join("Screenshots/Screenshot 1.png")));
        assert_eq!(sort_file(&a, &dl, "big.zip", &srcs), None);
        assert_eq!(sort_file(&a, &dl, "big.zip.part", &srcs), None);
        // a name already taken in the day folder
        fs::write(dl.join("notes.pdf"), "again").unwrap();
        assert_eq!(sort_file(&a, &dl, "notes.pdf", &srcs), Some(day.join("notes (2).pdf")));
        assert!(dl.join("old.pdf").exists() && !dl.join("notes.pdf").exists());
        assert_eq!(counts(&a), (6, 1));
        // downloads off: they stay
        let off = Active { downloads: false, ..a.clone() };
        fs::write(dl.join("keep.pdf"), "k").unwrap();
        assert_eq!(sort_file(&off, &dl, "keep.pdf", &srcs), None);
        // a subfolder of Downloads: into the same subfolder, and the new folder goes once empty
        let papers = dl.join("Papers");
        fs::create_dir_all(papers.join("Week 3")).unwrap();
        fs::write(papers.join("Week 3/a.pdf"), "a").unwrap();
        fs::write(papers.join("b.pdf"), "b").unwrap();
        assert_eq!(sort_file(&a, &papers.join("Week 3"), "a.pdf", &srcs), Some(day.join("Papers/Week 3/a.pdf")));
        assert!(!papers.join("Week 3").exists() && papers.exists());
        assert_eq!(sort_file(&a, &papers, "b.pdf", &srcs), Some(day.join("Papers/b.pdf")));
        assert!(!papers.exists());
        // a folder that was there before the session stays, emptied
        let old_dir = dl.join("Old");
        fs::create_dir_all(&old_dir).unwrap();
        let later = Active { started: Local::now().timestamp() + 1, ..a.clone() };
        std::thread::sleep(std::time::Duration::from_millis(2100));
        fs::write(old_dir.join("c.pdf"), "c").unwrap();
        assert_eq!(sort_file(&later, &old_dir, "c.pdf", &srcs), Some(day.join("Old/c.pdf")));
        assert!(old_dir.exists(), "a folder from before the session stays");
        assert_eq!(counts(&a).0, 9);
        // home is only watched at its top; hidden folders and projects never
        fs::create_dir_all(t.join("stuff")).unwrap();
        fs::write(t.join("stuff/x.pdf"), "x").unwrap();
        assert_eq!(sort_file(&a, &t.join("stuff"), "x.pdf", &srcs), None);
        fs::create_dir_all(pics.join(".thumbs")).unwrap();
        fs::write(pics.join(".thumbs/t.png"), "t").unwrap();
        assert_eq!(sort_file(&a, &pics.join(".thumbs"), "t.png", &srcs), None);
        let repo = t.join("Downloads/code/repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/out.o"), "o").unwrap();
        assert_eq!(sort_file(&a, &repo.join("src"), "out.o", &srcs), None);
        // the walk: subfolders, not Screenshots (its own source), not hidden or project folders
        let walked = tree(&pics, &srcs);
        assert!(walked.contains(&pics) && !walked.contains(&sh) && !walked.contains(&pics.join(".thumbs")));
        assert!(!tree(&dl, &srcs).iter().any(|d| d.starts_with(&repo)));
        assert_eq!(tree(&t, &srcs), vec![t.clone()]);
        let _ = fs::remove_dir_all(&t);
    }

    /// The watcher with a real download (Firefox style): DUSK_CTX_WATCH_TEST=1 cargo test -p
    /// dusk-core ctx::tests::watcher (it changes HOME, so it's not run with the others).
    #[test]
    fn watcher() {
        if std::env::var_os("DUSK_CTX_WATCH_TEST").is_none() {
            return;
        }
        let t = std::env::temp_dir().join(format!("dusk-ctx-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        std::env::set_var("HOME", &t);
        std::env::remove_var("XDG_STATE_HOME");
        std::env::set_var("XDG_CONFIG_HOME", t.join(".config"));
        let dl = t.join("Downloads");
        fs::create_dir_all(&dl).unwrap();
        fs::create_dir_all(t.join("Pictures/Screenshots")).unwrap();
        let day = t.join("Context/College/Maths/09_Dec_2026");
        let a = Active { context: "College".into(), session: "Maths".into(), day: day.clone(), started: Local::now().timestamp() - 1, downloads: true, screenshots: true, ..Default::default() };
        fs::create_dir_all(state_file().parent().unwrap()).unwrap();
        write_toml(&state_file(), &a).unwrap();
        std::thread::spawn(watch);
        std::thread::sleep(std::time::Duration::from_millis(300));
        // Firefox: an empty file with the final name, the data in .part, then renamed over it
        fs::write(dl.join("slides.pdf"), "").unwrap();
        fs::write(dl.join("slides.pdf.part"), "half").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2500));
        assert!(dl.join("slides.pdf").exists(), "moved while still downloading");
        fs::write(dl.join("slides.pdf.part"), "the whole lecture").unwrap();
        fs::rename(dl.join("slides.pdf.part"), dl.join("slides.pdf")).unwrap();
        // Chrome: .crdownload renamed to the final name
        fs::write(dl.join("pic.png.crdownload"), "png").unwrap();
        fs::rename(dl.join("pic.png.crdownload"), dl.join("pic.png")).unwrap();
        fs::write(t.join("Pictures/Screenshots/other tool.png"), "s").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(4500));
        assert_eq!(fs::read_to_string(day.join("slides.pdf")).unwrap(), "the whole lecture");
        assert!(day.join("pic.png").exists());
        assert!(day.join("Screenshots/other tool.png").exists());
        assert!(fs::read_dir(&dl).unwrap().next().is_none(), "Downloads should be empty now");
        // a folder made after the watcher started, with a subfolder made at once (an unzip)
        fs::create_dir_all(dl.join("Lab 3/data")).unwrap();
        fs::write(dl.join("Lab 3/data/r.csv"), "1,2").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        fs::write(dl.join("Lab 3/sheet.pdf"), "p").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2500));
        assert!(day.join("Lab 3/data/r.csv").exists() && day.join("Lab 3/sheet.pdf").exists());
        assert!(!dl.join("Lab 3").exists(), "the emptied new folder goes");
        // ended: nothing moves
        fs::remove_file(state_file()).unwrap();
        fs::write(dl.join("after.pdf"), "x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2500));
        assert!(dl.join("after.pdf").exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_pdf_of_the_screenshots() {
        let t = std::env::temp_dir().join(format!("dusk-ctx-pdf-{}", std::process::id()));
        fs::create_dir_all(&t).unwrap();
        let mut pics = vec![];
        for (i, (w, h)) in [(320, 200), (200, 320)].iter().enumerate() {
            let s = cairo::ImageSurface::create(cairo::Format::Rgb24, *w, *h).unwrap();
            let p = t.join(format!("{i}.png"));
            s.write_to_png(&mut fs::File::create(&p).unwrap()).unwrap();
            pics.push(p);
        }
        let out = t.join("day.pdf");
        make_pdf(&pics, &out).unwrap();
        let bytes = fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
        let _ = fs::remove_dir_all(&t);
    }
}
