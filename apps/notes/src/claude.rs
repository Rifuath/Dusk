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

/// The command (not started), with your settings (which `claude`, which model). It streams
/// what it does (`stream-json`), so each step can be shown.
pub fn command(scope: &Scope, ask: Option<&str>, cfg: &dusk_core::config::NotesConfig) -> Result<Command, String> {
    if !cfg.claude {
        return Err("Claude is off (Settings › Panels & alerts › Notes and Claude)".into());
    }
    let prog = cfg.claude_program().ok_or("Claude Code isn't on this machine: Settings › Panels & alerts › Notes and Claude installs it")?;
    let dir = scope.dir();
    let mut c = Command::new(prog);
    c.current_dir(&dir)
        .arg("-p")
        .arg(prompt(scope, ask, chrono::Local::now().date_naive()))
        .args(["--permission-mode", "acceptEdits"])
        .args(["--allowedTools", "Read", "Glob", "Grep", "Write", "Edit", "WebFetch"])
        .args(["--disallowedTools", "Bash"])
        .args(["--output-format", "stream-json", "--verbose"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !cfg.model.trim().is_empty() {
        c.args(["--model", cfg.model.trim()]);
    }
    if *scope == Scope::All {
        let _ = std::fs::create_dir_all(notebook::normal_dir());
    }
    Ok(c)
}

/// Start it.
pub fn start(scope: &Scope, ask: Option<&str>, cfg: &dusk_core::config::NotesConfig) -> Result<Child, String> {
    let mut c = command(scope, ask, cfg)?;
    c.spawn().map_err(|e| format!("Couldn't start Claude: {e}"))
}

fn file_name(p: &str) -> String {
    Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string())
}

/// One line of Claude's stream, as a step for people: "Reading Notes.md".
pub fn step(line: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return vec![] };
    if v["type"] != "assistant" {
        return vec![];
    }
    let mut out = vec![];
    for c in v["message"]["content"].as_array().into_iter().flatten() {
        if c["type"] != "tool_use" {
            continue;
        }
        let i = &c["input"];
        let path = i["file_path"].as_str().or(i["path"].as_str()).map(file_name).unwrap_or_default();
        let s = match c["name"].as_str().unwrap_or("") {
            "Read" => format!("Reading {path}"),
            "Write" => format!("Writing {path}"),
            "Edit" | "MultiEdit" => format!("Adding to {path}"),
            "Glob" => match i["pattern"].as_str().unwrap_or("") {
                p if p.contains("**") || p == "*" || p.is_empty() => "Looking through the folder".into(),
                p => format!("Looking for {p}"),
            },
            "Agent" | "Task" => "Handing part of it to a helper".into(),
            "TodoWrite" => "Planning".into(),
            "Grep" => format!("Searching the files for “{}”", i["pattern"].as_str().unwrap_or("")),
            "WebFetch" => {
                let u = i["url"].as_str().unwrap_or("");
                let host = u.split("://").nth(1).unwrap_or(u).split('/').next().unwrap_or(u);
                format!("Opening {host}")
            }
            "WebSearch" => format!("Searching the web for “{}”", i["query"].as_str().unwrap_or("")),
            other => format!("Using {other}"),
        };
        out.push(s.chars().take(90).collect());
    }
    out
}

/// The final line: Ok(its answer) or Err(why it stopped).
fn result(line: &str) -> Option<Result<String, String>> {
    let v = serde_json::from_str::<serde_json::Value>(line).ok()?;
    if v["type"] != "result" {
        return None;
    }
    let text = v["result"].as_str().unwrap_or("").trim().to_string();
    if v["is_error"].as_bool().unwrap_or(false) || v["subtype"].as_str().is_some_and(|s| s != "success") {
        let why = if text.is_empty() { v["subtype"].as_str().unwrap_or("it stopped").replace('_', " ") } else { text };
        return Some(Err(why.chars().take(160).collect()));
    }
    Some(Ok(text))
}

/// Follow it to the end, telling `on_step` each thing it does. Ok(what it said last) or
/// Err(the reason).
pub fn follow(mut child: Child, mut on_step: impl FnMut(String)) -> Result<String, String> {
    use std::io::BufRead;
    let mut last = None;
    if let Some(out) = child.stdout.take() {
        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            for s in step(&line) {
                on_step(s);
            }
            if let Some(r) = result(&line) {
                last = Some(r);
            }
        }
    }
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        use std::io::Read;
        let _ = e.read_to_string(&mut err);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    match last {
        Some(r) => r,
        None if status.success() => Ok(String::new()),
        None => Err(err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it stopped").chars().take(160).collect()),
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

    #[test]
    fn steps_in_plain_words() {
        let read = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"/x/09_Dec_2026/Notes.md"}},{"type":"tool_use","name":"WebFetch","input":{"url":"https://example.org/lecture-7"}}]}}"#;
        assert_eq!(step(read), vec!["Reading Notes.md", "Opening example.org"]);
        assert!(step(r#"{"type":"user"}"#).is_empty());
        assert_eq!(result(r#"{"type":"result","subtype":"success","is_error":false,"result":"Done."}"#), Some(Ok("Done.".into())));
        assert_eq!(result(r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#), Some(Err("error max turns".into())));
        let off = dusk_core::config::NotesConfig { claude: false, ..Default::default() };
        assert!(command(&Scope::All, None, &off).unwrap_err().contains("off"));
        let missing = dusk_core::config::NotesConfig { claude_path: "/nowhere/claude".into(), ..Default::default() };
        assert!(command(&Scope::All, None, &missing).unwrap_err().contains("isn't on this machine"));
    }
}
