//! Every popup belongs to a part of the bar, in this order: where it opens, what stays lit, and
//! which popups are one step away. What isn't here stands alone (Screenshot, the colour picker,
//! Power, Packages and its updates, the apps in the background).

use std::cell::Cell;
use std::path::PathBuf;
use std::process::{exit, Command};

pub struct Popup {
    /// What `dusk-pick` calls it; the first is the one to use.
    pub kinds: &'static [&'static str],
    pub icon: &'static str,
    pub name: &'static str,
}

pub struct Group {
    pub name: &'static str,
    pub popups: &'static [Popup],
}

const fn p(kinds: &'static [&'static str], icon: &'static str, name: &'static str) -> Popup {
    Popup { kinds, icon, name }
}

pub const START: usize = 0;
pub const TODAY: usize = 1;
pub const COMPUTER: usize = 2;
pub const CONTROLS: usize = 3;
pub const TIME: usize = 4;

pub static GROUPS: [Group; 5] = [
    Group {
        name: "Start",
        popups: &[
            p(&["apps", "launcher", "run"], "\u{f003b}", "Apps"),
            p(&["windows", "switch"], "\u{f05b2}", "Windows"),
            p(&["clip", "clipboard"], "\u{f0147}", "Clipboard"),
            p(&["emoji"], "\u{f01f2}", "Emoji"),
            p(&["keys", "shortcuts", "help"], "\u{f030c}", "Shortcuts"),
        ],
    },
    Group {
        name: "Today",
        popups: &[
            p(&["now", "timer"], "\u{f051b}", "Now"),
            p(&["ctx", "context", "contexts"], "\u{f0474}", "Contexts"),
            p(&["shelf"], "\u{f0120}", "Shelf"),
            p(&["day"], "\u{f0954}", "Your day"),
        ],
    },
    Group {
        name: "Computer",
        popups: &[
            p(&["monitor", "system", "top", "sys"], "\u{f0128}", "System"),
            p(&["storage", "disk", "clean", "cleaner"], "\u{f02ca}", "Storage"),
        ],
    },
    Group {
        name: "Controls",
        popups: &[
            p(&["quick", "qs", "control", "wifi", "bluetooth", "bt"], "\u{f062e}", "Quick settings"),
            p(&["audio", "sound"], "\u{f057e}", "Sound"),
            p(&["send", "localsend"], "\u{f048a}", "Send"),
            p(&["vault", "passwords", "pass"], "\u{f0306}", "Passwords"),
        ],
    },
    Group {
        name: "Time",
        popups: &[
            p(&["clock"], "\u{f00ed}", "Calendar"),
            p(&["notes", "notifications", "history"], "\u{f009a}", "Notifications"),
        ],
    },
];

/// The group a popup is in, and its place there.
pub fn find(kind: &str) -> Option<(usize, usize)> {
    GROUPS.iter().enumerate().find_map(|(g, group)| Some((g, group.popups.iter().position(|p| p.kinds.contains(&kind))?)))
}

/// The height of the line on top of a grouped popup that names the others (`Kit::on_line`).
pub const LINE: f64 = 36.0;

thread_local! {
    static OPEN: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    static STEP: Cell<bool> = const { Cell::new(false) };
}

/// The grouped popup this program is showing. The bar never sets it, nor do the popups that
/// stand alone.
pub fn open() -> Option<(usize, usize)> {
    OPEN.get()
}

/// Say which one it is. Returns what it was.
pub fn set_open(p: Option<(usize, usize)>) -> Option<(usize, usize)> {
    OPEN.replace(p)
}

/// Holds the pid and kind of the popup that's showing.
pub fn pidfile() -> PathBuf {
    PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())).join("dusk-pick.pid")
}

/// The popup that's showing: its pid and kind.
pub fn showing() -> Option<(u32, String)> {
    let s = std::fs::read_to_string(pidfile()).ok()?;
    let mut parts = s.split_whitespace();
    let pid = parts.next()?.parse().ok()?;
    let alive = std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-pick");
    alive.then(|| (pid, parts.next().unwrap_or("").to_string()))
}

pub fn write_pidfile(kind: &str) {
    let _ = std::fs::write(pidfile(), format!("{} {kind}", std::process::id()));
}

/// This popup was opened from another one (`dusk-pick KIND --step`), which stays, with the
/// keyboard, until this one has drawn itself (`arrived`).
pub fn stepping() -> bool {
    STEP.get()
}

pub fn set_stepping(on: bool) {
    STEP.set(on);
}

/// Take the place of the popup this one was opened from. If yet another was opened in between,
/// that one stays and this one goes.
pub fn arrived(kind: &str) {
    if !STEP.replace(false) {
        return;
    }
    match showing() {
        Some((pid, _)) if pid == std::os::unix::process::parent_id() => {
            write_pidfile(kind);
            let _ = Command::new("kill").arg(pid.to_string()).status();
        }
        Some(_) => exit(0),
        None => write_pidfile(kind),
    }
}

/// Open popup `kind` in this one's place. Comes back only when it had nothing to show.
pub fn step(kind: &str) {
    let Ok(mut child) = Command::new("dusk-pick").args([kind, "--step"]).spawn() else { return };
    // it ends this one; 5 s is for a slow disk
    for _ in 0..500 {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_popup_is_in_one_group() {
        let all: Vec<&str> = GROUPS.iter().flat_map(|g| g.popups).flat_map(|p| p.kinds).copied().collect();
        for (i, k) in all.iter().enumerate() {
            assert!(!all[..i].contains(k), "{k} twice");
        }
        assert_eq!(find("bluetooth"), Some((CONTROLS, 0)));
        assert_eq!(find("clip"), Some((START, 2)));
        // these stay as they were
        for alone in ["updates", "packages", "tray", "power", "screenshot", "color", "confirm"] {
            assert_eq!(find(alone), None);
        }
    }
}
