//! The parts every Dusk popup is put together from (the "v2" look): one frame, one header,
//! one row, one button, one field, one key line. A popup draws itself with a `Kit` and keeps
//! only what's its own.
//!
//! The grid: everything you can read starts and ends `EDGE` px inside the popup. Rows and
//! cards are `INSET` px inside it and hold their contents 12 px further in, so they land on
//! the same line.

use crate::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use crate::{groups, Config, Palette, Rgb};
use cairo::Context;
use std::cell::{Cell, RefCell};
use std::f64::consts::{PI, TAU};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{ButtonPressEvent, ConnectionExt as _, CreateGCAux, KeyPressEvent, BUTTON_PRESS_EVENT, KEY_PRESS_EVENT};
use x11rb::protocol::Event;

/// Where text, buttons, fields and tiles start and end.
pub const EDGE: f64 = 20.0;
/// Where the fills of rows and cards start and end.
pub const INSET: f64 = 8.0;
/// The body starts here, under the header.
pub const TOP: f64 = 76.0;
/// The key line at the bottom.
pub const FOOT: f64 = 40.0;
/// A row of two lines, a row of one.
pub const ROW: f64 = 48.0;
pub const ROW1: f64 = 36.0;
pub const BTN: f64 = 36.0;
pub const FIELD: f64 = 36.0;
pub const TABS: f64 = 32.0;
pub const RADIUS: f64 = 12.0;
/// A day strip, a hero card.
pub const STRIP: f64 = 52.0;
pub const HERO: f64 = 148.0;
/// Where a timeline's rail runs; its times end left of it.
const RAIL: f64 = 96.0;

pub const G_ENTER: &str = "\u{f0311}";
pub const G_SEARCH: &str = "\u{f0349}";
pub const G_CHECK: &str = "\u{f012c}";
pub const G_ALERT: &str = "\u{f0026}";
pub const G_MORE: &str = "\u{f0142}";
pub const G_KEYS: &str = "\u{f030c}";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RowState {
    Rest,
    Hover,
    Lit,
}

impl RowState {
    pub fn of(lit: bool, hover: bool) -> RowState {
        match (lit, hover) {
            (true, _) => RowState::Lit,
            (_, true) => RowState::Hover,
            _ => RowState::Rest,
        }
    }
    pub fn lit(self) -> bool {
        self == RowState::Lit
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BtnKind {
    /// The one accent button of a popup.
    Main,
    /// Think first (peach).
    Careful,
    /// Can't be undone (red).
    Danger,
    Plain,
    /// Nothing to do yet.
    Off,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FieldState {
    Rest,
    Typing,
    Checking,
    Wrong,
}

/// One line of a timeline: when, what, how far.
pub struct Moment<'a> {
    pub time: &'a str,
    pub icon: &'a str,
    pub c: Rgb,
    /// The share gone, when there is one: a ring round the icon.
    pub frac: Option<f64>,
    pub title: &'a str,
    pub sub: &'a str,
    /// At the right, and its colour.
    pub value: (&'a str, Rgb),
}

/// A ring of `track` with `frac` of it in `c`, from 12 o'clock.
pub fn arc(cr: &Context, (cx, cy, r): (f64, f64, f64), lw: f64, frac: Option<f64>, c: Rgb, track: Rgb) {
    cr.set_line_width(lw);
    x::set(cr, track);
    cr.new_sub_path();
    cr.arc(cx, cy, r, 0.0, TAU);
    let _ = cr.stroke();
    if let Some(f) = frac.filter(|f| *f > 0.0) {
        x::set(cr, c);
        cr.new_sub_path();
        cr.arc(cx, cy, r, -PI / 2.0, -PI / 2.0 + TAU * f.min(1.0));
        let _ = cr.stroke();
    }
}

/// A group of keys in the "all keys" popup: its name, then (key, what it does).
pub type Keys<'a> = (&'a str, &'a [(&'a str, &'a str)]);

/// Keys that work the same everywhere, the last column of "all keys".
pub const ANYWHERE: &[(&str, &str)] = &[("?", "this list"), ("Esc", "back, then close"), ("q", "close")];

pub struct Kit {
    pub p: Palette,
    /// Cards, tiles at rest, the tab strip, the key line, hover.
    pub card: Rgb,
    /// Quiet text; on a lit row use `quiet_lit`.
    pub quiet: Rgb,
    pub quiet_lit: Rgb,
    /// The five text sizes: body (and bold), small (and bold), title, number, hero.
    pub f: Font,
    pub b: Font,
    pub s: Font,
    pub sb: Font,
    pub t: Font,
    pub n: Font,
    pub hero: Font,
    /// Icons: in rows, in headers, in tiles.
    pub i: Font,
    pub ih: Font,
    pub it: Font,
    /// The keys of the key line as drawn last: (x, y, width, name). Clicking one presses it.
    chips: RefCell<Vec<(f64, f64, f64, String)>>,
    help: RefCell<Option<Help>>,
    /// The line of a grouped popup: how wide and in what outline its frame was drawn last, where
    /// its names are (from, to), and the one under the pointer.
    framed: Cell<(f64, Rgb)>,
    names: RefCell<Vec<(f64, f64)>>,
    over: Cell<Option<usize>>,
    /// The popup has been on the screen.
    shown: Cell<bool>,
}

/// "All keys", while it's open.
struct Help {
    win: u32,
    gc: u32,
    /// The popup it belongs to.
    of: u32,
    name: &'static str,
    groups: &'static [Keys<'static>],
    w: f64,
    h: f64,
}

/// A level on its way to where it was set: there in 100 ms, fast at first. With power saver on
/// it's there at once.
#[derive(Clone, Copy, Debug)]
pub struct Glide {
    from: f64,
    to: f64,
    since: Instant,
}

/// One frame of a 60 Hz screen.
pub const FRAME: Duration = Duration::from_millis(16);
const GLIDE: Duration = Duration::from_millis(100);

impl Glide {
    /// Resting at `v`.
    pub fn at(v: f64) -> Glide {
        Glide { from: v, to: v, since: Instant::now() }
    }

    /// Move to `v`, from wherever it is now.
    pub fn go(&mut self, v: f64) {
        let from = if x::still() || crate::gamma::saver_on() { v } else { self.now() };
        *self = Glide { from, to: v, since: Instant::now() };
    }

    /// The mouse holds it: be exactly at `v`, finishing the move to it if there's one.
    pub fn hold(&mut self, v: f64) {
        self.to = v;
    }

    /// Where it's going.
    pub fn to(&self) -> f64 {
        self.to
    }

    pub fn now(&self) -> f64 {
        self.after(self.since.elapsed())
    }

    fn after(&self, t: Duration) -> f64 {
        let left = 1.0 - (t.as_secs_f64() / GLIDE.as_secs_f64()).min(1.0);
        self.to + (self.from - self.to) * left.powi(3)
    }

    pub fn moving(&self) -> bool {
        self.from != self.to && self.since.elapsed() < GLIDE
    }
}

/// A speaker, `r` to each side, whose waves open with the level (`pct`): the inner one up to
/// 50 %, the outer one from there. `mute` (0–1) folds them in and draws a line across. `bg`:
/// what it lies on (the line's edge).
pub fn speaker(cr: &Context, (cx, cy, r): (f64, f64, f64), pct: f64, mute: f64, c: Rgb, bg: Rgb) {
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.scale(r, r);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    x::set(cr, c);
    cr.move_to(-0.92, -0.27);
    for (x, y) in [(-0.56, -0.27), (-0.14, -0.7), (-0.14, 0.7), (-0.56, 0.27), (-0.92, 0.27)] {
        cr.line_to(x, y);
    }
    cr.close_path();
    let _ = cr.fill_preserve();
    cr.set_line_width(0.14);
    let _ = cr.stroke();
    cr.set_line_width(0.19);
    for (i, radius) in [0.42, 0.84].into_iter().enumerate() {
        let open = (pct / 50.0 - i as f64).clamp(0.0, 1.0) * (1.0 - mute);
        if open > 0.02 {
            cr.arc(0.04, 0.0, radius, -0.9 * open, 0.9 * open);
            let _ = cr.stroke();
        }
    }
    if mute > 0.02 {
        let (from, to) = (-0.85, -0.85 + 1.7 * mute);
        for (w, c) in [(0.5, bg), (0.19, c)] {
            x::set(cr, c);
            cr.set_line_width(w);
            cr.move_to(from, from);
            cr.line_to(to, to);
            let _ = cr.stroke();
        }
    }
    let _ = cr.restore();
}

/// Wi-Fi's three arcs from `x` on, as `font` draws its Wi-Fi glyph: one is a weak
/// signal (0–100), two a fair one, three a strong one, and the others are dim. `locked`: a small
/// lock at the bottom right, for a network that asks for a password. `bg`: what it lies on.
pub fn wifi(cr: &Context, font: &Font, (x, cy): (f64, f64), signal: u8, locked: bool, c: Rgb, bg: Rgb) {
    let _ = cr.save();
    // the glyph's own grid: 24 to the font's size (points, at 96 dpi), the arcs around its tip
    let unit = font.desc.size() as f64 / pango::SCALE as f64 * 96.0 / 72.0 / 24.0;
    cr.translate(x.round() + 10.8 * unit, cy + 9.0 * unit);
    cr.scale(unit, unit);
    // up to -80 dBm is weak, from -67 dBm strong (NetworkManager's percent is 120 + dBm)
    let lit = match signal {
        0..=40 => 1,
        41..=52 => 2,
        _ => 3,
    };
    let (from, to) = (-PI / 2.0 - 0.6435, -PI / 2.0 + 0.6435);
    for (i, (inner, outer)) in [(0.0, 6.0), (9.0, 12.0), (15.0, 18.0)].into_iter().enumerate() {
        x::set(cr, if i < lit { c } else { c.mix(bg, 0.68) });
        cr.new_path();
        cr.arc(0.0, 0.0, outer, from, to);
        cr.arc_negative(0.0, 0.0, inner, to, from);
        cr.close_path();
        let _ = cr.fill();
    }
    if locked {
        // first a little wider in the background's colour, so it stands clear of the arcs
        for (edge, c) in [(1.6, bg), (0.0, c)] {
            x::set(cr, c);
            cr.set_line_width(1.8 + edge * 2.0);
            cr.new_path();
            cr.arc(9.5, -7.0, 2.7, PI, TAU);
            let _ = cr.stroke();
            fill_rounded(cr, 5.0 - edge, -7.0 - edge, 9.0 + edge * 2.0, 7.0 + edge * 2.0, 1.0, c);
        }
    }
    let _ = cr.restore();
}

/// A sun, `r` to each side: its rays grow with the brightness (`pct`), and it turns with it like
/// a gear, half a tooth for every 5 %.
pub fn sun(cr: &Context, (cx, cy, r): (f64, f64, f64), pct: f64, c: Rgb) {
    let _ = cr.save();
    cr.translate(cx, cy);
    cr.scale(r, r);
    x::set(cr, c);
    cr.arc(0.0, 0.0, 0.42, 0.0, TAU);
    let _ = cr.fill();
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_width(0.17);
    cr.rotate(pct / 5.0 * TAU / 16.0);
    for _ in 0..8 {
        cr.move_to(0.66, 0.0);
        cr.line_to(0.68 + 0.24 * (pct / 100.0).clamp(0.0, 1.0), 0.0);
        let _ = cr.stroke();
        cr.rotate(TAU / 8.0);
    }
    let _ = cr.restore();
}

impl Kit {
    pub fn new(cfg: &Config) -> Kit {
        Kit::with(cfg.palette(), &cfg.font)
    }

    pub fn with(p: Palette, font: &str) -> Kit {
        let f = Font::new(font);
        Kit {
            card: p.surface0.mix(p.base, 0.55),
            quiet: p.overlay2,
            quiet_lit: p.subtext0,
            b: f.bold(),
            s: f.sized(0.9),
            sb: f.sized(0.9).bold(),
            t: f.sized(1.111).bold(),
            n: f.sized(1.667).bold(),
            hero: f.sized(2.889).bold(),
            i: f.sized(1.25),
            ih: f.sized(1.35),
            it: f.sized(1.9),
            chips: RefCell::default(),
            help: RefCell::default(),
            framed: Cell::new((0.0, p.lavender)),
            names: RefCell::default(),
            over: Cell::default(),
            shown: Cell::default(),
            f,
            p,
        }
    }

    /// Text on a row: quiet, but readable on the lit fill.
    pub fn quiet_on(&self, st: RowState) -> Rgb {
        if st.lit() {
            self.quiet_lit
        } else {
            self.quiet
        }
    }

    // ------------------------------------------------------------ the frame

    /// Fill and outline of a popup.
    pub fn frame(&self, cr: &Context, w: f64, h: f64) {
        self.frame_in(cr, w, h, self.p.lavender);
    }

    /// The same with an outline of another colour (peach: it asks something).
    pub fn frame_in(&self, cr: &Context, w: f64, h: f64, c: Rgb) {
        x::set(cr, self.p.base);
        let _ = cr.paint();
        // a grouped popup goes on above its own picture, in its line
        let line = groups::open().map_or(0.0, |(g, _)| groups::line(g));
        if line > 0.0 {
            self.framed.set((w, c));
        }
        self.outline(cr, w, -line, h, c);
    }

    fn outline(&self, cr: &Context, w: f64, top: f64, bottom: f64, c: Rgb) {
        x::set(cr, if self.p.strong { c } else { c.mix(self.p.base, 0.35) });
        cr.set_line_width(1.5);
        x::rounded(cr, 0.75, top + 0.75, w - 1.5, bottom - top - 1.5, RADIUS - 0.75);
        let _ = cr.stroke();
    }

    // ------------------------------------------------------------ the line of its group

    /// The line on top of a grouped popup: its neighbours by name, itself lit, the keys that go
    /// from one to the next. A narrow one names only itself. Returns where each name is.
    pub fn draw_line(&self, cr: &Context, (w, c): (f64, Rgb), (g, at): (usize, usize), over: Option<usize>) -> Vec<(f64, f64)> {
        let (h, cy) = (groups::LINE, groups::LINE / 2.0 + 0.5);
        x::set(cr, self.card);
        let _ = cr.paint();
        // the outline ends in the popup's own picture
        self.outline(cr, w, 0.0, h * 3.0, c);
        let popups = groups::GROUPS[g].popups;
        let keys = "Ctrl+H/L";
        let end = w - 12.0 - self.key_w(cr, keys);
        let icon = 16.0;
        let wide = |i: usize, named: bool| 8.0 + icon + if named { 6.0 + self.sb.measure(cr, popups[i].name).0 } else { 0.0 } + 8.0;
        let all = 12.0 + (0..popups.len()).map(|i| wide(i, true) + 4.0).sum::<f64>() <= end;
        let mut x = 12.0;
        let mut spots = Vec::with_capacity(popups.len());
        for (i, p) in popups.iter().enumerate() {
            let (lit, named) = (i == at, all || i == at);
            let iw = wide(i, named);
            if lit || over == Some(i) {
                fill_rounded(cr, x, cy - 13.0, iw, 26.0, 6.0, if lit { self.p.surface1 } else { self.p.surface0 });
            }
            let ink = if lit { self.p.text } else if over == Some(i) { self.quiet_lit } else { self.quiet };
            self.f.draw_centered(cr, p.icon, x + 8.0 + icon / 2.0, cy, if lit { self.p.accent } else { ink });
            if named {
                (if lit { &self.sb } else { &self.s }).draw(cr, p.name, x + 8.0 + icon + 6.0, cy, ink);
            }
            spots.push((x, x + iw));
            x += iw + 4.0;
        }
        self.key(cr, end, cy, keys);
        spots
    }

    fn show_line(&self, xc: &Xc, at: (usize, usize)) -> Res<()> {
        let win = xc.grabbed.load(Relaxed);
        let framed = self.framed.get();
        if framed.0 < 1.0 {
            return Ok(());
        }
        let surf = x::new_surface(framed.0 as u16, groups::LINE as u16);
        self.names.replace(self.draw_line(&Context::new(&surf)?, framed, at, self.over.get()));
        let gc = xc.conn.generate_id()?;
        xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
        xc.put_surface_depth(win, gc, &surf, 0, 0, xc.depth)?;
        xc.conn.free_gc(gc)?;
        xc.conn.flush()?;
        Ok(())
    }

    /// The line on top of a grouped popup: draws it, follows the pointer over it, and goes to a
    /// neighbour by a click or Ctrl+H / Ctrl+L. The rest is the popup's, counted from its own
    /// picture, which starts under the line.
    pub fn on_line(&self, xc: &Xc, keymap: &Keymap, ev: Event) -> Option<Event> {
        let mut ev = xc.mine(ev)?;
        let win = xc.grabbed.load(Relaxed);
        if matches!(&ev, Event::Expose(e) if e.window == win) {
            if let Some(at) = groups::open() {
                let _ = self.show_line(xc, at);
            }
            // it's all there: now the popup it was opened from can go
            xc.arrived();
            // (the popup drew itself as it opened)
            if !self.shown.replace(true) {
                return None;
            }
        }
        let Some((g, at)) = groups::open() else { return Some(ev) };
        let n = groups::GROUPS[g].popups.len();
        let line = groups::line(g) as i16;
        let mut to = at;
        match &mut ev {
            Event::KeyPress(e) if line > 0 => match keymap.lookup(e.detail, e.state) {
                (Key::Char('l'), true) => to = (at + 1) % n,
                (Key::Char('h'), true) => to = (at + n - 1) % n,
                _ => {}
            },
            Event::MotionNotify(e) if e.event == win => {
                let over = self.name_at(e.event_x, e.event_y);
                if over != self.over.replace(over) {
                    let _ = self.show_line(xc, (g, at));
                }
                e.event_y -= line;
            }
            Event::ButtonPress(e) if e.event == win => {
                if (0..line).contains(&e.event_y) && e.event_x >= 0 && (e.event_x as f64) < self.framed.get().0 {
                    match (e.detail, self.name_at(e.event_x, e.event_y)) {
                        (1, Some(i)) if i != at => to = i,
                        _ => return None,
                    }
                }
                e.event_y -= line;
            }
            Event::ButtonRelease(e) if e.event == win => e.event_y -= line,
            _ => {}
        }
        if to != at {
            groups::go(groups::GROUPS[g].popups[to].kinds[0]);
            // a click outside it: every popup closes on that
            return Some(Event::ButtonPress(ButtonPressEvent { response_type: BUTTON_PRESS_EVENT, detail: 1, event: win, event_x: -1, event_y: -1, same_screen: true, ..Default::default() }));
        }
        Some(ev)
    }

    fn name_at(&self, x: i16, y: i16) -> Option<usize> {
        let x = x as f64;
        self.names.borrow().iter().position(|(a, b)| (0..groups::LINE as i16).contains(&y) && x >= *a && x < *b)
    }

    /// The soft circle an icon lies in, a tint of `c`. `bg`: what it lies on. Returns its fill.
    pub fn disc(&self, cr: &Context, (cx, cy, r): (f64, f64, f64), c: Rgb, bg: Rgb) -> Rgb {
        let fill = c.mix(bg, if bg == self.p.base { 0.8 } else { 0.78 });
        x::set(cr, fill);
        cr.arc(cx, cy, r, 0.0, TAU);
        let _ = cr.fill();
        fill
    }

    /// The same with an icon in it.
    pub fn circle(&self, cr: &Context, (cx, cy, r): (f64, f64, f64), icon: &str, c: Rgb, bg: Rgb) {
        self.disc(cr, (cx, cy, r), c, bg);
        let f = if r >= 21.0 {
            &self.it
        } else if r >= 18.0 {
            &self.ih
        } else {
            &self.i
        };
        f.draw_centered(cr, icon, cx, cy, c);
    }

    /// The same circle with a letter (your name, a login without an icon).
    pub fn letter(&self, cr: &Context, (cx, cy, r): (f64, f64, f64), of: &str, c: Rgb, bg: Rgb) {
        x::set(cr, c.mix(bg, if bg == self.p.base { 0.8 } else { 0.78 }));
        cr.arc(cx, cy, r, 0.0, TAU);
        let _ = cr.fill();
        let l: String = of.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
        (if r >= 18.0 { &self.t } else { &self.b }).draw_centered(cr, &l, cx, cy, c);
    }

    /// The header: an icon, the title, a quiet line, one fact at the right.
    pub fn head(&self, cr: &Context, w: f64, icon: &str, c: Rgb, title: &str, sub: &str, right: &str) {
        self.circle(cr, (40.0, 38.0, 20.0), icon, c, self.p.base);
        self.head_text(cr, w, title, sub, right);
    }

    /// The header's words alone (the popup draws its own circle).
    pub fn head_text(&self, cr: &Context, w: f64, title: &str, sub: &str, right: &str) {
        let mut max = w - 72.0 - EDGE;
        if !right.is_empty() {
            max -= self.right(cr, right, w - EDGE, 29.0, self.quiet) + 12.0;
        }
        self.t.draw_clipped(cr, title, 72.0, 29.0, max, self.p.text);
        self.s.draw_clipped(cr, sub, 72.0, 49.0, w - 72.0 - EDGE, self.quiet);
    }

    /// Small text ending at `x`. Returns its width.
    pub fn right(&self, cr: &Context, t: &str, x: f64, cy: f64, c: Rgb) -> f64 {
        let (tw, _) = self.s.measure(cr, t);
        self.s.draw(cr, t, x - tw, cy, c);
        tw
    }

    /// `t` in the middle of `cx`.
    pub fn centred(&self, cr: &Context, f: &Font, t: &str, cx: f64, cy: f64, c: Rgb) {
        let (tw, _) = f.measure(cr, t);
        f.draw(cr, t, cx - tw / 2.0, cy, c);
    }

    // ------------------------------------------------------------ the key line

    /// A key as it looks everywhere. Returns its width.
    pub fn key(&self, cr: &Context, x: f64, cy: f64, t: &str) -> f64 {
        let w = self.key_w(cr, t);
        fill_rounded(cr, x, cy - 9.0, w, 18.0, 5.0, self.p.surface1);
        if t == "⏎" {
            self.f.draw_centered(cr, G_ENTER, x + w / 2.0, cy, self.p.text);
        } else {
            let (tw, _) = self.s.measure(cr, t);
            self.s.draw(cr, t, x + (w - tw) / 2.0, cy, self.p.text);
        }
        w
    }

    pub fn key_w(&self, cr: &Context, t: &str) -> f64 {
        if t == "⏎" {
            18.0
        } else {
            (self.s.measure(cr, t).0 + 10.0).max(16.0)
        }
    }

    /// The key line: what will happen at the left, the keys at the right. A long message
    /// pushes keys out, the last one (`?`, or the way back) stays.
    pub fn foot(&self, cr: &Context, w: f64, h: f64, left: &str, c: Rgb, keys: &[(&str, &str)]) {
        self.foot_bar(cr, 0.0, w, h);
        self.foot_row(cr, EDGE, w, h, left, c, keys);
    }

    /// The same with a mode badge in front (NORMAL, SEARCH).
    pub fn foot_mode(&self, cr: &Context, w: f64, h: f64, (mode, mc): (&str, Rgb), left: &str, keys: &[(&str, &str)]) {
        self.foot_bar(cr, 0.0, w, h);
        let bw = self.badge(cr, EDGE, h - FOOT / 2.0, mode, mc);
        self.foot_row(cr, EDGE + bw + 12.0, w, h, left, self.p.subtext0, keys);
    }

    /// The strip itself, from `x` to the right edge.
    pub fn foot_bar(&self, cr: &Context, x0: f64, w: f64, h: f64) {
        self.chips.borrow_mut().clear();
        let (o, r) = (1.5, RADIUS - 1.5);
        let l = if x0 == 0.0 { o } else { x0 };
        x::set(cr, self.card);
        cr.new_path();
        cr.move_to(l, h - FOOT);
        cr.line_to(w - o, h - FOOT);
        cr.arc(w - o - r, h - o - r, r, 0.0, PI / 2.0);
        if x0 == 0.0 {
            cr.arc(o + r, h - o - r, r, PI / 2.0, PI);
        } else {
            cr.line_to(l, h - o);
        }
        cr.close_path();
        let _ = cr.fill();
    }

    /// Forget the keys drawn so far: an app window draws its key lines anew each frame.
    pub fn no_keys(&self) {
        self.chips.borrow_mut().clear();
    }

    pub fn foot_row(&self, cr: &Context, x: f64, w: f64, h: f64, left: &str, c: Rgb, keys: &[(&str, &str)]) {
        let cy = h - FOOT / 2.0;
        let wide = |k: &(&str, &str)| self.key_w(cr, k.0) + if k.1.is_empty() { 0.0 } else { 6.0 + self.s.measure(cr, k.1).0 };
        let f = if c == self.p.subtext0 || c == self.quiet { &self.s } else { &self.sb };
        let room = w - EDGE - x;
        let lw = f.measure(cr, left).0;
        let mut shown: Vec<&(&str, &str)> = keys.iter().collect();
        let total = |s: &[&(&str, &str)]| s.iter().map(|k| wide(k) + 12.0).sum::<f64>();
        while shown.len() > 1 && lw + total(&shown) > room {
            shown.remove(shown.len() - 2);
        }
        if shown.len() == 1 && lw + total(&shown) > room + 40.0 {
            shown.clear();
        }
        let mut kx = w - EDGE;
        for k in shown.iter().rev() {
            kx -= wide(k);
            let kw = self.key(cr, kx, cy, k.0);
            self.s.draw(cr, k.1, kx + kw + 6.0, cy, self.p.subtext0);
            self.chips.borrow_mut().push((kx - 4.0, cy, wide(k) + 8.0, k.0.to_string()));
            kx -= 12.0;
        }
        f.draw_clipped(cr, left, x, cy, (kx - x).max(0.0), c);
    }

    /// A click on a key of the key line becomes that key press; anything else stays as it is.
    pub fn clicks(&self, keymap: &Keymap, ev: Event) -> Event {
        let Event::ButtonPress(b) = &ev else { return ev };
        if b.detail != 1 {
            return ev;
        }
        let (x, y) = (b.event_x as f64, b.event_y as f64);
        let chips = self.chips.borrow();
        let Some((.., name)) = chips.iter().find(|(cx, cy, w, _)| x >= *cx && x < cx + w && (y - cy).abs() < FOOT / 2.0) else { return ev };
        let Some((code, state)) = keymap.code_of(name) else { return ev };
        Event::KeyPress(KeyPressEvent { response_type: KEY_PRESS_EVENT, detail: code, sequence: b.sequence, time: b.time, root: b.root, event: b.event, child: b.child, root_x: b.root_x, root_y: b.root_y, event_x: b.event_x, event_y: b.event_y, state: state.into(), same_screen: b.same_screen })
    }

    /// Every event of a popup goes through here first: clicks on the key line become keys, and
    /// while "all keys" is open it takes everything. None: nothing left for the popup to do.
    pub fn event(&self, xc: &Xc, keymap: &Keymap, ev: Event) -> Option<Event> {
        if let Event::KeyPress(e) = &ev {
            if xc.global_key(keymap, e.detail, e.state) {
                return None;
            }
        }
        // "all keys" has everything but the line's own picture
        let ev = if self.help.borrow().is_none() || matches!(ev, Event::Expose(_)) { self.on_line(xc, keymap, ev)? } else { ev };
        let Some(help) = self.help.borrow_mut().take() else { return Some(self.clicks(keymap, ev)) };
        let back = match &ev {
            Event::KeyPress(e) => match keymap.lookup(e.detail, e.state) {
                (Key::Escape | Key::Char('?' | 'q'), _) => None,
                (k, ctrl) if help.groups.iter().flat_map(|g| g.1).any(|(name, _)| names(name, k, ctrl)) => Some(ev),
                _ => {
                    self.help.replace(Some(help));
                    return None;
                }
            },
            Event::ButtonPress(_) => None,
            Event::Expose(e) if e.window == help.win => {
                let _ = self.show_help(xc, &help);
                self.help.replace(Some(help));
                return None;
            }
            // the popup behind it goes on living (it may have to redraw)
            Event::Expose(_) => {
                self.help.replace(Some(help));
                return Some(ev);
            }
            _ => {
                self.help.replace(Some(help));
                return None;
            }
        };
        // the keyboard goes back to the popup before this window goes
        let _ = xc.try_grab(help.of);
        let _ = xc.conn.destroy_window(help.win);
        let _ = xc.conn.flush();
        back
    }

    /// NORMAL, SEARCH, INSERT. Returns its width.
    pub fn badge(&self, cr: &Context, x: f64, cy: f64, t: &str, c: Rgb) -> f64 {
        let (tw, _) = self.sb.measure(cr, t);
        fill_rounded(cr, x, cy - 10.0, tw + 14.0, 20.0, 6.0, c);
        self.sb.draw(cr, t, x + 7.0, cy, self.p.crust);
        tw + 14.0
    }

    // ------------------------------------------------------------ rows and cards

    pub fn card(&self, cr: &Context, x: f64, y: f64, w: f64, h: f64) {
        fill_rounded(cr, x, y, w, h, 8.0, self.card);
    }

    /// What's behind a row: nothing, a hint under the pointer, or the lit fill with its
    /// accent bar. Returns the colour its contents lie on.
    pub fn row(&self, cr: &Context, x: f64, y: f64, w: f64, h: f64, st: RowState) -> Rgb {
        match st {
            RowState::Rest => self.p.base,
            RowState::Hover => {
                fill_rounded(cr, x, y, w, h, 8.0, self.card);
                self.card
            }
            RowState::Lit => {
                fill_rounded(cr, x, y, w, h, 8.0, self.p.surface0);
                fill_rounded(cr, x, y + h / 2.0 - 9.0, 3.0, 18.0, 1.5, self.p.accent);
                self.p.surface0
            }
        }
    }

    /// Two lines of a row, from `x`, at most `max` wide.
    pub fn two(&self, cr: &Context, x: f64, cy: f64, max: f64, title: &str, sub: &str, st: RowState) {
        self.b.draw_clipped(cr, title, x, cy - 8.0, max, self.p.text);
        self.s.draw_clipped(cr, sub, x, cy + 9.0, max, self.quiet_on(st));
    }

    /// The title of a one-line row (bold when lit).
    pub fn one(&self, cr: &Context, x: f64, cy: f64, max: f64, title: &str, st: RowState) {
        (if st.lit() { &self.b } else { &self.f }).draw_clipped(cr, title, x, cy, max, if st.lit() { self.p.text } else { self.p.subtext1 });
    }

    /// A group's name, in capitals.
    pub fn caption(&self, cr: &Context, x: f64, cy: f64, t: &str) {
        self.sb.draw(cr, &t.to_uppercase(), x, cy, self.quiet);
    }

    /// A group's name with something at the right.
    pub fn caption_right(&self, cr: &Context, w: f64, cy: f64, t: &str, right: &str) {
        self.caption(cr, EDGE, cy, t);
        self.right(cr, right, w - EDGE, cy, self.quiet);
    }

    pub fn line(&self, cr: &Context, x: f64, y: f64, w: f64) {
        x::set(cr, self.p.surface0);
        cr.rectangle(x, y.round(), w, 1.0);
        let _ = cr.fill();
    }

    /// The scrollbar of a list of `total` rows showing `view` from `first` (nothing when it fits).
    pub fn scroll(&self, cr: &Context, w: f64, y: f64, h: f64, first: usize, view: usize, total: usize) {
        if total <= view || view == 0 {
            return;
        }
        let th = (h * view as f64 / total as f64).max(24.0);
        let ty = y + (h - th) * first as f64 / (total - view) as f64;
        fill_rounded(cr, w - 6.0, ty, 3.0, th, 1.5, self.p.surface2);
    }

    /// The same for a list that scrolls by pixels: `at` of `content`, its bar ending at `right`.
    pub fn scroll_px(&self, cr: &Context, right: f64, y: f64, h: f64, at: f64, content: f64) {
        if content > h + 0.5 {
            let th = (h * h / content).max(24.0);
            let ty = y + (h - th) * (at / (content - h)).clamp(0.0, 1.0);
            fill_rounded(cr, right - 6.0, ty, 3.0, th, 1.5, self.p.surface2);
        }
    }

    // ------------------------------------------------------------ controls

    pub fn btn(&self, cr: &Context, (x, y, w, h): (f64, f64, f64, f64), label: &str, kind: BtnKind, hover: bool, focus: bool) {
        let p = &self.p;
        let solid = |c: Rgb| if hover { c.mix(p.text, 0.15) } else { c };
        let (bg, fg) = match kind {
            BtnKind::Main => (solid(p.accent), p.crust),
            BtnKind::Careful => (solid(p.peach), p.crust),
            BtnKind::Danger => (solid(p.red), p.crust),
            BtnKind::Plain => (if hover { p.surface1 } else { p.surface0 }, p.text),
            BtnKind::Off => (self.card, self.quiet),
        };
        fill_rounded(cr, x, y, w, h, 8.0, bg);
        if focus {
            self.ring(cr, x, y, w, h, 8.0);
        }
        let f = if fg == p.crust { &self.b } else { &self.f };
        let (tw, _) = f.measure(cr, label);
        f.draw_clipped(cr, label, x + ((w - tw) / 2.0).max(6.0), y + h / 2.0, w - 12.0, fg);
    }

    /// The focus ring, 2 px outside.
    pub fn ring(&self, cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
        self.edge(cr, x - 3.0, y - 3.0, w + 6.0, h + 6.0, r + 3.0, self.p.lavender, 2.0);
    }

    /// An edge drawn inside the shape.
    #[allow(clippy::too_many_arguments)]
    pub fn edge(&self, cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, c: Rgb, lw: f64) {
        x::set(cr, c);
        cr.set_line_width(lw);
        x::rounded(cr, x + lw / 2.0, y + lw / 2.0, w - lw, h - lw, (r - lw / 2.0).max(0.0));
        let _ = cr.stroke();
    }

    // ------------------------------------------------------------ time

    /// Time gone or left: an arc of `frac` from 12 o'clock on its track. None: a plain circle.
    #[allow(clippy::too_many_arguments)]
    pub fn gauge(&self, cr: &Context, cx: f64, cy: f64, r: f64, lw: f64, frac: Option<f64>, c: Rgb) {
        let track = if frac.is_none() { c.mix(self.p.base, 0.5) } else { self.p.surface1 };
        arc(cr, (cx, cy, r), lw, frac, c, track);
    }

    /// A day at a glance: spans and moments as shares (0–1) of the track, the "now" line, and
    /// times spread under it. From `EDGE` to `EDGE`, `STRIP` high.
    #[allow(clippy::too_many_arguments)]
    pub fn strip(&self, cr: &Context, w: f64, y: f64, spans: &[(f64, f64, Rgb)], dots: &[(f64, Rgb)], now: Option<f64>, labels: &[String]) {
        self.card(cr, EDGE, y, w - EDGE * 2.0, STRIP);
        let (x0, tw) = (EDGE + 12.0, w - EDGE * 2.0 - 24.0);
        let at = |f: f64| x0 + tw * f.clamp(0.0, 1.0);
        fill_rounded(cr, x0, y + 12.0, tw, 8.0, 4.0, self.p.surface1);
        for (a, b, c) in spans {
            if b > a {
                fill_rounded(cr, at(*a), y + 12.0, (at(*b) - at(*a)).max(2.0), 8.0, 3.0, *c);
            }
        }
        for (f, c) in dots {
            x::set(cr, *c);
            cr.new_sub_path();
            cr.arc(at(*f), y + 16.0, 5.0, 0.0, TAU);
            let _ = cr.fill();
        }
        if let Some(f) = now {
            x::set(cr, self.p.text);
            cr.rectangle(at(f) - 1.0, y + 7.0, 2.0, 18.0);
            let _ = cr.fill();
        }
        let last = labels.len().saturating_sub(1).max(1);
        for (i, l) in labels.iter().enumerate() {
            let lw = self.s.measure(cr, l).0;
            let x = at(i as f64 / last as f64) - if i == 0 { 0.0 } else if i == last { lw } else { lw / 2.0 };
            self.s.draw(cr, l, x, y + 37.0, self.quiet);
        }
    }

    /// The one thing that needs you, or is running: a tinted card with a gauge, a title, a big
    /// line in its colour and a quiet one. Its buttons go at `hero_btn`.
    #[allow(clippy::too_many_arguments)]
    pub fn hero(&self, cr: &Context, w: f64, y: f64, icon: &str, c: Rgb, frac: Option<f64>, title: &str, big: &str, sub: &str, lit: bool) {
        let (x, cw) = (EDGE, w - EDGE * 2.0);
        fill_rounded(cr, x, y, cw, HERO, 8.0, c.mix(self.p.base, 0.9));
        self.edge(cr, x, y, cw, HERO, 8.0, if lit { c } else { c.mix(self.p.base, 0.55) }, if lit { 2.0 } else { 1.0 });
        self.gauge(cr, x + 46.0, y + 52.0, 30.0, 4.0, frac, c);
        self.it.draw_centered(cr, icon, x + 46.0, y + 52.0, c);
        let max = cw - 92.0 - 12.0;
        self.t.draw_clipped(cr, title, x + 92.0, y + 28.0, max, self.p.text);
        self.n.draw_clipped(cr, big, x + 92.0, y + 54.0, max, c);
        self.s.draw_clipped(cr, sub, x + 92.0, y + 79.0, max, self.quiet_lit);
    }

    /// Where button `i` of `n` goes in a hero card at `y`.
    pub fn hero_btn(w: f64, y: f64, i: usize, n: usize) -> (f64, f64, f64, f64) {
        let bw = (w - EDGE * 2.0 - 24.0 - 8.0 * (n as f64 - 1.0)) / n as f64;
        (EDGE + 12.0 + i as f64 * (bw + 8.0), y + 100.0, bw, BTN)
    }

    /// A row of a timeline at `y`, `ROW` high; rows are `ROW + 4` apart. `ends`: it's the
    /// first, the last (where the rail stops).
    pub fn moment(&self, cr: &Context, w: f64, y: f64, m: &Moment, st: RowState, (first, last): (bool, bool)) {
        let cy = y + ROW / 2.0;
        let (from, to) = (if first { cy } else { y - 2.0 }, if last { cy } else { y + ROW + 2.0 });
        x::set(cr, self.p.surface1);
        cr.rectangle(RAIL - 1.0, from, 2.0, to - from);
        let _ = cr.fill();
        let x = RAIL + 16.0;
        self.row(cr, x, y, w - INSET - x, ROW, st);
        let tw = self.sb.measure(cr, m.time).0;
        self.sb.draw(cr, m.time, RAIL - 18.0 - tw, cy, self.quiet_lit);
        for (r, c) in [(14.0, self.p.base), (13.0, m.c.mix(self.p.base, 0.78))] {
            x::set(cr, c);
            cr.new_sub_path();
            cr.arc(RAIL, cy, r, 0.0, TAU);
            let _ = cr.fill();
        }
        if m.frac.is_some() {
            self.gauge(cr, RAIL, cy, 13.0, 2.0, m.frac, m.c);
        }
        self.i.draw_centered(cr, m.icon, RAIL, cy, m.c);
        let mut max = w - EDGE - x - 12.0;
        if !m.value.0.is_empty() {
            let vw = self.b.measure(cr, m.value.0).0;
            self.b.draw(cr, m.value.0, w - EDGE - vw, cy, m.value.1);
            max -= vw + 12.0;
        }
        self.two(cr, x + 12.0, cy, max, m.title, m.sub, st);
    }

    /// The empty field: its shape, its edge, its icon. Text starts at `x + 38`.
    pub fn field_box(&self, cr: &Context, x: f64, y: f64, w: f64, icon: &str, st: FieldState) {
        let p = &self.p;
        fill_rounded(cr, x, y, w, FIELD, FIELD / 2.0, p.crust);
        let (c, lw) = match st {
            FieldState::Rest => (p.overlay0, 1.0),
            FieldState::Typing => (p.accent, 2.0),
            FieldState::Checking => (p.yellow, 2.0),
            FieldState::Wrong => (p.red, 2.0),
        };
        self.edge(cr, x, y, w, FIELD, FIELD / 2.0, c, lw);
        if !icon.is_empty() {
            self.i.draw_centered(cr, icon, x + 20.0, y + FIELD / 2.0, if st == FieldState::Typing { p.accent } else { self.quiet });
        }
    }

    /// A text field. At rest the `/` at its right says how to get in.
    pub fn field(&self, cr: &Context, x: f64, y: f64, w: f64, icon: &str, text: &str, hint: &str, st: FieldState) {
        self.field_box(cr, x, y, w, icon, st);
        let tx = x + if icon.is_empty() { 18.0 } else { 38.0 };
        let (cy, rest) = (y + FIELD / 2.0, st == FieldState::Rest);
        let max = w - (tx - x) - 18.0 - if rest && icon == G_SEARCH { 22.0 } else { 0.0 };
        if text.is_empty() {
            self.f.draw_clipped(cr, hint, tx + if rest { 0.0 } else { 4.0 }, cy, max, self.quiet);
            if !rest {
                self.caret(cr, tx, cy);
            }
        } else {
            // the end of a long text is what you're typing: keep it in sight
            let mut t = text;
            while self.f.measure(cr, t).0 > max && t.chars().count() > 1 {
                t = &t[t.chars().next().map_or(0, char::len_utf8)..];
            }
            let tw = self.f.draw(cr, t, tx, cy, self.p.text);
            if !rest {
                self.caret(cr, tx + tw + 1.0, cy);
            }
        }
        if rest && icon == G_SEARCH {
            let kw = self.key_w(cr, "/");
            self.key(cr, x + w - 14.0 - kw, cy, "/");
        }
    }

    pub fn caret(&self, cr: &Context, x: f64, cy: f64) {
        fill_rounded(cr, x, cy - 9.0, 2.0, 18.0, 1.0, self.p.accent);
    }

    /// A password field's dots. Returns where they end.
    pub fn dots(&self, cr: &Context, x: f64, cy: f64, n: usize, max: f64) -> f64 {
        let n = n.min((max / 13.0) as usize);
        x::set(cr, self.p.text);
        for i in 0..n {
            cr.arc(x + 4.0 + i as f64 * 13.0, cy, 3.6, 0.0, TAU);
            let _ = cr.fill();
        }
        x + n as f64 * 13.0
    }

    /// Tabs: one strip, equal parts. Each is (name, count or "").
    pub fn tabs(&self, cr: &Context, x: f64, y: f64, w: f64, items: &[(&str, String)], on: usize, hover: Option<usize>) {
        fill_rounded(cr, x, y, w, TABS, 8.0, self.card);
        let tw = (w - 4.0) / items.len().max(1) as f64;
        for (i, (name, n)) in items.iter().enumerate() {
            let tx = x + 2.0 + i as f64 * tw;
            let lit = i == on;
            if lit || hover == Some(i) {
                fill_rounded(cr, tx, y + 2.0, tw, TABS - 4.0, 6.0, if lit { self.p.surface1 } else { self.p.surface0 });
            }
            let f = if lit { &self.b } else { &self.f };
            let (lw, _) = f.measure(cr, name);
            let nw = if n.is_empty() { 0.0 } else { self.s.measure(cr, n).0 + 7.0 };
            let lx = tx + (tw - lw - nw) / 2.0;
            f.draw(cr, name, lx, y + TABS / 2.0, if lit { self.p.text } else { self.p.subtext0 });
            if nw > 0.0 {
                self.s.draw(cr, n, lx + lw + 7.0, y + TABS / 2.0, if lit { self.quiet_lit } else { self.quiet });
            }
        }
    }

    /// Which tab is at (px, py).
    pub fn tab_at(x: f64, y: f64, w: f64, n: usize, px: f64, py: f64) -> Option<usize> {
        if !(y..y + TABS).contains(&py) || !(x..x + w).contains(&px) {
            return None;
        }
        Some((((px - x - 2.0).max(0.0) / ((w - 4.0) / n as f64)) as usize).min(n.saturating_sub(1)))
    }

    /// One of the big tiles (Screenshot, Power). `ask`: it waits for the second press.
    #[allow(clippy::too_many_arguments)]
    pub fn tile(&self, cr: &Context, (x, y, w, h): (f64, f64, f64, f64), icon: &str, label: &str, key: &str, c: Rgb, lit: bool, ask: bool) {
        let p = &self.p;
        let bg = if ask {
            c.mix(p.base, 0.72)
        } else if lit {
            p.surface0
        } else {
            self.card
        };
        fill_rounded(cr, x, y, w, h, RADIUS, bg);
        if lit || ask {
            self.edge(cr, x, y, w, h, RADIUS, c, 2.0);
        }
        let (cx, cy) = (x + w / 2.0, y + 38.0);
        self.circle(cr, (cx, cy, 22.0), icon, c, bg);
        let on = lit || ask;
        self.centred(cr, if on { &self.b } else { &self.f }, label, cx, y + h - 19.0, if on { p.text } else { p.subtext1 });
        self.right(cr, key, x + w - 8.0, y + 13.0, if on { self.quiet_lit } else { self.quiet });
    }

    /// A 36 × 20 switch with its left top corner at (x, y).
    pub fn switch(&self, cr: &Context, x: f64, y: f64, on: bool) {
        fill_rounded(cr, x, y, 36.0, 20.0, 10.0, if on { self.p.accent } else { self.card });
        if !on {
            self.edge(cr, x, y, 36.0, 20.0, 10.0, self.p.overlay0, 1.0);
        }
        x::set(cr, if on { self.p.crust } else { self.quiet });
        cr.arc(x + if on { 26.0 } else { 10.0 }, y + 10.0, if on { 7.0 } else { 6.0 }, 0.0, TAU);
        let _ = cr.fill();
    }

    /// An 18 × 18 tick box.
    pub fn tick(&self, cr: &Context, x: f64, y: f64, on: bool) {
        if on {
            fill_rounded(cr, x, y, 18.0, 18.0, 5.0, self.p.accent);
            self.f.draw_centered(cr, G_CHECK, x + 9.0, y + 9.0, self.p.crust);
        } else {
            self.edge(cr, x, y, 18.0, 18.0, 5.0, self.p.overlay0, 1.0);
        }
    }

    /// The same when only some of what's in it is ticked: a dash.
    pub fn tick_some(&self, cr: &Context, x: f64, y: f64) {
        fill_rounded(cr, x, y, 18.0, 18.0, 5.0, self.p.accent);
        fill_rounded(cr, x + 5.0, y + 8.0, 8.0, 2.0, 1.0, self.p.crust);
    }

    /// A level: the track, how full it is (0–1), and a knob when you can move it.
    #[allow(clippy::too_many_arguments)]
    pub fn level(&self, cr: &Context, x: f64, cy: f64, w: f64, v: f64, c: Rgb, knob: bool) {
        let v = v.clamp(0.0, 1.0);
        fill_rounded(cr, x, cy - 3.0, w, 6.0, 3.0, self.p.surface1);
        if v > 0.0 {
            fill_rounded(cr, x, cy - 3.0, (w * v).max(6.0), 6.0, 3.0, c);
        }
        if knob {
            x::set(cr, self.p.base);
            cr.arc(x + w * v, cy, 9.0, 0.0, TAU);
            let _ = cr.fill();
            x::set(cr, c);
            cr.arc(x + w * v, cy, 7.0, 0.0, TAU);
            let _ = cr.fill();
        }
    }

    /// Nothing to show: an icon, what's up, why; the button with the next step (when there is
    /// one) goes at `empty_btn`. `cy` is the middle of the space it has.
    pub fn empty(&self, cr: &Context, w: f64, cy: f64, icon: &str, title: &str, sub: &str) {
        let (cx, y) = (w / 2.0, cy - 40.0);
        x::set(cr, self.card);
        cr.arc(cx, y, 28.0, 0.0, TAU);
        let _ = cr.fill();
        self.it.draw_centered(cr, icon, cx, y, self.quiet);
        self.centred(cr, &self.t, title, cx, y + 50.0, self.p.text);
        for (i, l) in sub.lines().enumerate() {
            self.centred(cr, &self.s, l, cx, y + 72.0 + i as f64 * 17.0, self.quiet);
        }
    }

    pub fn empty_btn(w: f64, cy: f64) -> (f64, f64, f64, f64) {
        (w / 2.0 - 80.0, cy + 56.0, 160.0, BTN)
    }

    // ------------------------------------------------------------ all keys

    /// The `?` popup over `win`: every key of the popup it's opened from, in up to three
    /// columns. From then on `event` runs it; pressing a listed key closes it and does it.
    pub fn open_help(&self, xc: &Xc, win: u32, name: &'static str, groups: &'static [Keys<'static>]) -> Res<()> {
        let cols = groups.len().max(1) as f64;
        let rows = groups.iter().map(|g| g.1.len()).max().unwrap_or(0) as f64;
        let w = (EDGE * 2.0 + cols * 232.0).min(960.0);
        let h = TOP + 30.0 + rows * 28.0 + 12.0 + FOOT;
        let mon = xc.primary_monitor();
        let rect = Rect { x: mon.x + ((mon.w as f64 - w) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.6) as i16, w: w as u16, h: h as u16 };
        let (pop, gc) = xc.popup(rect, "dusk keys of this popup")?;
        let help = Help { win: pop, gc, of: win, name, groups, w, h };
        self.show_help(xc, &help)?;
        self.help.replace(Some(help));
        Ok(())
    }

    fn show_help(&self, xc: &Xc, v: &Help) -> Res<()> {
        let surf = x::new_surface(v.w as u16, v.h as u16);
        let (chips, framed) = (self.chips.take(), self.framed.get());
        // it isn't in a group itself
        let group = groups::set_open(None);
        self.draw_help(&Context::new(&surf)?, v.w, v.h, v.name, v.groups);
        groups::set_open(group);
        self.framed.set(framed);
        self.chips.replace(chips);
        xc.put_surface(v.win, v.gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    }

    pub fn draw_help(&self, cr: &Context, w: f64, h: f64, of: &str, groups: &[Keys]) {
        self.frame(cr, w, h);
        self.head(cr, w, G_KEYS, self.p.accent, &format!("Keys in {of}"), "The same moves work in every popup", "");
        let cw = (w - EDGE * 2.0) / groups.len().max(1) as f64;
        for (g, (name, keys)) in groups.iter().enumerate() {
            let x = EDGE + g as f64 * cw;
            self.caption(cr, x, TOP + 12.0, name);
            for (i, (k, what)) in keys.iter().enumerate() {
                let cy = TOP + 44.0 + i as f64 * 28.0;
                let kw = self.key(cr, x, cy, k);
                let tx = x + (kw + 10.0).max(52.0);
                self.f.draw_clipped(cr, what, tx, cy, x + cw - tx - 8.0, self.p.subtext1);
            }
        }
        self.foot(cr, w, h, "Press a key to do it", self.p.subtext0, &[("Esc", "back")]);
    }
}

/// "thumbs up" → "Thumbs up"
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Does the chip `name` ("j/k", "⏎", "Ctrl+D", "1-9") stand for this key press?
fn names(name: &str, k: Key, ctrl: bool) -> bool {
    if let Some(c) = name.strip_prefix("Ctrl+") {
        return ctrl && matches!(k, Key::Char(x) if c.eq_ignore_ascii_case(&x.to_string()));
    }
    if ctrl {
        return false;
    }
    match k {
        Key::Enter => name == "⏎",
        Key::Tab => name == "Tab",
        Key::Char(' ') => name == "Space",
        Key::Char('/') => name == "/",
        Key::Char(c @ '1'..='9') if name.len() == 3 && name.contains('-') => name.starts_with('1') && c <= name.chars().last().unwrap_or('9'),
        Key::Char(c) => name == c.to_string() || (name.len() > 1 && name.split('/').any(|p| p.len() == 1 && p == c.to_string())),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_arrives_and_never_overshoots() {
        let ms = Duration::from_millis;
        let mut g = Glide::at(20.0);
        assert!(!g.moving() && g.now() == 20.0);
        g = Glide { from: 20.0, to: 60.0, since: g.since };
        let path: Vec<f64> = (0..=12).map(|i| g.after(ms(i * 10))).collect();
        assert_eq!((path[0], path[10], path[12]), (20.0, 60.0, 60.0));
        assert!(path.windows(2).all(|w| w[0] <= w[1]));
        assert!(path[3] > 40.0, "most of the way early");
        // held by the mouse once it has arrived: exactly there
        g.hold(33.3);
        assert_eq!(g.after(ms(100)), 33.3);
    }

    /// The line of every group at the widths its popups have. To see them:
    /// `DUSK_LINE_PNG=/some/file.png cargo test -p dusk-core the_line_fits`
    #[test]
    fn the_line_fits() {
        let k = Kit::with(Palette::theme("mocha", 0.6), "JetBrainsMono Nerd Font 9");
        let widths: [&[f64]; 5] = [&[520.0, 436.0, 780.0, 860.0], &[440.0, 460.0, 520.0], &[600.0, 780.0], &[], &[384.0, 384.0]];
        let surf = x::new_surface(900, 11 * 110 + 20);
        let cr = Context::new(&surf).unwrap();
        x::set(&cr, k.p.surface0);
        let _ = cr.paint();
        let mut y = 20.0;
        for (g, ws) in widths.iter().enumerate() {
            for (i, w) in ws.iter().enumerate() {
                let at = (g, i % groups::GROUPS[g].popups.len());
                let own = x::new_surface(*w as u16, 90);
                let c = Context::new(&own).unwrap();
                // the popup under its line, as the window shows them
                c.translate(0.0, groups::LINE);
                groups::set_open(Some(at));
                k.frame(&c, *w, 54.0);
                groups::set_open(None);
                k.f.draw(&c, "its own picture", EDGE, 27.0, k.p.text);
                let line = x::new_surface(*w as u16, groups::LINE as u16);
                let spots = k.draw_line(&Context::new(&line).unwrap(), (*w, k.p.lavender), at, Some(0));
                c.identity_matrix();
                c.set_source_surface(&line, 0.0, 0.0).unwrap();
                c.paint().unwrap();
                assert_eq!(spots.len(), groups::GROUPS[g].popups.len());
                assert!(spots.windows(2).all(|s| s[0].1 <= s[1].0) && spots[spots.len() - 1].1 < w - 80.0, "{g} {w}: {spots:?}");
                cr.set_source_surface(&own, 20.0, y).unwrap();
                cr.paint().unwrap();
                y += 110.0;
            }
        }
        if let Ok(f) = std::env::var("DUSK_LINE_PNG") {
            surf.write_to_png(&mut std::fs::File::create(f).unwrap()).unwrap();
        }
    }

    #[test]
    fn chips_name_keys() {
        assert!(names("j/k", Key::Char('k'), false));
        assert!(names("⏎", Key::Enter, false));
        assert!(names("1-5", Key::Char('5'), false));
        assert!(!names("1-5", Key::Char('6'), false));
        assert!(names("Ctrl+D", Key::Char('d'), true));
        assert!(!names("d", Key::Char('d'), true));
        assert!(!names("Esc", Key::Char('E'), false));
        assert!(names("/", Key::Char('/'), false));
    }

    #[test]
    fn tabs_are_found() {
        assert_eq!(Kit::tab_at(20.0, 76.0, 400.0, 3, 25.0, 80.0), Some(0));
        assert_eq!(Kit::tab_at(20.0, 76.0, 400.0, 3, 419.0, 80.0), Some(2));
        assert_eq!(Kit::tab_at(20.0, 76.0, 400.0, 3, 25.0, 60.0), None);
    }

    /// Quiet text has to be readable on everything it lies on, in both themes.
    #[test]
    fn contrast_holds() {
        fn lum(c: Rgb) -> f64 {
            let f = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            let (r, g, b) = c.f();
            0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
        }
        fn ratio(a: Rgb, b: Rgb) -> f64 {
            let (a, b) = (lum(a), lum(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }
        for (id, darken) in [("manhattan", 0.6), ("manhattan", 0.0), ("mocha", 0.3), ("mocha", 0.0)] {
            let k = Kit::with(Palette::theme(id, darken), "monospace 9");
            assert!(ratio(k.quiet, k.p.base) >= 4.5, "{id} {darken}: quiet on base");
            assert!(ratio(k.quiet, k.card) >= 4.5, "{id} {darken}: quiet on card");
            assert!(ratio(k.quiet_lit, k.p.surface0) >= 4.5, "{id} {darken}: quiet on a lit row");
            assert!(ratio(k.p.text, k.p.surface1) >= 4.5, "{id} {darken}: keys");
            // Settings › Comfort › Stronger contrast
            let s = Kit::with(Palette::theme(id, darken).stronger(), "monospace 9");
            assert!(ratio(s.quiet, s.card) >= 7.0 && ratio(s.quiet_lit, s.p.surface0) >= 7.0, "{id} {darken}: quiet text, stronger");
            assert!(ratio(s.p.overlay0, s.p.base) >= 4.5 && ratio(s.p.lavender, s.p.base) >= 4.5, "{id} {darken}: edges, stronger");
        }
    }
}
