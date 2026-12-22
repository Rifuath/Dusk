//! dusk-pkg — installs, removes and upgrades packages in the background for the Packages popup.
//!
//!   dusk-pkg install [--aur] PKG…    queue an install (yay for the AUR, pacman otherwise)
//!   dusk-pkg remove PKG…             queue a removal (with what only they needed)
//!   dusk-pkg cancel ID               stop a job (while downloading or building) or unqueue it
//!   dusk-pkg status                  what's going on, as JSON
//!   dusk-pkg work                    (the worker; started by the above)
//!
//! Installs are always `-Syu PKG` (packages and the system updated together: installing onto
//! an out-of-date Arch is how things break). The password comes from the Dusk admin prompt
//! (pkexec → dusk-auth). Everything else you answer yourself, as in a terminal: the Packages
//! popup shows what pacman or yay print and passes on what you type (the `input` FIFO). When it
//! stops at a prompt (or sits quiet, using no CPU) the job is marked waiting for you, and with
//! the popup closed a notification says so. Nothing is answered for you.

use dusk_pkg::parse;
use dusk_pkg::*;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The most often the job's state is written out (the popup redraws on each write).
const FRAME: Duration = Duration::from_millis(16);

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
    if let Err(b) = precheck(kind == "install") {
        return Err(std::io::Error::other(format!("{}. {}", b.title(), b.why())));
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
        job.items.clear();
        // history first: the popup looks the moment the current job's file goes
        add_history(&job);
        set_current(None);
        tell(&job);
    }
}

fn command(j: &Job) -> Vec<String> {
    let mut c: Vec<String> = match (j.kind.as_str(), j.aur) {
        ("remove", _) => vec!["pkexec", "pacman", "-Rns", "--color", "never"],
        (_, true) => vec![
            "yay", "-Syu", "--needed", "--sudo", "pkexec", "--answerclean", "None", "--answerdiff", "None", "--answeredit", "None", "--answerupgrade", "None", "--askremovemake", "--cleanafter",
        ],
        _ => vec!["pkexec", "pacman", "-Syu", "--needed", "--color", "never"],
    }
    .into_iter()
    .map(String::from)
    .collect();
    if !j.pkgs.is_empty() {
        c.push("--".into());
        c.extend(j.pkgs.iter().cloned());
    }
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

fn write_pty(fd: &OwnedFd, s: &[u8]) {
    // SAFETY: writing bytes to an fd we own.
    unsafe { libc::write(fd.as_raw_fd(), s.as_ptr().cast(), s.len()) };
}

/// The FIFO the popup types into, open for reading (and writing, so it never reads as closed),
/// with anything left from before thrown away.
fn open_input() -> Option<OwnedFd> {
    use std::os::unix::fs::FileTypeExt;
    let p = input_path();
    if !std::fs::metadata(&p).is_ok_and(|m| m.file_type().is_fifo()) {
        let _ = std::fs::remove_file(&p);
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
        // SAFETY: a path we own, in our own runtime dir.
        if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
            return None;
        }
    }
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: open returns an fd we then own (or -1).
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    // SAFETY: just opened, owned by nobody else.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut buf = [0u8; 1024];
    // SAFETY: reading into our buffer, non-blocking.
    while unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
    Some(fd)
}

fn run(job: &mut Job) {
    let args = command(job);
    run_args(job, &args)
}

/// Run `args` as the job, on a terminal of its own (split from `run` so a test can run a script).
fn run_args(job: &mut Job, args: &[String]) {
    job.state = "running".into();
    job.started = now_ms();
    job.detail = "Starting".into();
    set_current(Some(job));
    let mut log = std::fs::File::create(log_path(job.id)).ok();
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
    let input = open_input();

    let mut raw: Vec<u8> = vec![];
    let mut partial = String::new();
    let mut last_cr: Option<String> = None;
    let mut recent: Vec<String> = vec![];
    let mut last_data = Instant::now();
    let mut last_write = Instant::now();
    // the prompt we last told you about (a notification once per question)
    let mut told = String::new();
    let mut buf = [0u8; 8192];
    // quiet and not working (no CPU in its whole session) since then: waiting on you
    let mut still: Option<(u64, Instant)> = None;
    let mut last_look = Instant::now();
    let sid = child.id() as i32;
    // every change goes out to the popup at once, at most one write per frame
    let mut dirty = false;
    loop {
        let due = FRAME.saturating_sub(last_write.elapsed()).as_millis().max(1) as i32;
        let timeout = if dirty {
            due
        } else if job.question.is_none() && !partial.is_empty() {
            50 // a half-printed line may be a question: look again soon
        } else {
            250
        };
        let mut pfd = [libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: input.as_ref().map_or(-1, |f| f.as_raw_fd()), events: libc::POLLIN, revents: 0 }];
        // SAFETY: two pollfds we own (a negative fd is skipped).
        let ready = unsafe { libc::poll(pfd.as_mut_ptr(), 2, timeout) };
        // what you typed in the popup: on to pacman as it is (its terminal echoes it back)
        if pfd[1].revents & libc::POLLIN != 0 {
            if let Some(f) = &input {
                let mut keys = [0u8; 1024];
                // SAFETY: reading into our buffer, non-blocking.
                let n = unsafe { libc::read(f.as_raw_fd(), keys.as_mut_ptr().cast(), keys.len()) };
                if n > 0 {
                    write_pty(&master, &keys[..n as usize]);
                }
            }
        }
        if pfd[0].revents != 0 {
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
                        // the answered question's line is finished: the same words again later
                        // (yay's AUR install asks "Proceed with installation?" twice) are a new one
                        told.clear();
                        apply(job, &line);
                        recent.push(line);
                        // (a big update's package list is long: keep all of it for the question)
                        if recent.len() > 120 {
                            recent.remove(0);
                        }
                        partial.clear();
                    }
                    // the terminal rubbing out what you typed ("\x08 \x08")
                    '\x08' => {
                        partial.pop();
                    }
                    c => {
                        last_cr = None;
                        partial.push(c);
                    }
                }
            }
            last_data = Instant::now();
            still = None;
            dirty = true;
            // what you type echoes onto the question's own line: still the same question
            if job.question.as_ref().is_some_and(|q| text.contains('\n') || !parse::strip(&partial).trim_start().starts_with(q.as_str())) {
                job.question = None;
            }
        }
        let prompt = parse::strip(&partial);
        // the popup's live line: the prompt, or the progress bar as last redrawn
        job.line = if prompt.is_empty() { last_cr.clone().unwrap_or_default() } else { prompt.clone() };
        // anything it waits on: no output for a few seconds and no CPU used anywhere in its
        // session, so it's not busy, it's waiting
        if last_data.elapsed() > Duration::from_secs(2) && last_look.elapsed() >= Duration::from_secs(1) {
            last_look = Instant::now();
            let t = session_ticks(sid);
            if still.map_or(true, |(t0, _)| t0 != t) {
                still = Some((t, Instant::now()));
            }
        }
        let idle = still.is_some_and(|(_, since)| since.elapsed() > Duration::from_secs(3));
        if job.question.is_none() {
            job.question = waiting_for(&prompt, &recent, last_data.elapsed(), idle);
            dirty |= job.question.is_some();
            if let Some(q) = job.question.clone().filter(|q| *q != told) {
                told = q.clone();
                if !watched() {
                    tell_waiting(job, &q);
                }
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
                    write_pty(&master, b"\x03");
                } else {
                    job.note = "Can't stop now: pacman is changing the system. It finishes in a moment.".into();
                }
                set_current(Some(job));
            }
        }
        if dirty && last_write.elapsed() >= FRAME {
            set_current(Some(job));
            dirty = false;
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
        job.note = stopped(&log_text).into();
        return;
    }
    match status.map(|s| s.code()) {
        Ok(Some(0)) => {
            job.state = "done".into();
            job.percent = Some(100.0);
            job.detail = "Done".into();
            job.note = if job.kind == "upgrade" && dusk_core::updates::kernel_pending() { "A new kernel was installed: restart when you can.".into() } else { String::new() };
        }
        Ok(Some(126)) => fail(job, "The password prompt was cancelled"),
        // you answered no to "go ahead?": a stop, not a failure
        _ if said_no(&log_text) => {
            job.state = "cancelled".into();
            job.note = stopped(&log_text).into();
        }
        Ok(Some(127)) if log_text.contains("authentication agent") => fail(job, "No password prompt is running (dusk-auth)"),
        _ => {
            let e = match parse::trouble(&log_text) {
                "keyring" => "A signature couldn't be checked: the keyring is out of date".to_string(),
                "lock" => "pacman's lock was in the way".to_string(),
                _ => parse::error_of(&log_text).unwrap_or_else(|| "It stopped with an error (see the log)".into()),
            };
            job.trouble = parse::trouble(&log_text).into();
            fail(job, &e)
        }
    }
}

/// What stopping left behind: an AUR package's dependencies may be in already.
fn stopped(log: &str) -> &'static str {
    if log.contains(":: Processing package changes") {
        "Stopped. What was already installed stays (see the log)."
    } else {
        "Stopped. Nothing was changed."
    }
}

fn apply(job: &mut Job, line: &str) {
    let u = parse::line(line);
    if let Some(s) = u.stage {
        if job.stage != s {
            job.percent = None;
            job.speed.clear();
            job.items.clear();
            job.total_seen = false;
        }
        job.stage = s.into();
    }
    if u.percent.is_some() {
        job.total_seen |= job.stage == "download";
        job.percent = u.percent;
        // a build counter: the package being built now
        if job.stage == "build" {
            if let Some(last) = job.items.last_mut() {
                last.1 = u.percent;
            }
        }
    }
    if let Some((name, pc)) = u.item {
        if job.stage == "download" {
            // several at once: update this one, drop it when done
            job.items.retain(|(n, _)| *n != name);
            if pc.is_none_or(|p| p < 100.0) {
                job.items.push((name, pc));
            }
            // one file only (no "Total" line): its percent is the job's
            if !job.total_seen {
                job.percent = pc;
            }
        } else {
            // installs and builds go one at a time
            job.items = vec![(name, pc)];
        }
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

/// Is it waiting for you? Stopped mid-line at something that asks (not a stalled progress
/// bar) for a moment, or quiet and idle after a whole line that asks. What it asks, if so.
fn waiting_for(prompt: &str, recent: &[String], quiet: Duration, idle: bool) -> Option<String> {
    let p = prompt.trim();
    let progress = parse::line(prompt).percent.is_some() || p.contains("/s");
    let asks = |l: &str| l.trim_end().ends_with(['?', ':', '>', ']']);
    if !p.is_empty() && !progress && ((asks(p) && quiet > Duration::from_millis(100)) || idle) {
        return Some(p.to_string());
    }
    if p.is_empty() && idle {
        return recent.iter().rev().find(|l| !l.trim().is_empty()).filter(|l| asks(l)).map(|l| l.trim().to_string());
    }
    None
}

/// The last thing in the log is a "no" to a [Y/n] question.
fn said_no(log: &str) -> bool {
    log.lines().rev().find(|l| !l.trim().is_empty()).is_some_and(|l| {
        let l = l.trim_end();
        (l.contains("[Y/n]") || l.contains("[y/N]")) && l.ends_with(['n', 'N'])
    })
}

/// It waits for you and the popup is closed: a notification that opens it on the terminal.
fn tell_waiting(job: &Job, q: &str) {
    let title = format!("{} is waiting for you", job.title());
    let _ = Command::new("sh")
        .args(["-c", "a=$(notify-send -a Packages -i dialog-question -A open='Answer' --wait -- \"$1\" \"$2\"); [ \"$a\" = open ] && exec dusk-pick packages --mode activity", "sh", &title, q])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// CPU time (clock ticks) used so far by every process in a session: the job and all it started,
/// root's too (/proc/N/stat is readable by anyone).
fn session_ticks(sid: i32) -> u64 {
    let Ok(dir) = std::fs::read_dir("/proc") else { return 0 };
    dir.flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok())
        .filter_map(|st| ticks_in(&st, sid))
        .sum()
}

/// utime + stime from one /proc/N/stat, if it's in session `sid`.
fn ticks_in(stat: &str, sid: i32) -> Option<u64> {
    // "pid (name with spaces) S ppid pgrp session … utime stime …"
    let f: Vec<&str> = stat.get(stat.rfind(')')? + 2..)?.split(' ').collect();
    (f.get(3)?.parse::<i32>().ok()? == sid).then(|| Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?))?
}

/// A notification at the end, with "Show log".
fn tell(job: &Job) {
    let upgrade = job.kind == "upgrade";
    let (icon, title, body) = match job.state.as_str() {
        "done" => ("emblem-default", job.title(), if job.note.is_empty() { "Done.".to_string() } else { job.note.clone() }),
        "cancelled" => ("dialog-information", if upgrade { "Stopped: updating the system".to_string() } else { format!("Stopped: {}", job.pkgs.join(", ")) }, job.note.trim_start_matches("Stopped. ").to_string()),
        _ => ("dialog-error", if upgrade { "Couldn't update the system".to_string() } else { format!("Couldn't {} {}", job.kind, job.pkgs.join(", ")) }, job.error.clone().unwrap_or_default()),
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
        // it asks, it doesn't decide
        assert!(a.contains(&"--askremovemake".to_string()) && !a.iter().any(|x| x == "--noconfirm" || x == "--removemake"));
        assert!(stopped(":: Processing package changes...").contains("stays"));
        assert!(stopped("resolving dependencies...").contains("Nothing"));
        assert_eq!(command(&Job::new("remove", vec!["btop".into()], false))[2], "-Rns");
        // the upgrade: yay when there is one, no package names, still nothing decided for you
        let u = command(&Job::new("upgrade", vec![], true));
        assert!(u[0] == "yay" && u.contains(&"pkexec".to_string()) && !u.iter().any(|x| x == "--" || x == "--noconfirm"));
        assert_eq!(command(&Job::new("upgrade", vec![], false)), ["pkexec", "pacman", "-Syu", "--needed", "--color", "never"]);
        assert!(queue_job("install", vec!["--root=/".into()], false).is_err());
    }

    #[test]
    fn items_follow_each_package() {
        let mut j = Job::new("install", vec!["a".into()], true);
        apply(&mut j, " foo-1.0-1-x86_64   1.0 MiB  1.0 MiB/s 00:01 [###---]  40%");
        assert_eq!((j.items.clone(), j.percent), (vec![("foo".into(), Some(40.0))], Some(40.0)));
        apply(&mut j, " Total (1/2)   2.0 MiB  1.0 MiB/s 00:01 [###---]  20%");
        apply(&mut j, " bar-2.0-1-any   1.0 MiB  1.0 MiB/s 00:01 [######]  3%");
        // after a Total line the job keeps the overall figure, not a file's
        assert_eq!((j.items.len(), j.percent), (2, Some(20.0)));
        apply(&mut j, " foo-1.0-1-x86_64   1.0 MiB  1.0 MiB/s 00:01 [######]  100%");
        assert_eq!(j.items, vec![("bar".into(), Some(3.0))]);
        apply(&mut j, "==> Making package: openclaude 0.37.0-1");
        apply(&mut j, "[ 30/300] Building CXX object x.o");
        assert_eq!(j.items, vec![("openclaude".into(), Some(10.0))]);
    }

    #[test]
    fn waiting() {
        let q = |p: &str, ms: u64, idle: bool| waiting_for(p, &[], Duration::from_millis(ms), idle);
        assert_eq!(q("Enter a number (default=1): ", 500, false).as_deref(), Some("Enter a number (default=1):"));
        assert_eq!(q(":: Proceed with installation? [Y/n] ", 50, false), None);
        assert!(q(":: Proceed with installation? [Y/n] ", 150, false).is_some());
        // a slow download isn't a question, however long it sits
        assert_eq!(q(" foo-1.0-1   1.0 MiB  1.0 MiB/s 00:01 [###---]  40%", 9000, true), None);
        let before = vec!["==> Packages to cleanBuild?".to_string()];
        assert_eq!(waiting_for("", &before, Duration::from_secs(9), true).as_deref(), Some("==> Packages to cleanBuild?"));
        assert!(said_no(":: Proceed with installation? [Y/n] n\n"));
        assert!(!said_no(":: Proceed with installation? [Y/n] y\nerror: failed\n"));
    }

    #[test]
    fn session_cpu() {
        let st = "26207 (pacman (x)) S 20619 20619 20619 34816 20619 4194560 900 0 0 0 3 1 0 0 20 0 1 0 1 2 3";
        assert_eq!(ticks_in(st, 20619), Some(4));
        assert_eq!(ticks_in(st, 1), None);
        // this test's own session uses some CPU
        let me = unsafe { libc::getsid(0) };
        assert!(session_ticks(me) > 0);
    }

    /// The popup's terminal in real time: a fake pacman asks [Y/n]; how long until the popup
    /// can know it asks, sees the key you typed, and sees the answer taken. Run with
    /// `cargo test -p dusk-pkg terminal_latency -- --nocapture` for the numbers.
    #[test]
    fn terminal_latency() {
        let tmp = std::env::temp_dir().join(format!("dusk-pkg-latency-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // (only this test reads these: the others never touch the job files)
        std::env::set_var("XDG_RUNTIME_DIR", &tmp);
        std::env::set_var("XDG_CACHE_HOME", &tmp);
        // no "waiting for you" notification on the real desktop
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        std::fs::create_dir_all(run_dir()).unwrap();
        std::fs::create_dir_all(cache_dir()).unwrap();
        let script = "printf ':: Proceed with installation? [Y/n] '; read a; echo \"got $a\"; sleep 0.5";
        let mut job = Job::new("install", vec!["x".into()], false);
        let id = job.id;
        let worker = std::thread::spawn(move || run_args(&mut job, &["sh".into(), "-c".into(), script.into()]));
        let shown = || -> Job { std::fs::read_to_string(run_dir().join("current.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default() };
        let until = |what: &str, ok: &dyn Fn(&Job) -> bool| -> Duration {
            let t = Instant::now();
            while !ok(&shown()) {
                assert!(t.elapsed() < Duration::from_secs(5), "never saw: {what}");
                std::thread::sleep(Duration::from_millis(1));
            }
            t.elapsed()
        };
        until("the prompt", &|j| j.line.contains("[Y/n]"));
        let asks = until("the question", &|j| j.question.is_some());
        type_keys("y").unwrap();
        let echo = until("the y", &|j| j.line.ends_with('y'));
        assert!(shown().question.is_some(), "typing keeps the question up");
        type_keys("\n").unwrap();
        let taken = until("the answer taken", &|j| j.line.is_empty() && log_tail(id, 5).iter().any(|l| l == "got y"));
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
        eprintln!("prompt -> question {asks:?}, key -> echo {echo:?}, enter -> taken {taken:?}");
        assert!(asks < Duration::from_millis(250), "question took {asks:?}");
        assert!(echo < Duration::from_millis(50), "echo took {echo:?}");
        assert!(taken < Duration::from_millis(50), "enter took {taken:?}");
    }
}
