//! Notes (dusk-notes): Markdown files that live with the class days.
//!
//!   ~/Context/College/Mathematics/09_Dec_2026/Notes.md    yours, for that class
//!   ~/Context/College/Mathematics/09_Dec_2026/Claude.md   what Claude wrote about it
//!   ~/Context/Notes/*.md                                   notes written in Normal
//!
//! Every note is found by walking ~/Context; `#tags` and dates (`2026-12-20`, `20 Dec 2026`,
//! `Dec 20, 2026`) are read from the text, so a date written in any note (by you or Claude)
//! shows in the list of what's coming up.

use crate::ctx;
use chrono::{Datelike, NaiveDate};
use std::fs;
use std::path::{Path, PathBuf};

/// Your note in a day folder.
pub const MINE: &str = "Notes.md";
/// Claude's note in a day folder.
pub const CLAUDE: &str = "Claude.md";

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub path: PathBuf,
    /// "College", or "" for Normal's notes.
    pub context: String,
    pub session: String,
    pub day: Option<NaiveDate>,
    /// Written by Claude (Claude.md).
    pub claude: bool,
    pub title: String,
    pub tags: Vec<String>,
    /// Seconds since 1970 it was last changed.
    pub modified: i64,
}

impl Note {
    /// "College › Mathematics · 9 Dec", "Normal"
    pub fn place(&self) -> String {
        if self.context.is_empty() {
            return "Normal".into();
        }
        match self.day {
            Some(d) => format!("{} › {} · {}", self.context, self.session, d.format("%-d %b %Y")),
            None => format!("{} › {}", self.context, self.session),
        }
    }
    pub fn dir(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_default()
    }
}

pub fn normal_dir() -> PathBuf {
    ctx::root().join(ctx::NOTES_DIR)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn mtime(p: &Path) -> i64 {
    fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

/// The first heading, else the first line with words, else the file's name.
pub fn title_of(text: &str, fallback: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| l.starts_with("# ")).map(|l| l.trim_start_matches('#').trim().to_string());
    line.or_else(|| text.lines().map(|l| l.trim().trim_start_matches(['#', '-', '*', '>', ' '])).find(|l| l.chars().any(char::is_alphanumeric)).map(String::from))
        .map(|t| t.chars().take(60).collect())
        .unwrap_or_else(|| fallback.to_string())
}

/// `#tags` in the text: a # at the start or after a space, then letters, digits, - _ /.
/// Headings (“# Title”), colours (#ff0000 is a tag, sadly) and code aren't skipped beyond
/// fenced blocks and `inline code`.
pub fn tags_of(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut in_code = false;
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '`' {
                in_code = !in_code;
            } else if c == '#' && !in_code && (i == 0 || chars[i - 1].is_whitespace() || chars[i - 1] == '(') {
                let tag: String = chars[i + 1..].iter().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '/')).collect();
                if tag.chars().any(char::is_alphabetic) {
                    let t = tag.to_lowercase();
                    if !out.contains(&t) {
                        out.push(t);
                    }
                    i += tag.chars().count();
                }
            }
            i += 1;
        }
    }
    out
}

/// Every note under ~/Context (yours and Claude's, every day, and Normal's), newest first.
pub fn all() -> Vec<Note> {
    let mut v = vec![];
    let read = |path: PathBuf, context: String, session: String, day: Option<NaiveDate>| -> Option<Note> {
        let text = fs::read_to_string(&path).ok()?;
        let name = file_name(&path);
        let claude = name == CLAUDE;
        let fallback = name.trim_end_matches(".md").to_string();
        Some(Note { title: title_of(&text, &fallback), tags: tags_of(&text), modified: mtime(&path), path, context, session, day, claude })
    };
    for f in md_files(&normal_dir()) {
        v.extend(read(f, String::new(), String::new(), None));
    }
    // Normal's own folders (made with f in Notes' list)
    for d in subdirs(&normal_dir()) {
        for f in md_files(&d) {
            v.extend(read(f, String::new(), file_name(&d), None));
        }
    }
    for c in ctx::contexts() {
        for s in ctx::sessions(&c) {
            for f in md_files(&s.dir) {
                v.extend(read(f, c.name.clone(), s.name.clone(), None));
            }
            for d in subdirs(&s.dir) {
                let Some(day) = ctx::parse_day(&file_name(&d)) else { continue };
                for f in md_files(&d) {
                    v.extend(read(f, c.name.clone(), s.name.clone(), Some(day)));
                }
            }
        }
    }
    v.sort_by(|a, b| b.day.cmp(&a.day).then(b.modified.cmp(&a.modified)).then(a.claude.cmp(&b.claude)));
    v
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir() && !file_name(p).starts_with('.')).collect()
}

fn md_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) && !file_name(p).starts_with('.'))
        .collect();
    v.sort();
    v
}

/// Your note for a day folder (made when you first write in it).
pub fn day_note(day_dir: &Path) -> PathBuf {
    day_dir.join(MINE)
}

/// A new note in Normal: "Note 9 Dec 14-05.md".
pub fn new_normal_note() -> PathBuf {
    new_note_in(&normal_dir())
}

/// A new note's file in `dir`, named for now ("Note 9 Dec 14-05.md"), never one that's there.
pub fn new_note_in(dir: &Path) -> PathBuf {
    let now = chrono::Local::now();
    let base = format!("Note {}", now.format("%-d %b %H-%M"));
    let mut p = dir.join(format!("{base}.md"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base} ({n}).md"));
        n += 1;
    }
    p
}

// ------------------------------------------------------------------ Claude at work

/// What Claude is doing, shared by whoever started it (Notes, or the session menu through
/// `dusk-notes --claude`) so Notes and the menu can both show it. Lives in the runtime folder
/// (gone after a reboot).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Progress {
    /// The process doing it (`dusk-notes`).
    pub pid: u32,
    /// "Mathematics · 9 Dec"
    pub label: String,
    /// The note it writes.
    pub note: PathBuf,
    /// A question, if it's answering one.
    pub ask: String,
    /// Unix time it started.
    pub started: i64,
    /// The last few steps, oldest first ("Reading Notes.md").
    pub steps: Vec<String>,
    /// Files read so far.
    pub files: usize,
    /// Unix time it finished (0: still working).
    pub done: i64,
    /// Why it stopped, if it failed.
    pub error: String,
}

impl Progress {
    pub fn new(label: &str, note: &Path, ask: Option<&str>) -> Progress {
        Progress { pid: std::process::id(), label: label.into(), note: note.into(), ask: ask.unwrap_or("").into(), started: chrono::Local::now().timestamp(), steps: vec!["Starting".into()], ..Default::default() }
    }
    /// A step: kept (the last 8), counted, written.
    pub fn step(&mut self, s: &str) {
        if s.starts_with("Reading") {
            self.files += 1;
        }
        self.steps.push(s.to_string());
        if self.steps.len() > 8 {
            self.steps.remove(0);
        }
        self.save();
    }
    pub fn finish(&mut self, error: Option<String>) {
        self.done = chrono::Local::now().timestamp();
        self.error = error.unwrap_or_default();
        self.save();
    }
    pub fn working(&self) -> bool {
        self.done == 0
    }
    /// Seconds it has been going (or went).
    pub fn seconds(&self) -> i64 {
        let end = if self.done > 0 { self.done } else { chrono::Local::now().timestamp() };
        (end - self.started).max(0)
    }
    /// "1:05"
    pub fn clock(&self) -> String {
        let s = self.seconds();
        format!("{}:{:02}", s / 60, s % 60)
    }
    pub fn now(&self) -> &str {
        self.steps.last().map(String::as_str).unwrap_or("Starting")
    }
    pub fn save(&self) {
        let f = progress_file();
        if let Some(d) = f.parent() {
            let _ = fs::create_dir_all(d);
        }
        if let Ok(t) = toml::to_string(self) {
            let tmp = f.with_extension("tmp");
            if fs::write(&tmp, t).is_ok() {
                let _ = fs::rename(&tmp, &f);
            }
        }
    }
}

fn progress_file() -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    run.join("dusk/claude.toml")
}

/// Claude's last job: working now, or finished in the last 15 minutes. One whose process
/// went away without finishing counts as stopped.
pub fn progress() -> Option<Progress> {
    let mut p: Progress = toml::from_str(&fs::read_to_string(progress_file()).ok()?).ok()?;
    if p.working() && !Path::new(&format!("/proc/{}", p.pid)).exists() {
        p.done = p.started + p.seconds();
        p.error = "it stopped".into();
    }
    (p.working() || chrono::Local::now().timestamp() - p.done < 15 * 60).then_some(p)
}

// ------------------------------------------------------------------ dates

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month(w: &str) -> Option<u32> {
    let w = w.trim_end_matches([',', '.']).to_lowercase();
    if w.len() < 3 {
        return None;
    }
    MONTHS.iter().position(|m| w.starts_with(m)).map(|i| i as u32 + 1)
}

fn num(w: &str) -> Option<u32> {
    let w = w.trim_end_matches([',', '.', 's', 't', 'h', 'n', 'd', 'r']);
    w.parse().ok()
}

/// Dates written in a line: 2026-12-20, 20 Dec 2026, Dec 20, 2026 (also 20th December 2026).
pub fn dates_in(line: &str) -> Vec<NaiveDate> {
    let mut out = vec![];
    // ISO
    let b = line.as_bytes();
    let mut i = 0;
    while i + 10 <= b.len() {
        let s = &line[i..];
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit()) {
            if let Some(d) = s.get(..10).and_then(|t| NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()) {
                if s.as_bytes().get(10).is_none_or(|c| !c.is_ascii_digit()) {
                    out.push(d);
                    i += 10;
                    continue;
                }
            }
        }
        i += 1;
        while i < b.len() && !line.is_char_boundary(i) {
            i += 1;
        }
    }
    // words
    let w: Vec<&str> = line.split(char::is_whitespace).filter(|s| !s.is_empty()).collect();
    for k in 0..w.len().saturating_sub(2) {
        let (a, m, y) = (w[k], w[k + 1], w[k + 2]);
        let year = |y: &str| y.trim_end_matches([',', '.', ')']).parse::<i32>().ok().filter(|y| (1990..2200).contains(y));
        // 20 Dec 2026
        if let (Some(d), Some(mo), Some(yr)) = (num(a), month(m), year(y)) {
            out.extend(NaiveDate::from_ymd_opt(yr, mo, d));
        }
        // Dec 20, 2026
        if let (Some(mo), Some(d), Some(yr)) = (month(a), num(m), year(y)) {
            out.extend(NaiveDate::from_ymd_opt(yr, mo, d));
        }
    }
    out.dedup();
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dated {
    pub date: NaiveDate,
    /// The line it's on, without list markers.
    pub text: String,
    pub note: PathBuf,
    pub line: usize,
}

/// Dates from today on, written in any note, soonest first (one per note line).
pub fn upcoming(notes: &[Note], today: NaiveDate) -> Vec<Dated> {
    let mut v = vec![];
    for n in notes {
        let Ok(text) = fs::read_to_string(&n.path) else { continue };
        let mut fenced = false;
        for (i, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.starts_with("```") {
                fenced = !fenced;
            }
            // a heading names the note's day; a picture's or link's file name isn't news
            if fenced || l.starts_with('#') || l.starts_with("![") || l.starts_with("[") {
                continue;
            }
            if let Some(d) = dates_in(line).into_iter().filter(|d| *d >= today).min() {
                let mut t = l.trim_start_matches(['-', '*', '>', ' ']).trim_start_matches("[ ]").trim_start_matches("[x]").trim();
                // "2026-12-20 — Midterm": the date is shown on its own
                let iso = d.format("%Y-%m-%d").to_string();
                if let Some(r) = t.strip_prefix(iso.as_str()) {
                    let r = r.trim_start_matches([' ', '—', '–', '-', ':', ',']);
                    if !r.is_empty() {
                        t = r;
                    }
                }
                v.push(Dated { date: d, text: t.chars().take(80).collect(), note: n.path.clone(), line: i });
            }
        }
    }
    v.sort_by(|a, b| a.date.cmp(&b.date).then(a.text.cmp(&b.text)));
    v.dedup_by(|a, b| a.date == b.date && a.text == b.text);
    v
}

/// "today", "tomorrow", "Fri 12 Dec", "in 3 weeks"
pub fn until(d: NaiveDate, today: NaiveDate) -> String {
    match (d - today).num_days() {
        0 => "today".into(),
        1 => "tomorrow".into(),
        n if n < 7 => d.format("%a %-d %b").to_string(),
        n if d.year() == today.year() || n < 120 => format!("{} · in {} days", d.format("%-d %b"), n),
        _ => d.format("%-d %b %Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_words_after_a_hash() {
        let t = "# Integrals\nSee #calculus and #exam-prep, not a#b.\n`#notatag`\n```\n#hidden\n```\n- (#paren)";
        assert_eq!(tags_of(t), vec!["calculus", "exam-prep", "paren"]);
        assert_eq!(tags_of("#123 #2026"), Vec::<String>::new());
        assert_eq!(tags_of("#Physics #physics"), vec!["physics"]);
    }

    #[test]
    fn coming_up_reads_what_matters() {
        let dir = std::env::temp_dir().join(format!("dusk-nb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("Claude.md");
        std::fs::write(&p, "# Maths · 20 Dec 2026\n![x](Shot - 20_Dec_2026.png)\n- 2026-12-20 — Midterm, room 4\n```\n2026-12-21\n```\n- [ ] essay due Dec 22, 2026\n").unwrap();
        let n = Note { path: p, context: "C".into(), session: "S".into(), day: None, claude: true, title: "t".into(), tags: vec![], modified: 0 };
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let u = upcoming(&[n], today);
        let got: Vec<(String, &str)> = u.iter().map(|d| (d.date.to_string(), d.text.as_str())).collect();
        assert_eq!(got, vec![("2026-12-20".to_string(), "Midterm, room 4"), ("2026-12-22".to_string(), "essay due Dec 22, 2026")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn titles() {
        assert_eq!(title_of("some text\n# Real title\n", "x"), "Real title");
        assert_eq!(title_of("\n- first point\n", "x"), "first point");
        assert_eq!(title_of("", "Notes"), "Notes");
    }

    #[test]
    fn dates_people_write() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(dates_in("- 2026-12-20 — Midterm exam"), vec![d(2026, 12, 20)]);
        assert_eq!(dates_in("Exam on 20 Dec 2026 in room 4"), vec![d(2026, 12, 20)]);
        assert_eq!(dates_in("due Dec 5, 2026"), vec![d(2026, 12, 5)]);
        assert_eq!(dates_in("the 3rd January 2027 deadline"), vec![d(2027, 1, 3)]);
        assert!(dates_in("folder 09_Dec_2026").is_empty());
        assert!(dates_in("call 555-1234, page 12 of 2026 pages").is_empty());
        assert!(dates_in("12026-12-200").is_empty());
    }
}
