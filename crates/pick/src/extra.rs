//! Item sources for the emoji picker, clipboard history and window switcher
//! (they all use the launcher-style list).

use crate::sources::{copy_text, ic, usage, Item, Outcome};
use dusk_core::{sys, Palette};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- emoji

const EMOJI_TEST: &str = "/usr/share/unicode/emoji/emoji-test.txt";

/// A few dozen common ones, for systems without the `unicode-emoji` data file.
const FALLBACK: &[(&str, &str)] = &[
    ("😀", "grinning face"), ("😂", "face with tears of joy"), ("🙂", "slightly smiling face"), ("😉", "winking face"),
    ("😍", "smiling face with heart-eyes"), ("😎", "smiling face with sunglasses"), ("🤔", "thinking face"), ("😅", "grinning face with sweat"),
    ("😭", "loudly crying face"), ("😴", "sleeping face"), ("😡", "enraged face"), ("🥲", "smiling face with tear"),
    ("👍", "thumbs up"), ("👎", "thumbs down"), ("👋", "waving hand"), ("🙏", "folded hands"), ("👏", "clapping hands"),
    ("💪", "flexed biceps"), ("👀", "eyes"), ("❤️", "red heart"), ("🔥", "fire"), ("✨", "sparkles"), ("🎉", "party popper"),
    ("✅", "check mark button"), ("❌", "cross mark"), ("⚠️", "warning"), ("💡", "light bulb"), ("📌", "pushpin"),
    ("🚀", "rocket"), ("☕", "hot beverage"), ("🌙", "crescent moon"), ("⭐", "star"), ("🎵", "musical note"), ("💻", "laptop"),
];

pub fn emoji(p: &Palette) -> Vec<Item> {
    let mut list: Vec<(String, String, String)> = vec![]; // (emoji, name, group)
    if let Ok(text) = std::fs::read_to_string(EMOJI_TEST) {
        let mut group = String::new();
        for l in text.lines() {
            if let Some(g) = l.strip_prefix("# group: ") {
                group = g.trim().to_string();
                continue;
            }
            // 1F600 ; fully-qualified # 😀 E1.0 grinning face
            let Some((_, rest)) = l.split_once("; fully-qualified") else { continue };
            let Some((_, desc)) = rest.split_once('#') else { continue };
            let mut it = desc.trim().splitn(3, ' ');
            let (Some(e), Some(_ver), Some(name)) = (it.next(), it.next(), it.next()) else { continue };
            list.push((e.to_string(), name.to_string(), group.clone()));
        }
    }
    if list.is_empty() {
        list = FALLBACK.iter().map(|(e, n)| (e.to_string(), n.to_string(), String::new())).collect();
    }
    let used = usage();
    let count = |e: &str| used.get(&format!("emoji:{e}")).copied().unwrap_or(0);
    // recently used first, then the usual order
    list.sort_by_key(|(e, _, _)| std::cmp::Reverse(count(e)));
    list.into_iter()
        .map(|(e, name, group)| {
            let mut it = Item::new(Box::leak(e.clone().into_boxed_str()), p.text, name);
            it.detail = group;
            it.id = e;
            it
        })
        .collect()
}

pub fn pick_emoji(it: &Item) -> Outcome {
    copy_text(&it.id);
    crate::sources::bump_usage(&format!("emoji:{}", it.id));
    let _ = sys::run_ok("notify-send", &["-t", "1500", &format!("Copied {}", it.id), &it.label]);
    Outcome::Close
}

// ---------------------------------------------------------------- clipboard history

/// Written by dusk-clip: one file per entry, named by time (newest sorts last).
pub fn clip_dir() -> PathBuf {
    sys::cache_dir().join("clip")
}

fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut b = [0u8; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut b).ok()?;
    let be = |o: usize| u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    (&b[1..4] == b"PNG").then(|| (be(16), be(20)))
}

pub fn clip(p: &Palette) -> Vec<Item> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(clip_dir()).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.retain(|f| matches!(f.extension().and_then(|e| e.to_str()), Some("txt") | Some("png")));
    files.sort();
    files.reverse();
    let mut out = vec![];
    for f in files {
        let png = f.extension().and_then(|e| e.to_str()) == Some("png");
        let mut it = if png {
            let mut it = Item::new("\u{f02e9}", p.pink, "Image");
            if let Some((w, h)) = png_size(&f) {
                it.detail = format!("{w}×{h}");
            }
            it
        } else {
            let Ok(text) = std::fs::read_to_string(&f) else { continue };
            let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let label: String = one.chars().take(140).collect();
            let mut it = Item::new("\u{f0219}", p.accent, label);
            let lines = text.lines().count();
            it.detail = if lines > 1 { format!("{lines} lines") } else { format!("{} chars", text.chars().count()) };
            it
        };
        it.id = f.display().to_string();
        out.push(it);
    }
    if out.is_empty() {
        let mut it = Item::new(ic::APP, p.overlay1, "Nothing copied yet");
        it.header = true;
        out.push(it);
    }
    out
}

pub fn pick_clip(it: &Item) -> Outcome {
    let path = Path::new(&it.id);
    if path.extension().and_then(|e| e.to_str()) == Some("png") {
        let _ = std::process::Command::new("xclip").args(["-selection", "clipboard", "-t", "image/png", "-i"]).arg(path).status();
    } else if let Ok(t) = std::fs::read_to_string(path) {
        copy_text(&t);
    }
    Outcome::Close
}

pub fn forget_clip(it: &Item) {
    if Path::new(&it.id).starts_with(clip_dir()) {
        let _ = std::fs::remove_file(&it.id);
    }
}

// ---------------------------------------------------------------- windows

pub fn windows(p: &Palette) -> Vec<Item> {
    let Ok(mut i3) = dusk_core::i3::I3::connect() else { return vec![] };
    let Ok(tree) = i3.tree() else { return vec![] };
    dusk_core::i3::windows_mru(&tree)
        .into_iter()
        .map(|(w, ws)| {
            let title = if w.title.is_empty() { w.class.clone() } else { w.title.clone() };
            let mut it = Item::new(ic::APP, if w.urgent { p.peach } else { p.subtext0 }, title);
            it.detail = if w.class.is_empty() { format!("workspace {ws}") } else { format!("{} · workspace {ws}", w.class) };
            it.image = w.class.to_lowercase();
            it.id = w.id.to_string();
            it.active = w.focused;
            it
        })
        .collect()
}

pub fn pick_window(it: &Item) -> Outcome {
    if let Ok(mut i3) = dusk_core::i3::I3::connect() {
        let _ = i3.command(&format!("[con_id={}] focus", it.id));
    }
    Outcome::Close
}
