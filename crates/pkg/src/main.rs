//! dusk-pkg — installs and removes packages in the background for the Packages popup.
//!
//!   dusk-pkg install [--aur] PKG…    queue an install (yay for the AUR, pacman otherwise)
//!   dusk-pkg remove PKG…             queue a removal (with what only they needed)
//!   dusk-pkg cancel ID               stop a job (while downloading or building) or unqueue it
//!   dusk-pkg status                  what's going on, as JSON
//!   dusk-pkg work                    (the worker; started by the above)
//!
//! Installs are always `-Syu PKG` (packages and the system updated together: installing onto
//! an out-of-date Arch is how things break). The password comes from the Dusk admin prompt
//! (pkexec → dusk-auth); questions pacman or yay ask come up as Dusk popups (dusk-pick
//! question); the "go ahead?" you already answered in the popup is answered for you.

use dusk_pkg::parse::{self, Ask};
use dusk_pkg::*;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("install") => {
            let aur = args.iter().any(|a| a == "--aur");
            let pkgs: Vec<String> = args[1..].iter().filter(|a| !a.starts_with("--")).cloned().collect();
            queue_job("install", pkgs, aur)
        }
        Some("remove") => queue_job("remove", args[1..].to_vec(), false),
        Some("cancel") => {
            if let Some(id) = args.get(1).and_then(|s| s.parse().ok()) {
                cancel(id);
            }
            Ok(())
        }
        Some("status") => {
            println!("{}", serde_json::json!({ "current": current(), "queue": queue(), "history": history() }));
            Ok(())
        }
        Some("work") => {
            work();
            Ok(())
        }
        _ => {
            eprintln!("usage: dusk-pkg install [--aur] PKG… | remove PKG… | cancel ID | status");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("dusk-pkg: {e}");
        std::process::exit(1);
    }
}

fn queue_job(kind: &str, pkgs: Vec<String>, aur: bool) -> std::io::Result<()> {
    // package names only: letters, digits and @._+- (never an option)
    if pkgs.is_empty() || pkgs.iter().any(|p| p.starts_with('-') || !p.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c))) {
        return Err(std::io::Error::other("not a package name"));
    }
    submit(Job::new(kind, pkgs, aur))
}

// ---------------------------------------------------------------- the worker

fn work() {
    if worker_alive() {
        return;
    }
    let _ = std::fs::create_dir_all(run_dir());
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = std::fs::write(run_dir().join("worker.pid"), std::process::id().to_string());
    loop {
        // take the next job; with none left, step down (under the lock, so a job added
        // meanwhile either is seen here or starts a new worker)
        let next = locked(|| {
            let mut q = queue();
            if q.is_empty() {
                let _ = std::fs::remove_file(run_dir().join("worker.pid"));
                return None;
            }
            let j = q.remove(0);
            set_queue(&q);
            Some(j)
        });
        let Some(mut job) = next else { break };
        run(&mut job);
        set_current(None);
        add_history(&job);
        tell(&job);
    }
}

fn command(j: &Job) -> Vec<String> {
    let mut c: Vec<String> = match (j.kind.as_str(), j.aur) {
        ("remove", _) => vec!["pkexec", "pacman", "-Rns", "--color", "never"],
        (_, true) => vec![
            "yay", "-Syu", "--needed", "--sudo", "pkexec", "--answerclean", "None", "--answerdiff", "None", "--answeredit", "None", "--answerupgrade", "None", "--removemake", "--cleanafter",
        ],
        _ => vec!["pkexec", "pacman", "-Syu", "--needed", "--color", "never"],
    }
    .into_iter()
    .map(String::from)
    .collect();
    c.push("--".into());
    c.extend(j.pkgs.iter().cloned());
    c
}

/// A pseudo-terminal: pacman and yay only show progress bars and ask questions on a terminal.
fn pty() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let (mut m, mut s) = (0, 0);
    let ws = libc::winsize { ws_row: 40, ws_col: 160, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: openpty fills two fds we then own.
    if unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), &ws) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: just returned by openpty, owned by nobody else.
    Ok(unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) })
}

fn write_pty(fd: &OwnedFd, s: &str) {
    // SAFETY: writing bytes to an fd we own.
    unsafe { libc::write(fd.as_raw_fd(), s.as_ptr().cast(), s.len()) };
}

fn run(job: &mut Job) {
    job.state = "running".into();
    job.started = now_ms();
    job.detail = "Starting".into();
    set_current(Some(job));
    let mut log = std::fs::File::create(log_path(job.id)).ok();
    let args = command(job);
    if let Some(l) = log.as_mut() {
        let _ = writeln!(l, "$ {}\n", args.join(" "));
    }

    let (master, slave) = match pty() {
        Ok(p) => p,
        Err(e) => return fail(job, &format!("no terminal for it: {e}")),
    };
    let mut cmd = Command::new(&args[0]);
    cmd.args(&args[1..]).env("TERM", "xterm-256color").env("LC_ALL", "C.UTF-8").env("LANG", "C.UTF-8");
    let fds = (slave.try_clone(), slave.try_clone(), slave.try_clone());
    let (Ok(a), Ok(b), Ok(c)) = fds else { return fail(job, "no terminal for it") };
    cmd.stdin(Stdio::from(a)).stdout(Stdio::from(b)).stderr(Stdio::from(c));
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid + the terminal as controlling terminal, in the child before exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY, 0);
                Ok(())
            });
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return fail(job, &format!("couldn't start {}: {e}", args[0])),
    };
    drop(slave);

    let mut raw: Vec<u8> = vec![];
    let mut partial = String::new();
    let mut last_cr: Option<String> = None;
    let mut recent: Vec<String> = vec![];
    let mut last_data = Instant::now();
    let mut last_write = Instant::now();
    let mut asked_for = String::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut pfd = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd we own.
        let ready = unsafe { libc::poll(&mut pfd, 1, 250) };
        if ready > 0 {
            // SAFETY: reading into our buffer.
            let n = unsafe { libc::read(master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break; // EIO: the program (and everything it started) is done
            }
            raw.extend_from_slice(&buf[..n as usize]);
            // whole UTF-8 only
            let upto = match std::str::from_utf8(&raw) {
                Ok(_) => raw.len(),
                Err(e) => e.valid_up_to(),
            };
            let text = String::from_utf8_lossy(&raw[..upto]).into_owned();
            raw.drain(..upto);
            for ch in text.chars() {
                match ch {
                    // a redraw (progress bars), or the first half of a terminal's "\r\n"
                    '\r' => {
                        let line = parse::strip(&partial);
                        apply(job, &line);
                        last_cr = Some(line);
                        partial.clear();
                    }
                    '\n' => {
                        // "text\r\n": the text came just before the \r
                        let line = match (partial.is_empty(), last_cr.take()) {
                            (true, Some(l)) => l,
                            _ => parse::strip(&partial),
                        };
                        if let Some(l) = log.as_mut() {
                            let _ = writeln!(l, "{line}");
                        }
                        apply(job, &line);
                        recent.push(line);
                        if recent.len() > 30 {
                            recent.remove(0);
                        }
                        partial.clear();
                    }
                    c => {
                        last_cr = None;
                        partial.push(c);
                    }
                }
            }
            last_data = Instant::now();
        }
        // stopped mid-line for a while: probably a question
        let prompt = parse::strip(&partial);
        if !prompt.trim().is_empty() && last_data.elapsed() > Duration::from_millis(400) && prompt != asked_for {
            if let Some(a) = parse::ask(&prompt, &recent) {
                // (the terminal echoes the question and its answer into the log itself)
                asked_for = prompt.clone();
                let answer = answer(job, a);
                write_pty(&master, &answer);
            }
        }
        // a stop request
        if let Ok(id) = std::fs::read_to_string(run_dir().join("cancel")) {
            if id.trim() == job.id.to_string() {
                let _ = std::fs::remove_file(run_dir().join("cancel"));
                if job.can_stop() {
                    job.note = "Stopping…".into();
                    job.state = "cancelled".into();
                    // Ctrl+C on its terminal: works for pacman running as root too
                    write_pty(&master, "\x03");
                } else {
                    job.note = "Can't stop now: pacman is changing the system. It finishes in a moment.".into();
                }
                set_current(Some(job));
            }
        }
        if last_write.elapsed() > Duration::from_millis(250) {
            set_current(Some(job));
            last_write = Instant::now();
        }
        if ready == 0 {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
        }
    }
    let status = child.wait();
    job.ended = now_ms();
    job.question = None;
    let log_text = std::fs::read_to_string(log_path(job.id)).unwrap_or_default();
    if job.state == "cancelled" {
        job.note = "Stopped. Nothing was changed.".into();
        return;
    }
    match status.map(|s| s.code()) {
        Ok(Some(0)) => {
            job.state = "done".into();
            job.percent = Some(100.0);
            job.detail = "Done".into();
        }
        Ok(Some(126)) => fail(job, "The password prompt was cancelled"),
        Ok(Some(127)) if log_text.contains("authentication agent") => fail(job, "No password prompt is running (dusk-auth)"),
        _ => {
            let e = parse::error_of(&log_text).unwrap_or_else(|| "It stopped with an error (see the log)".into());
            fail(job, &e)
        }
    }
}

fn apply(job: &mut Job, line: &str) {
    let u = parse::line(line);
    if let Some(s) = u.stage {
        if job.stage != s {
            job.percent = None;
            job.speed.clear();
        }
        job.stage = s.into();
    }
    if u.percent.is_some() {
        job.percent = u.percent;
    }
    if let Some(sp) = u.speed {
        job.speed = sp;
    }
    if let Some(d) = u.detail {
        if !d.is_empty() {
            job.detail = d;
        }
    }
}

fn fail(job: &mut Job, why: &str) {
    job.state = "failed".into();
    job.error = Some(why.to_string());
    job.ended = now_ms();
}

/// Answer a question: "go ahead" yourself (it was confirmed in the popup); anything else asks
/// you in a popup. What gets typed back (with Enter).
fn answer(job: &mut Job, a: Ask) -> String {
    let title = job.title();
    let (q, extra): (String, Vec<String>) = match &a {
        Ask::Proceed => return "y\n".into(),
        Ask::YesNo { question, .. } => (question.clone(), vec!["--ok".into(), "Yes".into(), "--no".into(), "No".into()]),
        Ask::Choice { question, options, default } => (question.clone(), vec!["--choices".into(), options.join("\u{1f}"), "--default".into(), default.to_string()]),
        Ask::Text { question } => (question.clone(), vec!["--input".into()]),
    };
    job.question = Some(q.clone());
    set_current(Some(job));
    let out = Command::new("dusk-pick").args(["question", "--title", &title, "--text", &q]).args(&extra).stderr(Stdio::null()).output();
    job.question = None;
    let got = out.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()).unwrap_or_default();
    match a {
        // closed without an answer: the careful one
        Ask::YesNo { .. } if got.is_empty() => "n\n".into(),
        Ask::YesNo { .. } => if got == "y" { "y\n" } else { "n\n" }.into(),
        // no choice made: stop the job rather than guess
        Ask::Choice { .. } if got.is_empty() => {
            job.state = "cancelled".into();
            "\x03".into()
        }
        _ => format!("{got}\n"),
    }
}

/// A notification at the end, with "Show log".
fn tell(job: &Job) {
    let (icon, title, body) = match job.state.as_str() {
        "done" => ("emblem-default", job.title(), "Done.".to_string()),
        "cancelled" => ("dialog-information", format!("Stopped: {}", job.pkgs.join(", ")), "Nothing was changed.".to_string()),
        _ => ("dialog-error", format!("Couldn't {} {}", job.kind, job.pkgs.join(", ")), job.error.clone().unwrap_or_default()),
    };
    let term = dusk_core::Config::load().terminal;
    let log = log_path(job.id).display().to_string();
    let _ = Command::new("sh")
        .args(["-c", "a=$(notify-send -a Packages -i \"$1\" -A log='Show log' --wait -- \"$2\" \"$3\"); [ \"$a\" = log ] && exec \"$4\" -e less +G \"$5\"", "sh", icon, &title, &body, &term, &log])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        let c = command(&Job::new("install", vec!["htop".into()], false));
        assert_eq!(c[..3], ["pkexec", "pacman", "-Syu"]);
        assert_eq!(c.last().unwrap(), "htop");
        let a = command(&Job::new("install", vec!["yay-bin".into()], true));
        assert!(a.contains(&"pkexec".to_string()) && a[0] == "yay");
        assert_eq!(command(&Job::new("remove", vec!["btop".into()], false))[2], "-Rns");
        assert!(queue_job("install", vec!["--root=/".into()], false).is_err());
    }
}
