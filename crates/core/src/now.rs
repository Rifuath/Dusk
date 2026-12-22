//! What's happening now: the timers and reminders you set, and files on their way. The bar's
//! pill shows the most urgent, `dusk-pick now` lists them all.
//!
//! Timers and reminders are kept in `~/.local/share/dusk/now.json` (the bar rings them, the popup
//! adds and stops them); a transfer is a small file in the runtime folder while it runs.

use crate::sys;
use chrono::{Datelike, Days, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Weekday};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A day with no time means this hour.
const MORNING: u32 = 9;
/// Nobody means a timer longer than this; a reminder has a day.
const LONGEST: i64 = 24 * 3600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Timer,
    Reminder,
    /// A timer with Do not disturb on until it's over.
    Focus,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub id: u64,
    pub kind: Kind,
    pub text: String,
    /// When it's due and when it was set (seconds since 1970).
    pub at: i64,
    pub set: i64,
    /// Paused, with this many seconds left.
    pub paused: Option<i64>,
    /// It's time: stays until you answer.
    pub rang: bool,
    /// This focus turned Do not disturb on, so it turns it off again.
    pub quiet: bool,
}

impl Plan {
    pub fn timer(&self) -> bool {
        self.kind != Kind::Reminder
    }
    pub fn left(&self, now: i64) -> i64 {
        self.paused.unwrap_or(self.at - now).max(0)
    }
    /// How much of a timer has gone (0–1).
    pub fn gone(&self, now: i64) -> f64 {
        let whole = match self.paused {
            Some(left) => self.at - self.set + left,
            None => self.at - self.set,
        };
        if whole <= 0 {
            return 1.0;
        }
        (1.0 - self.left(now) as f64 / whole as f64).clamp(0.0, 1.0)
    }
    /// Stop the clock, or let it go on. While paused `at` is when it stopped: `at - set` is then
    /// the time already gone.
    pub fn pause(&mut self, now: i64) {
        match self.paused.take() {
            Some(left) => {
                let gone = self.at - self.set;
                self.at = now + left;
                self.set = now - gone;
            }
            None => {
                self.paused = Some(self.left(now));
                self.at = now;
            }
        }
    }
    /// `secs` more; after it rang, from now.
    pub fn more(&mut self, secs: i64, now: i64) {
        if self.rang {
            self.rang = false;
            self.set = now;
            self.at = now + secs;
        } else if let Some(left) = &mut self.paused {
            *left += secs;
        } else {
            self.at += secs;
        }
    }
}

pub fn unix() -> i64 {
    Local::now().timestamp()
}

/// Seconds since 1970 as local time.
pub fn local(at: i64) -> NaiveDateTime {
    Local.timestamp_opt(at, 0).single().map(|t| t.naive_local()).unwrap_or_default()
}

/// "4:12", "1:02:05"
pub fn countdown(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// "5 min", "1 h 36 min", "2 days"
pub fn span(secs: i64) -> String {
    let m = (secs + 59) / 60;
    match (m / 1440, m / 60, m % 60) {
        (0, 0, _) if secs < 60 => format!("{} s", secs.max(0)),
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (1, ..) => "1 day".into(),
        (d, ..) => format!("{d} days"),
    }
}

fn twelve(bar_format: &str) -> bool {
    ["%I", "%l", "%p", "%P", "%r"].iter().any(|f| bar_format.contains(f))
}

/// The time as your bar's clock writes it: "6:00 PM" or "18:00".
pub fn clock(t: NaiveDateTime, bar_format: &str) -> String {
    t.format(if twelve(bar_format) { "%-I:%M %p" } else { "%-H:%M" }).to_string()
}

/// The same with its day unless that's today: "Tomorrow 9:30", "Fri 10:00", "20 Dec 9:00".
pub fn day_clock(t: NaiveDateTime, today: NaiveDate, bar_format: &str) -> String {
    let c = clock(t, bar_format);
    match (t.date() - today).num_days() {
        0 => c,
        1 => format!("Tomorrow {c}"),
        2..=6 => format!("{} {c}", t.format("%a")),
        _ => format!("{} {c}", t.format("%-d %b")),
    }
}

// ------------------------------------------------------------------ keeping them

fn file() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::config::home().join(".local/share")).join("dusk/now.json")
}

/// Soonest first.
pub fn load() -> Vec<Plan> {
    load_from(&file())
}

fn load_from(p: &Path) -> Vec<Plan> {
    let mut v: Vec<Plan> = std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v.sort_by_key(|p| p.at);
    v
}

/// Change the list while nobody else does (the bar rings while the popup adds).
pub fn edit<R>(f: impl FnOnce(&mut Vec<Plan>) -> R) -> std::io::Result<R> {
    edit_at(&file(), f)
}

fn edit_at<R>(p: &Path, f: impl FnOnce(&mut Vec<Plan>) -> R) -> std::io::Result<R> {
    use std::os::fd::AsRawFd;
    std::fs::create_dir_all(p.parent().unwrap_or(Path::new("/")))?;
    let lock = std::fs::File::create(p.with_extension("lock"))?;
    // SAFETY: flock on a file we hold open; closing it lets go.
    unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) };
    let before = load_from(p);
    // a file that can't be read as our list is kept aside, not written over
    if before.is_empty() && std::fs::read_to_string(p).is_ok_and(|s| serde_json::from_str::<Vec<Plan>>(&s).is_err()) {
        std::fs::rename(p, p.with_extension("broken"))?;
    }
    let mut v = before.clone();
    let r = f(&mut v);
    if v != before {
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string(&v)?)?;
        std::fs::rename(tmp, p)?;
    }
    Ok(r)
}

/// Add one, and turn Do not disturb on for a focus. A new one (id 0) gets its id; one that was
/// taken off keeps the id it had.
pub fn add(mut p: Plan) -> std::io::Result<u64> {
    edit(|v| {
        if p.id == 0 {
            // never one that was used before: a notification may still be asking about it
            p.id = v.iter().map(|p| p.id).max().unwrap_or(0).max(unix() as u64) + 1;
        }
        if p.kind == Kind::Focus && !p.rang {
            p.quiet = quiet_on(v);
        }
        v.push(p.clone());
        p.id
    })
}

/// Put `new` where the plan `id` is, under the same number.
pub fn replace(id: u64, mut new: Plan) -> std::io::Result<()> {
    edit(|v| {
        let Some(i) = v.iter().position(|p| p.id == id) else { return };
        let focus = new.kind == Kind::Focus;
        // a focus that goes on keeps Do not disturb as it is
        if focus && v[i].kind == Kind::Focus && !v[i].rang {
            new.quiet = v[i].quiet;
        } else {
            let old = v[i].clone();
            hand_on_quiet(v, &old);
            v[i].quiet = false;
            new.quiet = focus && quiet_on(v);
        }
        new.id = id;
        v[i] = new;
    })
}

/// `secs` more for one; a focus that had ended is quiet again.
pub fn more(id: u64, secs: i64) -> std::io::Result<()> {
    edit(|v| {
        let Some(i) = v.iter().position(|p| p.id == id) else { return };
        if v[i].rang && v[i].kind == Kind::Focus {
            v[i].quiet = quiet_on(v);
        }
        v[i].more(secs, unix());
    })
}

/// Take one off the list (stopped, or done).
pub fn remove(id: u64) -> std::io::Result<Option<Plan>> {
    edit(|v| {
        let p = v.remove(v.iter().position(|p| p.id == id)?);
        hand_on_quiet(v, &p);
        Some(p)
    })
}

/// Ring the ones whose time has come. Returns them.
pub fn ring(now: i64) -> Vec<Plan> {
    if !load().iter().any(|p| due(p, now)) {
        return vec![];
    }
    edit(|v| {
        let mut out = vec![];
        for i in 0..v.len() {
            if due(&v[i], now) {
                v[i].rang = true;
                let p = v[i].clone();
                v[i].quiet = false;
                hand_on_quiet(v, &p);
                out.push(p);
            }
        }
        out
    })
    .unwrap_or_default()
}

fn due(p: &Plan, now: i64) -> bool {
    !p.rang && p.paused.is_none() && p.at <= now
}

/// True when this turned it on (so it's ours to turn off).
fn quiet_on(v: &[Plan]) -> bool {
    let f = sys::dnd_file();
    if f.exists() || v.iter().any(|p| p.quiet) {
        return false;
    }
    let _ = std::fs::create_dir_all(sys::cache_dir());
    std::fs::write(f, "").is_ok()
}

/// A focus that's over turns Do not disturb off, unless another focus still runs: that one
/// turns it off then.
fn hand_on_quiet(v: &mut [Plan], over: &Plan) {
    if !over.quiet {
        return;
    }
    match v.iter_mut().find(|p| p.kind == Kind::Focus && !p.rang && p.id != over.id) {
        Some(next) => next.quiet = true,
        None => {
            let _ = std::fs::remove_file(sys::dnd_file());
        }
    }
}

// ------------------------------------------------------------------ understanding what you write

/// "1 h 30 min 5 s", as `length` reads it.
fn spelled(secs: i64) -> String {
    let parts = [(secs / 3600, "h"), (secs / 60 % 60, "min"), (secs % 60, "s")];
    parts.iter().filter(|p| p.0 > 0).map(|(n, u)| format!("{n} {u}")).collect::<Vec<_>>().join(" ")
}

/// A plan as you'd have written it, for editing it: `parse` reads it back. One that rang is
/// offered again: a timer with its whole length, a reminder tomorrow.
pub fn written(p: &Plan, now: i64, bar_format: &str) -> String {
    let secs = if p.rang { p.at - p.set } else { p.left(now) }.max(1);
    match p.kind {
        Kind::Timer => format!("{} in {}", p.text, spelled(secs)),
        Kind::Focus if p.text == "Focus" => format!("focus {}", spelled(secs)),
        Kind::Focus => format!("focus {} {}", spelled(secs), p.text),
        Kind::Reminder => {
            let (t, today) = (local(p.at), local(now).date());
            let day = match (t.date() - today).num_days() {
                _ if p.rang || p.at <= now => "tomorrow".into(),
                0 => "today".into(),
                1 => "tomorrow".into(),
                _ => t.format("%-d %b").to_string().to_lowercase(),
            };
            format!("{} {day} {}", p.text, t.format(if twelve(bar_format) { "%-I:%M%P" } else { "%H:%M" }))
        }
    }
}

/// What `old` becomes when its line `was` (from `written`) is changed to `text`. The same
/// times keep its clock, so renaming doesn't start it again; a paused one stays paused.
pub fn rewritten(old: &Plan, was: &str, text: &str, now: NaiveDateTime) -> Option<Plan> {
    let mut new = parse(text, now)?;
    if !old.rang && parse(was, now).is_some_and(|w| (w.kind, w.at - w.set) == (new.kind, new.at - new.set)) {
        return Some(Plan { text: new.text, ..old.clone() });
    }
    if old.paused.is_some() && new.kind != Kind::Reminder {
        new.paused = Some(new.at - new.set);
        new.at = new.set;
    }
    Some(new)
}

/// "tea in 5 min", "call mum 6pm", "dentist tomorrow 9:30", "report friday", "focus 25".
/// None when there's no time in it.
pub fn parse(text: &str, now: NaiveDateTime) -> Option<Plan> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let low: Vec<String> = words.iter().map(|w| w.trim_end_matches([',', '.']).to_lowercase()).collect();
    let plan = |kind: Kind, at: NaiveDateTime, title: String| -> Option<Plan> {
        let at = Local.from_local_datetime(&at).earliest()?.timestamp();
        let set = Local.from_local_datetime(&now).earliest()?.timestamp();
        let text = match (title.is_empty(), kind) {
            (false, _) => crate::ui::capital(&title),
            (_, Kind::Timer) => "Timer".into(),
            (_, Kind::Reminder) => "Reminder".into(),
            (_, Kind::Focus) => "Focus".into(),
        };
        Some(Plan { kind, text, at, set, ..Plan::default() })
    };
    // what's left once the words about time are taken out
    let rest = |used: &[usize]| -> String { words.iter().enumerate().filter(|(i, _)| !used.contains(i)).map(|(_, w)| *w).collect::<Vec<_>>().join(" ") };

    if low.first().is_some_and(|w| w == "focus") {
        let (secs, title) = match (low.len(), low.get(1).and_then(|w| w.parse::<i64>().ok()), length(&low, 1)) {
            (1, ..) => (25 * 60, String::new()),
            (_, _, Some((secs, n))) => (secs, rest(&(0..1 + n).collect::<Vec<_>>())),
            (_, Some(m), None) if m > 0 => (m.checked_mul(60)?, rest(&[0, 1])),
            // "focus on the essay 6pm" is something to remind you of
            _ => (0, String::new()),
        };
        if (1..=LONGEST).contains(&secs) {
            return plan(Kind::Focus, now + Duration::seconds(secs), title);
        }
    }

    let mut used = vec![];
    let day = find_day(&low, now.date(), &mut used);
    let time = find_time(&low, &mut used);
    if day.is_none() && time.is_none() {
        // a length of time: after "in", or at either end ("tea 5 min", "5 min tea")
        let (at, secs, n) = (0..low.len()).find_map(|i| {
            let after_in = i > 0 && low[i - 1] == "in";
            let (secs, n) = length(&low, i)?;
            (after_in || i == 0 || i + n == low.len()).then_some((i, secs, n))
        })?;
        if !(1..=LONGEST).contains(&secs) {
            return None;
        }
        let from = if at > 0 && matches!(low[at - 1].as_str(), "in" | "for") { at - 1 } else { at };
        return plan(Kind::Timer, now + Duration::seconds(secs), rest(&(from..at + n).collect::<Vec<_>>()));
    }

    let (clock, sure) = time.unwrap_or((NaiveTime::from_hms_opt(MORNING, 0, 0)?, true));
    let date = match day {
        Some(d) => d,
        // no day: the next time it's that late. "4:30" at three in the afternoon is 16:30
        None if clock > now.time() => now.date(),
        None if !sure && clock.hour() < 12 && clock + Duration::hours(12) > now.time() => return plan(Kind::Reminder, now.date().and_time(clock + Duration::hours(12)), rest(&used)),
        None => now.date().checked_add_days(Days::new(1))?,
    };
    let mut at = date.and_time(clock);
    if at <= now && !sure && clock.hour() < 12 {
        at += Duration::hours(12);
    }
    if at <= now {
        return None; // "today 9am" in the afternoon
    }
    plan(Kind::Reminder, at, rest(&used))
}

/// A length of time from word `i`: "5 min", "5min", "1 h 30 min", "1h30". (seconds, words)
fn length(w: &[String], i: usize) -> Option<(i64, usize)> {
    let unit = |u: &str| match u {
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(3600),
        _ => None,
    };
    let one = |i: usize| -> Option<(i64, usize, i64)> {
        let s = w.get(i)?;
        let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let n: i64 = s[..digits].parse().ok().filter(|n| *n <= LONGEST)?;
        match &s[digits..] {
            "" => Some((n * unit(w.get(i + 1)?)?, 2, unit(w.get(i + 1)?)?)),
            // 1h30, 1h30m
            t if t.starts_with('h') && t.len() > 1 && t[1..].starts_with(|c: char| c.is_ascii_digit()) => {
                let m: i64 = t[1..].trim_end_matches("min").trim_end_matches('m').parse().ok().filter(|m| *m < 60)?;
                Some((n * 3600 + m * 60, 1, 60))
            }
            t => Some((n * unit(t)?, 1, unit(t)?)),
        }
    };
    let (mut secs, mut used, mut size) = one(i)?;
    // smaller and smaller: an hour, then minutes, then seconds ("and" between is fine)
    loop {
        let skip = (w.get(i + used).is_some_and(|w| w == "and")) as usize;
        match one(i + used + skip) {
            Some((s, n, u)) if u < size => {
                secs += s;
                used += n + skip;
                size = u;
            }
            _ => return Some((secs, used)),
        }
    }
}

/// "tomorrow", "friday", "20 dec": the day, its words (and an "on" before them) added to `used`.
fn find_day(w: &[String], today: NaiveDate, used: &mut Vec<usize>) -> Option<NaiveDate> {
    let next = |d: Weekday| (1..=7).filter_map(|n| today.checked_add_days(Days::new(n))).find(|x| x.weekday() == d);
    let month = |m: &str| -> Option<u32> {
        let names = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
        names.iter().position(|n| m == *n || m == &n[..3] || (m == "sept" && *n == "september")).map(|i| i as u32 + 1)
    };
    let num = |s: &str| ["st", "nd", "rd", "th", ""].iter().find_map(|e| s.strip_suffix(e)).and_then(|s| s.parse::<u32>().ok());
    let (i, n, d) = (0..w.len()).find_map(|i| {
        // "20 dec", "dec 20"
        if let Some(b) = w.get(i + 1) {
            if let Some((day, m)) = num(&w[i]).zip(month(b)).or_else(|| num(b).zip(month(&w[i]))) {
                let d = NaiveDate::from_ymd_opt(today.year(), m, day).filter(|d| *d >= today).or_else(|| NaiveDate::from_ymd_opt(today.year() + 1, m, day))?;
                return Some((i, 2, d));
            }
        }
        let d = match w[i].as_str() {
            "today" | "tonight" => today,
            "tomorrow" | "tmrw" => today.checked_add_days(Days::new(1))?,
            // short names are words too ("sun cream"): they count at the end, after "on", or
            // with a time after them
            "monday" | "tuesday" | "wednesday" | "thursday" | "friday" | "saturday" | "sunday" => next(w[i].parse().ok()?)?,
            "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun" if i + 1 == w.len() || (i > 0 && w[i - 1] == "on") || w.get(i + 1).is_some_and(|t| t == "at" || a_time(t).is_some()) => next(w[i].parse().ok()?)?,
            _ => return None,
        };
        Some((i, 1, d))
    })?;
    if i > 0 && matches!(w[i - 1].as_str(), "on" | "next" | "this") {
        used.push(i - 1);
    }
    used.extend(i..i + n);
    Some(d)
}

/// "6pm", "6:30pm", "18:00", "9.30", "noon": (the time, morning or evening is certain).
fn a_time(s: &str) -> Option<(NaiveTime, bool)> {
    if let "noon" | "midday" = s {
        return Some((NaiveTime::from_hms_opt(12, 0, 0)?, true));
    }
    let (s, half) = match (s.strip_suffix("am"), s.strip_suffix("pm")) {
        (Some(s), _) => (s, Some(0)),
        (_, Some(s)) => (s, Some(12)),
        _ => (s, None),
    };
    let (h, m) = match s.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if half.is_some() => (s.parse().ok()?, 0),
        _ => return None,
    };
    let h = match half {
        Some(add) if (1..=12).contains(&h) => h % 12 + add,
        Some(_) => return None,
        None => h,
    };
    Some((NaiveTime::from_hms_opt(h, m, 0)?, half.is_some() || h == 0 || h > 12))
}

fn find_time(w: &[String], used: &mut Vec<usize>) -> Option<(NaiveTime, bool)> {
    let (i, n, t) = (0..w.len()).find_map(|i| {
        // "6 pm"
        if let Some(h @ ("am" | "pm")) = w.get(i + 1).map(String::as_str) {
            if let Some(t) = a_time(&format!("{}{h}", w[i])) {
                return Some((i, 2, t));
            }
        }
        // "at 6"
        if i > 0 && w[i - 1] == "at" {
            if let Some(h) = w[i].parse::<u32>().ok().filter(|h| *h < 24) {
                return Some((i, 1, (NaiveTime::from_hms_opt(h, 0, 0)?, h == 0 || h > 12)));
            }
        }
        a_time(&w[i]).map(|t| (i, 1, t))
    })?;
    if i > 0 && w[i - 1] == "at" {
        used.push(i - 1);
    }
    used.extend(i..i + n);
    Some(t)
}

// ------------------------------------------------------------------ files on their way

/// A LocalSend transfer, in either direction.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transfer {
    /// "3 photos to Pixel 8"
    pub title: String,
    pub detail: String,
    /// 0–100; None until the first file is through.
    pub percent: Option<u8>,
    pub receiving: bool,
}

fn run_dir() -> PathBuf {
    PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into()))
}

/// Say how this process's transfer is going; None when it's over.
pub fn set_transfer(t: Option<&Transfer>) {
    let p = run_dir().join(format!("dusk-transfer-{}", std::process::id()));
    match t {
        Some(t) => {
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, serde_json::to_string(t).unwrap_or_default()).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
        None => {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub fn transfers() -> Vec<Transfer> {
    let Ok(rd) = std::fs::read_dir(run_dir()) else { return vec![] };
    rd.flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.strip_prefix("dusk-transfer-")?.parse().ok()?;
            if std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-send") {
                let t: Transfer = serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
                // receiving says so every second: a sender that went away says nothing more
                let quiet = e.metadata().and_then(|m| m.modified()).ok()?.elapsed().unwrap_or_default();
                return (!t.receiving || quiet.as_secs() < 30).then_some(t);
            }
            // left behind by one that was stopped
            let _ = std::fs::remove_file(e.path());
            None
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday 14 December 2026, 16:24.
    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(16, 24, 0).unwrap()
    }

    fn says(t: &str) -> String {
        match parse(t, now()) {
            Some(p) if p.timer() => format!("{:?} {} {}", p.kind, p.text, p.at - p.set),
            Some(p) => format!("{} {}", p.text, local(p.at).format("%d %H:%M")),
            None => "-".into(),
        }
    }

    #[test]
    fn what_is_saved_can_be_edited() {
        for t in ["tea in 5 min", "in 90 min", "call mum 6pm", "dentist tomorrow 9:30", "report friday", "buy sun cream tomorrow", "focus 25", "focus 45 min essay", "focus on the essay 6pm", "gym 20 dec 7am", "read 5 min summary in 4 min", "check in in 1 h 30 min"] {
            for fmt in ["%H:%M", "%I:%M %p"] {
                let p = parse(t, now()).unwrap();
                let w = written(&p, p.set, fmt);
                let back = parse(&w, now()).unwrap_or_else(|| panic!("{t:?} as {w:?}"));
                assert_eq!((back.kind, &back.text, back.at), (p.kind, &p.text, p.at), "{t:?} as {w:?}");
                // one that rang can be saved as offered
                let rang = Plan { rang: true, ..p };
                assert!(rewritten(&rang, &written(&rang, rang.at, fmt), &written(&rang, rang.at, fmt), now()).is_some_and(|n| !n.rang), "{t:?}");
            }
        }
        // a new name keeps the clock; a new time starts it; paused stays paused
        let mut tea = Plan { id: 7, ..parse("tea in 5 min", now()).unwrap() };
        tea.set -= 60;
        let w = written(&tea, tea.at - 300, "%H:%M");
        let n = rewritten(&tea, &w, "coffee in 5 min", now()).unwrap();
        assert_eq!((n.text.as_str(), n.at, n.set), ("Coffee", tea.at, tea.set));
        assert_eq!(rewritten(&tea, &w, "tea in 9 min", now()).unwrap().at - parse("tea in 9 min", now()).unwrap().at, 0);
        tea.pause(tea.set + 60);
        let n = rewritten(&tea, &written(&tea, tea.at, "%H:%M"), "tea in 2 min", now()).unwrap();
        assert_eq!(n.paused, Some(120));
        assert_eq!(rewritten(&tea, "tea in 5 min", "tea", now()), None);
    }

    #[test]
    fn understands_what_you_write() {
        for (t, want) in [
            ("tea in 5 min", "Timer Tea 300"),
            ("5 min tea", "Timer Tea 300"),
            ("tea 5min", "Timer Tea 300"),
            ("in 1 h 30 min pizza", "Timer Pizza 5400"),
            ("laundry 1h30", "Timer Laundry 5400"),
            ("10m", "Timer Timer 600"),
            ("focus", "Focus Focus 1500"),
            ("focus 50", "Focus Focus 3000"),
            ("focus 1h essay", "Focus Essay 3600"),
            ("call mum 6pm", "Call mum 14 18:00"),
            ("call mum at 6", "Call mum 14 18:00"),
            ("call mum 6:30 pm", "Call mum 14 18:30"),
            ("dentist tomorrow 9:30", "Dentist 15 09:30"),
            ("report friday 10am", "Report 18 10:00"),
            ("report next friday", "Report 18 09:00"),
            ("gym on mon at 7", "Gym 21 07:00"),
            ("lunch 4:30", "Lunch 14 16:30"),
            ("lunch 18:00", "Lunch 14 18:00"),
            ("wake up 7am", "Wake up 15 07:00"),
            ("bus 11:00", "Bus 14 23:00"),
            ("party 20 dec 8pm", "Party 20 20:00"),
            ("focus on the essay 6pm", "Focus on the essay 14 18:00"),
            ("buy sun cream tomorrow", "Buy sun cream 15 09:00"),
            ("6pm", "Reminder 14 18:00"),
            // no time in it, or one that has gone
            ("call mum", "-"),
            ("buy 5 h of tape now", "-"),
            ("meet today 9am", "-"),
            ("tea in 0 min", "-"),
            ("tea in 99999999999999999999 h", "-"),
            ("13pm", "-"),
            ("", "-"),
        ] {
            assert_eq!(says(t), want, "{t}");
        }
    }

    #[test]
    fn a_timer_pauses_and_gets_longer() {
        let mut p = Plan { at: 1300, set: 1000, ..Plan::default() };
        assert_eq!((p.left(1100), (p.gone(1100) * 300.0).round()), (200, 100.0));
        p.pause(1100);
        assert_eq!((p.left(5000), (p.gone(5000) * 300.0).round()), (200, 100.0));
        assert!(!due(&p, 5000));
        p.pause(2000);
        assert_eq!((p.left(2000), (p.gone(2000) * 300.0).round()), (200, 100.0));
        p.more(60, 2000);
        assert_eq!(p.left(2000), 260);
        p.rang = true;
        p.more(300, 9000);
        assert_eq!((p.rang, p.left(9000)), (false, 300));
    }

    #[test]
    fn the_list_is_kept() {
        let d = std::env::temp_dir().join(format!("dusk-now-test-{}", std::process::id()));
        let f = d.join("now.json");
        edit_at(&f, |v| v.extend([Plan { id: 1, at: 50, ..Plan::default() }, Plan { id: 2, at: 20, ..Plan::default() }])).unwrap();
        assert_eq!(load_from(&f).iter().map(|p| p.id).collect::<Vec<_>>(), [2, 1]);
        // something else in the file isn't thrown away
        std::fs::write(&f, "oops").unwrap();
        edit_at(&f, |v| v.push(Plan::default())).unwrap();
        assert_eq!(std::fs::read_to_string(f.with_extension("broken")).unwrap(), "oops");
        assert_eq!(load_from(&f).len(), 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn times_read_well() {
        assert_eq!((countdown(252), countdown(3725)), ("4:12".into(), "1:02:05".into()));
        assert_eq!((span(5760), span(40), span(300)), ("1 h 36 min".into(), "40 s".into(), "5 min".into()));
        let t = now() + Duration::days(1);
        assert_eq!(day_clock(t, now().date(), "%I:%M %p"), "Tomorrow 4:24 PM");
        assert_eq!(clock(t, "%H:%M"), "16:24");
        assert_eq!(now().minute(), 24);
    }
}
