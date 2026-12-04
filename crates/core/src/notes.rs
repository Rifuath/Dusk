//! Notification history: dusk-notify appends every notification to `~/.cache/dusk/notes`
//! (one per line, tab-separated, escaped), and `dusk-pick notes` shows and dismisses them.
//! Plain std, so it's easy to test.

use std::io::Write;
use std::path::Path;

/// How many notifications are kept.
pub const KEEP: usize = 200;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Note {
    /// When it arrived (unix ms).
    pub ms: u64,
    /// Which dusk-notify run sent it (ids restart with every run).
    pub sid: u64,
    /// Notification id: an update (same sid + id) replaces the earlier line.
    pub id: u32,
    pub urgency: u8,
    /// Arrived during Do-not-disturb, so it never popped up.
    pub missed: bool,
    pub app: String,
    pub summary: String,
    /// Body as sent (may contain <b>, <i>, <u> markup): see [`plain`].
    pub body: String,
    pub icon: String,
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\t' => o.push_str("\\t"),
            '\n' => o.push_str("\\n"),
            '\r' => {}
            c => o.push(c),
        }
    }
    o
}

fn unesc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => o.push('\t'),
                Some('n') => o.push('\n'),
                Some(c) => o.push(c),
                None => {}
            }
        } else {
            o.push(c);
        }
    }
    o
}

impl Note {
    pub fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.ms,
            self.sid,
            self.id,
            self.urgency,
            self.missed as u8,
            esc(&self.app),
            esc(&self.summary),
            esc(&self.body),
            esc(&self.icon)
        )
    }

    pub fn parse(line: &str) -> Option<Note> {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 8 {
            return None;
        }
        Some(Note {
            ms: f[0].parse().ok()?,
            sid: f[1].parse().ok()?,
            id: f[2].parse().ok()?,
            urgency: f[3].parse().ok()?,
            missed: f[4] == "1",
            app: unesc(f[5]),
            summary: unesc(f[6]),
            body: unesc(f[7]),
            icon: f.get(8).map(|s| unesc(s)).unwrap_or_default(),
        })
    }

    /// Does every word of `query` appear in the app, summary or body?
    pub fn matches(&self, query: &str) -> bool {
        let all = format!("{} {} {}", self.app, self.summary, plain(&self.body)).to_lowercase();
        query.to_lowercase().split_whitespace().all(|w| all.contains(w))
    }

    /// The app's name for showing ("notify-send" and empty become "Notification").
    pub fn app_name(&self) -> &str {
        match self.app.trim() {
            "" | "notify-send" => "Notification",
            a => a,
        }
    }
}

/// The file's lines as notes, oldest first, keeping only the latest version of each.
pub fn parse_all(text: &str) -> Vec<Note> {
    let notes: Vec<Note> = text.lines().filter_map(Note::parse).collect();
    let mut out: Vec<Note> = Vec::with_capacity(notes.len());
    for n in notes {
        if let Some(old) = out.iter_mut().rev().find(|o| o.sid == n.sid && o.id == n.id && n.sid != 0) {
            // an update: keep its first arrival time, take the new text
            let ms = old.ms;
            *old = Note { ms, ..n };
        } else {
            out.push(n);
        }
    }
    out
}

/// Everything stored, oldest first.
pub fn load(path: &Path) -> Vec<Note> {
    parse_all(&std::fs::read_to_string(path).unwrap_or_default())
}

/// Rewrite the file with `notes` (oldest first).
pub fn save(path: &Path, notes: &[Note]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut s = String::new();
    for n in notes {
        s.push_str(&n.line());
        s.push('\n');
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, s)?;
    std::fs::rename(tmp, path)
}

/// Add one; now and then the file is squeezed back to the newest [`KEEP`].
pub fn append(path: &Path, n: &Note) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let big = std::fs::metadata(path).map(|m| m.len() > 256 * 1024).unwrap_or(false);
    if big {
        let mut all = load(path);
        all.push(n.clone());
        let all = parse_all(&all.iter().map(|n| n.line() + "\n").collect::<String>());
        let from = all.len().saturating_sub(KEEP);
        return save(path, &all[from..]);
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{}", n.line())
}

/// Display order: apps by their newest notification, each app's notifications newest first.
/// Returns indices into `notes`.
pub fn grouped(notes: &[Note], keep: impl Fn(&Note) -> bool) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..notes.len()).filter(|&i| keep(&notes[i])).collect();
    // newest first
    idx.sort_by(|&a, &b| notes[b].ms.cmp(&notes[a].ms).then(b.cmp(&a)));
    let mut apps: Vec<&str> = vec![];
    for &i in &idx {
        let a = notes[i].app_name();
        if !apps.contains(&a) {
            apps.push(a);
        }
    }
    let mut out = Vec::with_capacity(idx.len());
    for a in apps {
        out.extend(idx.iter().copied().filter(|&i| notes[i].app_name() == a));
    }
    out
}

/// Notification markup as plain text: tags dropped, entities decoded.
pub fn plain(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => o.push(c),
            _ => {}
        }
    }
    o.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(ms: u64, sid: u64, id: u32, app: &str, summary: &str) -> Note {
        Note { ms, sid, id, app: app.into(), summary: summary.into(), ..Default::default() }
    }

    #[test]
    fn round_trip() {
        let a = Note { body: "two\nlines\twith \\ tab".into(), icon: "/x/y.png".into(), missed: true, urgency: 2, ..n(5, 1, 2, "Fire\tfox", "hi") };
        assert_eq!(Note::parse(&a.line()), Some(a.clone()));
        assert!(!a.line().contains('\n'));
        assert_eq!(Note::parse("garbage"), None);
    }

    #[test]
    fn updates_replace() {
        let text = [n(1, 7, 1, "a", "10%"), n(2, 7, 2, "b", "x"), n(3, 7, 1, "a", "90%"), n(4, 8, 1, "a", "new run")].map(|n| n.line() + "\n").concat();
        let all = parse_all(&text);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].summary, "90%");
        assert_eq!(all[0].ms, 1);
        assert_eq!(all[2].summary, "new run");
    }

    #[test]
    fn grouping() {
        let all = vec![n(1, 1, 1, "Firefox", "a"), n(2, 1, 2, "notify-send", "b"), n(3, 1, 3, "Firefox", "c"), n(4, 1, 4, "", "d")];
        // Firefox (newest 3) after "Notification" (newest 4)
        assert_eq!(grouped(&all, |_| true), [3, 1, 2, 0]);
        assert_eq!(grouped(&all, |n| n.matches("firefox")), [2, 0]);
    }

    #[test]
    fn markup() {
        assert_eq!(plain("<b>Hi</b> &amp; <i>bye</i> 1 &lt; 2"), "Hi & bye 1 < 2");
    }

    #[test]
    fn file() {
        let p = std::env::temp_dir().join(format!("dusk-notes-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        append(&p, &n(1, 1, 1, "a", "x")).unwrap();
        append(&p, &n(2, 1, 2, "b", "y")).unwrap();
        assert_eq!(load(&p).len(), 2);
        save(&p, &load(&p)[1..]).unwrap();
        assert_eq!(load(&p)[0].summary, "y");
        let _ = std::fs::remove_file(&p);
    }
}
