//! Your day: the time in each app, told by your contexts. `mod+Shift+t`.
//!
//!   j k / ↑ ↓   move through the apps      h l / ← →   the day before, after
//!   Tab         today / 7 days             ⏎           (7 days) open that day     q Esc   close
//!
//! The bar counts it (dusk_core::day); this only reads.

use crate::{place, Args};
use chrono::{Datelike, Days, NaiveDate, Timelike};
use dusk_core::day::{self, Block, NORMAL};
use dusk_core::ui::{self, BtnKind, Kit, RowState, EDGE, FOOT, INSET, ROW, TABS, TOP};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Key, Keymap, Rect, Res, Xc};
use dusk_core::{ctx, glyphs, now, Config, Rgb};

const W: f64 = 520.0;
/// The ribbon, its hours, the contexts under it, and the list.
const RIBBON: f64 = 164.0;
const RIBBON_H: f64 = 28.0;
const LIST: f64 = 282.0;
const SHOWN: usize = 6;
const WEEK_H: f64 = 432.0;
const EMPTY_H: f64 = 372.0;
/// The 7 days: where the columns stand, and how tall the tallest is.
const BASE: f64 = 336.0;
const COL_H: f64 = 136.0;
const COL_X: f64 = 60.0;
const COL_STEP: f64 = 64.0;
const COL_W: f64 = 40.0;

const G_DAY: &str = "\u{f0150}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("h/l", "day before, after"), ("g/G", "first, last")]),
    ("Your day", &[("Tab", "one day, 7 days"), ("⏎", "open the day"), ("t", "today")]),
    ("Anywhere", ui::ANYWHERE),
];

struct St {
    today: NaiveDate,
    /// Seconds since 1970, now.
    now: i64,
    /// The last 8 days (the first only to compare with), each with its blocks.
    days: Vec<(NaiveDate, Vec<Block>)>,
    /// The day shown.
    at: usize,
    week: bool,
    sel: usize,
    top: usize,
    hover: Option<usize>,
    /// Counting is on.
    on: bool,
    note: Option<(String, Rgb)>,
    /// A context's colour, the same on every day.
    colours: Vec<(String, Rgb)>,
    fmt: String,
}

/// "5 h 21 min"
fn long(secs: i64) -> String {
    match (secs / 3600, secs / 60 % 60) {
        (0, 0) => "under a minute".into(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

fn total(b: &[Block]) -> i64 {
    b.iter().map(Block::secs).sum()
}

/// The time until `at` seconds after midnight.
fn by(d: NaiveDate, b: &[Block], at: i64) -> i64 {
    let end = day::midnight(d) + at;
    b.iter().map(|b| (b.to.min(end) - b.from).max(0)).sum()
}

/// "org.gnome.Nautilus" → "Nautilus", "dusk-notes" → "Notes"
fn name(class: &str) -> String {
    let c = class.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(class);
    let c = c.strip_prefix("dusk-").unwrap_or(c);
    ui::capital(&c.replace(['-', '_'], " "))
}

/// Normal in the accent, the others in their order in ~/Context, then any that are gone.
fn colours(p: &dusk_core::Palette, known: &[String], days: &[(NaiveDate, Vec<Block>)]) -> Vec<(String, Rgb)> {
    let mut names: Vec<String> = known.to_vec();
    for b in days.iter().flat_map(|d| &d.1) {
        if b.ctx != NORMAL && !names.contains(&b.ctx) {
            names.push(b.ctx.clone());
        }
    }
    let free: Vec<Rgb> = [p.teal, p.mauve, p.peach, p.green, p.pink, p.yellow, p.sky, p.blue].into_iter().filter(|c| *c != p.accent).collect();
    std::iter::once((NORMAL.to_string(), p.accent)).chain(names.into_iter().enumerate().map(|(i, n)| (n, free[i % free.len()]))).collect()
}

/// The hours the ribbon covers: from the first one used to the last, at least six.
fn hours(d: NaiveDate, blocks: &[Block], upto: Option<i64>) -> (i64, i64) {
    let m = day::midnight(d);
    let first = blocks.first().map_or(0, |b| (b.from - m).max(0) / 3600);
    let last = blocks.iter().map(|b| b.to).chain(upto).max().map_or(24, |t| (t - m + 3599) / 3600).clamp(1, 24);
    let last = last.max((first + 6).min(24));
    (first.min(last - 6).max(0), last)
}

impl St {
    fn blocks(&self) -> &[Block] {
        &self.days[self.at].1
    }
    fn apps(&self) -> Vec<(&str, i64)> {
        day::sum(self.blocks(), |b| &b.app).into_iter().filter(|(_, s)| *s >= 60).collect()
    }
    fn colour(&self, c: &str) -> Rgb {
        self.colours.iter().find(|(n, _)| n == c).map_or(self.colours[0].1, |c| c.1)
    }
    fn empty(&self) -> bool {
        self.days[1..].iter().all(|d| d.1.is_empty())
    }
    fn height(&self) -> f64 {
        if self.empty() {
            EMPTY_H
        } else if self.week {
            WEEK_H
        } else {
            LIST + self.apps().len().clamp(1, SHOWN) as f64 * ROW + 12.0 + FOOT
        }
    }
    fn select(&mut self, i: usize) {
        self.sel = i.min(self.apps().len().saturating_sub(1));
        self.top = self.top.min(self.sel).max((self.sel + 1).saturating_sub(SHOWN));
    }
    /// The day before (-1) or after; the oldest is only there to compare with.
    fn go(&mut self, by: isize) {
        self.at = self.at.saturating_add_signed(by).clamp(1, self.days.len() - 1);
        (self.sel, self.top, self.hover) = (0, 0, None);
    }
    fn day_name(&self, d: NaiveDate) -> String {
        match (self.today - d).num_days() {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            _ => d.format("%A").to_string(),
        }
    }
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St, h: f64) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, h);
    let d = st.days[st.at].0;
    let sub = if st.week && !st.empty() {
        let first = st.days[1].0;
        format!("{} to {}", first.format(if first.month() == st.today.month() { "%-d" } else { "%-d %B" }), st.today.format("%-d %B"))
    } else {
        d.format("%A %-d %B").to_string()
    };
    k.head(cr, W, G_DAY, p.accent, "Your day", &sub, if st.on { "" } else { "not counting" });
    if st.empty() {
        let cy = mid(h);
        let (title, why) = if st.on { ("Nothing counted yet", "Come back in a few minutes") } else { ("Screen time is off", "It counts the time in each app, only on this computer") };
        k.empty(cr, W, cy, G_DAY, title, why);
        if !st.on {
            k.btn(cr, Kit::empty_btn(W, cy), "Turn on", BtnKind::Main, false, false);
        }
        let (left, c) = st.note.clone().unwrap_or((if st.on { "Counting" } else { "Turn on counting" }.into(), p.accent));
        k.foot(cr, W, h, &left, c, if st.on { &[("?", "all keys")] } else { &[("⏎", "turn on"), ("?", "all keys")] });
        return Ok(());
    }
    let one = st.day_name(d);
    k.tabs(cr, EDGE, TOP, W - EDGE * 2.0, &[(&one, String::new()), ("7 days", String::new())], st.week as usize, None);
    if st.week {
        paint_week(cr, k, st, h)
    } else {
        paint_day(cr, k, st, h)
    }
}

fn paint_day(cr: &cairo::Context, k: &Kit, st: &St, h: f64) -> Res<()> {
    let p = &k.p;
    let (d, blocks) = &st.days[st.at];
    let all = total(blocks);
    k.n.draw(cr, &long(all), EDGE, 137.0, p.text);

    // a day that isn't over is compared with the other at the same time
    let today = *d == st.today;
    let until = if today { st.now - day::midnight(*d) } else { 48 * 3600 };
    let (pd, pb) = &st.days[st.at - 1];
    if !pb.is_empty() {
        let diff = all - by(*pd, pb, until);
        let than = if today { "than yesterday by now" } else { "than the day before" };
        let t = match diff.abs() / 60 {
            0..=4 => format!("about the same {}", than.replacen("than", "as", 1)),
            _ => format!("{} {} {than}", long(diff.abs()), if diff < 0 { "less" } else { "more" }),
        };
        k.right(cr, &t, W - EDGE, 137.0, k.quiet);
    }

    // the ribbon
    let w = W - EDGE * 2.0;
    let m = day::midnight(*d);
    let (from, to) = hours(*d, blocks, today.then_some(st.now));
    let px = |at: i64| EDGE + w * ((at - m) as f64 / 3600.0 - from as f64) / (to - from) as f64;
    fill_rounded(cr, EDGE, RIBBON, w, RIBBON_H, 6.0, k.card);
    cr.save()?;
    x::rounded(cr, EDGE, RIBBON, w, RIBBON_H, 6.0);
    cr.clip();
    for b in blocks {
        // neighbours of one context are one piece
        x::set(cr, st.colour(&b.ctx));
        let a = px(b.from).floor();
        cr.rectangle(a, RIBBON, (px(b.to).ceil() - a).max(1.0), RIBBON_H);
        cr.fill()?;
    }
    cr.restore()?;
    if today {
        fill_rounded(cr, (px(st.now) - 1.0).min(W - EDGE - 2.0), RIBBON - 6.0, 2.0, RIBBON_H + 12.0, 1.0, p.text);
    }
    let step = ((to - from) as f64 / 5.0).ceil() as i64;
    for t in (from..=to).step_by(step.max(1) as usize) {
        let label = hour(t, &st.fmt);
        let lw = k.s.measure(cr, &label).0;
        let x = if t == from { EDGE } else { (px(m + t * 3600) - lw / 2.0).min(W - EDGE - lw) };
        k.s.draw(cr, &label, x, 210.0, k.quiet);
    }

    legend(cr, k, st, 238.0, &day::sum(blocks, |b| &b.ctx), true);

    let apps = st.apps();
    k.caption_right(cr, W, 268.0, "Apps", &format!("{} used", apps.len()));
    if apps.is_empty() {
        k.f.draw(cr, "Nothing for longer than a minute", EDGE, LIST + ROW / 2.0, k.quiet);
    }
    let most = apps.first().map_or(1, |a| a.1);
    for (i, (app, secs)) in apps.iter().enumerate().skip(st.top).take(SHOWN) {
        let y = LIST + (i - st.top) as f64 * ROW;
        let row = RowState::of(i == st.sel, st.hover == Some(i));
        let bg = k.row(cr, INSET, y, W - INSET * 2.0, ROW, row);
        let cy = y + ROW / 2.0;
        let (g, c) = glyphs::app(app, p);
        k.circle(cr, (EDGE + 16.0, cy, 16.0), g, c, bg);
        let own: Vec<Block> = blocks.iter().filter(|b| b.app == *app).cloned().collect();
        let ctxs = day::sum(&own, |b| &b.ctx);
        let sub = if ctxs.len() == 1 { ctxs[0].0.to_string() } else { format!("mostly {}", ctxs[0].0) };
        k.two(cr, 64.0, cy, 176.0, &name(app), &sub, row);
        let bar = 160.0;
        fill_rounded(cr, 252.0, cy - 3.0, bar, 6.0, 3.0, if row == RowState::Lit { p.surface2 } else { p.surface1 });
        fill_rounded(cr, 252.0, cy - 3.0, (bar * *secs as f64 / most as f64).max(6.0), 6.0, 3.0, p.accent);
        k.right(cr, &long(*secs), W - EDGE, cy, k.quiet_on(row));
    }
    k.scroll(cr, W, LIST, SHOWN as f64 * ROW, st.top, SHOWN, apps.len());
    let left = match apps.get(st.sel) {
        Some((app, s)) => format!("{}, {} % of {}", name(app), (s * 100 + all / 2) / all.max(1), if today { "today" } else { "the day" }),
        None => st.day_name(*d),
    };
    k.foot(cr, W, h, &left, p.accent, &[("h/l", "day"), ("Tab", "7 days"), ("?", "all keys")]);
    Ok(())
}

/// The contexts with their colour, the most used first; as many as fit, then "+2".
fn legend(cr: &cairo::Context, k: &Kit, st: &St, cy: f64, sums: &[(&str, i64)], times: bool) {
    let mut x = EDGE;
    for (i, (c, secs)) in sums.iter().enumerate() {
        let time = if times { long(*secs) } else { String::new() };
        let w = 14.0 + k.sb.measure(cr, c).0 + if times { 6.0 + k.s.measure(cr, &time).0 } else { 0.0 };
        let rest = if i + 1 < sums.len() { 28.0 } else { 0.0 };
        if x + w + rest > W - EDGE && i > 0 {
            k.s.draw(cr, &format!("+{}", sums.len() - i), x, cy, k.quiet);
            return;
        }
        fill_rounded(cr, x, cy - 4.0, 8.0, 8.0, 2.0, st.colour(c));
        let t = x + 14.0 + k.sb.draw(cr, c, x + 14.0, cy, k.p.text);
        k.s.draw(cr, &time, t + 6.0, cy, k.quiet);
        x += w + 18.0;
    }
}

/// "8 AM" or "8:00"
fn hour(h: i64, fmt: &str) -> String {
    let t = chrono::NaiveTime::from_hms_opt(h as u32 % 24, 0, 0).unwrap_or_default();
    let c = now::clock(NaiveDate::default().and_time(t), fmt);
    if c.ends_with('M') { c.replacen(":00", "", 1) } else { format!("{}:00", t.hour()) }
}

fn paint_week(cr: &cairo::Context, k: &Kit, st: &St, h: f64) -> Res<()> {
    let p = &k.p;
    let days = &st.days[1..];
    let all: i64 = days.iter().map(|d| total(&d.1)).sum();
    let used = days.iter().filter(|d| !d.1.is_empty()).count().max(1) as i64;
    k.n.draw(cr, &long(all), EDGE, 137.0, p.text);
    k.right(cr, &format!("{} a day", long(all / used)), W - EDGE, 137.0, k.quiet);

    // lines at whole hours, at most four
    let most = days.iter().map(|d| total(&d.1)).max().unwrap_or(0).max(3600) as f64;
    let step = [1.0, 2.0, 3.0, 4.0, 6.0].into_iter().find(|s| most / 3600.0 / s <= 4.0).unwrap_or(6.0);
    let y = |secs: f64| BASE - COL_H * secs / most;
    let mut hr = step;
    while hr * 3600.0 <= most {
        let ly = y(hr * 3600.0).round();
        x::set(cr, k.card);
        cr.rectangle(48.0, ly, W - EDGE - 48.0, 1.0);
        cr.fill()?;
        k.s.draw(cr, &format!("{hr} h"), EDGE, ly, k.quiet);
        hr += step;
    }
    let mut every: Vec<Block> = vec![];
    for (i, (d, blocks)) in days.iter().enumerate() {
        let cx = COL_X + i as f64 * COL_STEP;
        let row = RowState::of(i + 1 == st.at, st.hover == Some(i));
        if row != RowState::Rest {
            fill_rounded(cr, cx - 8.0, 158.0, COL_W + 16.0, BASE + 26.0 - 158.0, 8.0, if row == RowState::Lit { p.surface0 } else { k.card });
        }
        let mut top = BASE;
        // in one order on every day, so the colours line up
        let sums = day::sum(blocks, |b| &b.ctx);
        for (c, colour) in st.colours.iter().rev() {
            let Some((_, secs)) = sums.iter().find(|s| s.0 == c) else { continue };
            let bh = COL_H * *secs as f64 / most;
            fill_rounded(cr, cx, top - bh, COL_W, (bh - 1.0).max(1.0), 3.0_f64.min(bh / 2.0), *colour);
            top -= bh;
        }
        let lit = row == RowState::Lit;
        let (f, c) = if lit { (&k.sb, p.text) } else { (&k.s, k.quiet) };
        k.centred(cr, f, &d.format("%a").to_string(), cx + COL_W / 2.0, BASE + 14.0, c);
        let t = total(blocks) / 60;
        if t > 0 {
            k.centred(cr, f, &format!("{}:{:02}", t / 60, t % 60), cx + COL_W / 2.0, top - 10.0, c);
        }
        every.extend(blocks.iter().cloned());
    }
    legend(cr, k, st, 376.0, &day::sum(&every, |b| &b.ctx), false);
    let (d, blocks) = &st.days[st.at];
    let left = if blocks.is_empty() { format!("{}: nothing", st.day_name(*d)) } else { format!("{}: {}", st.day_name(*d), long(total(blocks))) };
    k.foot(cr, W, h, &left, p.accent, &[("⏎", "open"), ("h/l", "day"), ("Tab", "one day"), ("?", "all keys")]);
    Ok(())
}

fn mid(h: f64) -> f64 {
    TOP + (h - TOP - FOOT) / 2.0 - 12.0
}

fn col_at(px: f64, py: f64) -> Option<usize> {
    let i = ((px - COL_X + 8.0) / COL_STEP).floor();
    ((TOP + TABS + 40.0..BASE + 28.0).contains(&py) && (0.0..7.0).contains(&i)).then_some(i as usize)
}

/// Count from now on (the bar looks at the setting once a minute).
fn turn_on(st: &mut St, k: &Kit) {
    let mut cfg = Config::load();
    cfg.panels.screen_time = true;
    match cfg.save() {
        Ok(()) => st.on = true,
        Err(e) => st.note = Some((format!("\u{f0026} Couldn’t save it: {e}"), k.p.red)),
    }
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let today = ctx::now().date();
    let days: Vec<(NaiveDate, Vec<Block>)> = (0..8).rev().filter_map(|n| today.checked_sub_days(Days::new(n))).map(|d| (d, day::load(d))).collect();
    let known: Vec<String> = ctx::contexts().into_iter().map(|c| c.name).collect();
    let mut st = St { today, now: now::unix(), at: days.len() - 1, week: false, sel: 0, top: 0, hover: None, on: cfg.panels.screen_time, note: None, colours: colours(&k.p, &known, &days), days, fmt: cfg.bar.clock_format.clone() };
    let mut h = st.height();
    let rect: Rect = place(&xc, args, W as u16, h as u16);
    let (win, gc) = xc.popup(rect, "dusk day")?;
    let keymap = Keymap::load(&xc)?;
    loop {
        // it grows and shrinks downwards, from where it opened
        if h != st.height() {
            h = st.height();
            xc.conn.configure_window(win, &ConfigureWindowAux::new().height(h as u32))?;
            let _ = xc.round_corners(win, W as u16, h as u16, 12);
        }
        let surf = x::new_surface(W as u16, h as u16);
        paint(&cairo::Context::new(&surf)?, &k, &st, h)?;
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        let Some(ev) = k.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        let last = st.days.len() - 1;
        match ev {
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                match key {
                    Key::Escape | Key::Char('q') => break,
                    Key::Char('c' | '[') if ctrl => break,
                    Key::Char('?') => k.open_help(&xc, win, "Your day", KEYS)?,
                    Key::Enter | Key::Char(' ') if st.empty() && !st.on => turn_on(&mut st, &k),
                    _ if st.empty() => {}
                    Key::Tab => (st.week, st.hover) = (!st.week, None),
                    Key::Char('h') | Key::Left => st.go(-1),
                    Key::Char('l') | Key::Right => st.go(1),
                    Key::Char('t') => {
                        st.week = false;
                        st.go(last as isize);
                    }
                    Key::Enter | Key::Char(' ') if st.week => st.week = false,
                    Key::Char('g') | Key::Home if st.week => st.go(-(last as isize)),
                    Key::Char('G') | Key::End if st.week => st.go(last as isize),
                    _ if st.week => {}
                    Key::Char('d') if ctrl => st.select(st.sel + SHOWN),
                    Key::Char('u') if ctrl => st.select(st.sel.saturating_sub(SHOWN)),
                    Key::Char('j') | Key::Down => st.select(st.sel + 1),
                    Key::Char('k') | Key::Up => st.select(st.sel.saturating_sub(1)),
                    Key::Char('g') | Key::Home => st.select(0),
                    Key::Char('G') | Key::End => st.select(usize::MAX),
                    _ => {}
                }
            }
            Event::ButtonPress(e) => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                if px < 0.0 || py < 0.0 || px > W || py > h {
                    break; // click outside closes
                }
                if st.empty() {
                    let (bx, by, bw, bh) = Kit::empty_btn(W, mid(h));
                    if e.detail == 1 && !st.on && (bx..bx + bw).contains(&px) && (by..by + bh).contains(&py) {
                        turn_on(&mut st, &k);
                    }
                    continue;
                }
                let on_list = !st.week && py >= LIST;
                match e.detail {
                    4 if on_list => st.select(st.sel.saturating_sub(1)),
                    5 if on_list => st.select(st.sel + 1),
                    4 => st.go(-1),
                    5 => st.go(1),
                    1 => {
                        if let Some(t) = Kit::tab_at(EDGE, TOP, W - EDGE * 2.0, 2, px, py) {
                            (st.week, st.hover) = (t == 1, None);
                        } else if st.week {
                            if let Some(i) = col_at(px, py) {
                                st.go(i as isize + 1 - st.at as isize);
                                st.week = false;
                            }
                        } else if let Some(i) = row_at(&st, px, py) {
                            st.select(i);
                        }
                    }
                    _ => {}
                }
            }
            Event::MotionNotify(e) if !st.empty() => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                st.hover = if st.week { col_at(px, py) } else { row_at(&st, px, py) };
            }
            _ => {}
        }
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    Ok(())
}

fn row_at(st: &St, px: f64, py: f64) -> Option<usize> {
    if !(INSET..W - INSET).contains(&px) || !(LIST..LIST + SHOWN as f64 * ROW).contains(&py) {
        return None;
    }
    let i = st.top + ((py - LIST) / ROW) as usize;
    (i < st.apps().len()).then_some(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> St {
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let mk = |d: NaiveDate, list: &[(i64, i64, &str, &str)]| -> Vec<Block> {
            let m = day::midnight(d);
            list.iter().map(|(a, b, app, c)| Block { from: m + a * 60, to: m + b * 60, app: (*app).into(), ctx: (*c).into() }).collect()
        };
        let mut days = vec![];
        for n in (0..8).rev() {
            let d = today - Days::new(n);
            days.push((d, match n {
                0 => mk(d, &[(510, 570, "firefox", "College"), (570, 595, "discord", NORMAL), (615, 685, "dusk-notes", "College"), (700, 760, "kitty", "Work"), (800, 840, "firefox", NORMAL), (850, 896, "kitty", "Work"), (912, 925, "mpv", NORMAL), (925, 932, "org.gnome.Nautilus", NORMAL), (932, 934, "gimp", NORMAL)]),
                3 => vec![],
                n => mk(d, &[(540, 600 + n as i64 * 12, "firefox", "College"), (760, 800 + n as i64 * 20, "kitty", "Work"), (1000, 1080 + n as i64 * 9, "mpv", NORMAL)]),
            }));
        }
        let p = Config::default().palette();
        St { today, now: day::midnight(today) + 984 * 60, at: 7, week: false, sel: 0, top: 0, hover: None, on: true, note: None, colours: colours(&p, &["College".into(), "Work".into()], &days), days, fmt: "%I:%M %p".into() }
    }

    #[test]
    fn the_numbers_add_up() {
        let mut st = sample();
        let all = total(st.blocks());
        assert_eq!(all, 323 * 60);
        assert_eq!((long(38 * 3600 + 120), long(30), name("dusk-notes")), ("38 h 2 min".into(), "under a minute".into(), "Notes".into()));
        assert_eq!(st.apps().iter().map(|a| a.1).sum::<i64>(), all);
        assert_eq!(day::sum(st.blocks(), |b| &b.ctx).iter().map(|a| a.1).sum::<i64>(), all);
        // only what was before that time of day
        let (d, b) = &st.days[7];
        assert_eq!(by(*d, b, 600 * 60), 85 * 60);
        assert_eq!(hours(*d, b, Some(st.now)), (8, 17));
        assert_eq!(hours(*d, &b[..1], None), (8, 14));
        // late at night there's still room for six hours
        let late = [Block { from: day::midnight(*d) + 23 * 3600, to: day::midnight(*d) + 24 * 3600, ..b[0].clone() }];
        assert_eq!(hours(*d, &late, None), (18, 24));
        // the days stop at both ends, the list too
        st.go(-99);
        assert_eq!(st.at, 1);
        st.go(99);
        st.select(usize::MAX);
        assert_eq!((st.at, st.sel, st.top), (7, 6, 1));
    }

    /// DUSK_DAY_PNG=dir cargo test -p dusk-pick day::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_DAY_PNG") else { return };
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let mut cfg = Config::load();
        for theme in ["manhattan", "mocha"] {
            cfg.theme = theme.into();
            let k = Kit::new(&cfg);
            let mut st = sample();
            st.colours = colours(&k.p, &["College".into(), "Work".into()], &st.days);
            let save = |st: &St, name: &str| {
                let h = st.height();
                let surf = x::new_surface(W as u16, h as u16);
                paint(&cairo::Context::new(&surf).unwrap(), &k, st, h).unwrap();
                surf.write_to_png(&mut std::fs::File::create(out.join(format!("{theme}-{name}.png"))).unwrap()).unwrap();
            };
            save(&st, "1-day");
            st.week = true;
            save(&st, "2-week");
            for d in &mut st.days {
                d.1.clear();
            }
            (st.week, st.on) = (false, false);
            save(&st, "3-off");
        }
    }
}
