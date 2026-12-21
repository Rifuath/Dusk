//! Package updates: what's waiting (official repos through `checkupdates`, which uses its own
//! copy of the database, so it never causes a partial upgrade; the AUR through `yay -Qua`),
//! and the Arch news posted since your last full upgrade (where Arch says when an update needs
//! you to do something by hand). Nothing here installs anything.
//!
//! The bar checks now and then and keeps the result in `~/.cache/dusk/updates`; the popup
//! reads it.

use crate::sys;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct Pkg {
    pub name: String,
    pub old: String,
    pub new: String,
    pub aur: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct News {
    pub title: String,
    pub link: String,
    /// "2026-12-02"
    pub date: String,
    /// Unix seconds.
    pub when: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub pkgs: Vec<Pkg>,
    pub news: Vec<News>,
    /// Unix seconds of the check.
    pub checked: u64,
    /// Why the check (or part of it) didn't work ("offline", "pacman-contrib isn't installed").
    pub error: Option<String>,
}

impl Report {
    pub fn official(&self) -> impl Iterator<Item = &Pkg> {
        self.pkgs.iter().filter(|p| !p.aur)
    }
    pub fn aur(&self) -> impl Iterator<Item = &Pkg> {
        self.pkgs.iter().filter(|p| p.aur)
    }
}

pub fn has(cmd: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "name 1.0-1 -> 1.1-1" lines (both checkupdates and yay -Qua print these).
pub fn parse(text: &str, aur: bool) -> Vec<Pkg> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.as_slice() {
                [name, old, "->", new, ..] => Some(Pkg { name: name.to_string(), old: old.to_string(), new: new.to_string(), aur }),
                _ => None,
            }
        })
        .collect()
}

/// When the last full upgrade (`pacman -Syu`) started, from /var/log/pacman.log.
pub fn last_upgrade() -> Option<u64> {
    let log = std::fs::read_to_string("/var/log/pacman.log").ok()?;
    let line = log.lines().rev().find(|l| l.contains("starting full system upgrade"))?;
    let stamp = line.strip_prefix('[')?.split(']').next()?;
    chrono::DateTime::parse_from_str(stamp, "%Y-%m-%dT%H:%M:%S%z").ok().map(|d| d.timestamp() as u64)
}

fn tag<'a>(item: &'a str, name: &str) -> Option<&'a str> {
    let a = item.find(&format!("<{name}>"))? + name.len() + 2;
    let b = item[a..].find(&format!("</{name}>"))? + a;
    Some(item[a..b].trim())
}

fn unescape(s: &str) -> String {
    s.trim_start_matches("<![CDATA[").trim_end_matches("]]>").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// Arch news items from the RSS feed's text.
pub fn parse_news(rss: &str) -> Vec<News> {
    rss.split("<item>")
        .skip(1)
        .filter_map(|it| {
            let title = unescape(tag(it, "title")?);
            let link = unescape(tag(it, "link").unwrap_or(""));
            let when = chrono::DateTime::parse_from_rfc2822(tag(it, "pubDate")?).ok()?;
            Some(News { title, link, date: when.format("%Y-%m-%d").to_string(), when: when.timestamp() as u64 })
        })
        .collect()
}

/// News since the last full upgrade (or the last two weeks, if there's never been one).
fn news(since: u64) -> Result<Vec<News>, String> {
    let out = Command::new("curl").args(["-sfL", "--max-time", "15", "https://archlinux.org/feeds/news/"]).stderr(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("offline".into());
    }
    Ok(parse_news(&String::from_utf8_lossy(&out.stdout)).into_iter().filter(|n| n.when > since).collect())
}

/// Check everything (takes a few seconds; network).
pub fn check() -> Report {
    let mut r = Report { checked: now(), ..Default::default() };
    if has("checkupdates") {
        // 0: updates, 2: none, anything else: it couldn't check (offline, locked database)
        match Command::new("checkupdates").args(["--nocolor"]).stderr(Stdio::null()).output() {
            Ok(o) if o.status.code() == Some(0) => r.pkgs.extend(parse(&String::from_utf8_lossy(&o.stdout), false)),
            Ok(o) if o.status.code() == Some(2) => {}
            _ => r.error = Some("Couldn't check (offline?)".into()),
        }
    } else {
        r.error = Some("pacman-contrib isn't installed (it has checkupdates)".into());
    }
    if has("yay") {
        if let Ok(o) = Command::new("yay").args(["-Qua", "--color", "never"]).stderr(Stdio::null()).output() {
            r.pkgs.extend(parse(&String::from_utf8_lossy(&o.stdout), true));
        }
    }
    let since = last_upgrade().unwrap_or_else(|| now().saturating_sub(14 * 86400));
    match news(since) {
        Ok(n) => r.news = n,
        Err(e) if r.error.is_none() => r.error = Some(format!("Couldn't get the Arch news ({e})")),
        Err(_) => {}
    }
    r.pkgs.sort_by(|a, b| a.aur.cmp(&b.aur).then_with(|| a.name.cmp(&b.name)));
    r
}

fn cache() -> PathBuf {
    sys::cache_dir().join("updates")
}

fn esc(s: &str) -> String {
    s.replace(['\t', '\n'], " ")
}

/// Keep a report (one line per thing, tab-separated).
pub fn save(r: &Report) {
    let mut s = format!("checked\t{}\n", r.checked);
    if let Some(e) = &r.error {
        s += &format!("error\t{}\n", esc(e));
    }
    for p in &r.pkgs {
        s += &format!("{}\t{}\t{}\t{}\n", if p.aur { "aur" } else { "pkg" }, esc(&p.name), esc(&p.old), esc(&p.new));
    }
    for n in &r.news {
        s += &format!("news\t{}\t{}\t{}\t{}\n", n.when, esc(&n.date), esc(&n.link), esc(&n.title));
    }
    let _ = std::fs::create_dir_all(sys::cache_dir());
    let tmp = cache().with_extension("tmp");
    if std::fs::write(&tmp, s).is_ok() {
        let _ = std::fs::rename(tmp, cache());
    }
}

/// The last report (None before the first check).
pub fn load() -> Option<Report> {
    let text = std::fs::read_to_string(cache()).ok()?;
    let mut r = Report::default();
    for l in text.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        match f.as_slice() {
            ["checked", t] => r.checked = t.parse().unwrap_or(0),
            ["error", e] => r.error = Some(e.to_string()),
            [kind @ ("pkg" | "aur"), name, old, new] => r.pkgs.push(Pkg { name: name.to_string(), old: old.to_string(), new: new.to_string(), aur: *kind == "aur" }),
            ["news", when, date, link, title] => r.news.push(News { title: title.to_string(), link: link.to_string(), date: date.to_string(), when: when.parse().unwrap_or(0) }),
            _ => {}
        }
    }
    Some(r)
}

/// Installed packages and their versions (`pacman -Q`; local, instant).
pub fn installed() -> std::collections::HashMap<String, String> {
    let out = Command::new("pacman").arg("-Q").stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    out.lines().filter_map(|l| l.split_once(' ')).map(|(n, v)| (n.to_string(), v.to_string())).collect()
}

/// After an upgrade: drop what's no longer waiting (now at another version, or gone), and the
/// news that came before it. No network, so the bar clears as soon as pacman is done.
pub fn prune(r: &mut Report, installed: &std::collections::HashMap<String, String>) {
    r.pkgs.retain(|p| installed.get(&p.name).is_some_and(|v| *v == p.old));
    if let Some(t) = last_upgrade() {
        r.news.retain(|n| n.when > t);
    }
}

/// pacman is running (its database is locked).
pub fn pacman_busy() -> bool {
    std::path::Path::new("/var/lib/pacman/db.lck").exists()
}

/// The installed-packages database changed (something was installed, removed or upgraded).
pub fn db_stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata("/var/lib/pacman/local").and_then(|m| m.modified()).ok()
}

/// The script the Update button runs in a terminal: the upgrade (you see and answer every
/// prompt), a word about restarting after a new kernel, then Enter closes it.
pub fn upgrade_script() -> String {
    let cmd = if has("yay") { "yay -Syu" } else { "sudo pacman -Syu" };
    format!(
        "#!/bin/sh\necho 'Updating: {cmd}'\necho\n{cmd}\nstatus=$?\necho\nif [ $status -eq 0 ]; then\n  [ -d \"/usr/lib/modules/$(uname -r)\" ] || echo 'A new kernel was installed: restart when you can.'\n  echo 'Done.'\nelse\n  echo 'The update stopped (see above). Nothing was half-done: pacman finishes or rolls back.'\nfi\necho\nprintf 'Press Enter to close '\nread x\n"
    )
}

/// A kernel upgrade replaced the running kernel's modules (pacman keeps only the new ones), so
/// new drivers (a USB stick, say) won't load until a restart.
pub fn kernel_pending() -> bool {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    !release.trim().is_empty() && kernel_pending_in(std::path::Path::new("/usr/lib/modules"), release.trim())
}

fn kernel_pending_in(modules: &std::path::Path, release: &str) -> bool {
    modules.is_dir() && !modules.join(release).is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_pending_when_the_running_kernels_modules_are_gone() {
        let m = std::env::temp_dir().join(format!("dusk-modules-{}", std::process::id()));
        std::fs::create_dir_all(m.join("6.18.1-arch1-1")).unwrap();
        assert!(!kernel_pending_in(&m, "6.18.1-arch1-1"));
        assert!(kernel_pending_in(&m, "6.17.9-arch1-1"));
        assert!(!kernel_pending_in(&m.join("none"), "6.17.9-arch1-1")); // no modules dir at all: not Arch-like, say nothing
        let _ = std::fs::remove_dir_all(&m);
    }

    #[test]
    fn parses_lines_and_news() {
        let p = parse("linux 6.1-1 -> 6.2-1\njunk\nyay-bin 13.0-1 -> 13.1-1\n", false);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].new, "6.2-1");
        let rss = "<rss><item><title>Manual intervention for foo &amp; bar</title><link>https://archlinux.org/news/foo/</link><pubDate>Wed, 02 Dec 2026 10:00:00 +0000</pubDate></item><item><title>Old</title><pubDate>Mon, 01 Jan 2024 10:00:00 +0000</pubDate></item></rss>";
        let n = parse_news(rss);
        assert_eq!(n[0].title, "Manual intervention for foo & bar");
        assert_eq!(n[0].date, "2026-12-02");
        assert!(n[0].when > n[1].when);
        assert!(upgrade_script().contains("Syu"));
    }

    #[test]
    fn prune_drops_what_was_upgraded() {
        let mut r = Report { pkgs: parse("linux 6.1-1 -> 6.2-1\nfirefox 140-1 -> 141-1\ngone 1-1 -> 2-1\n", false), ..Default::default() };
        let inst = [("linux", "6.2-1"), ("firefox", "140-1")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        prune(&mut r, &inst);
        assert_eq!(r.pkgs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["firefox"]);
    }
}
