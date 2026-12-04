//! Clipboard history entries, as dusk-clip stores them: one file per copy in
//! ~/.cache/dusk/clip, named `<unix ms>.txt` or `<unix ms>.png` (newest sorts last).
//! Plain std, so it's easy to test.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Text,
    Image,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: Kind,
    /// When it was copied (unix ms, from the file name).
    pub ms: u64,
    /// The text (empty for images).
    pub text: String,
    /// Image size in pixels.
    pub size: Option<(u32, u32)>,
}

impl Entry {
    /// One line for the list: whitespace squeezed.
    pub fn summary(&self, max_chars: usize) -> String {
        match self.kind {
            Kind::Image => "Image".into(),
            Kind::Text => one_line(&self.text, max_chars),
        }
    }

    /// "12 lines · 340 chars" / "1920 × 1080 image"
    pub fn detail(&self) -> String {
        match self.kind {
            Kind::Image => match self.size {
                Some((w, h)) => format!("{w} × {h} image"),
                None => "image".into(),
            },
            Kind::Text => {
                let lines = self.text.lines().count().max(1);
                let chars = self.text.chars().count();
                if lines > 1 {
                    format!("{lines} lines · {chars} chars")
                } else {
                    format!("{chars} char{}", if chars == 1 { "" } else { "s" })
                }
            }
        }
    }
}

/// Everything in `dir`, newest first.
pub fn load(dir: &Path) -> Vec<Entry> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.retain(|f| matches!(f.extension().and_then(|e| e.to_str()), Some("txt") | Some("png")));
    files.sort();
    files.reverse();
    files
        .into_iter()
        .filter_map(|path| {
            let ms = ms_of(&path);
            if path.extension().and_then(|e| e.to_str()) == Some("png") {
                let size = png_size(&path);
                Some(Entry { path, kind: Kind::Image, ms, text: String::new(), size })
            } else {
                let text = std::fs::read_to_string(&path).ok()?;
                Some(Entry { path, kind: Kind::Text, ms, text, size: None })
            }
        })
        .collect()
}

pub fn ms_of(p: &Path) -> u64 {
    p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// Width and height from a PNG's header.
pub fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut b = [0u8; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut b).ok()?;
    let be = |o: usize| u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    (&b[1..4] == b"PNG").then(|| (be(16), be(20)))
}

/// "just now", "5 min ago", "3 h ago", "yesterday", "4 days ago"
pub fn ago(now_ms: u64, ms: u64) -> String {
    let s = now_ms.saturating_sub(ms) / 1000;
    match s {
        0..=44 => "just now".into(),
        45..=3599 => format!("{} min ago", (s + 30) / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => format!("{} days ago", s / 86_400),
    }
}

pub fn one_line(text: &str, max_chars: usize) -> String {
    let squeezed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if squeezed.chars().count() > max_chars {
        format!("{}…", squeezed.chars().take(max_chars.saturating_sub(1)).collect::<String>())
    } else {
        squeezed
    }
}

/// Every word of the query is in the text ("image" finds pictures).
pub fn matches(e: &Entry, q: &str) -> bool {
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return true;
    }
    let hay = match e.kind {
        Kind::Image => "image picture png screenshot".to_string(),
        Kind::Text => e.text.to_lowercase(),
    };
    words.iter().all(|w| hay.contains(w.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Entry {
        Entry { path: PathBuf::from("/x/0000001700000000000.txt"), kind: Kind::Text, ms: 0, text: t.into(), size: None }
    }

    #[test]
    fn ages() {
        let now = 10_000_000_000;
        assert_eq!(ago(now, now - 5_000), "just now");
        assert_eq!(ago(now, now - 5 * 60_000), "5 min ago");
        assert_eq!(ago(now, now - 3 * 3_600_000), "3 h ago");
        assert_eq!(ago(now, now - 30 * 3_600_000), "yesterday");
        assert_eq!(ago(now, now - 4 * 86_400_000), "4 days ago");
        assert_eq!(ago(now, now + 1_000), "just now"); // clock skew
    }

    #[test]
    fn summaries() {
        assert_eq!(one_line("  fn main() {\n    println!();\n}  ", 100), "fn main() { println!(); }");
        assert_eq!(one_line("abcdef", 4), "abc…");
        assert_eq!(text("one\ntwo\nthree").detail(), "3 lines · 13 chars");
        assert_eq!(text("hi").detail(), "2 chars");
        let img = Entry { kind: Kind::Image, size: Some((1920, 1080)), ..text("") };
        assert_eq!(img.detail(), "1920 × 1080 image");
        assert_eq!(img.summary(10), "Image");
    }

    #[test]
    fn searching() {
        let e = text("Hello World from dusk");
        assert!(matches(&e, "world HELLO"));
        assert!(!matches(&e, "world bye"));
        assert!(matches(&e, ""));
        let img = Entry { kind: Kind::Image, ..text("") };
        assert!(matches(&img, "image"));
        assert!(!matches(&img, "hello"));
    }

    #[test]
    fn names_and_files() {
        assert_eq!(ms_of(Path::new("/c/0001733000000123.txt")), 1_733_000_000_123);
        assert_eq!(ms_of(Path::new("/c/junk.txt")), 0);
        let dir = std::env::temp_dir().join(format!("dusk-clip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0000000000000001.txt"), "old").unwrap();
        std::fs::write(dir.join("0000000000000002.txt"), "new").unwrap();
        std::fs::write(dir.join("notes.md"), "ignored").unwrap();
        let l = load(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(l.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["new", "old"]);
    }
}
