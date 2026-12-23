//! The Trash that file managers show (the freedesktop one): put something in it, and take it
//! back out. What's in it still takes its space until it's emptied.

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

/// Where it is: `files` holds what was thrown away, `info` where each came from and when.
pub fn dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::config::home().join(".local/share")).join("Trash")
}

/// Move a file or folder to the Trash, with where it came from, so “Restore” puts it back.
/// Returns where it is now.
pub fn put(path: &Path) -> Result<PathBuf> {
    put_in(&dir(), path)
}

fn put_in(trash: &Path, path: &Path) -> Result<PathBuf> {
    let (files, info) = (trash.join("files"), trash.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) => (a.to_string(), format!(".{b}")),
        None => (name.clone(), String::new()),
    };
    let mut pick = name.clone();
    let mut n = 2;
    while files.join(&pick).symlink_metadata().is_ok() || info_of(trash, &pick).exists() {
        pick = format!("{stem}.{n}{ext}");
        n += 1;
    }
    let enc: String = path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(b) { (*b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    std::fs::write(info_of(trash, &pick), format!("[Trash Info]\nPath={enc}\nDeletionDate={}\n", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")))?;
    if let Err(e) = std::fs::rename(path, files.join(&pick)) {
        let _ = std::fs::remove_file(info_of(trash, &pick));
        return Err(e);
    }
    Ok(files.join(&pick))
}

fn info_of(trash: &Path, name: &str) -> PathBuf {
    trash.join("info").join(format!("{name}.trashinfo"))
}

/// Take `from` (what `put` returned) out again, to `to`. Not when something is there now.
pub fn back(from: &Path, to: &Path) -> Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(Error::new(ErrorKind::AlreadyExists, "something new is in its place"));
    }
    std::fs::rename(from, to)?;
    if let (Some(name), Some(trash)) = (from.file_name(), from.parent().and_then(Path::parent)) {
        let _ = std::fs::remove_file(info_of(trash, &name.to_string_lossy()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let d = std::env::temp_dir().join(format!("dusk-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (trash, note) = (d.join("Trash"), d.join("a b/Notes.md"));
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        let mut at = vec![];
        for n in ["one", "two"] {
            std::fs::write(&note, n).unwrap();
            at.push(put_in(&trash, &note).unwrap());
        }
        assert!(!note.exists());
        assert_eq!(at, [trash.join("files/Notes.md"), trash.join("files/Notes.2.md")]);
        let info = std::fs::read_to_string(trash.join("info/Notes.md.trashinfo")).unwrap();
        assert!(info.contains("a%20b/Notes.md"), "{info}");
        back(&at[1], &note).unwrap();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "two");
        assert!(!trash.join("info/Notes.2.md.trashinfo").exists());
        // never over something new
        assert!(back(&at[0], &note).is_err());
        assert!(at[0].exists() && std::fs::read_to_string(&note).unwrap() == "two");
        // a whole folder; and one that can't move leaves no trace
        let folder = put_in(&trash, note.parent().unwrap()).unwrap();
        assert!(folder.join("Notes.md").exists());
        assert!(put_in(&trash, &d.join("not there")).is_err() && !trash.join("info/not there.trashinfo").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
