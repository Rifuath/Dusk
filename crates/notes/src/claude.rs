//! Claude as a study helper, through the Claude Code CLI you already use (`claude -p`, your
//! subscription; no API key). It runs in the folder it's about, reads what's there (PDFs,
//! pictures, screenshots, subtitle files, the links in your notes) and writes its note:
//!
//!   a class day     ~/Context/College/Mathematics/09_Dec_2026/Claude.md
//!   a whole course  ~/Context/College/Mathematics/Claude.md
//!   everything      ~/Context/Notes/Overview.md
//!
//! Dates it finds go in as `- 2026-12-20 — Midterm`, so they show under “Coming up”.
//! It may only read and write files (no shell), and it's told to change nothing but its note.

use dusk_core::{ctx, notebook};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    /// One class day: its folder, "College", "Mathematics".
    Day(PathBuf, String, String),
    /// A course: its folder, "College", "Mathematics".
    Session(PathBuf, String, String),
    /// Every context.
    All,
}

impl Scope {
    /// The folder Claude works in.
    pub fn dir(&self) -> PathBuf {
        match self {
            Scope::Day(d, ..) | Scope::Session(d, ..) => d.clone(),
            Scope::All => ctx::root(),
        }
    }
    /// The note it writes.
    pub fn note(&self) -> PathBuf {
        match self {
            Scope::All => notebook::normal_dir().join("Overview.md"),
            s => s.dir().join(notebook::CLAUDE),
        }
    }
    /// "Mathematics · 9 Dec", "Mathematics (all days)", "everything"
    pub fn label(&self) -> String {
        match self {
            Scope::Day(d, _, s) => {
                let day = d.file_name().and_then(|n| ctx::parse_day(&n.to_string_lossy())).map(|d| d.format("%-d %b").to_string()).unwrap_or_default();
                format!("{s} · {day}")
            }
            Scope::Session(_, _, s) => format!("{s} (all days)"),
            Scope::All => "everything".into(),
        }
    }
    /// The scope a note belongs to: its day, else its course, else everything.
    pub fn of(note: &notebook::Note) -> Scope {
        if note.context.is_empty() {
            return Scope::All;
        }
        match note.day {
            Some(_) => Scope::Day(note.dir(), note.context.clone(), note.session.clone()),
            None => Scope::Session(note.dir(), note.context.clone(), note.session.clone()),
        }
    }
    /// The course around a day.
    pub fn course(&self) -> Scope {
        match self {
            Scope::Day(d, c, s) => Scope::Session(d.parent().map(Path::to_path_buf).unwrap_or_default(), c.clone(), s.clone()),
            s => s.clone(),
        }
    }
}

const RULES: &str = "Rules: only create or change the one note file named below; never move, rename, \
change or delete any other file. Write in clear, plain English, in Markdown. Write every date \
as YYYY-MM-DD (work out relative ones like \"next Friday\" from today's date). Tags are \
lowercase words with hyphens, written like #calculus. Pictures you include are written as \
![name](relative/path) on a line of their own.";

/// What Claude is asked. `ask`: a question instead of a summary.
pub fn prompt(scope: &Scope, ask: Option<&str>, today: chrono::NaiveDate) -> String {
    let note = scope.note();
    let note_name = match scope {
        Scope::All => "Notes/Overview.md".to_string(),
        _ => notebook::CLAUDE.to_string(),
    };
    let today = today.format("%Y-%m-%d (%A)");
    let place = match scope {
        Scope::Day(d, c, s) => format!(
            "This folder is one class day of “{s}” (in “{c}”), the day folder {}. It holds what came \
             from that class: downloaded files, PDFs, pictures, screenshots (in Screenshots/), maybe \
             subtitle files (.srt, .vtt) or transcripts, and the user's own notes in Notes.md (which may \
             list web links: read those pages too).",
            d.file_name().unwrap_or_default().to_string_lossy()
        ),
        Scope::Session(_, c, s) => format!(
            "This folder holds every class day of “{s}” (in “{c}”): day folders named like 09_Dec_2026, \
             each with that day's files, the user's Notes.md and often a Claude.md summary. Read the \
             Notes.md and Claude.md of each day first; open the other files only for what they don't cover."
        ),
        Scope::All => "This folder holds everything: each top folder is a context (like College), its \
             subfolders are sessions (courses), and those hold day folders (09_Dec_2026) with files, the \
             user's Notes.md and Claude.md summaries. Notes/ has notes written outside sessions. Read the \
             Claude.md and Notes.md files (and Claude.md of each session); don't open every file."
            .to_string(),
    };
    let task = match (scope, ask) {
        (_, Some(q)) => format!(
            "Answer this question from the files here: «{q}». Add the answer to the end of {note_name} \
             (make it if it's missing; keep what's there) as a section “## Q: {q}” followed by the answer \
             with the files it comes from. Then print just the answer."
        ),
        (Scope::Day(_, _, s), None) => format!(
            "Read everything useful here (look at the pictures and screenshots too). Then write \
             {note_name} (replace it if it's there) with exactly these parts:\n\
             # {s} · <the day, like 9 Dec 2026>\n\
             <one line of 3 to 6 #tags>\n\
             ## Summary\n<short paragraphs: what the class covered>\n\
             ## Key points\n<a list: definitions, formulas, names, steps worth remembering>\n\
             ## Important dates\n<every exam, test, deadline or assignment mentioned, as “- YYYY-MM-DD — what”, \
             or “None mentioned”>\n\
             ## Revise\n<5 to 10 questions to test yourself, each as “- [ ] question” with the answer on the \
             next line indented as “  - Answer: …”>\n\
             ## Files\n<each file you used as a link [name](path), and the 1 to 3 most useful pictures or \
             screenshots as ![name](path) lines>"
        ),
        (Scope::Session(_, _, s), None) => format!(
            "Write {note_name} here (replace it if it's there): an overview of the whole course so far, \
             with exactly these parts:\n\
             # {s} · overview\n<one line of #tags>\n\
             ## Where we are\n<a short paragraph>\n\
             ## Topics so far\n<per day, newest last: the day, its main topics, and a link to that day's \
             Claude.md or Notes.md>\n\
             ## Important dates\n<every date that matters, upcoming first, as “- YYYY-MM-DD — what”>\n\
             ## Revision plan\n<what to revise, in order, until the next exam or deadline>\n\
             ## Questions\n<8 to 12 harder questions that mix the days, as “- [ ] question” with “  - Answer: …”>"
        ),
        (Scope::All, None) => format!(
            "Write {note_name} (replace it if it's there): a broad overview across all contexts, with \
             exactly these parts:\n\
             # Overview · <today, like 9 Dec 2026>\n\
             ## Coming up\n<every date from today on, soonest first, as “- YYYY-MM-DD — what (context › session)”>\n\
             ## Each course\n<per context and session: where it stands in a sentence or two, and a link to \
             its notes>\n\
             ## This week\n<a short plan: what to revise or finish first>\n\
             ## Threads\n<topics or #tags that connect different courses, if any>"
        ),
    };
    format!("You are the study helper inside the user's notes app. Today is {today}.\n\n{place}\n\n{task}\n\n{RULES}\n\nThe note file: {}", note.display())
}

/// The `claude` program: on PATH, else where its installer puts it (i3 starts us without
/// ~/.local/bin on PATH).
pub fn program() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for d in path.split(':') {
            let p = Path::new(d).join("claude");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let h = dusk_core::config::home();
    [h.join(".local/bin/claude"), h.join(".claude/local/claude"), PathBuf::from("/usr/local/bin/claude"), PathBuf::from("/usr/bin/claude")].into_iter().find(|p| p.is_file())
}

/// The command (not started).
pub fn command(scope: &Scope, ask: Option<&str>) -> Option<Command> {
    let prog = program()?;
    let dir = scope.dir();
    let mut c = Command::new(prog);
    c.current_dir(&dir)
        .arg("-p")
        .arg(prompt(scope, ask, chrono::Local::now().date_naive()))
        .args(["--permission-mode", "acceptEdits"])
        .args(["--allowedTools", "Read", "Glob", "Grep", "Write", "Edit", "WebFetch"])
        .args(["--disallowedTools", "Bash"])
        .args(["--output-format", "text"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if *scope == Scope::All {
        let _ = std::fs::create_dir_all(notebook::normal_dir());
    }
    Some(c)
}

/// Start it.
pub fn start(scope: &Scope, ask: Option<&str>) -> Result<Child, String> {
    let mut c = command(scope, ask).ok_or("Claude Code isn't installed (the claude command)")?;
    c.spawn().map_err(|e| format!("Couldn't start Claude: {e}"))
}

/// Wait for it: Ok(what it printed) or Err(the reason).
pub fn finish(child: Child) -> Result<String, String> {
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        Ok(text)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let why = err.lines().chain(text.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("it stopped").to_string();
        Err(why.chars().take(160).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_name_the_note_and_rules() {
        let d = PathBuf::from("/h/Context/College/Mathematics/09_Dec_2026");
        let day = Scope::Day(d.clone(), "College".into(), "Mathematics".into());
        let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let p = prompt(&day, None, t);
        assert!(p.contains("2026-12-09 (Wednesday)"));
        assert!(p.contains("## Important dates"));
        assert!(p.contains("/h/Context/College/Mathematics/09_Dec_2026/Claude.md"));
        assert!(p.contains("never move"));
        assert_eq!(day.course(), Scope::Session(PathBuf::from("/h/Context/College/Mathematics"), "College".into(), "Mathematics".into()));
        assert_eq!(day.label(), "Mathematics · 9 Dec");
        let q = prompt(&day.course(), Some("When is the exam?"), t);
        assert!(q.contains("## Q: When is the exam?"));
        assert!(prompt(&Scope::All, None, t).contains("## Coming up"));
    }
}
