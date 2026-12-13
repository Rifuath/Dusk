//! The music folder: every song and video in it and the folders inside it.

use dusk_core::filekind::{self, Kind};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Something mpv can play the sound of (notes for a synthesiser it can't).
pub fn plays(name: &str) -> bool {
    matches!(filekind::of(name), Some(Kind::Music | Kind::Video)) && !matches!(filekind::ext(name).as_str(), "mid" | "midi")
}

pub fn is_video(p: &Path) -> bool {
    filekind::of(&p.to_string_lossy()) == Some(Kind::Video)
}

/// Every file that plays, in order. Links to folders aren't followed (they can go in circles).
pub fn scan(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(e.path());
            } else if plays(&name) {
                out.push(e.path());
            }
        }
    }
    out.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// A folder, and how many play in it.
    Dir(PathBuf, usize),
    File(PathBuf),
}

/// What's in a folder: folders first.
pub fn inside(all: &[PathBuf], dir: &Path) -> Vec<Row> {
    let mut dirs: BTreeMap<(String, PathBuf), usize> = BTreeMap::new();
    let mut files = vec![];
    for p in all {
        let Ok(rest) = p.strip_prefix(dir) else { continue };
        let mut c = rest.components();
        match (c.next(), c.next()) {
            (Some(d), Some(_)) => *dirs.entry((d.as_os_str().to_string_lossy().to_lowercase(), dir.join(d))).or_default() += 1,
            (Some(_), None) => files.push(Row::File(p.clone())),
            _ => {}
        }
    }
    dirs.into_iter().map(|((_, d), n)| Row::Dir(d, n)).chain(files).collect()
}

/// Every file whose path below the music folder has all the words ("beatles help").
pub fn find(all: &[PathBuf], root: &Path, query: &str) -> Vec<Row> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    let has = |p: &&PathBuf| {
        let t = p.strip_prefix(root).unwrap_or(p).to_string_lossy().to_lowercase();
        words.iter().all(|w| t.contains(w))
    };
    all.iter().filter(has).cloned().map(Row::File).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding_what_plays() {
        let d = std::env::temp_dir().join(format!("dusk-music-lib-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Beatles/Help")).unwrap();
        std::fs::create_dir_all(d.join(".hidden")).unwrap();
        for f in ["Beatles/Help/01 Help.FLAC", "Beatles/x.opus", "b.mkv", "A.m4b", "notes.txt", "tune.mid", ".hidden/h.mp3"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        std::os::unix::fs::symlink(&d, d.join("again")).unwrap();
        let all = scan(&d);
        assert_eq!(all.len(), 4);
        assert_eq!(inside(&all, &d), vec![Row::Dir(d.join("Beatles"), 2), Row::File(d.join("A.m4b")), Row::File(d.join("b.mkv"))]);
        assert_eq!(find(&all, &d, "beatles 01"), vec![Row::File(d.join("Beatles/Help/01 Help.FLAC"))]);
        // the folder's own path doesn't count
        assert!(find(&all, &d, "dusk-music-lib").is_empty());
        assert!(is_video(&d.join("b.mkv")) && !is_video(&d.join("A.m4b")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
