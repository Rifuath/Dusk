//! Screen time: which app you were in and for which context, one small file per day in
//! `~/.local/share/dusk/days`. The bar writes it (only app names and times, never window titles),
//! `dusk-pick day` shows it. Nothing leaves the computer; days older than two weeks are deleted.

use chrono::{Local, NaiveDate, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const KEEP_DAYS: i64 = 14;
/// Passing through a window isn't using it.
const BLINK: i64 = 2;
/// Time without a context.
pub const NORMAL: &str = "Normal";

/// In one app, in one context, from `from` to `to` (seconds since 1970).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub from: i64,
    pub to: i64,
    /// The window's class.
    pub app: String,
    pub ctx: String,
}

impl Block {
    pub fn secs(&self) -> i64 {
        (self.to - self.from).max(0)
    }
}

fn dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::config::home().join(".local/share")).join("dusk/days")
}

fn file(dir: &Path, d: NaiveDate) -> PathBuf {
    dir.join(format!("{d}.json"))
}

pub fn date(at: i64) -> NaiveDate {
    Local.timestamp_opt(at, 0).single().map(|t| t.date_naive()).unwrap_or_default()
}

pub fn midnight(d: NaiveDate) -> i64 {
    Local.from_local_datetime(&d.and_time(NaiveTime::MIN)).earliest().map(|t| t.timestamp()).unwrap_or(0)
}

pub fn load(d: NaiveDate) -> Vec<Block> {
    load_in(&dir(), d)
}

fn load_in(dir: &Path, d: NaiveDate) -> Vec<Block> {
    std::fs::read_to_string(file(dir, d)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Minutes and contexts are added up from these: seconds per name, the most first.
pub fn sum<'a>(blocks: &'a [Block], by: impl Fn(&'a Block) -> &'a str) -> Vec<(&'a str, i64)> {
    let mut out: Vec<(&str, i64)> = vec![];
    for b in blocks {
        let k = by(b);
        match out.iter_mut().find(|(n, _)| *n == k) {
            Some(o) => o.1 += b.secs(),
            None => out.push((k, b.secs())),
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    out
}

/// Keeps today's list while the bar runs.
pub struct Recorder {
    dir: PathBuf,
    day: NaiveDate,
    blocks: Vec<Block>,
    /// The last block is still going.
    open: bool,
    /// When `at` was last called: a gap means the computer slept.
    seen: i64,
}

impl Recorder {
    pub fn new(now: i64) -> Recorder {
        Recorder::in_dir(dir(), now)
    }

    fn in_dir(dir: PathBuf, now: i64) -> Recorder {
        let day = date(now);
        Recorder { blocks: load_in(&dir, day), dir, day, open: false, seen: now }
    }

    /// Now in `what` (app, context), or away (None) since `until`. Call it on every change and
    /// at least once a minute; more than two minutes without a call is sleep, and isn't counted.
    pub fn at(&mut self, now: i64, until: i64, what: Option<(&str, &str)>) {
        let slept = now - self.seen > 120 || now < self.seen;
        let until = if slept { self.seen } else { until.min(now) };
        self.seen = now;
        let was = self.open;
        if self.open {
            if let Some(b) = self.blocks.last_mut() {
                // the day's last block ends with the day
                let end = midnight(self.day.succ_opt().unwrap_or(self.day));
                b.to = until.min(end).max(b.from);
            }
        }
        let start = if slept { now } else { until };
        if date(now) != self.day {
            self.close();
            self.day = date(now);
            self.blocks = load_in(&self.dir, self.day);
            // in it since before midnight: the new day starts with it
            self.begin(if was && !slept { midnight(self.day) } else { start }, what);
        } else if slept || !what.is_some_and(|w| self.open && self.blocks.last().is_some_and(|b| (b.app.as_str(), b.ctx.as_str()) == w)) {
            self.close();
            self.begin(start, what);
        }
    }

    fn close(&mut self) {
        if self.open && self.blocks.last().is_some_and(|b| b.secs() < BLINK) {
            self.blocks.pop();
        }
        self.open = false;
        let _ = self.save();
    }

    fn begin(&mut self, from: i64, what: Option<(&str, &str)>) {
        let Some((app, ctx)) = what else { return };
        self.open = true;
        // back in the same app after a moment: the same block goes on
        if self.blocks.last().is_some_and(|b| b.app == app && b.ctx == ctx && (0..=BLINK).contains(&(from - b.to))) {
            return;
        }
        self.blocks.push(Block { from, to: from, app: app.into(), ctx: ctx.into() });
    }

    pub fn save(&self) -> std::io::Result<()> {
        if self.blocks.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        // what you did all day is nobody else's business
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
        let p = file(&self.dir, self.day);
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string(&self.blocks)?)?;
        std::fs::rename(tmp, p)
    }

    /// Delete the days that are too old to show.
    pub fn tidy(&self) {
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = e.file_name();
            let day = name.to_str().and_then(|n| n.strip_suffix(".json")).and_then(|n| n.parse::<NaiveDate>().ok());
            if day.is_some_and(|d| (self.day - d).num_days() >= KEEP_DAYS) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(name: &str, now: i64) -> Recorder {
        let d = std::env::temp_dir().join(format!("dusk-day-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Recorder::in_dir(d, now)
    }

    /// 14 December 2026, 10:00 here.
    fn ten() -> i64 {
        midnight(NaiveDate::from_ymd_opt(2026, 12, 14).unwrap()) + 10 * 3600
    }

    #[test]
    fn time_is_counted_where_it_was_spent() {
        let t = ten();
        let mut r = rec("count", t);
        let ff = Some(("firefox", "College"));
        r.at(t, t, ff);
        r.at(t + 60, t + 60, ff);
        r.at(t + 100, t + 100, Some(("kitty", "College"))); // passed through
        r.at(t + 101, t + 101, ff);
        r.at(t + 160, t + 160, ff);
        r.at(t + 160, t + 160, Some(("firefox", NORMAL)));
        r.at(t + 220, t + 220, Some(("firefox", NORMAL)));
        // gone for a while: noticed later, not counted from when you left
        r.at(t + 280, t + 230, None);
        r.at(t + 340, t + 230, None);
        r.at(t + 400, t + 400, ff);
        r.at(t + 460, t + 460, ff);
        // the lid was shut for an hour
        r.at(t + 4000, t + 4000, ff);
        r.at(t + 4050, t + 4050, ff);
        assert_eq!(sum(&r.blocks, |b| &b.ctx), [("College", 160 + 60 + 50), (NORMAL, 70)]);
        assert_eq!(sum(&r.blocks, |b| &b.app), [("firefox", 340)]);
        r.save().unwrap();
        // a new bar goes on with the same day
        assert_eq!(Recorder::in_dir(r.dir.clone(), t + 4100).blocks, r.blocks);
        std::fs::remove_dir_all(&r.dir).unwrap();
    }

    #[test]
    fn midnight_starts_a_new_day_and_old_ones_go() {
        let end = ten() + 14 * 3600;
        let mut r = rec("night", end - 30);
        let a = Some(("mpv", NORMAL));
        r.at(end - 30, end - 30, a);
        r.at(end + 30, end + 30, a);
        r.at(end + 60, end + 60, a);
        r.save().unwrap();
        let day = |d| load_in(&r.dir, NaiveDate::from_ymd_opt(2026, 12, d).unwrap());
        assert_eq!((day(14)[0].secs(), day(15)[0].secs(), day(15)[0].from), (30, 60, end));
        for (d, left) in [("2026-12-01", false), ("2026-12-02", true)] {
            std::fs::write(r.dir.join(format!("{d}.json")), "[]").unwrap();
            r.tidy();
            assert_eq!(r.dir.join(format!("{d}.json")).exists(), left);
        }
        std::fs::remove_dir_all(&r.dir).unwrap();
    }
}
