//! Package jobs: installing and removing packages in the background, one at a time, so a
//! closed popup doesn't stop them. `dusk-pkg` (the worker) runs pacman / yay as if in a
//! terminal, follows their progress, and asks you (a Dusk popup) whenever they have a
//! question. The Packages popup and the bar read what it's doing from small files:
//!
//!   $XDG_RUNTIME_DIR/dusk-pkg/queue.json     jobs waiting
//!   $XDG_RUNTIME_DIR/dusk-pkg/current.json   the job running now, and its progress
//!   ~/.cache/dusk/pkg/history.json           the last jobs, and how they ended
//!   ~/.cache/dusk/pkg/<id>.log               each job's full output

pub mod parse;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Job {
    /// Unix milliseconds when it was asked for (also its name).
    pub id: u64,
    /// "install" or "remove".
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
    /// It's waiting for an answer to this.
    pub question: Option<String>,
    /// Something to say ("Can't stop now: pacman is changing the system").
    pub note: String,
    /// Why it failed.
    pub error: Option<String>,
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
            (_, "done") => "Installed",
            (_, "queued") => "Install",
            _ => "Installing",
        };
        let what = match self.pkgs.as_slice() {
            [one] => one.clone(),
            many => format!("{} packages", many.len()),
        };
        format!("{verb} {what}")
    }

    /// Stopping now can't break anything (nothing on the system has changed yet).
    pub fn can_stop(&self) -> bool {
        matches!(self.stage.as_str(), "" | "sync" | "download" | "source" | "build")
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
    }
}
