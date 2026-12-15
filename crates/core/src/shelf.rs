//! The shelf: files you're carrying somewhere. It only remembers where they are
//! (`~/.local/share/dusk/shelf.json`); nothing moves until you say so in `dusk-pick shelf`.

use crate::ctx;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub path: PathBuf,
    /// When it was put here (seconds since 1970).
    pub at: i64,
}

fn file() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::config::home().join(".local/share")).join("dusk/shelf.json")
}

/// The newest first.
pub fn load() -> Vec<Item> {
    std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(items: &[Item]) -> std::io::Result<()> {
    let p = file();
    std::fs::create_dir_all(p.parent().unwrap_or(Path::new("/")))?;
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string(items)?)?;
    std::fs::rename(tmp, p)
}

/// Put `paths` on top; one that's there already comes up again. How many are really there.
pub fn add(items: &mut Vec<Item>, paths: &[PathBuf], at: i64) -> usize {
    let new: Vec<Item> = paths.iter().filter(|p| p.is_absolute() && p.symlink_metadata().is_ok()).map(|p| Item { path: p.clone(), at }).collect();
    items.retain(|i| !new.iter().any(|n| n.path == i.path));
    let n = new.len();
    items.splice(0..0, new);
    n
}

/// Move a file or folder into `dir`, on any disk, never over another one. Where it is then.
pub fn move_to(from: &Path, dir: &Path) -> Result<PathBuf, String> {
    let name = from.file_name().ok_or("it has no name")?.to_string_lossy().into_owned();
    if from.parent() == Some(dir) {
        return Ok(from.to_path_buf());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = ctx::free_name(dir, &name);
    move_as(from, &to)?;
    Ok(to)
}

/// `mv` does folders and other disks, and keeps the original until its copy is whole.
fn move_as(from: &Path, to: &Path) -> Result<(), String> {
    let out = std::process::Command::new("mv").env("LC_ALL", "C").args(["-n", "-T", "--"]).args([from, to]).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        return Err(e.lines().next().and_then(|l| l.rsplit(": ").next()).unwrap_or("it didn’t work").to_string());
    }
    // -n says nothing when something was there after all
    if from.symlink_metadata().is_ok() {
        return Err("there’s one with that name".into());
    }
    Ok(())
}

/// Back to where it was, unless something else is there now.
pub fn move_back(now: &Path, was: &Path) -> Result<(), String> {
    if now == was {
        return Ok(());
    }
    if was.symlink_metadata().is_ok() {
        return Err("there’s another file in its old place".into());
    }
    move_as(now, was)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn files_go_there_and_back() {
        let d = std::env::temp_dir().join(format!("dusk-shelf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let to = d.join("Day");
        fs::create_dir_all(d.join("from/pics")).unwrap();
        fs::create_dir_all(&to).unwrap();
        let (a, pics) = (d.join("from/-a b.txt"), d.join("from/pics"));
        fs::write(&a, "mine").unwrap();
        fs::write(pics.join("x.png"), "x").unwrap();
        fs::write(to.join("-a b.txt"), "other").unwrap();

        let mut v = vec![];
        assert_eq!(add(&mut v, &[a.clone(), pics.clone(), d.join("no such"), "relative".into()], 5), 2);
        add(&mut v, std::slice::from_ref(&pics), 9);
        assert_eq!(v, [Item { path: pics.clone(), at: 9 }, Item { path: a.clone(), at: 5 }]);

        // never over another file; folders go whole
        let went = move_to(&a, &to).unwrap();
        assert_eq!((went.clone(), fs::read_to_string(to.join("-a b.txt")).unwrap()), (to.join("-a b (2).txt"), "other".into()));
        assert_eq!(fs::read_to_string(move_to(&pics, &to).unwrap().join("x.png")).unwrap(), "x");
        assert_eq!(move_to(&went, &to).unwrap(), went); // already there
        assert!(move_to(&to, &to.join("in itself")).is_err() && to.exists());
        assert!(move_to(&d.join("no such"), &to).is_err());

        // back, but not over something new
        fs::write(&a, "new").unwrap();
        assert!(move_back(&went, &a).is_err() && went.exists());
        fs::remove_file(&a).unwrap();
        move_back(&went, &a).unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "mine");
        fs::remove_dir_all(&d).unwrap();
    }
}
