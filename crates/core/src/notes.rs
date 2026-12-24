//! Notification history: dusk-notify appends every notification to `~/.cache/dusk/notes`
//! (one per line, tab-separated, escaped), and `dusk-pick notes` shows and dismisses them.
//! Plain std, so it's easy to test.

use std::ffi::OsString;
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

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
    /// What it's about (a LocalSend transfer): a later notification with the same key takes
    /// this one's place, so "wants to send" becomes "received". Empty: nothing.
    pub key: String,
    /// The files it's about, when it says something arrived.
    pub got: Option<Received>,
}

/// Files that arrived, as dusk-send tells it (the `x-dusk-received` hint) and as it's stored.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Received {
    pub from: String,
    /// Where they are (their common folder).
    pub folder: PathBuf,
    /// How many came; `files` has only the first few.
    pub count: usize,
    pub files: Vec<PathBuf>,
}

impl Received {
    /// How many files are named in full.
    pub const MAX: usize = 12;

    /// `from,count,folder,file,file…`, percent-encoded: no tabs, and no colons either, which
    /// notify-send doesn't take in a hint.
    pub fn encode(&self) -> String {
        let path = |p: &Path| percent(p.as_os_str().as_bytes());
        let mut v = vec![percent(self.from.as_bytes()), self.count.to_string(), path(&self.folder)];
        v.extend(self.files.iter().take(Self::MAX).map(|p| path(p)));
        v.join(",")
    }

    pub fn decode(s: &str) -> Option<Received> {
        let mut it = s.split(',');
        let from = String::from_utf8_lossy(&unpercent(it.next()?)).into_owned();
        let count = it.next()?.parse().ok()?;
        let mut paths = it.map(|p| PathBuf::from(OsString::from_vec(unpercent(p))));
        let folder = paths.next().filter(|p| p.is_absolute())?;
        Some(Received { from, count, folder, files: paths.collect() })
    }
}

/// A path as it goes in a file:// address.
pub fn percent(b: &[u8]) -> String {
    let mut o = String::with_capacity(b.len());
    for &c in b {
        if c.is_ascii_alphanumeric() || b"/._-".contains(&c) {
            o.push(c as char);
        } else {
            o.push_str(&format!("%{c:02X}"));
        }
    }
    o
}

pub fn unpercent(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        o.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    o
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
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.ms,
            self.sid,
            self.id,
            self.urgency,
            self.missed as u8,
            esc(&self.app),
            esc(&self.summary),
            esc(&self.body),
            esc(&self.icon),
            esc(&self.key),
            self.got.as_ref().map(Received::encode).unwrap_or_default()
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
            key: f.get(9).map(|s| unesc(s)).unwrap_or_default(),
            got: f.get(10).and_then(|s| Received::decode(s)),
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
        } else if let Some(old) = out.iter_mut().rev().find(|o| !n.key.is_empty() && o.key == n.key) {
            // the next step of the same thing: it happened now
            *old = n;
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

/// An offer nobody answered: its notification (by key) counts as missed. Nothing happens when
/// it isn't in the history, or something came of it.
pub fn mark_missed(path: &Path, key: &str) -> std::io::Result<()> {
    match load(path).into_iter().rev().find(|n| !key.is_empty() && n.key == key) {
        Some(n) if !n.missed && n.got.is_none() => append(path, &Note { missed: true, ..n }),
        _ => Ok(()),
    }
}

/// Notifications was opened now: what was missed until here has been seen.
pub fn mark_seen(path: &Path) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let _ = std::fs::write(path.with_extension("seen"), now.to_string());
}

/// How many were missed since Notifications was last opened (the bell on the bar).
pub fn missed(path: &Path) -> usize {
    let seen: u64 = std::fs::read_to_string(path.with_extension("seen")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    load(path).iter().filter(|n| n.missed && n.ms > seen).count()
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
    fn received() {
        let r = Received {
            from: "Rifey's S22, blue".into(),
            folder: "/home/a b/Downloads".into(),
            count: 30,
            files: vec!["/home/a b/Downloads/50%, 12:30\tü.jpg".into(), "/x/y.mp4".into()],
        };
        assert!(!r.encode().contains([':', '\t', ' ']));
        assert_eq!(Received::decode(&r.encode()), Some(r.clone()));
        assert_eq!(Received::decode(""), None);
        assert_eq!(Received::decode("a,1,relative"), None);
        let a = Note { key: "k".into(), got: Some(r), ..n(5, 1, 2, "LocalSend", "Received") };
        assert_eq!(Note::parse(&a.line()), Some(a));
        // a line from before there were keys
        let old = Note::parse("5\t1\t2\t1\t0\tapp\thi\tbody\ticon").unwrap();
        assert_eq!((old.key.as_str(), old.got), ("", None));
    }

    #[test]
    fn one_row_per_transfer() {
        let k = |ms, id, key: &str, s: &str| Note { key: key.into(), ..n(ms, 7, id, "LocalSend", s) };
        let text = [k(1, 1, "a", "wants to send"), k(2, 2, "b", "wants to send"), k(9, 3, "a", "received")].map(|n| n.line() + "\n").concat();
        let all = parse_all(&text);
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].summary.as_str(), all[0].ms), ("received", 9));

        let p = std::env::temp_dir().join(format!("dusk-notes-missed-{}", std::process::id()));
        save(&p, &all).unwrap();
        mark_missed(&p, "b").unwrap();
        mark_missed(&p, "gone").unwrap();
        mark_missed(&p, "").unwrap();
        let all = load(&p);
        assert_eq!(all.iter().map(|n| (n.ms, n.missed)).collect::<Vec<_>>(), [(9, false), (2, true)]);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn missed_until_seen() {
        let p = std::env::temp_dir().join(format!("dusk-notes-seen-{}", std::process::id()));
        let _ = std::fs::remove_file(p.with_extension("seen"));
        let miss = |ms, id| Note { missed: true, ..n(ms, 1, id, "a", "x") };
        save(&p, &[miss(1, 1), n(2, 1, 2, "a", "shown"), miss(3, 3)]).unwrap();
        assert_eq!(missed(&p), 2);
        mark_seen(&p);
        assert_eq!(missed(&p), 0);
        append(&p, &miss(u64::MAX, 4)).unwrap();
        assert_eq!(missed(&p), 1);
        let _ = std::fs::remove_file(p.with_extension("seen"));
        let _ = std::fs::remove_file(&p);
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
