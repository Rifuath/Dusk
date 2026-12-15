//! Storage: what takes the space, what can go, and cleaning it up (`dusk-pick storage`).
//!
//! One walk of your home folder (on a thread; ~1 s) gives the size of every folder, the
//! biggest files, and the Rust build folders. The rest is measured where it lives: pacman's
//! download cache (paccache), the system journal, crash dumps, packages nothing needs.
//! Sizes are disk blocks used, like `du`; a hard-linked file counts once.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Space on the filesystem holding `path`: (total, free for you) in bytes.
pub fn usage(path: &Path) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and an out struct we own.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let f = s.f_frsize as u64;
    Some((s.f_blocks as u64 * f, s.f_bavail as u64 * f))
}

/// "12.4 GB", "820 MB", "4 KB" (powers of 1000, like the bar and file managers).
pub fn human(b: u64) -> String {
    let b = b as f64;
    match b {
        b if b >= 1e12 => format!("{:.1} TB", b / 1e12),
        b if b >= 1e10 => format!("{:.0} GB", b / 1e9),
        b if b >= 1e9 => format!("{:.1} GB", b / 1e9),
        b if b >= 1e7 => format!("{:.0} MB", b / 1e6),
        b if b >= 1e6 => format!("{:.1} MB", b / 1e6),
        b if b >= 1e3 => format!("{:.0} KB", b / 1e3),
        _ => format!("{b} B"),
    }
}

// ---------------------------------------------------------------- the walk

/// A folder: its size (everything under it) and what's in it.
#[derive(Debug, Default, Clone)]
pub struct Dir {
    pub name: String,
    pub size: u64,
    pub dirs: Vec<Dir>,
    /// Files of 1 MB or more here (name, size), biggest first.
    pub files: Vec<(String, u64)>,
    /// The rest of the files here: how many, and their size together.
    pub small: (u64, u64),
}

/// A file among the biggest.
#[derive(Debug, Clone, PartialEq)]
pub struct BigFile {
    pub path: PathBuf,
    pub size: u64,
    /// Last changed (unix seconds).
    pub modified: u64,
}

/// What a walk found.
#[derive(Debug, Default, Clone)]
pub struct Scan {
    pub root: Dir,
    pub root_path: PathBuf,
    pub big: Vec<BigFile>,
    /// Rust build folders (`target` next to a Cargo.toml) and their size.
    pub rust: Vec<(PathBuf, u64)>,
    pub files: u64,
}

const KEEP_FILE: u64 = 1_000_000;
const BIG_FILE: u64 = 50_000_000;
const BIG_MAX: usize = 60;

struct Walk<'a> {
    dev: u64,
    seen: HashSet<(u64, u64)>,
    big: Vec<BigFile>,
    rust: Vec<(PathBuf, u64)>,
    files: u64,
    progress: &'a mut dyn FnMut(u64),
}

/// Walk `root` (not into other filesystems, not along symlinks). `progress` hears the count
/// of files so far, now and then.
pub fn scan(root: &Path, progress: &mut dyn FnMut(u64)) -> Scan {
    let dev = std::fs::symlink_metadata(root).map(|m| m.dev()).unwrap_or(0);
    let mut w = Walk { dev, seen: HashSet::new(), big: vec![], rust: vec![], files: 0, progress };
    let mut d = walk(&mut w, root, root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()));
    sort(&mut d);
    w.big.sort_by_key(|x| std::cmp::Reverse(x.size));
    w.rust.sort_by_key(|x| std::cmp::Reverse(x.1));
    Scan { root: d, root_path: root.to_path_buf(), big: w.big, rust: w.rust, files: w.files }
}

fn walk(w: &mut Walk, path: &Path, name: String) -> Dir {
    let mut d = Dir { name, ..Default::default() };
    let Ok(rd) = std::fs::read_dir(path) else { return d };
    for e in rd.flatten() {
        let Ok(m) = e.metadata() else { continue }; // symlink_metadata: DirEntry doesn't follow
        let p = e.path();
        let n = e.file_name().to_string_lossy().into_owned();
        if m.is_dir() {
            if m.dev() != w.dev {
                continue; // a drive mounted in here: not this disk
            }
            let sub = walk(w, &p, n);
            d.size += sub.size;
            d.dirs.push(sub);
        } else {
            w.files += 1;
            if w.files.is_multiple_of(4096) {
                (w.progress)(w.files);
            }
            if m.nlink() > 1 && !w.seen.insert((m.dev(), m.ino())) {
                continue; // a hard link to something already counted
            }
            let size = m.blocks() * 512;
            d.size += size;
            if size >= KEEP_FILE && m.is_file() {
                d.files.push((n, size));
            } else {
                d.small.0 += 1;
                d.small.1 += size;
            }
            if size >= BIG_FILE && m.is_file() {
                w.big.push(BigFile { path: p, size, modified: m.mtime().max(0) as u64 });
                if w.big.len() > BIG_MAX * 2 {
                    w.big.sort_by_key(|x| std::cmp::Reverse(x.size));
                    w.big.truncate(BIG_MAX);
                }
            }
        }
    }
    // a Rust project's build folder
    if d.name == "target" && path.join("CACHEDIR.TAG").exists() && path.parent().is_some_and(|p| p.join("Cargo.toml").exists()) {
        w.rust.push((path.to_path_buf(), d.size));
    }
    d
}

fn sort(d: &mut Dir) {
    d.dirs.sort_by_key(|x| std::cmp::Reverse(x.size));
    d.files.sort_by_key(|x| std::cmp::Reverse(x.1));
    for s in &mut d.dirs {
        sort(s);
    }
}

impl Dir {
    /// The folder at `parts` below this one.
    pub fn at(&self, parts: &[String]) -> Option<&Dir> {
        let mut d = self;
        for p in parts {
            d = d.dirs.iter().find(|x| &x.name == p)?;
        }
        Some(d)
    }

    /// Size of the folder at `rel` (a path below this one), if the walk saw it.
    pub fn size_of(&self, rel: &Path) -> Option<u64> {
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        self.at(&parts).map(|d| d.size)
    }

    /// `rel` was deleted: take it out, and its size off every folder above it.
    pub fn forget(&mut self, rel: &Path) -> u64 {
        fn go(d: &mut Dir, parts: &[String]) -> u64 {
            let Some((first, rest)) = parts.split_first() else { return 0 };
            let gone = if rest.is_empty() {
                if let Some(i) = d.dirs.iter().position(|x| &x.name == first) {
                    d.dirs.remove(i).size
                } else if let Some(i) = d.files.iter().position(|x| &x.0 == first) {
                    d.files.remove(i).1
                } else {
                    0
                }
            } else {
                d.dirs.iter_mut().find(|x| &x.name == first).map(|s| go(s, rest)).unwrap_or(0)
            };
            d.size = d.size.saturating_sub(gone);
            gone
        }
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        go(self, &parts)
    }
}

// ---------------------------------------------------------------- what can go

/// A kind of thing that can be cleaned.
#[derive(Debug, Clone, PartialEq)]
pub struct Cleaner {
    pub id: &'static str,
    pub title: &'static str,
    /// What it is and what happens (a line).
    pub sub: String,
    /// Bytes it would free (None: still measuring).
    pub size: Option<u64>,
    /// Ticked to start with: only things that come back by themselves.
    pub default_on: bool,
    /// Needs your password (pkexec).
    pub root: bool,
}

fn home() -> PathBuf {
    crate::config::home()
}

/// Everything, in the order shown; sizes come from `measure`.
pub fn cleaners() -> Vec<Cleaner> {
    let c = |id, title, sub: &str, default_on, root| Cleaner { id, title, sub: sub.into(), size: None, default_on, root };
    vec![
        c("rust", "Rust build files", "Test builds · made again on the next build (release builds kept)", true, false),
        c("pacman", "Package downloads", "Old versions pacman keeps · the newest stays (password)", true, true),
        c("aur", "AUR build leftovers", "What yay downloaded and built · not needed once installed", true, false),
        c("thumbs", "Thumbnails", "Small previews of pictures · made again when needed", true, false),
        c("temp", "Old temporary files", "Yours, untouched for 3 days, in /tmp and /var/tmp", true, false),
        c("crash", "Crash reports", "Memory dumps of programs that crashed (password)", true, true),
        c("caches", "App caches", "Browsers, shaders, pip, npm… · apps fetch them again", false, false),
        c("logs", "System logs", "Older than 2 weeks (password)", false, true),
        c("orphans", "Unused packages", "Installed as a dependency, nothing needs them now", false, false),
        c("trash", "Trash", "Files you deleted in the file manager", false, false),
    ]
}

/// ~/.cache folders that are someone else's line (or ours).
const CACHE_SKIP: [&str; 3] = ["yay", "thumbnails", "dusk"];

/// Old enough to go (temporary files): 3 days.
const TEMP_AGE: u64 = 3 * 86400;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Bytes (du-like) under a path; 0 when it isn't there.
pub fn du(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.blocks() * 512;
    }
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            n += du(&e.path());
        }
    }
    n + m.blocks() * 512
}

/// The Rust build folders' parts that go: everything but `release`.
pub fn rust_parts(target: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(target).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n != "release" && n != "CACHEDIR.TAG")).collect()).unwrap_or_default()
}

/// One Rust project's build files of one kind: its test builds (all of `target` but
/// `release`) or its release build.
#[derive(Debug, Clone, PartialEq)]
pub struct RustBuild {
    pub project: PathBuf,
    pub release: bool,
    pub paths: Vec<PathBuf>,
    pub size: u64,
}

/// Each project's test builds and release build (empty ones left out), biggest project first.
pub fn rust_builds(s: &Scan) -> Vec<RustBuild> {
    let size = |p: &PathBuf| s.root.size_of(p.strip_prefix(&s.root_path).unwrap_or(p)).unwrap_or_else(|| du(p));
    let mut v = vec![];
    for (t, _) in &s.rust {
        let release: Vec<PathBuf> = Some(t.join("release")).filter(|p| p.exists()).into_iter().collect();
        for (is_release, paths) in [(false, rust_parts(t)), (true, release)] {
            let n: u64 = paths.iter().map(size).sum();
            if n > 0 {
                v.push(RustBuild { project: t.parent().unwrap_or(t).to_path_buf(), release: is_release, paths, size: n });
            }
        }
    }
    v
}

/// Temporary files of yours older than TEMP_AGE (top level of /tmp and /var/tmp).
fn old_temp() -> Vec<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let mut v = vec![];
    for d in ["/tmp", "/var/tmp"] {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            // sockets, X and session things, and anything in use recently stay
            if m.uid() != uid || name.starts_with(".X") || name.starts_with("systemd-") || name.starts_with("claude-") {
                continue;
            }
            if now().saturating_sub(m.mtime().max(0) as u64) >= TEMP_AGE && !m.file_type().is_socket_like() {
                v.push(e.path());
            }
        }
    }
    v
}

trait SocketLike {
    fn is_socket_like(&self) -> bool;
}

impl SocketLike for std::fs::FileType {
    fn is_socket_like(&self) -> bool {
        use std::os::unix::fs::FileTypeExt;
        self.is_socket() || self.is_fifo()
    }
}

fn cache_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(home().join(".cache"))
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| CACHE_SKIP.iter().any(|s| n == *s))).collect())
        .unwrap_or_default();
    for extra in [".npm/_cacache", ".cargo/registry/cache"] {
        let p = home().join(extra);
        if p.exists() {
            v.push(p);
        }
    }
    v
}

/// "1.97 GiB" (paccache, journalctl) to bytes.
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (n, unit) = s.split_at(split);
    let n: f64 = n.parse().ok()?;
    let mul = match unit.trim().trim_end_matches('B').trim_end_matches('i') {
        "" => 1.0,
        "K" | "k" => 1024.0,
        "M" => 1024.0 * 1024.0,
        "G" => 1024.0 * 1024.0 * 1024.0,
        "T" => 1024.0f64.powi(4),
        _ => return None,
    };
    Some((n * mul) as u64)
}

fn out(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd).args(args).stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// What paccache would free: old versions (keep 1) and uninstalled packages.
fn pacman_size() -> u64 {
    let saved = |s: String| s.lines().find_map(|l| l.split("disk space saved: ").nth(1).and_then(|x| parse_size(x.trim_end_matches(')')))).unwrap_or(0);
    saved(out("paccache", &["-dk1"])) + saved(out("paccache", &["-duk0"]))
}

/// Packages nothing needs: (names, installed size).
pub fn orphans() -> (Vec<String>, u64) {
    let names: Vec<String> = out("pacman", &["-Qdtq"]).lines().map(str::to_string).filter(|s| !s.is_empty()).collect();
    if names.is_empty() {
        return (names, 0);
    }
    let mut args = vec!["-Qi"];
    args.extend(names.iter().map(String::as_str));
    let size = out("pacman", &args).lines().filter_map(|l| l.strip_prefix("Installed Size").and_then(|r| r.split(':').nth(1)).and_then(parse_size)).sum();
    (names, size)
}

/// The journal older than 2 weeks (roughly, by its files' dates).
fn journal_size() -> u64 {
    let mut old = 0;
    let Ok(rd) = std::fs::read_dir("/var/log/journal") else { return 0 };
    for d in rd.flatten() {
        let Ok(files) = std::fs::read_dir(d.path()) else { continue };
        for f in files.flatten() {
            let Ok(m) = f.metadata() else { continue };
            if now().saturating_sub(m.mtime().max(0) as u64) > 14 * 86400 {
                old += m.blocks() * 512;
            }
        }
    }
    old
}

fn crash_size() -> u64 {
    du(Path::new("/var/lib/systemd/coredump"))
}

/// Measure one cleaner (some take a second: paccache, pacman). `scan`: the walk of home.
pub fn measure(id: &str, scan: Option<&Scan>) -> Option<(u64, String)> {
    let h = home();
    let rel = |p: &str| scan.and_then(|s| s.root.size_of(Path::new(p)));
    Some(match id {
        // all of it, test and release: the picker ticks each project's builds (`rust_builds`)
        "rust" => {
            let s = scan?;
            let all: u64 = rust_builds(s).iter().map(|b| b.size).sum();
            let sub = match s.rust.len() {
                0 => "No Rust projects in your home folder".to_string(),
                1 => format!("In {} · l to choose test or release builds", s.rust[0].0.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                n => format!("In {n} projects · l to choose each one's builds"),
            };
            (all, sub)
        }
        "pacman" => (pacman_size(), String::new()),
        "aur" => (rel(".cache/yay").unwrap_or_else(|| du(&h.join(".cache/yay"))), String::new()),
        "thumbs" => (rel(".cache/thumbnails").unwrap_or_else(|| du(&h.join(".cache/thumbnails"))), String::new()),
        "temp" => (old_temp().iter().map(|p| du(p)).sum(), String::new()),
        "crash" => (crash_size(), String::new()),
        "caches" => {
            let dirs = cache_dirs();
            let size = dirs.iter().map(|p| p.strip_prefix(&h).ok().and_then(|r| rel(&r.to_string_lossy())).unwrap_or_else(|| du(p))).sum();
            let mut named: Vec<(String, u64)> = dirs.iter().map(|p| (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), du(p))).collect();
            named.sort_by_key(|x| std::cmp::Reverse(x.1));
            let top: Vec<String> = named.iter().take(3).filter(|(_, s)| *s > 1_000_000).map(|(n, _)| n.clone()).collect();
            (size, if top.is_empty() { String::new() } else { format!("Biggest: {} · apps fetch them again", top.join(", ")) })
        }
        "logs" => (journal_size(), String::new()),
        "orphans" => {
            let (names, size) = orphans();
            let sub = match names.len() {
                0 => "None: everything installed is needed".to_string(),
                n => format!("{n} · {}{}", names.iter().take(3).cloned().collect::<Vec<_>>().join(", "), if n > 3 { ", …" } else { "" }),
            };
            (size, sub)
        }
        "trash" => (du(&h.join(".local/share/Trash/files")) + du(&h.join(".local/share/Trash/info")), String::new()),
        _ => return None,
    })
}

// ---------------------------------------------------------------- cleaning

fn remove(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Empty a folder (keep the folder).
fn empty(d: &Path) -> std::io::Result<()> {
    let Ok(rd) = std::fs::read_dir(d) else { return Ok(()) };
    let mut last = Ok(());
    for e in rd.flatten() {
        if let Err(e) = remove(&e.path()) {
            last = Err(e);
        }
    }
    last
}

/// Do `f` to each (all of them, even after one fails); the last error.
fn each(paths: &[PathBuf], f: fn(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut last = Ok(());
    for p in paths {
        if let Err(e) = f(p) {
            last = Err(e);
        }
    }
    last
}

/// Delete these (all of them, even after one fails): the Rust builds ticked.
pub fn remove_all(paths: &[PathBuf]) -> Result<(), String> {
    each(paths, remove).map_err(|e| e.to_string())
}

/// Clean the ones that don't need a password (not "rust": see `remove_all`). Returns what went
/// wrong, if anything.
pub fn clean_user(id: &str) -> Result<(), String> {
    let h = home();
    let r = match id {
        "aur" => empty(&h.join(".cache/yay")),
        "thumbs" => empty(&h.join(".cache/thumbnails")),
        "temp" => each(&old_temp(), remove),
        "caches" => each(&cache_dirs(), empty),
        "trash" => empty(&h.join(".local/share/Trash/files")).and(empty(&h.join(".local/share/Trash/info"))),
        _ => Ok(()),
    };
    // a file in use or someone else's in the way: the rest is gone, that's fine
    r.map_err(|e| e.to_string())
}

/// The commands the password ones run, together (one password for all).
pub fn root_script(ids: &[&str]) -> String {
    let mut s = vec![];
    for id in ids {
        match *id {
            "pacman" => s.push("paccache -rk1 -q; paccache -ruk0 -q"),
            "crash" => s.push("rm -rf /var/lib/systemd/coredump/*"),
            "logs" => s.push("journalctl --vacuum-time=2weeks -q"),
            _ => {}
        }
    }
    s.join("; ")
}

/// Run the password ones (pkexec asks, through Dusk's prompt). Ok(false): you said no.
pub fn clean_root(ids: &[&str]) -> Result<bool, String> {
    let script = root_script(ids);
    if script.is_empty() {
        return Ok(true);
    }
    let st = Command::new("pkexec").args(["sh", "-c", &script]).stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| e.to_string())?;
    match st.code() {
        Some(0) => Ok(true),
        Some(126 | 127) => Ok(false), // dismissed, or not allowed
        _ => Err("Some of it couldn't be cleaned".into()),
    }
}

/// Folders and files Dusk won't delete from the Space and Big files lists: your home itself,
/// and where settings and keys live.
pub fn protected(path: &Path) -> bool {
    let h = home();
    if path == h || !path.starts_with(&h) {
        return true;
    }
    let rel = path.strip_prefix(&h).unwrap_or(path);
    let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    [".config", ".local", ".ssh", ".gnupg", ".mozilla", ".password-store"].contains(&first.as_str()) && rel.components().count() == 1
        || rel.components().any(|c| c.as_os_str() == ".ssh" || c.as_os_str() == ".gnupg")
}

/// Delete a file or folder for good.
pub fn delete(path: &Path) -> Result<(), String> {
    if protected(path) {
        return Err("Dusk won't delete that: your settings or keys live there".into());
    }
    remove(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_and_written() {
        assert_eq!(parse_size("1.97 GiB"), Some(2115271393));
        assert_eq!(parse_size("120.0M"), Some(125829120));
        assert_eq!(parse_size("12 KiB"), Some(12288));
        assert_eq!(human(12_400_000_000), "12 GB");
        assert_eq!(human(1_240_000_000), "1.2 GB");
        assert_eq!(human(820_000), "820 KB");
    }

    #[test]
    fn walk_counts_and_forgets() {
        let d = std::env::temp_dir().join(format!("dusk-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("proj/target/debug")).unwrap();
        std::fs::create_dir_all(d.join("proj/target/release")).unwrap();
        std::fs::write(d.join("proj/Cargo.toml"), "").unwrap();
        std::fs::write(d.join("proj/target/CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55").unwrap();
        std::fs::write(d.join("proj/target/debug/big"), vec![1u8; 2_000_000]).unwrap();
        std::fs::write(d.join("proj/target/release/app"), vec![1u8; 1_500_000]).unwrap();
        std::fs::hard_link(d.join("proj/target/debug/big"), d.join("proj/target/debug/big-link")).unwrap();
        let s = scan(&d, &mut |_| {});
        assert_eq!(s.rust.len(), 1);
        let debug = s.root.size_of(Path::new("proj/target/debug")).unwrap();
        assert!((2_000_000..2_100_000).contains(&debug), "hard link counted once: {debug}");
        assert_eq!(rust_parts(&s.rust[0].0).len(), 1, "only debug goes");
        let b = rust_builds(&s);
        assert_eq!(b.iter().map(|b| (b.release, b.paths.len())).collect::<Vec<_>>(), [(false, 1), (true, 1)]);
        assert_eq!(b[0].size, debug);
        assert!((1_500_000..1_600_000).contains(&b[1].size), "release: {}", b[1].size);
        assert_eq!(b[1].project, d.join("proj"));
        let mut root = s.root.clone();
        let before = root.size;
        let gone = root.forget(Path::new("proj/target/debug"));
        assert_eq!(gone, debug);
        assert_eq!(root.size, before - debug);
        assert_eq!(root.size_of(Path::new("proj")).unwrap(), s.root.size_of(Path::new("proj")).unwrap() - debug);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn settings_and_keys_are_kept() {
        let h = home();
        assert!(protected(&h));
        assert!(protected(&h.join(".config")));
        assert!(protected(&h.join(".ssh/id_ed25519")));
        assert!(!protected(&h.join(".config/someapp")));
        assert!(!protected(&h.join("Downloads/big.iso")));
        assert!(protected(Path::new("/usr/lib")));
    }

    #[test]
    fn root_script_joins() {
        assert_eq!(root_script(&["rust", "pacman"]), "paccache -rk1 -q; paccache -ruk0 -q");
        assert!(root_script(&["crash", "logs"]).contains("journalctl"));
        assert_eq!(root_script(&["trash"]), "");
    }
}
