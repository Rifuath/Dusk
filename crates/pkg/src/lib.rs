//! Package jobs: installing and removing packages in the background, one at a time, so a
//! closed popup doesn't stop them. `dusk-pkg` (the worker) runs pacman / yay as if in a
//! terminal, follows their progress, and asks you (a Dusk popup) whenever they have a
//! question. The Packages popup and the bar read what it's doing from small files:
//!
//!   $XDG_RUNTIME_DIR/dusk-pkg/queue.json     jobs waiting
//!   $XDG_RUNTIME_DIR/dusk-pkg/current.json   the job running now, and its progress
//!   ~/.cache/dusk/pkg/history.json           the last jobs, and how they ended
//!   ~/.cache/dusk/pkg/<id>.log               each job's full output
//!   $XDG_RUNTIME_DIR/dusk-pkg/input          what you type in the popup's terminal (a FIFO)
//!   $XDG_RUNTIME_DIR/dusk-pkg/watching       the pid of the popup while it shows Activity

pub mod parse;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Job {
    /// Unix milliseconds when it was asked for (also its name).
    pub id: u64,
    /// "install", "remove", or "upgrade" (the whole system: no `pkgs`).
    pub kind: String,
    pub pkgs: Vec<String>,
    /// From the AUR (built here, through yay).
    pub aur: bool,
    /// "queued", "running", "done", "failed", "cancelled".
    pub state: String,
    /// "sync", "download", "source" (git fetching an AUR package's code), "build", "check",
    /// "install", "remove", "hooks" (see parse).
    pub stage: String,
    /// 0–100 for the current stage, when it says.
    pub percent: Option<f32>,
    /// What it's doing right now, in a line.
    pub detail: String,
    /// "4.2 MiB/s" while downloading.
    pub speed: String,
    /// The packages in progress now (downloading, installing, building), each with its own
    /// percent when it says.
    #[serde(default)]
    pub items: Vec<(String, Option<f32>)>,
    /// pacman printed its "Total" line this stage: the overall percent comes from it.
    #[serde(skip)]
    pub total_seen: bool,
    /// It's waiting for you: the prompt it stopped at (you answer in the popup's terminal).
    pub question: Option<String>,
    /// The line it's printing now (a prompt, or a progress bar being redrawn): not in the log yet.
    #[serde(default)]
    pub line: String,
    /// Something to say ("Can't stop now: pacman is changing the system").
    pub note: String,
    /// Why it failed.
    pub error: Option<String>,
    /// What can fix it: "keyring" (signatures couldn't be checked), "lock" (pacman's lock was
    /// in the way), or "".
    #[serde(default)]
    pub trouble: String,
    pub started: u64,
    pub ended: u64,
}

impl Job {
    pub fn new(kind: &str, pkgs: Vec<String>, aur: bool) -> Job {
        Job { id: now_ms(), kind: kind.into(), pkgs, aur, state: "queued".into(), ..Default::default() }
    }

    /// "Installing obs-studio", "Removing 3 packages".
    pub fn title(&self) -> String {
        let verb = match (self.kind.as_str(), self.state.as_str()) {
            ("remove", "done") => "Removed",
            ("remove", "queued") => "Remove",
            ("remove", _) => "Removing",
            ("upgrade", "done") => "Updated",
            ("upgrade", "queued") => "Update",
            ("upgrade", _) => "Updating",
            (_, "done") => "Installed",
            (_, "queued") => "Install",
            _ => "Installing",
        };
        let what = match self.pkgs.as_slice() {
            [] => "the system".into(),
            [one] => one.clone(),
            many => format!("{} packages", many.len()),
        };
        format!("{verb} {what}")
    }

    /// Stopping now can't break anything (nothing on the system has changed yet).
    pub fn can_stop(&self) -> bool {
        matches!(self.stage.as_str(), "" | "sync" | "download" | "source" | "build")
    }

    /// What runs, as you'd type it: "pacman -Syu obs-studio".
    pub fn command(&self) -> String {
        let c = match (self.kind.as_str(), self.aur) {
            ("remove", _) => "pacman -Rns",
            (_, true) => "yay -Syu",
            _ => "pacman -Syu",
        };
        format!("{c} {}", self.pkgs.join(" ")).trim_end().to_string()
    }

    /// The stage in words.
    pub fn stage_label(&self) -> String {
        if self.question.is_some() {
            return "Waiting for you".into();
        }
        match self.stage.as_str() {
            "sync" => "Getting the package lists".into(),
            "download" => "Downloading".into(),
            "source" => "Getting the source".into(),
            "build" => "Building".into(),
            "check" => "Checking".into(),
            "install" => "Installing".into(),
            "remove" => "Removing".into(),
            "hooks" => "Finishing".into(),
            _ => "Starting".into(),
        }
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn run_dir() -> PathBuf {
    PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/tmp/dusk-{}", unsafe { libc::getuid() }))).join("dusk-pkg")
}

pub fn cache_dir() -> PathBuf {
    dusk_core::sys::cache_dir().join("pkg")
}

pub fn log_path(id: u64) -> PathBuf {
    cache_dir().join(format!("{id}.log"))
}

fn read<T: for<'a> Deserialize<'a> + Default>(p: &PathBuf) -> T {
    std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write<T: Serialize>(p: &PathBuf, v: &T) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_string(v).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

/// Hold the queue lock while `f` runs (the popup adds jobs while the worker takes them).
pub fn locked<R>(f: impl FnOnce() -> R) -> R {
    let _ = std::fs::create_dir_all(run_dir());
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(run_dir().join("lock"));
    let fd = file.as_ref().map(std::os::fd::AsRawFd::as_raw_fd).ok();
    if let Some(fd) = fd {
        // SAFETY: flock on a file we hold open.
        unsafe { libc::flock(fd, libc::LOCK_EX) };
    }
    let r = f();
    if let Some(fd) = fd {
        // SAFETY: as above.
        unsafe { libc::flock(fd, libc::LOCK_UN) };
    }
    r
}

pub fn queue() -> Vec<Job> {
    read(&run_dir().join("queue.json"))
}

pub fn set_queue(q: &[Job]) {
    write(&run_dir().join("queue.json"), &q)
}

/// The job running now (None when idle).
pub fn current() -> Option<Job> {
    let j: Job = read(&run_dir().join("current.json"));
    (j.id != 0 && worker_alive()).then_some(j)
}

pub fn set_current(j: Option<&Job>) {
    let p = run_dir().join("current.json");
    match j {
        Some(j) => write(&p, j),
        None => {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub fn history() -> Vec<Job> {
    read(&cache_dir().join("history.json"))
}

pub fn add_history(j: &Job) {
    let mut h = history();
    h.insert(0, j.clone());
    h.truncate(20);
    write(&cache_dir().join("history.json"), &h);
    // logs of jobs that fell off the list go too
    if let Ok(rd) = std::fs::read_dir(cache_dir()) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".log").and_then(|s| s.parse::<u64>().ok()) {
                if !h.iter().any(|j| j.id == id) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

/// The last `n` lines of a job's log (without the "$ command" it starts with). Reads only the end
/// of the file: an AUR build's log can be large.
pub fn log_tail(id: u64, n: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(log_path(id)) else { return vec![] };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(32 * 1024);
    let _ = f.seek(SeekFrom::Start(from));
    let mut buf = vec![];
    let _ = f.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    // started mid-line: that first piece isn't a whole line
    if from > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines.retain(|l| !l.starts_with("$ "));
    let skip = lines.len().saturating_sub(n);
    lines[skip..].iter().map(|l| l.to_string()).collect()
}

pub fn input_path() -> PathBuf {
    run_dir().join("input")
}

/// Type into the running job's terminal (the worker passes it on to pacman / yay as-is).
pub fn type_keys(s: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // non-blocking: with no worker reading, this fails instead of hanging the popup
    let mut f = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(input_path())?;
    f.write_all(s.as_bytes())
}

/// The popup shows Activity: while this lives, a job waiting for you doesn't send a notification.
pub struct Watching;

pub fn watching() -> Watching {
    let _ = std::fs::create_dir_all(run_dir());
    let _ = std::fs::write(run_dir().join("watching"), std::process::id().to_string());
    Watching
}

impl Drop for Watching {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(run_dir().join("watching"));
    }
}

/// Block, calling `f` each time the job's files change (and when a password prompt's marker comes
/// or goes, next to their folder), until it returns false.
pub fn on_change(mut f: impl FnMut() -> bool) {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let dir = run_dir();
    let _ = std::fs::create_dir_all(&dir);
    // SAFETY: a new inotify fd (or -1).
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if fd < 0 {
        return;
    }
    // SAFETY: just opened, owned by nobody else.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    for (d, mask) in [(Some(dir.as_path()), libc::IN_MOVED_TO | libc::IN_DELETE), (dir.parent(), libc::IN_CREATE | libc::IN_DELETE)] {
        if let Some(c) = d.and_then(|d| std::ffi::CString::new(d.as_os_str().as_encoded_bytes()).ok()) {
            // SAFETY: our fd and a C string.
            unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), mask) };
        }
    }
    let mut buf = [0u8; 4096];
    // SAFETY: reading into our buffer.
    while unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 && f() {}
}

/// Is someone looking at the terminal (the popup, on Activity)?
pub fn watched() -> bool {
    let Some(pid) = std::fs::read_to_string(run_dir().join("watching")).ok().and_then(|s| s.trim().parse::<u32>().ok()) else { return false };
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-pick")
}

/// Why a job can't start now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Block {
    /// pacman (or yay) is running outside Dusk.
    Busy,
    /// pacman's lock is there, but nothing is running: left over from an install cut off.
    StaleLock,
    Offline,
}

impl Block {
    pub fn title(self) -> &'static str {
        match self {
            Block::Busy => "Another package manager is running",
            Block::StaleLock => "pacman's lock is left over",
            Block::Offline => "No internet",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Block::Busy => "pacman or yay is running elsewhere (a terminal, an update). When it's done, try again.",
            Block::StaleLock => "The lock is still there, but no pacman is running: an earlier install was cut off. Clearing it is safe.",
            Block::Offline => "Nothing can be downloaded. Connect to a network, then try again.",
        }
    }
}

pub const LOCK: &str = "/var/lib/pacman/db.lck";

/// pacman, yay or makepkg running anywhere (ours or not).
pub fn pacman_running() -> bool {
    let Ok(rd) = std::fs::read_dir("/proc") else { return false };
    rd.flatten().filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())).any(|e| std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| matches!(c.trim(), "pacman" | "yay" | "makepkg" | "paru" | "pamac")))
}

/// pacman's lock is there with nothing holding it.
pub fn lock_stale() -> bool {
    std::path::Path::new(LOCK).exists() && !pacman_running()
}

/// Before queueing a job: anything that would only make it fail. While a job of ours runs, its
/// own pacman holds the lock: the new one just waits its turn. `net`: it downloads (installs do,
/// removals don't).
pub fn precheck(net: bool) -> Result<(), Block> {
    if !worker_alive() && std::path::Path::new(LOCK).exists() {
        return Err(if pacman_running() { Block::Busy } else { Block::StaleLock });
    }
    // NetworkManager's word ("none": no network at all); without nmcli, don't guess
    if net && std::process::Command::new("nmcli").args(["-t", "networking", "connectivity"]).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "none") {
        return Err(Block::Offline);
    }
    Ok(())
}

/// Clear a left-over lock (asks for the password). Checked again first: never while pacman runs.
pub fn clear_lock() -> Result<(), String> {
    if !lock_stale() {
        return Err("pacman is running, so the lock stays".into());
    }
    match std::process::Command::new("pkexec").args(["rm", "-f", "--", LOCK]).status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) if s.code() == Some(126) => Err("The password prompt was cancelled".into()),
        Ok(_) => Err("Couldn't clear the lock".into()),
        Err(e) => Err(format!("Couldn't run pkexec: {e}")),
    }
}

/// Is the worker running?
pub fn worker_alive() -> bool {
    let Some(pid) = std::fs::read_to_string(run_dir().join("worker.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok()) else { return false };
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-pkg")
}

/// Busy: running or waiting jobs (the power menu warns before logging out).
pub fn busy() -> Option<Job> {
    current().or_else(|| queue().into_iter().next())
}

/// Queue a job and make sure the worker is on it.
pub fn submit(j: Job) -> std::io::Result<()> {
    locked(|| {
        let mut q = queue();
        q.push(j);
        set_queue(&q);
    });
    if !worker_alive() {
        use std::os::unix::process::CommandExt;
        let exe = std::env::var_os("DUSK_PKG").map(PathBuf::from).unwrap_or_else(|| "dusk-pkg".into());
        let mut c = std::process::Command::new(exe);
        c.arg("work").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // its own session: it outlives whatever started it
        // SAFETY: setsid in the child before exec.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        c.spawn()?;
    }
    Ok(())
}

/// Ask the worker to stop a job (a queued one just leaves the queue).
pub fn cancel(id: u64) {
    let was_queued = locked(|| {
        let mut q = queue();
        let n = q.len();
        q.retain(|j| j.id != id);
        set_queue(&q);
        q.len() != n
    });
    if !was_queued {
        let _ = std::fs::write(run_dir().join("cancel"), id.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        let mut j = Job::new("install", vec!["obs-studio".into()], false);
        assert_eq!(j.title(), "Install obs-studio");
        j.state = "running".into();
        assert_eq!(j.title(), "Installing obs-studio");
        j.stage = "build".into();
        assert!(j.can_stop());
        j.stage = "install".into();
        assert!(!j.can_stop());
        let r = Job { state: "done".into(), ..Job::new("remove", vec!["a".into(), "b".into()], false) };
        assert_eq!(r.title(), "Removed 2 packages");
        assert_eq!(r.command(), "pacman -Rns a b");
        assert_eq!(Job::new("install", vec!["yay-bin".into()], true).command(), "yay -Syu yay-bin");
        let u = Job::new("upgrade", vec![], true);
        assert_eq!((u.command().as_str(), u.title().as_str()), ("yay -Syu", "Update the system"));
    }
}
