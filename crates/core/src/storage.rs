//! Storage: what takes the space, what can go, and cleaning it up (`dusk-pick storage`).
//!
//! One walk of your home folder (several threads) gives the size of every folder of 1 MB or
//! more, the biggest files, and the folders build tools made. The rest is measured where it lives:
//! pacman's download cache (paccache), the system journal, crash dumps, packages nothing needs.
//! Sizes are disk blocks used, like `du`; a hard-linked file counts once.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};

/// Space on a filesystem, in bytes. `used` and `free` don't add up to `total` where some is
/// kept back for the system (ext4 does).
#[derive(Debug, Default, Clone, Copy)]
pub struct Space {
    pub total: u64,
    pub used: u64,
    pub free: u64,
}

/// Space on the filesystem holding `path`.
pub fn usage(path: &Path) -> Option<Space> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and an out struct we own.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let f = s.f_frsize as u64;
    Some(Space { total: s.f_blocks as u64 * f, used: (s.f_blocks - s.f_bfree) as u64 * f, free: s.f_bavail as u64 * f })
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
    /// Folders of 1 MB or more here, biggest first.
    pub dirs: Vec<Dir>,
    /// Files of 1 MB or more here (name, size), biggest first.
    pub files: Vec<(String, u64)>,
    /// The smaller files and folders here: how many, and their size together.
    pub small: (u64, u64),
    /// Files in it, all the way down.
    pub count: u64,
    /// When one of them was last opened or changed (unix seconds).
    pub used: u64,
    /// Bigger than at `Scan::since` by this much, when that's worth saying.
    pub grew: u64,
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
    /// Folders a build tool filled and can fill again.
    pub builds: Vec<PathBuf>,
    /// Files of yours as long as another one, the oldest first in each set: `copies` says which
    /// are really the same.
    pub alike: Vec<Vec<BigFile>>,
    /// When the sizes were kept that `Dir::grew` is about (unix seconds).
    pub since: Option<u64>,
    pub files: u64,
}

/// Files and folders smaller than this aren't kept one by one.
const KEEP: u64 = 1_000_000;
const BIG_FILE: u64 = 50_000_000;
/// Files from this size on are looked at for copies.
const COPY: u64 = 10_000_000;
/// Threads for the walk, at most.
const THREADS: usize = 8;

/// A folder as the walk finds it, before the sizes below it are added up.
struct Found {
    id: u32,
    parent: u32,
    name: Box<str>,
    size: u64,
    small: (u64, u64),
    count: u64,
    used: u64,
}

/// A file worth its own line (1 MB or more, or with more than one name).
struct File {
    dir: u32,
    name: String,
    /// What it takes on the disk, and how long it is.
    size: u64,
    len: u64,
    modified: u64,
    /// For a file with more than one name (a hard link), what tells it's the same one.
    inode: Option<u64>,
}

/// Folders still to look in, shared by the threads.
struct Todo {
    dirs: Vec<(PathBuf, u32, u32)>,
    /// Threads looking in a folder now: they may find more.
    busy: usize,
    /// The next folder's number: always higher than its parent's.
    next: u32,
}

/// What one thread found.
#[derive(Default)]
struct Haul {
    dirs: Vec<Found>,
    files: Vec<File>,
    tagged: Vec<PathBuf>,
}

/// Walk `root` (not into other filesystems, not along symlinks). `progress` hears the count
/// of files so far, after each folder. None: `go_on` said to stop.
pub fn scan(root: &Path, progress: &mut dyn FnMut(u64), go_on: &(dyn Fn() -> bool + Sync)) -> Option<Scan> {
    let dev = std::fs::symlink_metadata(root).map(|m| m.dev()).unwrap_or(0);
    let todo = Mutex::new(Todo { dirs: vec![(root.to_path_buf(), 0, 0)], busy: 0, next: 1 });
    let (wake, count) = (Condvar::new(), AtomicU64::new(0));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(THREADS);
    let mut all = Haul::default();
    std::thread::scope(|sc| {
        let more: Vec<_> = (1..threads).map(|_| sc.spawn(|| work(dev, &todo, &wake, &count, &mut |_| {}, go_on))).collect();
        all = work(dev, &todo, &wake, &count, progress, go_on);
        for t in more {
            let p = t.join().expect("a storage thread");
            all.dirs.extend(p.dirs);
            all.files.extend(p.files);
            all.tagged.extend(p.tagged);
        }
    });
    let s = go_on().then(|| add_up(root, all, count.into_inner()));
    // SAFETY: gives the threads' freed memory back to the system; no arguments that matter.
    unsafe { libc::malloc_trim(0) };
    s
}

/// One thread: look in folders until there are none left.
fn work(dev: u64, todo: &Mutex<Todo>, wake: &Condvar, count: &AtomicU64, progress: &mut dyn FnMut(u64), go_on: &(dyn Fn() -> bool + Sync)) -> Haul {
    let mut haul = Haul::default();
    let mut subs = vec![];
    loop {
        let (path, id, parent) = {
            let mut t = todo.lock().unwrap();
            loop {
                if let Some(d) = t.dirs.pop() {
                    t.busy += 1;
                    break d;
                }
                if t.busy == 0 {
                    return haul;
                }
                t = wake.wait(t).unwrap();
            }
        };
        let n = look_in(dev, &path, id, parent, &mut haul, &mut subs);
        progress(count.fetch_add(n, Relaxed) + n);
        let mut t = todo.lock().unwrap();
        t.busy -= 1;
        if !go_on() {
            t.dirs.clear();
            subs.clear();
        }
        let new = subs.len();
        for p in subs.drain(..) {
            let n = t.next;
            t.dirs.push((p, n, id));
            t.next += 1;
        }
        let over = t.busy == 0 && t.dirs.is_empty();
        drop(t);
        // this thread takes one itself
        if new > 1 || over {
            wake.notify_all();
        }
    }
}

/// What's in one folder; the folders in it go to `subs`. Returns how many files.
fn look_in(dev: u64, path: &Path, id: u32, parent: u32, haul: &mut Haul, subs: &mut Vec<PathBuf>) -> u64 {
    let name = path.file_name().map_or("/".into(), |n| n.to_string_lossy().into());
    let mut d = Found { id, parent, name, size: 0, small: (0, 0), count: 0, used: 0 };
    let mut tag = false;
    for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue }; // symlink_metadata: DirEntry doesn't follow
        if m.is_dir() {
            if m.dev() == dev {
                subs.push(e.path()); // else a drive mounted in here: not this disk
            }
            continue;
        }
        d.count += 1;
        d.used = d.used.max(used(&m));
        let size = m.blocks() * 512;
        let inode = (m.nlink() > 1).then(|| m.ino());
        if inode.is_some() || size >= KEEP && m.is_file() {
            let name = e.file_name().to_string_lossy().into_owned();
            haul.files.push(File { dir: id, name, size, len: m.len(), modified: m.mtime().max(0) as u64, inode });
        } else {
            d.size += size;
            d.small.0 += 1;
            d.small.1 += size;
        }
        tag |= e.file_name() == "CACHEDIR.TAG";
    }
    if tag {
        haul.tagged.push(path.to_path_buf());
    }
    let n = d.count;
    haul.dirs.push(d);
    n
}

/// When a file was last opened or changed. Linux notes an opening once a day, enough for this.
fn used(m: &std::fs::Metadata) -> u64 {
    m.atime().max(m.mtime()).max(0) as u64
}

/// In a hidden folder below `root`, or hidden itself.
fn hidden(root: &Path, p: &Path) -> bool {
    p.strip_prefix(root).unwrap_or(p).components().any(|c| c.as_os_str().as_encoded_bytes().starts_with(b"."))
}

/// Of the folders with a CACHEDIR.TAG (the mark cargo and others leave in what they can make
/// again), those that are a project's build folder. Not in hidden folders: there, an installed
/// tool may carry the mark too.
fn builds(root: &Path, mut tagged: Vec<PathBuf>) -> Vec<PathBuf> {
    let signed = |p: &Path| {
        let mut b = [0; 43];
        std::fs::File::open(p.join("CACHEDIR.TAG")).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok() && &b == b"Signature: 8a477f597d28d172789f06886806bc55"
    };
    tagged.retain(|p| !hidden(root, p) && signed(p) && (is_rust(p) || repo(p).is_some()));
    tagged.sort();
    // one inside another goes with it
    tagged.dedup_by(|b, a| b.starts_with(&*a));
    tagged
}

/// Cargo's build folder, whatever its name.
fn is_rust(p: &Path) -> bool {
    p.join(".rustc_info.json").exists() || p.file_name().is_some_and(|n| n == "target") && p.with_file_name("Cargo.toml").exists()
}

/// The git repository a folder is in.
fn repo(p: &Path) -> Option<&Path> {
    p.ancestors().skip(1).find(|a| a.join(".git").exists())
}

/// Of the files that are as long as another, those that are the same to the last byte: the
/// oldest first in each set, and the set with the most to win first. Reads them all, until `go_on`
/// says to stop.
pub fn copies(alike: &[Vec<BigFile>], go_on: &dyn Fn() -> bool) -> Vec<Vec<BigFile>> {
    let mut all: Vec<Vec<BigFile>> = vec![];
    for g in alike {
        let mut sets: Vec<Vec<BigFile>> = vec![];
        for f in g {
            // one that can't be read isn't a copy of anything
            match sets.iter_mut().find(|s| same(&s[0].path, &f.path, go_on).unwrap_or(false)) {
                Some(s) => s.push(f.clone()),
                None => sets.push(vec![f.clone()]),
            }
        }
        all.extend(sets.into_iter().filter(|s| s.len() > 1));
    }
    all.sort_by_key(|s| std::cmp::Reverse(to_win(s)));
    all
}

/// What a set of copies takes more than one of them would.
pub fn to_win(set: &[BigFile]) -> u64 {
    set.iter().skip(1).map(|f| f.size).sum()
}

fn same(a: &Path, b: &Path, go_on: &dyn Fn() -> bool) -> std::io::Result<bool> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    // looking doesn't count as using it
    let open = |p| std::fs::File::options().read(true).custom_flags(libc::O_NOATIME).open(p);
    let (mut a, mut b) = (open(a)?, open(b)?);
    let (mut x, mut y) = (vec![0; 1 << 18], vec![0; 1 << 18]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y)? == 0);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] || !go_on() {
            return Ok(false);
        }
    }
}

impl BigFile {
    /// Not changed, moved or replaced since the walk saw it.
    pub fn still(&self) -> bool {
        std::fs::symlink_metadata(&self.path).is_ok_and(|m| m.is_file() && m.blocks() * 512 == self.size && m.mtime().max(0) as u64 == self.modified)
    }
}

/// Say in `s` which folders grew since a week or two ago, and keep today's sizes for a later
/// look. Two lists are kept, the older one to compare with: when the newer is a week old it
/// becomes the older. Nothing runs in between, so after a long time without a look the older
/// one is older than that; `since` says when it's from.
pub fn remember(s: &mut Scan) {
    let dir = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("dusk");
    if let Err(e) = remember_in(&dir, s, now()) {
        eprintln!("dusk: can't keep the folder sizes: {e}");
    }
}

fn remember_in(dir: &Path, s: &mut Scan, now: u64) -> std::io::Result<()> {
    let (older, newer) = (dir.join("storage-older"), dir.join("storage-newer"));
    // the first line is when, then a size and a folder on each
    let read = |p: &Path| -> Option<(u64, String)> {
        let t = std::fs::read_to_string(p).ok()?;
        let when = t.lines().next()?.parse().ok().filter(|w| *w <= now)?;
        Some((when, t))
    };
    let last = read(&newer);
    if last.as_ref().is_none_or(|l| now - l.0 >= 7 * DAY) {
        let mut t = format!("{now}\n");
        list(&s.root, "", &mut t);
        std::fs::create_dir_all(dir)?;
        let part = dir.join("storage-part");
        std::fs::write(&part, t)?;
        if last.is_some() {
            std::fs::rename(&newer, &older)?;
        }
        std::fs::rename(&part, &newer)?;
    }
    if let Some((when, t)) = read(&older) {
        let was = t.lines().skip(1).filter_map(|l| l.split_once(' ').and_then(|(n, p)| Some((p, n.parse().ok()?)))).collect();
        compare(&mut s.root, "", &was);
        s.since = Some(when);
    }
    Ok(())
}

fn below(at: &str, name: &str) -> String {
    if at.is_empty() { name.into() } else { format!("{at}/{name}") }
}

fn list(d: &Dir, at: &str, to: &mut String) {
    for x in d.dirs.iter().filter(|x| !x.name.contains('\n')) {
        let p = below(at, &x.name);
        to.push_str(&format!("{} {p}\n", x.size));
        list(x, &p, to);
    }
}

fn compare(d: &mut Dir, at: &str, was: &std::collections::HashMap<&str, u64>) {
    // in a smaller one nothing can have grown that much
    for x in d.dirs.iter_mut().filter(|x| x.size >= GREW) {
        let p = below(at, &x.name);
        // not in the list: it was under 1 MB, or not there
        x.grew = Some(x.size.saturating_sub(was.get(p.as_str()).copied().unwrap_or(0))).filter(|g| *g >= GREW).unwrap_or(0);
        compare(x, &p, was);
    }
}

/// Every folder's size, from the deepest up; the small ones become a part of the folder they're in.
fn add_up(root: &Path, haul: Haul, files: u64) -> Scan {
    let mut dirs = haul.dirs;
    dirs.sort_unstable_by_key(|d| d.id);
    let path = |dirs: &[Found], mut i: u32| {
        let mut names = vec![];
        while i != 0 {
            names.push(&*dirs[i as usize].name);
            i = dirs[i as usize].parent;
        }
        root.join(names.iter().rev().collect::<PathBuf>())
    };
    // a file with several names counts once, at the first of its paths, whichever thread was first
    let (mut kept, mut links): (Vec<File>, Vec<File>) = haul.files.into_iter().partition(|f| f.inode.is_none());
    links.sort_unstable_by_key(|f| f.inode);
    for same in links.chunk_by_mut(|a, b| a.inode == b.inode) {
        let i = if same.len() == 1 { 0 } else { (0..same.len()).min_by_key(|&i| path(&dirs, same[i].dir).join(&same[i].name)).unwrap_or(0) };
        let f = File { name: std::mem::take(&mut same[i].name), ..same[i] };
        if f.size >= KEEP {
            kept.push(f);
        } else {
            let d = &mut dirs[f.dir as usize];
            d.size += f.size;
            d.small.0 += 1;
            d.small.1 += f.size;
        }
    }
    drop(links);
    let file = |f: &File| BigFile { path: path(&dirs, f.dir).join(&f.name), size: f.size, modified: f.modified };
    let mut big: Vec<BigFile> = kept.iter().filter(|f| f.size >= BIG_FILE).map(file).collect();
    // what you threw away is one thing: the Trash
    big.retain(|b| !b.path.starts_with(crate::trash::dir()));
    big.sort_by_key(|x| std::cmp::Reverse(x.size));
    // files that may be copies: as long as another one, and in a folder of your own (each
    // project's node_modules needs the ones it has)
    let builds = builds(root, haul.tagged);
    let own = |b: &BigFile| !hidden(root, &b.path) && !builds.iter().any(|t| b.path.starts_with(t)) && !b.path.iter().any(|c| c == "node_modules");
    let mut alike: Vec<(u64, BigFile)> = kept.iter().filter(|f| f.size >= COPY).map(|f| (f.len, file(f))).filter(|f| own(&f.1)).collect();
    alike.sort_by(|(l, a), (m, b)| (l, a.modified, &a.path).cmp(&(m, b.modified, &b.path)));
    let alike = alike.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 1).map(|g| g.iter().map(|f| f.1.clone()).collect()).collect();
    // the folders worth keeping, by number
    let mut keep: std::collections::HashMap<u32, Dir> = Default::default();
    for f in kept {
        dirs[f.dir as usize].size += f.size;
        keep.entry(f.dir).or_default().files.push((f.name, f.size));
    }
    // a folder's number is higher than its parent's: going down, each is complete when it's its turn
    for i in (0..dirs.len()).rev() {
        let f = &dirs[i];
        let (size, small, count, used, parent) = (f.size, f.small, f.count, f.used, f.parent as usize);
        if i != 0 {
            dirs[parent].size += size;
            dirs[parent].count += count;
            dirs[parent].used = dirs[parent].used.max(used);
            if size < KEEP {
                dirs[parent].small.0 += 1;
                dirs[parent].small.1 += size;
                continue;
            }
        }
        let mut d = keep.remove(&(i as u32)).unwrap_or_default();
        d = Dir { name: dirs[i].name.to_string(), size, small, count, used, ..d };
        d.dirs.shrink_to_fit();
        d.files.shrink_to_fit();
        if i == 0 {
            sort(&mut d);
            return Scan { root: d, root_path: root.to_path_buf(), big, builds, alike, since: None, files };
        }
        keep.entry(parent as u32).or_default().dirs.push(d);
    }
    Scan { root_path: root.to_path_buf(), ..Default::default() }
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

    /// The folder at `rel` (a path below this one), if it's there and 1 MB or more.
    pub fn find(&self, rel: &Path) -> Option<&Dir> {
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        self.at(&parts)
    }

    /// `rel` is gone from there: take it out, and its size and files off every folder above it.
    /// Returns those.
    pub fn forget(&mut self, rel: &Path) -> (u64, u64) {
        fn go(d: &mut Dir, parts: &[String]) -> (u64, u64) {
            let Some((first, rest)) = parts.split_first() else { return (0, 0) };
            let gone = if rest.is_empty() {
                if let Some(i) = d.dirs.iter().position(|x| &x.name == first) {
                    let d = d.dirs.remove(i);
                    (d.size, d.count)
                } else if let Some(i) = d.files.iter().position(|x| &x.0 == first) {
                    (d.files.remove(i).1, 1)
                } else {
                    (0, 0)
                }
            } else {
                d.dirs.iter_mut().find(|x| &x.name == first).map(|s| go(s, rest)).unwrap_or((0, 0))
            };
            d.size = d.size.saturating_sub(gone.0);
            d.count = d.count.saturating_sub(gone.1);
            gone
        }
        let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        go(self, &parts)
    }

    /// This much came to `rel`: add it to the folders on the way that the walk saw.
    pub fn grow(&mut self, rel: &Path, (size, count): (u64, u64)) {
        self.size += size;
        self.count += count;
        let mut d = self;
        for c in rel.components() {
            let Some(x) = d.dirs.iter_mut().find(|x| *x.name == *c.as_os_str().to_string_lossy()) else { return };
            x.size += size;
            x.count += count;
            d = x;
        }
    }
}

// ---------------------------------------------------------------- what can go

/// A kind of thing that can be cleaned.
#[derive(Debug, Clone, PartialEq)]
pub struct Cleaner {
    pub id: &'static str,
    pub title: &'static str,
    /// What it is, in a few words.
    pub sub: String,
    /// What happens when it goes.
    pub about: &'static str,
    /// Bytes it would free (None: still measuring).
    pub size: Option<u64>,
    /// Ticked to start with: only things that come back by themselves (for one with parts, each
    /// part says).
    pub on: bool,
    /// Needs your password (pkexec).
    pub root: bool,
}

/// Something in a cleaner with a tick of its own: a project's builds, an app's cache.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// The cleaner it's in.
    pub of: &'static str,
    pub name: String,
    /// "test builds", "release build", "build folder", or nothing.
    pub kind: &'static str,
    /// It's made or fetched again when it's needed.
    pub again: bool,
    pub paths: Vec<PathBuf>,
    pub size: u64,
    /// When something in it was last opened or changed (unix seconds).
    pub used: u64,
    pub on: bool,
}

fn home() -> PathBuf {
    crate::config::home()
}

/// Everything, in the order shown; sizes come from `measure` and `parts`.
pub fn cleaners() -> Vec<Cleaner> {
    let c = |id, title, sub: &str, about, on, root| Cleaner { id, title, sub: sub.into(), about, size: None, on, root };
    vec![
        c("rust", "Build files", "What's left of building your projects", "Test builds are made again on the next build: ticked when unused for 3 days. A release build is what you run.", false, false),
        c("caches", "App caches", "What apps keep to start faster", "Apps fetch these again: ticked when unused for 15 days. A few developer tools want their install command again.", false, false),
        c("pacman", "Package downloads", "Old versions · password", "Old versions of packages, and those of packages you removed. The newest of each stays, to install it again without a download.", true, true),
        c("aur", "AUR leftovers", "Not needed once installed", "What yay downloaded and built. It's fetched again when there's an update.", true, false),
        c("orphans", "Unused packages", "Nothing needs them now", "Installed because another package needed them, and nothing does now. They are uninstalled.", false, false),
        c("thumbs", "Thumbnails", "Made again when needed", "Small previews of your pictures and videos, for the file manager.", true, false),
        c("temp", "Old temporary files", "Yours, untouched for 3 days", "What programs left in /tmp and /var/tmp. Anything touched in the last 3 days stays.", true, false),
        c("crash", "Crash reports", "Of programs that crashed · password", "Memory dumps, only useful to find out why a program crashed.", true, true),
        c("logs", "System logs", "Older than 2 weeks · password", "What the system wrote down. The last 2 weeks stay.", false, true),
        c("trash", "Trash", "What you deleted in Files", "Emptied for good: nothing in it can be brought back.", false, false),
    ]
}

/// ~/.cache folders that are someone else's line (or ours).
const CACHE_SKIP: [&str; 3] = ["yay", "thumbnails", "dusk"];

const DAY: u64 = 86400;
/// Old enough to go: temporary files and test builds, and apps' caches (some of those want a
/// command from you to come back, so they get longer).
const TEMP_AGE: u64 = 3 * DAY;
const BUILD_AGE: u64 = 3 * DAY;
const CACHE_AGE: u64 = 15 * DAY;
/// A folder that got this much bigger is worth saying.
const GREW: u64 = 100_000_000;

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Bytes in the files under a path, and when one was last opened or changed; zeros when it isn't
/// there. Like the walk, folders themselves don't count: an empty Trash is 0.
fn weigh(p: &Path) -> (u64, u64) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return (0, 0) };
    if !m.is_dir() {
        return (m.blocks() * 512, used(&m));
    }
    std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| weigh(&e.path())).fold((0, 0), |a, b| (a.0 + b.0, a.1.max(b.1)))
}

/// Bytes in the files under a path; 0 when it isn't there.
pub fn du(p: &Path) -> u64 {
    weigh(p).0
}

/// What's in cargo's build folder: the test builds, and the release builds (its own, those of
/// a project's own profiles, like `dist`, and those for other platforms, which have a folder
/// each). Cargo leaves a .cargo-lock in every profile's folder.
fn rust_parts(target: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let list = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let release = |p: &Path| p.ends_with("release") || !p.ends_with("debug") && p.join(".cargo-lock").exists();
    let all = list(target).into_iter().flat_map(|p| if !release(&p) && !p.ends_with("debug") && list(&p).iter().any(|c| release(c)) { list(&p) } else { vec![p] });
    all.filter(|p| !p.ends_with("CACHEDIR.TAG")).partition(|p| !release(p))
}

/// What can be ticked one by one, biggest first in each cleaner: every project's test builds
/// and release build, every app's cache (the smallest of them as one). Ticked already: what
/// comes back by itself and wasn't used for a while.
pub fn parts(s: &Scan) -> Vec<Part> {
    // from the walk; what was too small for it is weighed now
    let of = |p: &PathBuf| s.root.find(p.strip_prefix(&s.root_path).unwrap_or(p)).map(|d| (d.size, d.used)).unwrap_or_else(|| weigh(p));
    let part = |of_: &'static str, name: &str, kind, paths: Vec<PathBuf>, again, age| {
        let (size, used) = paths.iter().map(of).fold((0, 0), |a, b| (a.0 + b.0, a.1.max(b.1)));
        Part { of: of_, name: name.into(), kind, paths, size, used, again, on: again && now().saturating_sub(used) >= age }
    };
    let mut v = vec![];
    for t in &s.builds {
        // "Dusk", "Rvim/dist/arch": the project, and where in it
        let at = t.parent().unwrap_or(t);
        let top = repo(t).filter(|r| r.starts_with(&s.root_path)).unwrap_or(at);
        let name = at.strip_prefix(top.parent().unwrap_or(top)).unwrap_or(at).to_string_lossy();
        if is_rust(t) {
            let (tests, release) = rust_parts(t);
            v.push(part("rust", &name, "test builds", tests, true, BUILD_AGE));
            v.push(part("rust", &name, "release build", release, false, 0));
        } else {
            v.push(part("rust", &name, "build folder", vec![t.clone()], false, 0));
        }
    }
    v.retain(|b| b.size >= KEEP);
    v.sort_by_key(|x| std::cmp::Reverse(x.size));
    let (mut big, small): (Vec<Part>, Vec<Part>) = cache_dirs().into_iter().map(|(n, p)| part("caches", &n, "", p, true, CACHE_AGE)).partition(|c| c.size >= KEEP);
    big.sort_by_key(|x| std::cmp::Reverse(x.size));
    v.append(&mut big);
    if !small.is_empty() {
        let name = format!("{} smaller", small.len());
        v.push(part("caches", &name, "", small.into_iter().flat_map(|c| c.paths).collect(), true, CACHE_AGE));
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

/// Every app's cache folders, with the app's name (as its folder says it). Those outside
/// ~/.cache are here by hand: nothing marks them, and other folders called "cache" may hold
/// things an app can't do without.
fn cache_dirs() -> Vec<(String, Vec<PathBuf>)> {
    let mut v: Vec<(String, Vec<PathBuf>)> = std::fs::read_dir(home().join(".cache"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), vec![e.path()]))
        .filter(|(n, p)| p[0].is_dir() && !CACHE_SKIP.contains(&n.as_str()))
        .collect();
    for (name, at) in [("npm", &[".npm/_cacache"][..]), ("bun", &[".bun/install/cache"]), ("cargo", &[".cargo/registry/cache", ".cargo/registry/src"])] {
        let paths: Vec<PathBuf> = at.iter().map(|p| home().join(p)).filter(|p| p.is_dir()).collect();
        if !paths.is_empty() {
            v.push((name.into(), paths));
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

/// The cleaners made of `parts`, which need the walk of home.
pub const IN_PARTS: [&str; 2] = ["rust", "caches"];

/// Measure one cleaner that has no parts (some take a moment: paccache, pacman): its size, and
/// what it is when that's better than what it says already.
pub fn measure(id: &str) -> Option<(u64, String)> {
    let h = home();
    let size = match id {
        "pacman" => pacman_size(),
        "aur" => du(&h.join(".cache/yay")),
        "thumbs" => du(&h.join(".cache/thumbnails")),
        "temp" => old_temp().iter().map(|p| du(p)).sum(),
        "crash" => crash_size(),
        "logs" => journal_size(),
        "orphans" => {
            let (names, size) = orphans();
            return Some((size, format!("{}{}", names.iter().take(3).cloned().collect::<Vec<_>>().join(", "), if names.len() > 3 { format!(" and {} more", names.len() - 3) } else { String::new() })));
        }
        "trash" => du(&crate::trash::dir().join("files")),
        _ => return None,
    };
    Some((size, String::new()))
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

/// Clean the ticked parts of one cleaner (all of them, even after one fails). A cache's folder
/// itself stays, for apps that expect it.
pub fn clean_parts(id: &str, paths: &[PathBuf]) -> Result<(), String> {
    each(paths, if id == "caches" { empty } else { remove }).map_err(|e| e.to_string())
}

/// Clean one that has no parts and doesn't need a password. Returns what went wrong, if anything.
pub fn clean_user(id: &str) -> Result<(), String> {
    let h = home();
    let r = match id {
        "aur" => empty(&h.join(".cache/yay")),
        "thumbs" => empty(&h.join(".cache/thumbnails")),
        "temp" => each(&old_temp(), remove),
        "trash" => empty(&crate::trash::dir().join("files")).and(empty(&crate::trash::dir().join("info"))),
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

/// Folders and files Dusk won't take away from the Space and Big files lists: your home itself,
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
        let s = scan(&d, &mut |_| {}, &|| true).unwrap();
        assert_eq!(s.builds, [d.join("proj/target")]);
        let debug = s.root.find(Path::new("proj/target/debug")).unwrap().size;
        assert!((2_000_000..2_100_000).contains(&debug), "hard link counted once: {debug}");
        let b: Vec<Part> = parts(&s).into_iter().filter(|p| p.of == "rust").collect();
        assert_eq!(b.iter().map(|b| (b.name.as_str(), b.kind, b.paths.len(), b.on)).collect::<Vec<_>>(), [("proj", "test builds", 1, false), ("proj", "release build", 1, false)], "used just now: neither is ticked");
        assert_eq!(b[0].size, debug);
        assert!((1_500_000..1_600_000).contains(&b[1].size), "release: {}", b[1].size);
        assert!(now() - b[0].used < 60, "used just now");
        assert_eq!(s.root.count, 5);
        assert_eq!((s.root.at(&["proj".into()]).unwrap().small, s.files), ((1, 0), 5), "the empty Cargo.toml");
        let mut root = s.root.clone();
        let before = root.size;
        let gone = root.forget(Path::new("proj/target/debug"));
        assert_eq!(gone, (debug, 2));
        assert_eq!((root.size, root.count), (before - debug, 3));
        assert_eq!(root.find(Path::new("proj")).unwrap().size, s.root.find(Path::new("proj")).unwrap().size - debug);
        root.grow(Path::new("proj/not/seen"), gone);
        assert_eq!((root.size, root.count), (before, 5));
        assert_eq!(root.find(Path::new("proj")).unwrap().size, s.root.find(Path::new("proj")).unwrap().size);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn builds_are_found_by_their_mark() {
        let d = std::env::temp_dir().join(format!("dusk-storage-builds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let tag = "Signature: 8a477f597d28d172789f06886806bc55\n# made by a test";
        let file = |p: &str, what: &[u8]| {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), what).unwrap();
        };
        let mb = vec![1u8; 1_500_000];
        // cargo's, deep in a repository, with a release build for another platform
        file("app/.git/HEAD", b"");
        file("app/dist/arch/target/CACHEDIR.TAG", tag.as_bytes());
        file("app/dist/arch/target/.rustc_info.json", b"");
        file("app/dist/arch/target/debug/x", &mb);
        file("app/dist/arch/target/x86_64-unknown-linux-musl/release/x", &mb);
        file("app/dist/arch/target/x86_64-unknown-linux-musl/debug/x", &mb);
        file("app/dist/arch/target/debug/docs/CACHEDIR.TAG", tag.as_bytes());
        // a profile of the project's own: what it runs, so not a test build
        file("app/dist/arch/target/dist/.cargo-lock", b"");
        file("app/dist/arch/target/dist/x", b"x");
        file("app/dist/arch/target/debug/.cargo-lock", b"");
        file("app/dist/arch/target/wasm32-wasip1/dist/.cargo-lock", b"");
        // another tool's, in the same repository
        file("app/out/CACHEDIR.TAG", tag.as_bytes());
        file("app/out/x", &mb);
        // not builds: an installed tool, a folder you marked yourself, a file only named so
        file(".local/share/tool/CACHEDIR.TAG", tag.as_bytes());
        file("Videos/CACHEDIR.TAG", tag.as_bytes());
        file("app/src/CACHEDIR.TAG", b"something else");
        // the test builds weren't touched for 4 days
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(4 * DAY);
        for p in ["debug/x", "x86_64-unknown-linux-musl/debug/x", "debug/docs/CACHEDIR.TAG", "debug/.cargo-lock", ".rustc_info.json", "x86_64-unknown-linux-musl/release/x"] {
            let f = std::fs::File::options().write(true).open(d.join("app/dist/arch/target").join(p)).unwrap();
            f.set_times(std::fs::FileTimes::new().set_accessed(old).set_modified(old)).unwrap();
        }
        let s = scan(&d, &mut |_| {}, &|| true).unwrap();
        assert_eq!(s.builds, [d.join("app/dist/arch/target"), d.join("app/out")]);
        let v: Vec<Part> = parts(&s).into_iter().filter(|p| p.of == "rust").collect();
        let is: Vec<_> = v.iter().map(|p| (p.name.as_str(), p.kind, p.on, p.again)).collect();
        assert_eq!(is[0], ("app/dist/arch", "test builds", true, true), "unused for 4 days: ticked");
        assert!(is[1..].contains(&("app/dist/arch", "release build", false, false)) && is[1..].contains(&("app", "build folder", false, false)), "{is:?}");
        let (tests, mut release) = rust_parts(&s.builds[0]);
        release.sort();
        assert_eq!(release, ["dist", "wasm32-wasip1/dist", "x86_64-unknown-linux-musl/release"].map(|p| d.join("app/dist/arch/target").join(p)));
        assert!(tests.contains(&d.join("app/dist/arch/target/debug")) && !tests.iter().any(|p| release.iter().any(|r| r.starts_with(p))), "a release build never goes with the test builds: {tests:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn parts_are_ticked_one_by_one() {
        let d = std::env::temp_dir().join(format!("dusk-storage-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("keep")).unwrap();
        std::fs::create_dir_all(d.join("go")).unwrap();
        std::fs::write(d.join("go/x"), "x").unwrap();
        std::fs::write(d.join("keep/y"), "y").unwrap();
        clean_parts("caches", &[d.join("go"), d.join("not there")]).unwrap();
        assert!(d.join("go").is_dir() && !d.join("go/x").exists() && d.join("keep/y").exists(), "a cache is emptied, its folder stays");
        clean_parts("rust", &[d.join("go")]).unwrap();
        assert!(!d.join("go").exists() && d.join("keep/y").exists(), "a build folder goes");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn walk_folds_small_and_places_links() {
        let d = std::env::temp_dir().join(format!("dusk-storage-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for p in ["b/deep/er", "a", "tiny/x", "tiny/y"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        std::fs::write(d.join("b/deep/er/film"), vec![1u8; 3_000_000]).unwrap();
        std::fs::hard_link(d.join("b/deep/er/film"), d.join("a/film")).unwrap();
        std::fs::write(d.join("b/deep/own"), vec![1u8; 2_000_000]).unwrap();
        std::fs::write(d.join("tiny/x/note"), vec![1u8; 9_000]).unwrap();
        // the same answer every time, whichever thread got there first
        for _ in 0..20 {
            let s = scan(&d, &mut |_| {}, &|| true).unwrap();
            assert_eq!(s.root.dirs.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["a", "b"], "biggest first, the small one folded");
            assert_eq!(s.root.at(&["a".into()]).unwrap().files[0].0, "film", "a linked file is at the first of its paths");
            let deep = s.root.at(&["b".into(), "deep".into()]).unwrap();
            assert_eq!((deep.files.len(), deep.small, deep.dirs.len()), (1, (1, 0), 0), "`er` holds nothing of its own");
            assert_eq!((s.root.small.0, s.files), (1, 4));
            assert!((9_000..20_000).contains(&s.root.small.1), "{}", s.root.small.1);
            assert_eq!(s.root.size, s.root.dirs.iter().map(|x| x.size).sum::<u64>() + s.root.small.1);
        }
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

    /// What looking costs on your real home folder (reads only):
    /// `cargo test --release -p dusk-core home_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn home_cost() {
        let kb = |k: &str| std::fs::read_to_string("/proc/self/status").unwrap().lines().find_map(|l| l.strip_prefix(k).map(|r| r.trim().trim_end_matches(" kB").parse::<u64>().unwrap())).unwrap();
        let before = kb("VmRSS:");
        let t = std::time::Instant::now();
        let rest = std::thread::spawn(|| cleaners().iter().for_each(|c| drop(measure(c.id))));
        let mut s = scan(&home(), &mut |_| {}, &|| true).unwrap();
        let walked = t.elapsed();
        // the sizes kept, and compared with a week ago's
        let (d, t2) = (std::env::temp_dir().join(format!("dusk-storage-cost-{}", std::process::id())), std::time::Instant::now());
        for ago in [8 * DAY, 0] {
            remember_in(&d, &mut s, now() - ago).unwrap();
        }
        println!("sizes kept twice and compared once in {:.2?}: {} each", t2.elapsed(), human(du(&d) / 2));
        let _ = std::fs::remove_dir_all(&d);
        for p in parts(&s) {
            println!("{} {:8} {} {} · {} days", if p.on { "[x]" } else { "[ ]" }, human(p.size), p.name, p.kind, now().saturating_sub(p.used) / DAY);
        }
        rest.join().unwrap();
        let took = t.elapsed();
        println!("{} bytes, {} files, walk {walked:.2?}, all {took:.2?}, memory +{} KB, peak +{} KB", s.root.size, s.files, kb("VmRSS:") - before, kb("VmHWM:") - before);
        let t = std::time::Instant::now();
        let (n, same) = (s.alike.iter().map(Vec::len).sum::<usize>(), copies(&s.alike, &|| true));
        println!("{n} files as long as another, compared in {:.2?}, peak +{} KB", t.elapsed(), kb("VmHWM:") - before);
        for set in same {
            println!("{} to win: {:?}", human(to_win(&set)), set.iter().map(|f| &f.path).collect::<Vec<_>>());
        }
    }

    #[test]
    fn growth_is_since_a_week_or_two_ago() {
        let d = std::env::temp_dir().join(format!("dusk-storage-grew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        const MB: u64 = 1_000_000;
        // share/pnpm in .local, and Videos, as big as this
        let look = |day: u64, pnpm: u64, videos: u64| {
            let dir = |name: &str, size, dirs| Dir { name: name.into(), size: size * MB, dirs, ..Default::default() };
            let local = dir(".local", pnpm + 500, vec![dir("a share", pnpm, vec![])]);
            let mut s = Scan { root: dir("me", pnpm + videos + 500, vec![local, dir("Videos", videos, vec![])]), ..Default::default() };
            remember_in(&d, &mut s, 1_000_000_000 + day * DAY).unwrap();
            let grew = [&s.root.dirs[0], &s.root.dirs[0].dirs[0], &s.root.dirs[1]].map(|x| x.grew / MB);
            (s.since.map(|t| (t - 1_000_000_000) / DAY), grew)
        };
        assert_eq!(look(0, 1000, 300), (None, [0, 0, 0]), "the first look: nothing to compare with");
        assert_eq!(look(3, 1500, 300), (None, [0, 0, 0]));
        assert_eq!(look(7, 2000, 399), (Some(0), [1000, 1000, 0]), "a week later; 99 MB isn't worth saying");
        assert_eq!(look(13, 2000, 400), (Some(0), [1000, 1000, 100]));
        assert_eq!(look(14, 2100, 100), (Some(7), [100, 100, 0]), "since the last week's; what shrank isn't said");
        assert_eq!(look(60, 2100, 100), (Some(14), [0, 0, 0]), "nobody looked for long: since the last look that was kept");
        // a list that can't be read is made again
        std::fs::write(d.join("storage-newer"), "?").unwrap();
        assert_eq!(look(61, 2100, 100).0, Some(14));
        assert_eq!(look(68, 2300, 100), (Some(61), [200, 200, 0]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copies_are_the_same_to_the_last_byte() {
        let d = std::env::temp_dir().join(format!("dusk-storage-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mb = vec![7u8; 11_000_000];
        let mut other = mb.clone();
        *other.last_mut().unwrap() = 8;
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(9 * DAY);
        let tag = b"Signature: 8a477f597d28d172789f06886806bc55";
        for (p, what) in [("Videos/a", &mb), ("Downloads/a", &mb), ("Downloads/a (1)", &mb), ("Downloads/b", &other), (".hidden/a", &mb), ("app/target/a", &mb), ("app/node_modules/x/a", &mb)] {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), what).unwrap();
        }
        std::fs::write(d.join("app/Cargo.toml"), "").unwrap();
        std::fs::write(d.join("app/target/CACHEDIR.TAG"), tag).unwrap();
        // one file with two names isn't a copy: it takes its space once
        std::fs::hard_link(d.join("Videos/a"), d.join("Videos/z")).unwrap();
        std::fs::File::options().write(true).open(d.join("Videos/a")).unwrap().set_modified(old).unwrap();
        let s = scan(&d, &mut |_| {}, &|| true).unwrap();
        assert_eq!(s.alike.iter().map(Vec::len).collect::<Vec<_>>(), [4], "b is as long, but isn't the same; not the hidden one, nor what a build needs");
        let v = copies(&s.alike, &|| true);
        let is: Vec<Vec<_>> = v.iter().map(|g| g.iter().map(|f| f.path.strip_prefix(&d).unwrap().to_str().unwrap()).collect()).collect();
        assert_eq!(is.len(), 1);
        assert_eq!(is[0][0], "Videos/a", "the oldest first");
        assert_eq!(is[0].len(), 3);
        assert_eq!(to_win(&v[0]), v[0][1].size + v[0][2].size);
        assert!(v[0].iter().all(BigFile::still));
        std::fs::write(d.join("Downloads/a"), "new").unwrap();
        std::fs::remove_file(d.join("Downloads/a (1)")).unwrap();
        assert_eq!(v[0].iter().filter(|f| f.still()).count(), 1, "changed and gone ones are noticed");
        let _ = std::fs::remove_dir_all(&d);
    }
}
