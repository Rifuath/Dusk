//! What the context pill says while something runs: a timer, a reminder that's due, a class about
//! to start, files on their way, a package job. `dusk-pick now` (a click) lists them all.

use crate::{Msg, State};
use chrono::NaiveDateTime;
use dusk_core::now::{self, Kind, Plan};
use dusk_core::{ctx, shelf, sys, volume, Palette, Rgb};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// A reminder or a class shows this long before (seconds).
const SOON: i64 = 5 * 60;

/// The most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    /// Files held over the bar, or just let go there.
    Drop,
    Kept,
    /// Time is up: stays until you answer.
    Rang,
    /// A package job waits for an answer.
    Asking,
    Timer,
    /// A reminder in a few minutes.
    Soon,
    Class,
    Transfer,
    Pkg,
    Paused,
}

impl What {
    pub fn icon(self) -> &'static str {
        use crate::icons::*;
        match self {
            What::Rang | What::Soon => BELL,
            What::Drop | What::Kept => SHELF,
            What::Timer => TIMER,
            What::Paused => PAUSE,
            What::Class => SCHOOL,
            What::Transfer => SEND,
            What::Asking | What::Pkg => PKG_JOB,
        }
    }
    pub fn colour(self, p: &Palette) -> Rgb {
        match self {
            What::Rang | What::Asking | What::Soon => p.peach,
            What::Timer | What::Drop | What::Kept => p.accent,
            What::Class => p.teal,
            What::Transfer => p.sky,
            What::Pkg => p.green,
            What::Paused => p.subtext0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
    pub what: What,
    pub text: String,
    pub percent: Option<u8>,
}

pub fn most_urgent_first(st: &State) -> Vec<Thing> {
    let mut v: Vec<Thing> = st.shelf.iter().chain(&st.plans).chain(&st.jobs).cloned().collect();
    if let crate::CtxShow::Soon(text) = &st.ctx {
        v.push(Thing { what: What::Class, text: text.clone(), percent: None });
    }
    v.sort_by_key(|t| t.what);
    v
}

/// Files were let go on the bar: onto the shelf. What to say about it.
pub fn keep(paths: &[std::path::PathBuf]) -> Thing {
    let mut items = shelf::load();
    let n = shelf::add(&mut items, paths, now::unix());
    let text = match (n, shelf::save(&items)) {
        (0, _) => "Those files aren’t there".into(),
        (_, Err(_)) => "Couldn’t save the shelf".into(),
        (1, _) => "1 file on the shelf".into(),
        (n, _) => format!("{n} files on the shelf"),
    };
    Thing { what: What::Kept, text, percent: None }
}

/// "Mathematics in 5 min", for a class with reminders on.
pub fn class_soon(at: NaiveDateTime) -> Option<String> {
    let u = ctx::upcoming(at, 1).into_iter().find(|u| u.reminders && u.start > at)?;
    let left = (u.start - at).num_seconds();
    (left <= SOON).then(|| format!("{} in {}", u.session, now::span(left)))
}

pub fn transfers() -> Vec<Thing> {
    now::transfers()
        .into_iter()
        .map(|t| Thing { what: What::Transfer, text: t.percent.map(|p| format!("{} {p}%", t.title)).unwrap_or(t.title), percent: t.percent })
        .collect()
}

/// The plans worth showing at `at`, and how long that stays true (None: until the list changes).
fn look(plans: &[Plan], at: i64) -> (Vec<Thing>, Option<i64>) {
    let mut out = vec![];
    let mut wait: Option<i64> = None;
    for p in plans {
        let left = p.left(at);
        let percent = Some((p.gone(at) * 100.0) as u8);
        let (thing, next) = if p.rang {
            let text = if p.timer() { format!("{}: time is up", p.text) } else { p.text.clone() };
            (Some(Thing { what: What::Rang, text, percent: None }), None)
        } else if p.paused.is_some() {
            (Some(Thing { what: What::Paused, text: format!("{} {}", p.text, now::countdown(left)), percent }), None)
        } else if p.timer() && left < 3600 {
            (Some(Thing { what: What::Timer, text: format!("{} {}", p.text, now::countdown(left)), percent }), Some(1))
        } else if p.timer() {
            // minutes are enough for a long one
            (Some(Thing { what: What::Timer, text: format!("{} {}", p.text, now::span(left)), percent }), Some((left - 1) % 60 + 1))
        } else if left <= SOON {
            (Some(Thing { what: What::Soon, text: format!("{} in {}", p.text, now::span(left)), percent: None }), Some(if left <= 60 { 1 } else { (left - 1) % 60 + 1 }))
        } else {
            // a look each minute: the clock doesn't run while the laptop sleeps
            (None, Some((left - SOON).min(60)))
        };
        out.extend(thing);
        wait = match (wait, next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    (out, wait)
}

/// Asleep while there's nothing to count down; the popup pokes the bar when the list changes.
pub fn spawn(tx: Sender<Msg>, poke: Receiver<()>, rings: bool, clock_format: String) {
    std::thread::spawn(move || loop {
        if rings {
            let rang = now::ring(now::unix());
            if !rang.is_empty() {
                volume::ring();
                // the other bars, and the Do not disturb of a focus that's over
                sys::poke_bar();
            }
            for p in &rang {
                tell(p, &clock_format);
            }
        }
        let (things, wait) = look(&now::load(), now::unix());
        if tx.send(Msg::Now(things)).is_err() {
            return;
        }
        let r = match wait {
            // on the second, so the countdown doesn't skip one
            Some(s) => {
                let part = chrono::Local::now().timestamp_subsec_millis().min(999) as u64;
                poke.recv_timeout(Duration::from_millis(s.max(1) as u64 * 1000 - part + 5))
            }
            None => poke.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        if r == Err(RecvTimeoutError::Disconnected) {
            return;
        }
    });
}

/// "Tea: time is up", with Done and 5 more minutes.
fn tell(p: &Plan, clock_format: &str) {
    let q = ctx::sh_quote;
    let today = ctx::now().date();
    let late = now::unix() - p.at > 90;
    let at = now::day_clock(now::local(p.at), today, clock_format);
    let title = if p.timer() { format!("{}: time is up", p.text) } else { p.text.clone() };
    let body = match (late, p.kind) {
        (true, _) => format!("It was for {at}"),
        (_, Kind::Reminder) => format!("Reminder for {at}"),
        (_, Kind::Focus) if p.quiet => "Notifications are back on".into(),
        _ => format!("Set for {}", now::span(p.at - p.set)),
    };
    let script = format!(
        "a=$(notify-send -a Now -i appointment-soon -h boolean:suppress-sound:true -t 60000 -A done=Done -A more='5 more min' --wait -- {} {}); case \"$a\" in done|more) dusk-pick now --mode \"$a\" --cmd {};; esac",
        q(&title),
        q(&body),
        p.id
    );
    sys::spawn(&format!("sh -c {}", q(&script)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_shows_what_matters() {
        let plan = |text: &str, kind: Kind, at: i64| Plan { text: text.into(), kind, at, set: 0, ..Plan::default() };
        let texts = |v: &[Plan], at: i64| {
            let (t, w) = look(v, at);
            (t.into_iter().map(|t| t.text).collect::<Vec<_>>(), w)
        };
        assert_eq!(texts(&[], 0), (vec![], None));
        assert_eq!(texts(&[plan("Tea", Kind::Timer, 300)], 48), (vec!["Tea 4:12".into()], Some(1)));
        assert_eq!(texts(&[plan("Film", Kind::Timer, 7230)], 0), (vec!["Film 2 h 1 min".into()], Some(30)));
        // a reminder shows five minutes before, and is looked at each minute until then
        assert_eq!(texts(&[plan("Call mum", Kind::Reminder, 5000)], 0), (vec![], Some(60)));
        assert_eq!(texts(&[plan("Call mum", Kind::Reminder, 5000)], 4710), (vec!["Call mum in 5 min".into()], Some(50)));
        let mut rang = plan("Tea", Kind::Timer, 300);
        rang.rang = true;
        assert_eq!(texts(&[rang], 900), (vec!["Tea: time is up".into()], None));

        let jobs = vec![Thing { what: What::Pkg, text: "obs".into(), percent: None }, Thing { what: What::Asking, text: "gimp".into(), percent: None }];
        let st = State { plans: look(&[plan("Tea", Kind::Timer, 300)], 0).0, jobs, ..State::default() };
        assert_eq!(most_urgent_first(&st).iter().map(|t| t.what).collect::<Vec<_>>(), [What::Asking, What::Timer, What::Pkg]);
    }
}
