//! Installing fonts: drop font files or archives onto the Settings window (XDND), or type
//! a path. Fonts go to ~/.local/share/fonts (no password needed), then `fc-cache` runs.
//!
//! Accepted: .ttf .otf .ttc (and .woff/.woff2), archives (.zip .tar.* .tgz .7z .rar, unpacked
//! with bsdtar, falling back to unzip / tar / 7z), and folders.

use super::{App, Msg};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

const FONT_EXT: &[&str] = &["ttf", "otf", "ttc", "otc", "woff", "woff2"];

// ---------------------------------------------------------------- added fonts

/// Something the user put in ~/.local/share/fonts: a folder (one per archive) or a loose file.
#[derive(Clone)]
pub struct Added {
    pub path: PathBuf,
    pub name: String,
    pub files: usize,
    /// Font families inside (from fc-scan).
    pub families: Vec<String>,
}

pub fn added() -> Vec<Added> {
    let Ok(rd) = std::fs::read_dir(fonts_dir()) else { return vec![] };
    let mut v: Vec<Added> = rd
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let files = if path.is_dir() {
                let mut f = vec![];
                walk(&path, &mut f, 0);
                f.len()
            } else if is_font(&path) {
                1
            } else {
                return None;
            };
            if files == 0 {
                return None;
            }
            let out = dusk_core::sys::output("fc-scan", &["--format", "%{family[0]}\n", path.to_str()?]);
            let mut families: Vec<String> = out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
            families.sort();
            families.dedup();
            Some(Added { name: e.file_name().to_string_lossy().into_owned(), path, files, families })
        })
        .collect();
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

/// Delete one added font (folder or file) and refresh the font cache.
pub fn remove(a: &Added) -> Result<(), String> {
    if !a.path.starts_with(fonts_dir()) {
        return Err("only fonts in ~/.local/share/fonts can be removed here".into());
    }
    let r = if a.path.is_dir() { std::fs::remove_dir_all(&a.path) } else { std::fs::remove_file(&a.path) };
    r.map_err(|e| format!("{}: {e}", a.path.display()))?;
    let _ = std::process::Command::new("fc-cache").arg("-f").arg(fonts_dir()).status();
    Ok(())
}

// ---------------------------------------------------------------- installing

pub fn fonts_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| dusk_core::config::home().join(".local/share"))
        .join("fonts")
}

fn ext(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn is_font(p: &Path) -> bool {
    FONT_EXT.contains(&ext(p).as_str())
}

fn is_archive(p: &Path) -> bool {
    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    [".zip", ".tar", ".tgz", ".tbz2", ".txz", ".tzst", ".7z", ".rar"].iter().any(|e| n.ends_with(e))
        || [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"].iter().any(|e| n.ends_with(e))
}

/// Can this dropped path be installed as fonts?
pub fn accepts(p: &Path) -> bool {
    p.is_dir() || is_font(p) || is_archive(p)
}

/// Folder name for an archive / folder: "JetBrainsMono.tar.xz" → "JetBrainsMono".
fn stem(p: &Path) -> String {
    let mut n = p.file_name().and_then(|n| n.to_str()).unwrap_or("fonts").to_string();
    for suf in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if let Some(s) = n.strip_suffix(suf) {
            n = s.to_string();
            break;
        }
    }
    if let Some(i) = n.rfind('.').filter(|_| !p.is_dir()) {
        n.truncate(i);
    }
    let n: String = n.chars().map(|c| if c == '/' { '_' } else { c }).collect();
    if n.is_empty() { "fonts".into() } else { n }
}

pub fn start_install(app: &mut App, paths: Vec<PathBuf>, tx: Sender<Msg>) {
    let (ok, bad): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| accepts(p));
    if ok.is_empty() {
        let names: Vec<String> = bad.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        app.status = (format!("Not a font or archive: {}", names.join(", ")), true);
        return;
    }
    app.fonts_job = true;
    app.status = ("Installing fonts…".into(), false);
    std::thread::spawn(move || {
        let r = install(&ok);
        let _ = tx.send(Msg::FontDone(r));
    });
}

/// Install everything; returns the font families that were added.
fn install(paths: &[PathBuf]) -> Result<Vec<String>, String> {
    let root = fonts_dir();
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let mut installed: Vec<PathBuf> = vec![];
    for p in paths {
        if is_font(p) {
            let dest = root.join(p.file_name().ok_or("bad file name")?);
            std::fs::copy(p, &dest).map_err(|e| format!("{}: {e}", p.display()))?;
            installed.push(dest);
        } else if p.is_dir() {
            installed.extend(copy_fonts(p, &root.join(stem(p)))?);
        } else {
            let work = std::env::temp_dir().join(format!("dusk-font-{}-{}", std::process::id(), installed.len()));
            let _ = std::fs::remove_dir_all(&work);
            std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
            let r = extract(p, &work).and_then(|_| copy_fonts(&work, &root.join(stem(p))));
            let _ = std::fs::remove_dir_all(&work);
            let got = r?;
            if got.is_empty() {
                return Err(format!("no font files inside {}", p.file_name().unwrap_or_default().to_string_lossy()));
            }
            installed.extend(got);
        }
    }
    if installed.is_empty() {
        return Err("no font files found".into());
    }
    let _ = std::process::Command::new("fc-cache").arg("-f").arg(&root).status();
    let mut fams: Vec<String> = vec![];
    for f in &installed {
        let out = dusk_core::sys::output("fc-scan", &["--format", "%{family[0]}\n", f.to_str().unwrap_or("")]);
        for l in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if !fams.iter().any(|x| x == l) {
                fams.push(l.to_string());
            }
        }
    }
    fams.sort();
    Ok(fams)
}

fn extract(archive: &Path, to: &Path) -> Result<(), String> {
    let a = archive.to_str().ok_or("bad path")?;
    let t = to.to_str().ok_or("bad path")?;
    let n = a.to_ascii_lowercase();
    let seven_out = format!("-o{t}");
    let mut tries: Vec<(&str, Vec<&str>)> = vec![("bsdtar", vec!["-xf", a, "-C", t])];
    if n.ends_with(".zip") {
        tries.push(("unzip", vec!["-o", "-q", a, "-d", t]));
    } else if n.ends_with(".7z") || n.ends_with(".rar") {
        tries.push(("7z", vec!["x", "-y", &seven_out, a]));
    } else {
        tries.push(("tar", vec!["-xf", a, "-C", t]));
    }
    let mut last = String::from("no extractor found (install libarchive or unzip)");
    for (prog, args) in tries {
        match std::process::Command::new(prog).args(&args).stdout(std::process::Stdio::null()).output() {
            Ok(o) if o.status.success() => return Ok(()),
            Ok(o) => last = format!("{prog}: {}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("failed")),
            Err(_) => {}
        }
    }
    Err(last)
}

/// Copy every font file under `src` (recursively) into `dest`, flattened.
fn copy_fonts(src: &Path, dest: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = vec![];
    walk(src, &mut found, 0);
    if found.is_empty() {
        return Ok(vec![]);
    }
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let mut out = vec![];
    for f in found {
        let target = dest.join(f.file_name().unwrap_or_default());
        std::fs::copy(&f, &target).map_err(|e| format!("{}: {e}", f.display()))?;
        out.push(target);
    }
    Ok(out)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 8 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("._") || name == "__MACOSX" {
            continue; // macOS resource forks inside zips
        }
        if p.is_dir() {
            walk(&p, out, depth + 1);
        } else if is_font(&p) {
            out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems() {
        assert_eq!(stem(Path::new("/x/JetBrainsMono.tar.xz")), "JetBrainsMono");
        assert_eq!(stem(Path::new("/x/Fira Code.zip")), "Fira Code");
    }

    #[test]
    fn kinds() {
        assert!(is_font(Path::new("a.TTF")));
        assert!(is_archive(Path::new("a.tar.zst")));
        assert!(!is_archive(Path::new("a.png")));
    }
}
