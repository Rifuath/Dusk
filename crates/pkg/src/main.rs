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
//! question), the "go ahead?" too: nothing is answered for you. Anything
//! else it sits waiting on (quiet, and no CPU in its session for a few seconds) asks you too.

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
        job.items.clear();
        set_current(None);
        add_history(&job);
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
    // quiet and not working (no CPU in its whole session) since then: waiting on you
    let mut still: Option<(u64, Instant)> = None;
    let mut last_look = Instant::now();
    let sid = child.id() as i32;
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
                        // the answered question's line is finished: the same words again later
                        // (yay's AUR install asks "Proceed with installation?" twice, once for
                        // the dependencies and once for the package) are a new question
                        asked_for.clear();
                        apply(job, &line);
                        recent.push(line);
                        // (a big update's package list is long: keep all of it for the question)
                        if recent.len() > 120 {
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
            still = None;
        }
        // stopped mid-line for a while: probably a question
        let prompt = parse::strip(&partial);
        if !prompt.trim().is_empty() && last_data.elapsed() > Duration::from_millis(400) && prompt != asked_for {
            if let Some(a) = parse::ask(&prompt, &recent) {
                // (the terminal echoes the question and its answer into the log itself)
                asked_for = prompt.clone();
                let answer = answer(job, a, &prompt, &recent);
                write_pty(&master, &answer);
            }
        }
        // anything else it waits on (a question we don't know the words of): no output for a
        // few seconds and no CPU used anywhere in its session, so it's not busy, it's waiting
        if last_data.elapsed() > Duration::from_secs(2) && last_look.elapsed() >= Duration::from_secs(1) {
            last_look = Instant::now();
            let t = session_ticks(sid);
            if still.map_or(true, |(t0, _)| t0 != t) {
                still = Some((t, Instant::now()));
            }
        }
        if still.is_some_and(|(_, since)| since.elapsed() > Duration::from_secs(3)) {
            let (q, ctx) = if prompt.trim().is_empty() {
                // a whole line ending like a question, then nothing
                let mut ls = recent.iter().rev().filter(|l| !l.trim().is_empty());
                match ls.next() {
                    Some(l) if l.trim_end().ends_with(['?', ':', '>', ']']) => (l.trim().to_string(), ls.next().cloned()),
                    _ => (String::new(), None),
                }
            } else if parse::line(&prompt).percent.is_some() || prompt.contains("/s") {
                // a progress line that stalled (a slow mirror), not a question
                (String::new(), None)
            } else {
                (prompt.trim().to_string(), recent.iter().rev().find(|l| !l.trim().is_empty()).cloned())
            };
            if !q.is_empty() && q != asked_for {
                asked_for = q.clone();
                let question = match ctx {
                    Some(c) if !q.starts_with(":: ") => format!("{} {q}", c.trim()),
                    _ => q,
                };
                let answer = answer(job, Ask::Text { question }, &prompt, &recent);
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
        job.note = stopped(&log_text).into();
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

/// Ask you, in a popup: every question, pacman's "go ahead?" too. What gets typed back (with
/// Enter).
fn answer(job: &mut Job, a: Ask, prompt: &str, before: &[String]) -> String {
    let title = job.title();
    let (q, extra): (String, Vec<String>) = match &a {
        Ask::Proceed => {
            let (q, yes) = parse::proceed(prompt, before);
            (q, vec!["--ok".into(), yes.into(), "--no".into(), "Stop".into()])
        }
        // the button its own default is on has the keyboard
        Ask::YesNo { question, default_yes } => (question.clone(), vec!["--ok".into(), "Yes".into(), "--no".into(), "No".into(), "--default".into(), if *default_yes { "2" } else { "1" }.into()]),
        Ask::Choice { question, options, default } => (question.clone(), vec!["--choices".into(), options.join("\u{1f}"), "--default".into(), default.to_string()]),
        Ask::Text { question } => (question.clone(), vec!["--input".into()]),
    };
    job.question = Some(q.clone());
    set_current(Some(job));
    let out = Command::new("dusk-pick").args(["question", "--title", &title, "--text", &q]).args(&extra).stderr(Stdio::null()).output();
    job.question = None;
    // nothing printed: closed without an answer (an empty line is an answer: "the default")
    let closed = out.as_ref().map_or(true, |o| o.stdout.is_empty());
    let got = out.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()).unwrap_or_default();
    match a {
        Ask::Proceed if got == "y" => "y\n".into(),
        // no (or closed): that's a stop, not a failure
        Ask::Proceed => {
            job.state = "cancelled".into();
            "n\n".into()
        }
        // closed without an answer: the careful one
        Ask::YesNo { .. } if got.is_empty() => "n\n".into(),
        Ask::YesNo { .. } => if got == "y" { "y\n" } else { "n\n" }.into(),
        // no choice made: stop the job rather than guess
        Ask::Choice { .. } if got.is_empty() => {
            job.state = "cancelled".into();
            "\x03".into()
        }
        // something to type, closed instead: stop rather than guess
        Ask::Text { .. } if closed => {
            job.state = "cancelled".into();
            "\x03".into()
        }
        _ => format!("{got}\n"),
    }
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
    let (icon, title, body) = match job.state.as_str() {
        "done" => ("emblem-default", job.title(), "Done.".to_string()),
        "cancelled" => ("dialog-information", format!("Stopped: {}", job.pkgs.join(", ")), job.note.trim_start_matches("Stopped. ").to_string()),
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
        // it asks, it doesn't decide
        assert!(a.contains(&"--askremovemake".to_string()) && !a.iter().any(|x| x == "--noconfirm" || x == "--removemake"));
        assert!(stopped(":: Processing package changes...").contains("stays"));
        assert!(stopped("resolving dependencies...").contains("Nothing"));
        assert_eq!(command(&Job::new("remove", vec!["btop".into()], false))[2], "-Rns");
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
    fn session_cpu() {
        let st = "26207 (pacman (x)) S 20619 20619 20619 34816 20619 4194560 900 0 0 0 3 1 0 0 20 0 1 0 1 2 3";
        assert_eq!(ticks_in(st, 20619), Some(4));
        assert_eq!(ticks_in(st, 1), None);
        // this test's own session uses some CPU
        let me = unsafe { libc::getsid(0) };
        assert!(session_ticks(me) > 0);
    }
}
