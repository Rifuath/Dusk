//! Every popup belongs to a part of the bar, in this order: where it opens, what stays lit, and
//! which popups are one step away. What isn't here stands alone (the window switcher, Screenshot,
//! the colour picker, Power, Packages and its updates, the apps in the background).

use std::cell::Cell;
use std::path::PathBuf;
use std::process::{exit, Command};

pub struct Popup {
    /// What `dusk-pick` calls it; the first is the one to use.
    pub kinds: &'static [&'static str],
    pub icon: &'static str,
    pub name: &'static str,
    /// What to press for it in "Everything in Dusk" (Super+/): its own key's letter where that's
    /// free. Never h j k l (they move) or q (it closes). None: its own key is shown there.
    pub letter: &'static str,
    /// What it's for, in a few words.
    pub what: &'static str,
}

impl Popup {
    /// The key that opens it in this i3 config ("Super+Shift+D").
    pub fn key(&self, conf: &str) -> Option<String> {
        let own = self.kinds.iter().find_map(|k| crate::i3::key_of(conf, &format!("dusk-pick {k}")));
        // (that key goes to the newest notification first, if one is on screen)
        own.or_else(|| self.kinds.contains(&"notes").then(|| crate::i3::key_of(conf, "dusk-notify focus")).flatten())
    }
}

pub struct Group {
    pub name: &'static str,
    pub popups: &'static [Popup],
}

const fn p(kinds: &'static [&'static str], icon: &'static str, name: &'static str, letter: &'static str, what: &'static str) -> Popup {
    Popup { kinds, icon, name, letter, what }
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
            p(&["apps", "launcher", "run"], "\u{f003b}", "Apps", "d", "every app, and a calculator"),
            p(&["clip", "clipboard"], "\u{f0147}", "Clipboard", "v", "what you copied lately"),
            p(&["emoji"], "\u{f01f2}", "Emoji", "e", "find one by its name"),
            p(&["keys", "shortcuts", "help"], "\u{f030c}", "Shortcuts", "Tab", "every key there is"),
        ],
    },
    Group {
        name: "Today",
        popups: &[
            p(&["now", "timer"], "\u{f051b}", "Now", "z", "timers, reminders, what’s running"),
            p(&["ctx", "context", "contexts"], "\u{f0474}", "Contexts", "x", "college, work, hobbies: start a session"),
            p(&["shelf"], "\u{f0120}", "Shelf", "f", "files you’re carrying somewhere"),
            p(&["day"], "\u{f0954}", "Your day", "y", "the time in each app"),
        ],
    },
    Group {
        name: "Computer",
        popups: &[
            p(&["monitor", "system", "top", "sys"], "\u{f0128}", "System", "m", "CPU, memory, graphics, network"),
            p(&["storage", "disk", "clean", "cleaner"], "\u{f02ca}", "Storage", "s", "what takes the space, what can go"),
        ],
    },
    Group {
        name: "Controls",
        popups: &[
            p(&["quick", "qs", "control", "wifi", "bluetooth", "bt"], "\u{f062e}", "Quick settings", "o", "Wi-Fi, Bluetooth, sound, brightness"),
            p(&["audio", "sound"], "\u{f057e}", "Sound", "a", "volume, speakers, microphone"),
            p(&["send", "localsend"], "\u{f048a}", "Send", "n", "files to a phone or laptop nearby"),
            p(&["vault", "passwords", "pass"], "\u{f0306}", "Passwords", "p", "copy a password, or have it typed"),
        ],
    },
    Group {
        name: "Time",
        popups: &[
            p(&["clock"], "\u{f00ed}", "Calendar", "c", "the month, the weather, Hijri, nakaiy"),
            p(&["notes", "notifications", "history"], "\u{f009a}", "Notifications", "g", "what came, and what you missed"),
        ],
    },
];

/// The popups that stand alone.
pub static ALONE: [Popup; 6] = [
    p(&["windows", "switch"], "\u{f05b2}", "Windows", "w", "everything that’s open"),
    p(&["packages", "pkg", "install"], "\u{f03d7}", "Packages", "i", "install, remove, update"),
    p(&["tray", "background"], "\u{f0328}", "Background apps", "t", "what runs without a window"),
    p(&["screenshot", "shot"], "\u{f0e51}", "Screenshot", "", "the screen, an area, or with a timer"),
    p(&["color", "colour", "picker", "eyedropper"], "\u{f020a}", "Colour picker", "", "copies the colour you click"),
    p(&["power"], "\u{f0425}", "Power", "", "lock, sleep, restart, turn off"),
];

/// Every popup, the grouped ones first.
pub fn all() -> impl Iterator<Item = &'static Popup> {
    GROUPS.iter().flat_map(|g| g.popups).chain(&ALONE)
}

/// The group a popup is in, and its place there.
pub fn find(kind: &str) -> Option<(usize, usize)> {
    GROUPS.iter().enumerate().find_map(|(g, group)| Some((g, group.popups.iter().position(|p| p.kinds.contains(&kind))?)))
}

/// The height of the line on top of a grouped popup that names the others (`Kit::on_line`).
pub const LINE: f64 = 36.0;

/// The same for a popup of group `g`: those of Controls share their spot, but each stands by itself.
pub fn line(g: usize) -> f64 {
    if g == CONTROLS { 0.0 } else { LINE }
}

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

/// Open popup `kind` from the one that's showing. True: that one should close now, the new one
/// stands alone and comes after it.
pub fn go(kind: &str) -> bool {
    if find(kind).is_some() {
        step(kind);
        return false;
    }
    // (the switcher is opened to stay: there's no Alt to let go of)
    let stay = if kind == "windows" { " --mode stay" } else { "" };
    // (the colour picker takes a picture of the screen: not with this popup still on it)
    crate::sys::spawn(&format!("sh -c 'sleep 0.1; exec dusk-pick {kind}{stay}'"));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_popup_is_in_one_group() {
        let all: Vec<&str> = super::all().flat_map(|p| p.kinds).copied().collect();
        for (i, k) in all.iter().enumerate() {
            assert!(!all[..i].contains(k), "{k} twice");
        }
        assert_eq!(find("bluetooth"), Some((CONTROLS, 0)));
        assert_eq!(find("clip"), Some((START, 1)));
        // these stay as they were
        for alone in ["windows", "updates", "packages", "tray", "power", "screenshot", "color", "confirm"] {
            assert_eq!(find(alone), None);
        }
    }

    #[test]
    fn each_popup_has_its_own_letter() {
        let letters: Vec<&str> = all().map(|p| p.letter).filter(|l| !l.is_empty()).collect();
        for (i, l) in letters.iter().enumerate() {
            assert!(!letters[..i].contains(l), "{l} twice");
            assert!(!["h", "j", "k", "l", "q", "/", "?"].contains(l), "{l} does something else there");
        }
        assert_eq!(letters.len(), all().count() - 3);
        let conf = "bindsym Mod4+Shift+d exec --no-startup-id dusk-pick storage\nbindsym Mod4+g exec --no-startup-id dusk-notify focus\nbindsym Mod4+Shift+n exec dusk-pick wifi";
        let key = |k: &str| all().find(|p| p.kinds[0] == k).unwrap().key(conf);
        assert_eq!(key("storage").as_deref(), Some("Super+Shift+D"));
        assert_eq!(key("notes").as_deref(), Some("Super+G"));
        assert_eq!(key("send"), None);
    }
}
