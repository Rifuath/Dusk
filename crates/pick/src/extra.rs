//! Item source for the clipboard history (it uses the launcher-style list).

use crate::sources::{copy_text, ic, Item, Outcome};
use dusk_core::{sys, Palette};
use std::path::{Path, PathBuf};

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
