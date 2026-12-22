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
    /// What follows the text and isn't cut with it: ": time is up", " in 5 min".
    pub tail: String,
    /// The short figure ("4:12", "62%"): bold in front of the text, alone on a chip.
    pub value: String,
    pub percent: Option<u8>,
    /// What rang: the plan its snooze button puts off.
    pub snooze: Option<u64>,
    /// The others of its kind it stands for ("+2").
    pub more: usize,
}

impl Thing {
    pub fn new(what: What, text: impl Into<String>) -> Thing {
        Thing { what, text: text.into(), tail: String::new(), value: String::new(), percent: None, snooze: None, more: 0 }
    }
}

pub fn most_urgent_first(st: &State) -> Vec<Thing> {
    let mut v: Vec<Thing> = st.shelf.iter().chain(&st.plans).chain(&st.jobs).cloned().collect();
    if let crate::CtxShow::Soon(name, tail) = &st.ctx {
        v.push(Thing { tail: tail.clone(), ..Thing::new(What::Class, name.clone()) });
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
    Thing::new(What::Kept, text)
}

/// "Mathematics" and " in 5 min", for a class with reminders on.
pub fn class_soon(at: NaiveDateTime) -> Option<(String, String)> {
    let u = ctx::upcoming(at, 1).into_iter().find(|u| u.reminders && u.start > at)?;
    let left = (u.start - at).num_seconds();
    (left <= SOON).then(|| (u.session, format!(" in {}", now::span(left))))
}

pub fn transfers() -> Vec<Thing> {
    now::transfers()
        .into_iter()
        .map(|t| Thing { value: t.percent.map(|p| format!("{p}%")).unwrap_or_default(), percent: t.percent, ..Thing::new(What::Transfer, t.title) })
        .collect()
}

/// The plans worth showing at `at`: one timer and one reminder, the most urgent, each counting the
/// others of its kind. And how long that stays true (None: until the list changes).
fn look(plans: &[Plan], at: i64) -> (Vec<Thing>, Option<i64>) {
    let (mut timer, mut reminder): (Option<Thing>, Option<Thing>) = (None, None);
    let mut wait: Option<i64> = None;
    for p in plans {
        let left = p.left(at);
        let percent = Some((p.gone(at) * 100.0) as u8);
        let (thing, next) = if p.rang {
            let tail = if p.timer() { ": time is up" } else { "" }.into();
            (Some(Thing { snooze: Some(p.id), tail, ..Thing::new(What::Rang, p.text.clone()) }), None)
        } else if p.paused.is_some() {
            (Some(Thing { value: now::countdown(left), percent, ..Thing::new(What::Paused, p.text.clone()) }), None)
        } else if p.timer() && left < 3600 {
            (Some(Thing { value: now::countdown(left), percent, ..Thing::new(What::Timer, p.text.clone()) }), Some(1))
        } else if p.timer() {
            // minutes are enough for a long one
            (Some(Thing { value: now::span(left), percent, ..Thing::new(What::Timer, p.text.clone()) }), Some((left - 1) % 60 + 1))
        } else if left <= SOON {
            (Some(Thing { tail: format!(" in {}", now::span(left)), ..Thing::new(What::Soon, p.text.clone()) }), Some(if left <= 60 { 1 } else { (left - 1) % 60 + 1 }))
        } else {
            // a look each minute: the clock doesn't run while the laptop sleeps
            (None, Some((left - SOON).min(60)))
        };
        if let Some(t) = thing {
            let shown = if p.timer() { &mut timer } else { &mut reminder };
            // the list is by time, so of two alike the first ends sooner
            *shown = Some(match shown.take() {
                Some(s) if s.what <= t.what => Thing { more: s.more + 1, ..s },
                s => Thing { more: s.map_or(0, |s| s.more + 1), ..t },
            });
        }
        wait = match (wait, next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    (timer.into_iter().chain(reminder).collect(), wait)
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
            (t.into_iter().map(|t| format!("{}{} {}", t.text, t.tail, t.value).trim_end().to_string()).collect::<Vec<_>>(), w)
        };
        assert_eq!(texts(&[], 0), (vec![], None));
        assert_eq!(texts(&[plan("Tea", Kind::Timer, 300)], 48), (vec!["Tea 4:12".into()], Some(1)));
        assert_eq!(texts(&[plan("Film", Kind::Timer, 7230)], 0), (vec!["Film 2 h 1 min".into()], Some(30)));
        // a reminder shows five minutes before, and is looked at each minute until then
        assert_eq!(texts(&[plan("Call mum", Kind::Reminder, 5000)], 0), (vec![], Some(60)));
        assert_eq!(texts(&[plan("Call mum", Kind::Reminder, 5000)], 4710), (vec!["Call mum in 5 min".into()], Some(50)));
        let mut rang = plan("Tea", Kind::Timer, 300);
        rang.rang = true;
        rang.id = 4;
        assert_eq!(look(&[rang.clone()], 900).0[0].snooze, Some(4));
        assert_eq!(texts(&[rang], 900), (vec!["Tea: time is up".into()], None));

        // one timer and one reminder, each counting the others: what rang, then what ends first,
        // then a paused one; a reminder that isn't due soon doesn't count
        let shown = |v: &[Plan]| look(v, 0).0.into_iter().map(|t| (t.text, t.more)).collect::<Vec<_>>();
        let paused = Plan { paused: Some(9), ..plan("Focus", Kind::Focus, 10) };
        let (tea, eggs) = (plan("Tea", Kind::Timer, 60), plan("Eggs", Kind::Timer, 90));
        let (mum, bins, later) = (plan("Call mum", Kind::Reminder, 100), plan("Bins", Kind::Reminder, 200), plan("Dentist", Kind::Reminder, 9000));
        let mut v = vec![paused, tea, eggs, mum, bins, later];
        assert_eq!(shown(&v), [("Tea".into(), 2), ("Call mum".into(), 1)]);
        v[2].rang = true;
        assert_eq!(shown(&v), [("Eggs".into(), 2), ("Call mum".into(), 1)]);

        let jobs = vec![Thing::new(What::Pkg, "obs"), Thing::new(What::Asking, "gimp")];
        let st = State { plans: look(&[plan("Tea", Kind::Timer, 300)], 0).0, jobs, ..State::default() };
        assert_eq!(most_urgent_first(&st).iter().map(|t| t.what).collect::<Vec<_>>(), [What::Asking, What::Timer, What::Pkg]);
    }
}
