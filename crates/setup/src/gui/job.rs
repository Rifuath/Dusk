//! A background job the user can pause, resume and cancel.
//!
//! Each command a job runs starts in its own process group, so pausing (SIGSTOP) and
//! cancelling (SIGTERM) reach everything it spawned too — `git clone` runs helpers like
//! `git-remote-https`, install scripts run `cp`, and so on.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct Job(Arc<Inner>);

#[derive(Default)]
struct Inner {
    /// Process group of the command running right now.
    pgid: Mutex<Option<u32>>,
    paused: AtomicBool,
    cancelled: AtomicBool,
}

pub const CANCELLED: &str = "cancelled";

fn signal(pgid: u32, sig: &str) {
    let _ = Command::new("kill").args([sig, "--", &format!("-{pgid}")]).status();
}

impl Job {
    /// Start `cmd` as part of this job. Fails if the job was already cancelled.
    pub fn spawn(&self, cmd: &mut Command) -> Result<Child, String> {
        if self.cancelled() {
            return Err(CANCELLED.into());
        }
        let child = cmd.process_group(0).spawn().map_err(|e| e.to_string())?;
        *self.0.pgid.lock().unwrap() = Some(child.id());
        if self.paused() {
            signal(child.id(), "-STOP");
        }
        Ok(child)
    }

    /// The current command ended (call after `wait`).
    pub fn done(&self) {
        *self.0.pgid.lock().unwrap() = None;
    }

    pub fn paused(&self) -> bool {
        self.0.paused.load(Ordering::SeqCst)
    }

    pub fn cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// Pause or resume. Returns the new paused state.
    pub fn toggle_pause(&self) -> bool {
        let now = !self.paused();
        self.0.paused.store(now, Ordering::SeqCst);
        if let Some(g) = *self.0.pgid.lock().unwrap() {
            signal(g, if now { "-STOP" } else { "-CONT" });
        }
        now
    }

    /// Stop the job. The worker sees `cancelled()` and cleans up.
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(g) = *self.0.pgid.lock().unwrap() {
            // a stopped process can't act on SIGTERM until it runs again
            signal(g, "-TERM");
            signal(g, "-CONT");
        }
        self.0.paused.store(false, Ordering::SeqCst);
    }

    /// Error to return from a worker: "cancelled" wins over whatever the killed command said.
    pub fn err(&self, e: impl Into<String>) -> String {
        if self.cancelled() {
            CANCELLED.into()
        } else {
            e.into()
        }
    }
}
