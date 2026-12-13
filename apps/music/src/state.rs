//! What's remembered between openings, and the schedule (systemd user timers, so it works with
//! the popup closed).

use crate::mpv::{Loop, Res};
use chrono::{Datelike, Days, Local, NaiveDateTime, NaiveTime, Timelike, Weekday};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum On {
    #[default]
    Once,
    Daily,
    Weekdays,
    Weekend,
}

impl On {
    pub fn next(self) -> On {
        match self {
            On::Once => On::Daily,
            On::Daily => On::Weekdays,
            On::Weekdays => On::Weekend,
            On::Weekend => On::Once,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            On::Once => "once",
            On::Daily => "every day",
            On::Weekdays => "Monday to Friday",
            On::Weekend => "at the weekend",
        }
    }
    fn has(self, d: Weekday) -> bool {
        let weekend = matches!(d, Weekday::Sat | Weekday::Sun);
        match self {
            On::Once | On::Daily => true,
            On::Weekdays => !weekend,
            On::Weekend => weekend,
        }
    }
}

/// Start or stop at a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alarm {
    pub on: bool,
    /// Minutes after midnight.
    pub at: u32,
    pub days: On,
    /// The day of one that's only once.
    pub once: Option<NaiveDateTime>,
}

impl Alarm {
    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.at / 60, self.at % 60)
    }

    /// When it's next.
    pub fn next(&self, now: NaiveDateTime) -> NaiveDateTime {
        let t = NaiveTime::from_hms_opt(self.at / 60 % 24, self.at % 60, 0).unwrap_or_default();
        (0..8).map(|i| now.date() + Days::new(i)).map(|d| d.and_time(t)).find(|d| *d > now && self.days.has(d.weekday())).unwrap_or(now)
    }

    fn calendar(&self, now: NaiveDateTime) -> String {
        let t = self.time();
        match self.days {
            On::Once => self.once.unwrap_or_else(|| self.next(now)).format("%Y-%m-%d %H:%M:00").to_string(),
            On::Daily => format!("*-*-* {t}:00"),
            On::Weekdays => format!("Mon..Fri *-*-* {t}:00"),
            On::Weekend => format!("Sat,Sun *-*-* {t}:00"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub folder: Option<PathBuf>,
    pub repeat: Loop,
    pub shuffle: bool,
    /// What played last, to go on from there.
    pub last: String,
    pub start: Alarm,
    pub stop: Alarm,
    /// The sleep timer: when it stops.
    pub sleep: Option<NaiveDateTime>,
}

impl Default for State {
    fn default() -> State {
        let alarm = |at| Alarm { on: false, at, days: On::Once, once: None };
        State { folder: None, repeat: Loop::Off, shuffle: false, last: String::new(), start: alarm(7 * 60), stop: alarm(23 * 60), sleep: None }
    }
}

pub fn now() -> NaiveDateTime {
    Local::now().naive_local().with_nanosecond(0).unwrap_or_default()
}

fn dir() -> PathBuf {
    // (tests run side by side, each on its own thread: they mustn't write each other's queue)
    #[cfg(test)]
    return std::env::temp_dir().join(format!("dusk-music-state-{}-{:?}", std::process::id(), std::thread::current().id()));
    #[cfg(not(test))]
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/state")).join("dusk")
}

/// The songs played last, for `dusk-music start` after a restart.
pub fn queue_file() -> PathBuf {
    dir().join("music.m3u")
}

impl State {
    pub fn load() -> State {
        let mut s: State = std::fs::read_to_string(dir().join("music.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.forget_past(now());
        if s.folder.is_none() {
            s.folder = Some(dusk_core::config::home().join("Music")).filter(|d| d.is_dir());
        }
        s
    }

    /// What was only once is over.
    pub fn forget_past(&mut self, now: NaiveDateTime) {
        self.sleep = self.sleep.filter(|t| *t > now);
        for a in [&mut self.start, &mut self.stop] {
            if a.days == On::Once && a.once.is_some_and(|t| t <= now) {
                a.on = false;
                a.once = None;
            }
        }
    }

    pub fn save(&self) -> Res<()> {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(dir())?;
            std::fs::write(dir().join("music.json"), serde_json::to_string_pretty(self)?)
        };
        write().map_err(|e| format!("Couldn't save: {e}"))
    }

    /// Give the schedule to systemd.
    pub fn schedule(&mut self) -> Res<()> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let units = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".config")).join("systemd/user");
        std::fs::create_dir_all(&units).map_err(|e| e.to_string())?;
        let t = now();
        for (what, a) in [("start", &mut self.start), ("stop", &mut self.stop)] {
            a.once = (a.on && a.days == On::Once).then(|| a.next(t));
            let timer = format!("dusk-music-{what}.timer");
            if a.on {
                let service = format!("[Unit]\nDescription=Music: {what}\n\n[Service]\nType=oneshot\nExecStart=\"{}\" {what}\n", exe.display());
                let text = format!("[Unit]\nDescription=Music: {what} at {}\n\n[Timer]\nOnCalendar={}\nAccuracySec=1s\n\n[Install]\nWantedBy=timers.target\n", a.time(), a.calendar(t));
                std::fs::write(units.join(format!("dusk-music-{what}.service")), service).map_err(|e| e.to_string())?;
                std::fs::write(units.join(&timer), text).map_err(|e| e.to_string())?;
                run("systemctl", &["--user", "daemon-reload"])?;
                run("systemctl", &["--user", "enable", &timer])?;
                run("systemctl", &["--user", "restart", &timer])?;
            } else if units.join(&timer).exists() {
                run("systemctl", &["--user", "disable", "--now", &timer])?;
            }
        }
        // (there may be none to stop)
        let _ = run("systemctl", &["--user", "stop", "dusk-music-sleep.timer"]);
        if let Some(at) = self.sleep.filter(|at| *at > t) {
            let secs = format!("--on-active={}s", (at - t).num_seconds());
            run("systemd-run", &["--user", "--collect", "--quiet", "--unit=dusk-music-sleep", &secs, "--timer-property=AccuracySec=1s", &exe.to_string_lossy(), "stop"])?;
        }
        self.save()
    }
}

fn run(prog: &str, args: &[&str]) -> Res<()> {
    let o = std::process::Command::new(prog).args(args).output().map_err(|e| format!("{prog}: {e}"))?;
    if o.status.success() {
        return Ok(());
    }
    Err(format!("Couldn't set the schedule: {}", String::from_utf8_lossy(&o.stderr).trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        // a Friday
        let t: NaiveDateTime = "2026-12-11T20:00:00".parse().unwrap();
        let a = |at, days| Alarm { on: true, at, days, once: None };
        let next = |at, days| a(at, days).next(t).format("%a %H:%M").to_string();
        assert_eq!(next(21 * 60, On::Once), "Fri 21:00");
        assert_eq!(next(7 * 60, On::Daily), "Sat 07:00");
        assert_eq!(next(7 * 60 + 5, On::Weekdays), "Mon 07:05");
        assert_eq!(next(20 * 60, On::Weekend), "Sat 20:00");
        let cal = [On::Once, On::Daily, On::Weekdays, On::Weekend].map(|d| a(425, d).calendar(t));
        assert_eq!(cal, ["2026-12-12 07:05:00", "*-*-* 07:05:00", "Mon..Fri *-*-* 07:05:00", "Sat,Sun *-*-* 07:05:00"]);
        // systemd reads them the way they're meant
        for c in cal {
            if let Ok(o) = std::process::Command::new("systemd-analyze").args(["calendar", &c]).output() {
                assert!(o.status.success(), "{c}");
            }
        }
        let mut s = State { sleep: Some(t), ..State::default() };
        s.start = Alarm { once: Some(t), ..a(1200, On::Once) };
        s.stop = a(1200, On::Daily);
        s.forget_past(t);
        assert!(!s.start.on && s.stop.on && s.sleep.is_none());
    }
}
