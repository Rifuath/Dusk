//! Now: timers and reminders you write like you say them, with the files on their way, the
//! package job and today's classes in one list. From the bar's context pill or `mod+z`.
//!
//!   i           write one: "tea in 5 min", "call mum 6pm", "focus 25"     ⏎ add, Esc back
//!   j k / ↑ ↓   move          ⏎ / click   pause a timer, tick off a reminder, open the rest
//!   +           more time     x   stop it (u brings it back)              q Esc   close
//!   e           edit a timer or reminder
//!   1 2 3       on what rang: again in 5 min, in 1 hour, this time tomorrow
//!
//!   dusk-pick now --mode done|more --cmd ID      the buttons of its notification

use crate::{place, Args};
use chrono::{NaiveDateTime, Timelike};
use dusk_core::ctx::{self, Upcoming};
use dusk_core::now::{self, Kind, Plan, Transfer};
use dusk_core::ui::{self, BtnKind, FieldState, Kit, Moment, RowState, EDGE, FIELD, FOOT, HERO, INSET, ROW, ROW1, STRIP, TOP};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Rgb};
use dusk_pkg::Job;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

const W: f64 = 440.0;
/// The list starts here, under the field and the day strip.
const LIST: f64 = TOP + FIELD + 8.0 + STRIP + 8.0;
/// Snoozing what rang, keys 1 2 3: (the button, how long, how it's said).
const SNOOZE: [(&str, i64, &str); 3] = [("5 min", 5 * 60, "in 5 min"), ("1 hour", 3600, "in 1 hour"), ("Tomorrow", 24 * 3600, "this time tomorrow")];
/// The buttons of the card for what rang: (its key, what it says). Enter's has no key.
const BUTTONS: [(&str, &str); 4] = [("1", SNOOZE[0].0), ("2", SNOOZE[1].0), ("3", SNOOZE[2].0), ("", "Done")];
/// Writing again what's there: the field and what was understood.
const EDIT_H: f64 = 188.0 + 12.0 + FOOT;
const EMPTY_H: f64 = 372.0;
const WRITE_H: f64 = 226.0 + 4.0 * ROW1 + 12.0 + FOOT;

const G_TIMER: &str = "\u{f051b}";
const G_BELL: &str = "\u{f009a}";
const G_FOCUS: &str = "\u{f0594}";
const G_PAUSE: &str = "\u{f03e4}";
const G_SEND: &str = "\u{f048a}";
const G_PKG: &str = "\u{f03d6}";
const G_SCHOOL: &str = "\u{f0474}";
const G_DAY: &str = "\u{f00ed}";
const G_ADD: &str = "\u{f0415}";
const G_EDIT: &str = "\u{f03eb}";

const HINT: &str = "tea in 5 min, call mum 6pm";
const EXAMPLES: [(&str, &str, &str); 4] = [(G_TIMER, "tea in 5 min", "timer"), (G_DAY, "dentist tomorrow 9:30", "reminder"), (G_FOCUS, "focus 25", "timer, no alerts"), (G_BELL, "report friday", "reminder, 9 in the morning")];

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("1-9", "that one")]),
    ("Now", &[("i", "add one"), ("⏎", "pause, tick off, open"), ("e", "edit it"), ("+", "more time"), ("1-3", "snooze what rang"), ("x", "stop it"), ("u", "bring it back")]),
    ("Anywhere", ui::ANYWHERE),
];

#[derive(Clone)]
enum Item {
    Plan(Plan),
    Send(Transfer),
    Job(Box<Job>),
    Class(Upcoming),
}

impl Item {
    /// Enough to find it again after the list changed.
    fn key(&self) -> String {
        match self {
            Item::Plan(p) => format!("p{}", p.id),
            Item::Send(t) => format!("s{}", t.title),
            Item::Job(j) => format!("j{}", j.id),
            Item::Class(u) => format!("c{}{}", u.session, u.start),
        }
    }
    /// It has a clock or a progress line (counted as running).
    fn running(&self) -> bool {
        match self {
            Item::Plan(p) => p.timer() || p.rang,
            Item::Class(_) => false,
            _ => true,
        }
    }
}

struct St {
    items: Vec<Item>,
    classes: Vec<Upcoming>,
    sel: usize,
    hover: Option<usize>,
    /// The hero card's button under the pointer.
    hot: Option<usize>,
    /// What you're writing, while you are.
    write: Option<String>,
    /// The plan you're writing again, and its line as it was.
    edit: Option<(u64, String)>,
    /// Pressed x on this package job once.
    armed: Option<u64>,
    note: Option<(String, Rgb)>,
    /// Taken off just now: u brings it back.
    gone: Option<Plan>,
    /// Pixels scrolled, when there's more than fits.
    scroll: f64,
    now: i64,
    fmt: String,
}

/// The order of the list: what's due, then timers, what's on its way, and later today and on.
fn arrange(plans: Vec<Plan>, sends: Vec<Transfer>, job: Option<Job>, classes: &[Upcoming]) -> Vec<Item> {
    let (mut first, rest): (Vec<Plan>, Vec<Plan>) = plans.into_iter().partition(|p| p.rang || p.timer());
    first.sort_by_key(|p| (!p.rang, p.paused.is_some(), p.at));
    let mut later: Vec<(chrono::NaiveDateTime, Item)> = rest.into_iter().map(|p| (now::local(p.at), Item::Plan(p))).collect();
    later.extend(classes.iter().map(|u| (u.start, Item::Class(u.clone()))));
    later.sort_by_key(|(t, _)| *t);
    first.into_iter().map(Item::Plan).chain(sends.into_iter().map(Item::Send)).chain(job.map(|j| Item::Job(Box::new(j)))).chain(later.into_iter().map(|(_, i)| i)).collect()
}

/// Classes still to come today, or on now without their session.
fn classes_today() -> Vec<Upcoming> {
    let t = ctx::now();
    let on = ctx::active();
    ctx::upcoming(t, 1).into_iter().filter(|u| u.start.date() == t.date() && !on.as_ref().is_some_and(|a| a.context == u.ctx && a.session == u.session)).collect()
}

impl St {
    /// Read everything again, the cursor staying on what it was on.
    fn refresh(&mut self) {
        self.now = now::unix();
        let was = self.items.get(self.sel).map(Item::key);
        self.items = arrange(now::load(), now::transfers(), dusk_pkg::current(), &self.classes);
        self.sel = was.and_then(|k| self.items.iter().position(|i| i.key() == k)).unwrap_or(self.sel).min(self.items.len().saturating_sub(1));
    }

    fn go_to(&mut self, id: u64) {
        self.refresh();
        if let Some(i) = self.items.iter().position(|i| matches!(i, Item::Plan(p) if p.id == id)) {
            self.sel = i;
        }
    }

    /// What rang, when it's first: it gets the hero card.
    fn hero(&self) -> Option<&Plan> {
        match self.items.first() {
            Some(Item::Plan(p)) if p.rang => Some(p),
            _ => None,
        }
    }

    /// Each row's top and height, and the height of it all, from `LIST`.
    fn rows(&self) -> (Vec<(f64, f64)>, f64) {
        let mut y = 0.0;
        let mut out = vec![];
        for i in 0..self.items.len() {
            let (h, gap) = if i == 0 && self.hero().is_some() { (HERO, 8.0) } else { (ROW, 4.0) };
            out.push((y, h));
            y += h + gap;
        }
        (out, y + 8.0)
    }

    fn height(&self, max: f64) -> f64 {
        if self.write.is_some() {
            if self.edit.is_some() {
                EDIT_H
            } else {
                WRITE_H
            }
        } else if self.items.is_empty() {
            EMPTY_H
        } else {
            (LIST + self.rows().1 + FOOT).min(max)
        }
    }

    /// Keep the lit row in sight.
    fn follow(&mut self, h: f64) {
        let (rows, total) = self.rows();
        let view = h - LIST - FOOT;
        if let Some((y, rh)) = rows.get(self.sel) {
            self.scroll = self.scroll.min(*y).max(y + rh + 8.0 - view);
        }
        self.scroll = self.scroll.clamp(0.0, (total - view).max(0.0));
    }

    fn row_at(&self, h: f64, x: f64, y: f64) -> Option<usize> {
        if !(LIST..h - FOOT).contains(&y) || !(INSET..W - INSET).contains(&x) {
            return None;
        }
        let y = y - LIST + self.scroll;
        self.rows().0.iter().position(|(ry, rh)| (*ry..ry + rh).contains(&y))
    }

    fn button_at(&self, h: f64, x: f64, y: f64) -> Option<usize> {
        self.hero()?;
        if !(LIST..h - FOOT).contains(&y) {
            return None;
        }
        let y = y - LIST + self.scroll;
        (0..BUTTONS.len()).find(|i| {
            let (bx, by, bw, bh) = Kit::hero_btn(W, 0.0, *i, BUTTONS.len());
            (bx..bx + bw).contains(&x) && (by..by + bh).contains(&y)
        })
    }

    /// The lit row, when it's one that rang.
    fn rung(&self) -> Option<&Plan> {
        match self.items.get(self.sel) {
            Some(Item::Plan(p)) if p.rang => Some(p),
            _ => None,
        }
    }

    /// The plan being written again, as it is now.
    fn edited(&self) -> Option<&Plan> {
        let id = self.edit.as_ref()?.0;
        self.items.iter().find_map(|i| match i {
            Item::Plan(p) if p.id == id => Some(p),
            _ => None,
        })
    }

    /// The day strip: what's gone by, today's plans and classes as dots, where now is, and the
    /// times under it. 8 to 8, wider for anything outside that.
    #[allow(clippy::type_complexity)]
    fn day(&self, k: &Kit) -> (Vec<(f64, f64, Rgb)>, Vec<(f64, Rgb)>, f64, Vec<String>) {
        let at = now::local(self.now);
        let hour = |t: NaiveDateTime| t.hour() as f64 + t.minute() as f64 / 60.0;
        let mut marks = vec![];
        for it in &self.items {
            match it {
                Item::Plan(p) if p.paused.is_none() && now::local(p.at).date() == at.date() => marks.push((hour(now::local(p.at)), describe(k, p, self.now, &self.fmt).1)),
                Item::Class(u) if u.start.date() == at.date() => marks.push((hour(u.start), k.p.teal)),
                _ => {}
            }
        }
        let lo = marks.iter().map(|m| m.0).chain([hour(at), 8.0]).fold(24.0, f64::min).floor();
        let hi = marks.iter().map(|m| m.0).chain([hour(at), 20.0]).fold(0.0, f64::max).ceil();
        // thirds of whole hours, so the four times under it are round
        let span = (((hi - lo) / 3.0).ceil() * 3.0).min(24.0);
        let lo = lo.min(24.0 - span);
        let share = |h: f64| (h - lo) / span;
        let labels = (0..4).map(|i| now::clock(at.date().and_hms_opt((lo + span / 3.0 * i as f64) as u32 % 24, 0, 0).unwrap_or(at), &self.fmt).replace(":00", "")).collect();
        (vec![(0.0, share(hour(at)), k.p.overlay0)], marks.into_iter().map(|(h, c)| (share(h), c)).collect(), share(hour(at)), labels)
    }

    /// The timeline's left column: the time today, else the day.
    fn when(&self, t: NaiveDateTime) -> String {
        let clock = now::clock(t, &self.fmt);
        match now::day_clock(t, now::local(self.now).date(), &self.fmt).strip_suffix(&clock).map(str::trim_end) {
            Some(day) if !day.is_empty() => day.into(),
            _ => clock,
        }
    }
}

/// How much `+` adds (minutes).
fn step(p: &Plan) -> i64 {
    match (p.rang, p.timer()) {
        (true, _) => 5,
        (_, true) => 1,
        _ => 10,
    }
}

/// What a plan looks like: icon, colour, the quiet line, the detail at the right.
fn describe(k: &Kit, p: &Plan, at: i64, fmt: &str) -> (&'static str, Rgb, String, String) {
    let today = now::local(at).date();
    let when = now::day_clock(now::local(p.at), today, fmt);
    match (p.rang, p.paused, p.kind) {
        (true, ..) => (G_BELL, k.p.peach, format!("It was for {when}"), "time is up".into()),
        (_, Some(_), _) => (G_PAUSE, k.p.subtext0, "Paused".into(), format!("{} left", now::countdown(p.left(at)))),
        (_, _, Kind::Reminder) => (G_BELL, k.p.peach, format!("Reminder · in {}", now::span(p.left(at))), when),
        (_, _, Kind::Focus) => (G_FOCUS, k.p.mauve, format!("No alerts until {when}"), format!("{} left", now::countdown(p.left(at)))),
        (_, _, Kind::Timer) => (G_TIMER, k.p.accent, format!("Ends at {when}"), format!("{} left", now::countdown(p.left(at)))),
    }
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St, h: f64) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, h);
    let running = st.items.iter().filter(|i| i.running()).count();
    let later = st.items.len() - running;
    let sub = match (running, later) {
        (0, 0) => "Nothing running".into(),
        (r, 0) => format!("{r} running"),
        (0, l) => format!("{l} later"),
        (r, l) => format!("{r} running, {l} later"),
    };
    let text = st.write.as_deref().unwrap_or("");
    let field = if st.edit.is_some() { G_EDIT } else { G_ADD };
    if let Some(old) = st.edited() {
        let title = match old.kind {
            Kind::Timer => "Edit timer",
            Kind::Reminder => "Edit reminder",
            Kind::Focus => "Edit focus",
        };
        let was = match old.paused {
            Some(left) => format!("Paused with {} left", now::countdown(left)),
            None => format!("Was {}", now::day_clock(now::local(old.at), now::local(st.now).date(), &st.fmt)),
        };
        k.head(cr, W, G_EDIT, p.accent, title, &was, "");
    } else {
        k.head(cr, W, G_TIMER, p.accent, "Now", &sub, &now::clock(now::local(st.now), &st.fmt));
    }
    k.field(cr, EDGE, TOP, W - EDGE * 2.0, field, text, HINT, if st.write.is_some() { FieldState::Typing } else { FieldState::Rest });

    if let Some(t) = &st.write {
        return paint_write(cr, k, st, t, h);
    }
    let kw = k.key_w(cr, "i");
    k.key(cr, W - EDGE - 14.0 - kw, TOP + FIELD / 2.0, "i");

    if st.items.is_empty() {
        let cy = empty_mid(h);
        k.empty(cr, W, cy, G_TIMER, "Nothing running", "Timers, reminders, transfers and installs show here");
        k.btn(cr, Kit::empty_btn(W, cy), "Add one", BtnKind::Main, false, false);
        let (note, c) = st.note.clone().unwrap_or(("Write “tea in 5 min”".into(), p.accent));
        let last = if st.gone.is_some() { ("u", "undo") } else { ("⏎", "add one") };
        k.foot(cr, W, h, &note, c, &[last, ("?", "all keys")]);
        return Ok(());
    }

    let (spans, dots, at, labels) = st.day(k);
    k.strip(cr, W, TOP + FIELD + 8.0, &spans, &dots, Some(at), &labels);

    let (rows, total) = st.rows();
    let hero = st.hero().is_some();
    cr.save()?;
    cr.rectangle(0.0, LIST - 4.0, W, h - FOOT - LIST + 4.0);
    cr.clip();
    cr.translate(0.0, LIST - st.scroll);
    for (i, (it, (y, _))) in st.items.iter().zip(&rows).enumerate() {
        if let (0, true, Item::Plan(pl)) = (i, hero, it) {
            let (icon, c, sub, _) = describe(k, pl, st.now, &st.fmt);
            k.hero(cr, W, *y, icon, c, Some(1.0), &pl.text, "Time is up", &sub, st.sel == 0);
            for (n, (key, label)) in BUTTONS.iter().enumerate() {
                let b = Kit::hero_btn(W, *y, n, BUTTONS.len());
                if key.is_empty() {
                    k.btn(cr, b, label, BtnKind::Main, st.hot == Some(n), false);
                } else {
                    k.btn(cr, b, "", BtnKind::Plain, st.hot == Some(n), false);
                    let cy = b.1 + b.3 / 2.0;
                    let kw = k.key(cr, b.0 + 8.0, cy, key);
                    k.centred(cr, &k.f, label, b.0 + (8.0 + kw + b.2) / 2.0, cy, p.text);
                }
            }
            continue;
        }
        let row = RowState::of(i == st.sel, st.hover == Some(i));
        let (time, icon, c, title, sub, value, frac) = match it {
            Item::Plan(pl) => {
                let (icon, c, sub, _) = describe(k, pl, st.now, &st.fmt);
                let due = now::local(pl.at);
                let today = due.date() == now::local(st.now).date();
                let (time, sub) = match (pl.rang, pl.paused) {
                    (true, _) => ("now".into(), sub),
                    (_, Some(_)) => ("paused".into(), sub),
                    // the column says which day, so the line says what time
                    _ if !today => (st.when(due), format!("{} · {sub}", now::clock(due, &st.fmt))),
                    _ => (st.when(due), sub),
                };
                let value = match (pl.rang, pl.timer()) {
                    (true, _) => ("time is up".into(), p.peach),
                    (_, true) => (now::countdown(pl.left(st.now)), p.text),
                    _ => (String::new(), p.text),
                };
                (time, icon, c, pl.text.clone(), sub, value, (pl.timer() && !pl.rang).then(|| pl.gone(st.now)))
            }
            Item::Send(t) => ("now".into(), G_SEND, p.sky, t.title.clone(), t.detail.clone(), (t.percent.map(|n| format!("{n} %")).unwrap_or_default(), p.text), t.percent.map(|n| n as f64 / 100.0)),
            Item::Job(j) => {
                let c = if j.question.is_some() { p.peach } else { p.green };
                let sub = if st.armed == Some(j.id) { "Stop it?".into() } else { j.stage_label() };
                ("now".into(), G_PKG, c, j.title(), sub, (j.percent.map(|n| format!("{n:.0} %")).unwrap_or_default(), p.text), j.percent.map(|n| n as f64 / 100.0))
            }
            Item::Class(u) => {
                let on = now::local(st.now) >= u.start;
                let sub = if on { format!("{} · on now", u.ctx) } else { u.ctx.clone() };
                let time = if on { "now".into() } else { st.when(u.start) };
                (time, G_SCHOOL, p.teal, u.session.clone(), sub, (String::new(), p.text), None)
            }
        };
        let m = Moment { time: &time, icon, c, frac, title: &title, sub: &sub, value: (&value.0, value.1) };
        k.moment(cr, W, *y, &m, row, (i == hero as usize, i + 1 == st.items.len()));
    }
    cr.restore()?;
    k.scroll_px(cr, W, LIST, h - FOOT - LIST, st.scroll, total);

    let more;
    let (left, c, mut keys): (String, Rgb, Vec<(&str, &str)>) = match &st.items[st.sel] {
        // what rang: the card shows its snooze keys, a row of the list can't
        Item::Plan(pl) if pl.rang => {
            let mut keys = vec![("⏎", "done"), ("x", "stop"), ("e", "edit")];
            if !(hero && st.sel == 0) {
                keys.push(("1-3", "snooze"));
            }
            (format!("Done with {}", pl.text), p.peach, keys)
        }
        Item::Plan(pl) => {
            more = format!("{} min", step(pl));
            let (say, key, c) = match (pl.paused, pl.kind) {
                (_, Kind::Reminder) => ("Tick off", "done", p.peach),
                (Some(_), _) => ("Go on with", "go on", p.accent),
                _ => ("Pause", "pause", p.accent),
            };
            (format!("{say} {}", pl.text), c, vec![("⏎", key), ("x", "stop"), ("e", "edit"), ("+", more.as_str())])
        }
        Item::Send(_) => ("Open LocalSend".into(), p.sky, vec![("⏎", "open")]),
        Item::Job(j) if st.armed == Some(j.id) => ("Press again to stop it".into(), p.red, vec![("x", "stop")]),
        Item::Job(_) => ("Open Packages".into(), p.green, vec![("⏎", "open"), ("x", "stop")]),
        Item::Class(u) => (format!("Start {}", u.session), p.teal, vec![("⏎", "start")]),
    };
    let (left, c) = match &st.note {
        Some(n) => {
            if st.gone.is_some() {
                keys = vec![("u", "undo")];
            }
            n.clone()
        }
        None => (left, c),
    };
    keys.push(("?", "all keys"));
    k.foot(cr, W, h, &left, c, &keys);
    Ok(())
}

fn empty_mid(h: f64) -> f64 {
    TOP + FIELD + (h - TOP - FIELD - FOOT) / 2.0 - 12.0
}

/// While you write: what was understood, and what else you can write.
fn paint_write(cr: &cairo::Context, k: &Kit, st: &St, t: &str, h: f64) -> Res<()> {
    let p = &k.p;
    k.card(cr, INSET, 124.0, W - INSET * 2.0, 64.0);
    let plan = now::parse(t, now::local(st.now));
    let cy = 156.0;
    match &plan {
        Some(pl) => {
            let (icon, c, _, when) = describe(k, pl, st.now, &st.fmt);
            k.circle(cr, (EDGE + 16.0, cy, 16.0), icon, c, k.card);
            let ends = now::day_clock(now::local(pl.at), now::local(st.now).date(), &st.fmt);
            let (sub, trail) = match pl.kind {
                Kind::Reminder => (format!("Reminder · {when}"), format!("in {}", now::span(pl.at - st.now))),
                Kind::Timer => (format!("Timer · until {ends}"), now::span(pl.at - pl.set)),
                Kind::Focus => (format!("Timer, no alerts · until {ends}"), now::span(pl.at - pl.set)),
            };
            let tw = k.right(cr, &trail, W - EDGE, cy, p.subtext0) + 12.0;
            k.two(cr, 64.0, cy, W - EDGE - 64.0 - tw, &pl.text, &sub, RowState::Rest);
        }
        None => {
            k.circle(cr, (EDGE + 16.0, cy, 16.0), G_DAY, k.quiet, k.card);
            k.two(cr, 64.0, cy, W - EDGE - 64.0, if t.trim().is_empty() { "What, and when?" } else { "When?" }, "A time, a day, or how long", RowState::Rest);
        }
    }
    let editing = st.edit.is_some();
    if !editing {
        k.caption(cr, EDGE, 212.0, "You can also write");
    }
    for (i, (icon, t, what)) in EXAMPLES.iter().enumerate().filter(|_| !editing) {
        let y = 226.0 + i as f64 * ROW1;
        let row = RowState::of(false, st.hover == Some(i));
        k.row(cr, INSET, y, W - INSET * 2.0, ROW1, row);
        let cy = y + ROW1 / 2.0;
        k.i.draw_centered(cr, icon, EDGE + 8.0, cy, k.quiet);
        k.one(cr, 48.0, cy, 220.0, t, row);
        k.right(cr, what, W - EDGE, cy, k.quiet_on(row));
    }
    let (left, c) = match (&st.note, &plan) {
        (Some(n), _) => n.clone(),
        (_, Some(pl)) if pl.kind == Kind::Reminder && editing => (format!("Saves for {}", at_day(pl, st).trim_start_matches("at ")), p.peach),
        (_, Some(pl)) if pl.kind == Kind::Reminder => (format!("Reminds you {}", at_day(pl, st)), p.peach),
        (_, Some(pl)) => (format!("{} {}", if editing { "Saves, over in" } else { "Starts" }, now::span(pl.at - pl.set)), p.accent),
        _ => ("No time in it yet".into(), p.subtext0),
    };
    k.foot(cr, W, h, &left, c, &[("⏎", if editing { "save" } else { "add" }), ("Esc", "back")]);
    Ok(())
}

/// "at 6:00 PM", "tomorrow 9:30"
fn at_day(p: &Plan, st: &St) -> String {
    let t = now::local(p.at);
    let today = now::local(st.now).date();
    let s = now::day_clock(t, today, &st.fmt);
    if t.date() == today {
        format!("at {s}")
    } else {
        s.replacen("Tomorrow", "tomorrow", 1)
    }
}

fn example_at(y: f64) -> Option<usize> {
    let i = ((y - 226.0) / ROW1).floor();
    (i >= 0.0 && (i as usize) < EXAMPLES.len()).then_some(i as usize)
}

/// Top left under (or over) the bar, where the context pill is.
fn place_left(xc: &Xc, cfg: &Config, h: f64) -> Rect {
    let mon = xc.primary_monitor();
    let gap = (cfg.i3.gaps as i32).max(6);
    let bar = cfg.bar.height as i32;
    let y = if cfg.bar.position == "bottom" { mon.y as i32 + mon.h as i32 - bar - gap - h as i32 } else { mon.y as i32 + bar + gap };
    Rect { x: (mon.x as i32 + gap) as i16, y: y as i16, w: W as u16, h: h as u16 }
}

/// Done or 5 more minutes, from the notification.
pub fn headless(args: &Args) -> Res<()> {
    let id: u64 = args.cmd.as_deref().unwrap_or("").parse().map_err(|_| "--cmd needs the timer's number")?;
    match args.mode.as_deref() {
        Some("done") => {
            now::remove(id)?;
        }
        Some("more") => now::more(id, 5 * 60)?,
        m => return Err(format!("unknown --mode {m:?} (done, more)").into()),
    }
    sys::poke_bar();
    Ok(())
}

/// Couldn't save: said at the bottom, in red.
fn failed(k: &Kit, e: std::io::Error) -> Option<(String, Rgb)> {
    Some((format!("\u{f0026} Couldn’t save it: {e}"), k.p.red))
}

/// Take a plan off the list, for `u` to bring back.
fn take_off(st: &mut St, k: &Kit, p: &Plan, said: &str) {
    match now::remove(p.id) {
        Ok(gone) => {
            st.note = Some((format!("{said} {}", p.text), k.p.subtext0));
            st.gone = gone;
            sys::poke_bar();
        }
        Err(e) => st.note = failed(k, e),
    }
}

/// `secs` more for a timer or reminder.
fn add_time(st: &mut St, k: &Kit, id: u64, secs: i64, said: String) {
    st.note = match now::more(id, secs) {
        Ok(()) => Some((said, k.p.accent)),
        Err(e) => failed(k, e),
    };
    sys::poke_bar();
}

/// Snooze number `n` (0, 1, 2) for what rang.
fn snooze(st: &mut St, k: &Kit, p: &Plan, n: usize) {
    let (_, secs, said) = SNOOZE[n];
    add_time(st, k, p.id, secs, format!("{}: again {said}", p.text));
}

/// Enter in the edit field: put the new line in the plan's place.
fn save_edit(st: &mut St, k: &Kit, text: &str, at: NaiveDateTime) {
    let Some((id, was)) = st.edit.clone() else { return };
    let Some(old) = st.edited() else {
        // done or stopped meanwhile (from its notification)
        (st.write, st.edit) = (None, None);
        return;
    };
    match now::rewritten(old, &was, text, at).map(|new| now::replace(id, new)) {
        Some(Ok(())) => {
            (st.write, st.edit) = (None, None);
            st.go_to(id);
            sys::poke_bar();
        }
        Some(Err(e)) => st.note = failed(k, e),
        None => st.note = Some(("Add a time: “6pm”, “in 5 min”, “friday”".into(), k.p.peach)),
    }
}

/// Enter on the lit row. A command to run once the popup is gone, or None to stay.
fn act(st: &mut St, k: &Kit) -> Option<String> {
    match st.items.get(st.sel).cloned()? {
        Item::Plan(p) if p.rang => take_off(st, k, &p, "Done:"),
        Item::Plan(p) if !p.timer() => take_off(st, k, &p, "Ticked off"),
        Item::Plan(p) => {
            if let Err(e) = now::edit(|v| v.iter_mut().filter(|q| q.id == p.id && !q.rang).for_each(|q| q.pause(now::unix()))) {
                st.note = failed(k, e);
            }
            sys::poke_bar();
        }
        Item::Send(_) => return Some("dusk-pick send".into()),
        Item::Job(_) => return Some("dusk-pick packages".into()),
        Item::Class(u) => return Some(format!("dusk-pick ctx --mode start --cmd {}", ctx::sh_quote(&format!("{}/{}", u.ctx, u.session)))),
    }
    None
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let xc = std::sync::Arc::new(xc);
    let k = Kit::new(cfg);
    let mut st = St { items: vec![], classes: classes_today(), sel: 0, hover: None, hot: None, write: None, edit: None, armed: None, note: None, gone: None, scroll: 0.0, now: 0, fmt: cfg.bar.clock_format.clone() };
    st.refresh();
    let max_h = (xc.primary_monitor().h as f64 * 0.75).floor();
    let mut h = st.height(max_h);
    let at = |h: f64| if args.x.is_some() { place(&xc, args, W as u16, h as u16) } else { place_left(&xc, cfg, h) };
    let (win, gc) = xc.popup(at(h), "dusk now")?;
    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel();
    {
        let xc = xc.clone();
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(e).is_err() {
                    break;
                }
            }
        });
    }
    let mut then: Option<String> = None;
    loop {
        // the popup fits what it shows
        let was = h;
        h = st.height(max_h);
        if h != was {
            let r = at(h);
            xc.conn.configure_window(win, &ConfigureWindowAux::new().y(r.y as i32).height(h as u32))?;
            // the rounded-corner mask was made for the old size
            let _ = xc.round_corners(win, W as u16, h as u16, 12);
        }
        let surf = x::new_surface(W as u16, h as u16);
        paint(&cairo::Context::new(&surf)?, &k, &st, h)?;
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;

        let ev = match rx.recv_timeout(Duration::from_millis(1005 - chrono::Local::now().timestamp_subsec_millis().min(999) as u64)) {
            Ok(e) => k.event(&xc, &keymap, e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        st.refresh();
        let Some(ev) = ev else { continue };
        let last = st.items.len().saturating_sub(1);
        match ev {
            Event::KeyPress(e) if st.write.is_some() => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                let text = st.write.get_or_insert_default();
                st.note = None;
                match key {
                    Key::Char('c') if ctrl => break,
                    Key::Escape => (st.write, st.edit) = (None, None),
                    Key::Char('[') if ctrl => (st.write, st.edit) = (None, None),
                    Key::Char('u') if ctrl => text.clear(),
                    Key::Char('w') if ctrl => {
                        let t = text.trim_end();
                        text.truncate(t.rfind(' ').map_or(0, |i| i + 1));
                    }
                    Key::Backspace => {
                        text.pop();
                    }
                    Key::Enter if st.edit.is_some() => {
                        let text = text.clone();
                        save_edit(&mut st, &k, &text, ctx::now());
                    }
                    Key::Enter => match now::parse(text, ctx::now()) {
                        Some(p) => match now::add(p) {
                            Ok(id) => {
                                st.write = None;
                                st.gone = None;
                                st.go_to(id);
                                sys::poke_bar();
                            }
                            Err(e) => st.note = failed(&k, e),
                        },
                        None => st.note = Some(("Add a time: “6pm”, “in 5 min”, “friday”".into(), k.p.peach)),
                    },
                    Key::Char(c) if !ctrl && text.chars().count() < 120 => text.push(c),
                    _ => {}
                }
            }
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                let armed = st.armed.take();
                let gone = st.gone.take();
                st.note = None;
                match key {
                    Key::Char('c' | '[') if ctrl => break,
                    Key::Escape if armed.is_some() => {}
                    Key::Escape | Key::Char('q') => break,
                    Key::Char('?') => {
                        st.gone = gone;
                        k.open_help(&xc, win, "Now", KEYS)?
                    }
                    Key::Char('i' | 'a' | '/') => {
                        st.write = Some(String::new());
                        st.hover = None;
                    }
                    Key::Enter | Key::Char(' ') if st.items.is_empty() => st.write = Some(String::new()),
                    Key::Char('d') if ctrl => st.sel = (st.sel + 5).min(last),
                    Key::Char('u') if ctrl => st.sel = st.sel.saturating_sub(5),
                    Key::Down | Key::Char('j') | Key::Tab => st.sel = (st.sel + 1).min(last),
                    Key::Up | Key::Char('k') => st.sel = st.sel.saturating_sub(1),
                    Key::Char('g') | Key::Home => st.sel = 0,
                    Key::Char('G') | Key::End => st.sel = last,
                    Key::Char(d @ '1'..='3') if st.rung().is_some() => {
                        if let Some(p) = st.rung().cloned() {
                            snooze(&mut st, &k, &p, d as usize - '1' as usize);
                        }
                    }
                    Key::Char(d @ '1'..='9') if (d as usize - '1' as usize) <= last => st.sel = d as usize - '1' as usize,
                    Key::Char('e') => {
                        if let Some(Item::Plan(p)) = st.items.get(st.sel).cloned() {
                            let line = now::written(&p, now::unix(), &st.fmt);
                            st.write = Some(line.clone());
                            st.edit = Some((p.id, line));
                            st.hover = None;
                        }
                    }
                    Key::Enter | Key::Char(' ' | 'l' | 'o') | Key::Right => {
                        then = act(&mut st, &k);
                        if then.is_some() {
                            break;
                        }
                    }
                    Key::Char('+' | '=') => {
                        if let Some(Item::Plan(p)) = st.items.get(st.sel).cloned() {
                            let mins = step(&p);
                            add_time(&mut st, &k, p.id, mins * 60, format!("{mins} min more for {}", p.text));
                        }
                    }
                    Key::Char('x') | Key::Delete => match st.items.get(st.sel).cloned() {
                        Some(Item::Plan(p)) => take_off(&mut st, &k, &p, "Stopped"),
                        Some(Item::Job(j)) if !j.can_stop() => st.note = Some(("It’s installing: it can’t stop halfway".into(), k.p.peach)),
                        Some(Item::Job(j)) if armed == Some(j.id) => {
                            dusk_pkg::cancel(j.id);
                            st.note = Some(("Stopping…".into(), k.p.subtext0));
                        }
                        Some(Item::Job(j)) => st.armed = Some(j.id),
                        Some(Item::Send(_)) => st.note = Some(("The other device can stop it".into(), k.p.peach)),
                        Some(Item::Class(_)) => st.note = Some(("Its schedule is in Contexts".into(), k.p.peach)),
                        None => {}
                    },
                    Key::Char('u') => {
                        if let Some(p) = gone {
                            match now::add(p) {
                                Ok(id) => {
                                    st.go_to(id);
                                    sys::poke_bar();
                                }
                                Err(e) => st.note = failed(&k, e),
                            }
                        }
                    }
                    _ => st.gone = gone,
                }
            }
            Event::ButtonPress(e) => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                if px < 0.0 || py < 0.0 || px > W || py > h {
                    break; // click outside closes
                }
                let on_field = (TOP..TOP + FIELD).contains(&py);
                match e.detail {
                    4 => st.sel = st.sel.saturating_sub(1),
                    5 => st.sel = (st.sel + 1).min(last),
                    1 if st.write.is_some() => {
                        if let Some(i) = example_at(py).filter(|_| st.edit.is_none()) {
                            st.write = Some(EXAMPLES[i].1.into());
                        }
                    }
                    1 if on_field => st.write = Some(String::new()),
                    1 if st.items.is_empty() => {
                        let (bx, by, bw, bh) = Kit::empty_btn(W, empty_mid(h));
                        if (bx..bx + bw).contains(&px) && (by..by + bh).contains(&py) {
                            st.write = Some(String::new());
                        }
                    }
                    1 if st.button_at(h, px, py).is_some() => {
                        st.sel = 0;
                        (st.note, st.gone, st.armed) = (None, None, None);
                        match (st.button_at(h, px, py), st.hero().cloned()) {
                            (Some(n), Some(p)) if n < SNOOZE.len() => snooze(&mut st, &k, &p, n),
                            _ => then = act(&mut st, &k),
                        }
                    }
                    1 | 3 => {
                        if let Some(i) = st.row_at(h, px, py) {
                            st.sel = i;
                            (st.note, st.gone, st.armed) = (None, None, None);
                            // the card's body only lights it: its buttons do things
                            if e.detail == 1 && !(i == 0 && st.hero().is_some()) {
                                then = act(&mut st, &k);
                                if then.is_some() {
                                    break;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::MotionNotify(e) => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                st.hover = if st.write.is_some() { example_at(py).filter(|_| st.edit.is_none()) } else { st.row_at(h, px, py) };
                st.hot = if st.write.is_some() { None } else { st.button_at(h, px, py) };
            }
            _ => {}
        }
        st.refresh();
        st.follow(st.height(max_h));
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if let Some(c) = then {
        sys::spawn(&c);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> St {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(16, 24, 0).unwrap();
        let plans: Vec<Plan> = ["call mum 6pm", "dentist tomorrow 9:30", "tea in 5 min", "focus 25"].iter().enumerate().map(|(i, s)| Plan { id: i as u64 + 1, ..now::parse(s, t).unwrap() }).collect();
        let mut job = Job::new("install", vec!["obs-studio".into()], false);
        job.stage = "download".into();
        job.percent = Some(42.0);
        let class = Upcoming { start: t + chrono::Duration::hours(3), end: t + chrono::Duration::hours(4), ctx: "College".into(), session: "Academic Writing".into(), icon: String::new(), reminders: true };
        let send = Transfer { title: "3 photos to Pixel 8".into(), detail: "2 of 3 · beach.jpg".into(), percent: Some(62), receiving: false };
        let now = plans[0].set + 48;
        let mut st = St { items: vec![], classes: vec![class], sel: 0, hover: None, hot: None, write: None, edit: None, armed: None, note: None, gone: None, scroll: 0.0, now, fmt: "%I:%M %p".into() };
        st.items = arrange(plans, vec![send], Some(job), &st.classes);
        st
    }

    #[test]
    fn in_order() {
        let st = sample();
        let names: Vec<String> = st.items.iter().map(|i| match i {
            Item::Plan(p) => p.text.clone(),
            Item::Send(t) => t.title.clone(),
            Item::Job(j) => j.pkgs[0].clone(),
            Item::Class(u) => u.session.clone(),
        }).collect();
        assert_eq!(names, ["Tea", "Focus", "3 photos to Pixel 8", "obs-studio", "Call mum", "Academic Writing", "Dentist"]);
        // each row is found where it's drawn
        let h = st.height(2000.0);
        for (i, (y, rh)) in st.rows().0.iter().enumerate() {
            assert_eq!(st.row_at(h, 100.0, LIST + y + rh / 2.0), Some(i));
        }
        assert_eq!(st.row_at(h, 100.0, h - 10.0), None);
    }

    #[test]
    fn the_lit_row_stays_in_sight() {
        let mut st = sample();
        let h = 300.0;
        for sel in [6, 3, 0] {
            st.sel = sel;
            st.follow(h);
            let (y, rh) = st.rows().0[sel];
            assert!(y >= st.scroll && y + rh <= st.scroll + h - LIST - FOOT, "{sel}");
        }
        assert_eq!(st.scroll, 0.0);
    }

    #[test]
    fn what_rang_gets_a_card() {
        let mut st = sample();
        assert_eq!(st.button_at(2000.0, 100.0, LIST + 120.0), None);
        if let Item::Plan(p) = &mut st.items[0] {
            p.rang = true;
        }
        let h = st.height(2000.0);
        assert_eq!(st.rows().0[0], (0.0, HERO));
        for n in 0..BUTTONS.len() {
            let (x, y, w, bh) = Kit::hero_btn(W, LIST, n, BUTTONS.len());
            assert_eq!(st.button_at(h, x + w / 2.0, y + bh / 2.0), Some(n));
        }
        assert_eq!(st.button_at(h, 100.0, LIST + 20.0), None);
    }

    /// DUSK_NOW_PNG=dir cargo test -p dusk-pick now::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_NOW_PNG") else { return };
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let mut cfg = Config::load();
        for theme in ["manhattan", "mocha"] {
            cfg.theme = theme.into();
            let k = Kit::new(&cfg);
            let save = |st: &St, name: &str, max: f64| {
                let h = st.height(max);
                let surf = x::new_surface(W as u16, h as u16);
                paint(&cairo::Context::new(&surf).unwrap(), &k, st, h).unwrap();
                surf.write_to_png(&mut std::fs::File::create(out.join(format!("{theme}-{name}.png"))).unwrap()).unwrap();
            };
            let mut st = sample();
            save(&st, "1-list", 2000.0);
            if let Item::Plan(p) = &mut st.items[0] {
                p.rang = true;
            }
            if let Item::Plan(p) = &mut st.items[1] {
                p.pause(p.set + 60);
            }
            save(&st, "2-due", 2000.0);
            st.write = Some("call mum 6pm".into());
            save(&st, "3-write", 2000.0);
            st.write = Some(String::new());
            save(&st, "4-write-empty", 2000.0);
            st.write = None;
            st.sel = 6;
            st.follow(400.0);
            save(&st, "5-scrolled", 400.0);
            st.sel = 4;
            let line = now::written(match &st.items[4] { Item::Plan(p) => p, _ => panic!("a plan") }, st.now, &st.fmt);
            st.edit = Some((match &st.items[4] { Item::Plan(p) => p.id, _ => 0 }, line.clone()));
            st.write = Some(line);
            save(&st, "7-edit", 2000.0);
            (st.write, st.edit) = (None, None);
            st.items.clear();
            save(&st, "6-empty", 2000.0);
        }
    }
}
