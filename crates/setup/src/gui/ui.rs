//! A tiny immediate-mode widget kit on cairo + pango. Every frame the whole window is
//! described from scratch; widgets read the pointer/keys and return whether they changed.
//! Frames are only drawn in response to input, so an idle Settings window costs nothing.
//!
//! Keyboard: every control registers itself as focusable while it's drawn (in drawing order).
//! The window moves the focus with j / k and sends the focused control an [`Act`] (h / l /
//! Enter); the control applies it the next time it's drawn.

use dusk_core::ui::{BtnKind, Kit};
use dusk_core::x::{self, fill_rounded, Font, Key};
use dusk_core::{Palette, Rgb};

pub type Id = u64;

pub fn id(s: &str) -> Id {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct R {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl R {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> R {
        R { x, y, w, h }
    }
    pub fn contains(&self, (px, py): (f64, f64)) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Default)]
pub struct Input {
    pub mouse: (f64, f64),
    pub click: Option<(f64, f64)>,
    pub down: bool,
    pub wheel: i32,
    pub keys: Vec<(Key, bool)>,
}

/// What the keyboard asks of the focused control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// h / ←: less, previous option, off
    Dec,
    /// l / →: more, next option, on
    Inc,
    /// Enter / Space: flip, press, start typing
    Activate,
}

/// Survives between frames.
#[derive(Default)]
pub struct Persist {
    pub active: Option<Id>,
    /// The text field being typed into.
    pub focus: Option<Id>,
    pub hover: Option<Id>,
    /// The control with the keyboard focus (j / k move it).
    pub kbd: Option<Id>,
    /// Waiting for the focused control.
    pub act: Option<Act>,
    /// Focusable controls of the last frame, in order.
    pub order: Vec<Id>,
    /// The control with the focus and the top of the row it sits in (the row is filled).
    pub lit: Option<(Id, f64)>,
    /// The focus just moved: scroll it into view.
    pub reveal: bool,
}

impl Persist {
    /// Move the keyboard focus `by` controls (clamped); with no focus yet, start at the top.
    pub fn move_focus(&mut self, by: isize) {
        if self.order.is_empty() {
            return;
        }
        let at = self.kbd.and_then(|k| self.order.iter().position(|&o| o == k));
        let next = match at {
            Some(i) => (i as isize + by).clamp(0, self.order.len() as isize - 1) as usize,
            None if by < 0 => self.order.len() - 1,
            None => 0,
        };
        self.kbd = Some(self.order[next]);
        self.reveal = true;
    }

    pub fn focus_edge(&mut self, last: bool) {
        let o = if last { self.order.last() } else { self.order.first() };
        if let Some(&k) = o {
            self.kbd = Some(k);
            self.reveal = true;
        }
    }
}

/// A setting found while the pages are drawn for the search index.
#[derive(Clone, Debug)]
pub struct IndexRow {
    pub label: String,
    pub desc: String,
    pub r: R,
    pub id: Option<Id>,
}

pub struct Fonts {
    pub body: Font,
    pub small: Font,
    pub bold: Font,
    pub title: Font,
    pub icon: Font,
    /// The parts shared with every Dusk popup, at this window's text size.
    pub k: Kit,
}

impl Fonts {
    pub fn new(p: &Palette, family: &str) -> Fonts {
        Fonts {
            body: Font::new(&format!("{family} 9")),
            small: Font::new(&format!("{family} 8.1")),
            bold: Font::new(&format!("{family} Bold 9")),
            title: Font::new(&format!("{family} Bold 15")),
            icon: Font::new(&format!("{family} 11.5")),
            k: Kit::with(p.clone(), &format!("{family} 9")),
        }
    }
}

pub struct Ui<'a> {
    pub cr: &'a cairo::Context,
    pub p: &'a Palette,
    pub f: &'a Fonts,
    pub inp: &'a mut Input,
    pub st: &'a mut Persist,
    pub changed: bool,
    pub hovered: Option<Id>,
    /// Focusable controls drawn this frame, in order.
    pub order: Vec<Id>,
    /// The row being drawn (its control gets the whole row highlighted).
    pub row_r: Option<R>,
    /// Where the keyboard focus was drawn this frame.
    pub kbd_r: Option<R>,
    /// Set while building the search index: rows are collected here.
    pub index: Option<Vec<IndexRow>>,
    /// Draw another frame (something scrolled to show the focus).
    pub again: bool,
    /// The current row's label and description, drawn once its control has been placed so
    /// the text can stop short of it (see `row_text` / `flush_row`).
    pending: Option<RowText>,
    /// Bottom of the card drawn last: a row starting there joins it.
    joined: Option<f64>,
    /// Lowest point drawn so far (how tall the page is, for scrolling).
    pub bottom: std::cell::Cell<f64>,
}

struct RowText {
    label: String,
    desc: String,
    x: f64,
    cy: f64,
    right: f64,
    /// Row's vertical span: controls inside it push `ctrl_x` left.
    top: f64,
    bottom: f64,
    /// Left edge of the leftmost control in the row.
    ctrl_x: f64,
    lit: bool,
}

impl<'a> Ui<'a> {
    pub fn new(cr: &'a cairo::Context, p: &'a Palette, f: &'a Fonts, inp: &'a mut Input, st: &'a mut Persist) -> Ui<'a> {
        Ui { cr, p, f, inp, st, changed: false, hovered: None, order: vec![], row_r: None, kbd_r: None, index: None, again: false, pending: None, joined: None, bottom: std::cell::Cell::new(0.0) }
    }

    /// Register a keyboard-focusable control drawn at `r`. Draws the focus highlight (the whole
    /// row, when the control sits in one) and returns the key action meant for it, if any.
    pub fn focusable(&mut self, k: Id, r: R) -> Option<Act> {
        self.order.push(k);
        self.claim(r.x, r.y + r.h / 2.0);
        if let Some(ix) = self.index.as_mut() {
            let cy = r.y + r.h / 2.0;
            if let Some(last) = ix.last_mut() {
                if last.id.is_none() && cy >= last.r.y && cy <= last.r.y + last.r.h {
                    last.id = Some(k);
                }
            }
        }
        if self.st.kbd != Some(k) {
            return None;
        }
        let cy = r.y + r.h / 2.0;
        match self.row_r.filter(|rr| cy >= rr.y && cy <= rr.y + rr.h) {
            // the row is filled before its text and controls: on the next frame, when it wasn't yet
            Some(rr) => {
                if self.st.lit != Some((k, rr.y)) {
                    self.st.lit = Some((k, rr.y));
                    self.again = true;
                }
                self.kbd_r = Some(rr);
            }
            None => {
                self.f.k.ring(self.cr, r.x, r.y, r.w, r.h, 8.0);
                self.kbd_r = Some(R::new(r.x - 4.0, r.y - 4.0, r.w + 8.0, r.h + 8.0));
            }
        }
        self.st.act.take()
    }

    /// The card of a row, joined to the one above it when they touch. Filled (with a bar at its
    /// left) when the keyboard focus is in it: returns that.
    pub fn row_card(&mut self, r: R) -> bool {
        const Q: f64 = 8.0;
        let (cr, card) = (self.cr, self.f.k.card);
        self.rect(r, Q, card);
        if self.joined == Some(r.y) {
            // square this one's top corners and the last one's bottom ones
            self.rect(R::new(r.x, r.y, r.w, Q), 0.0, card);
            x::set(cr, card);
            for (x0, side) in [(r.x, 1.0), (r.x + r.w, -1.0)] {
                cr.new_path();
                cr.move_to(x0, r.y);
                cr.line_to(x0, r.y - Q);
                for i in 1..=6 {
                    let a = i as f64 / 6.0 * std::f64::consts::FRAC_PI_2;
                    cr.line_to(x0 + side * Q * (1.0 - a.cos()), r.y - Q + Q * a.sin());
                }
                cr.close_path();
                let _ = cr.fill();
            }
            self.rect(R::new(r.x + 12.0, r.y, r.w - 24.0, 1.0), 0.0, self.p.surface0);
        }
        self.joined = Some(r.y + r.h);
        self.row_r = Some(r);
        self.lit_row(r)
    }

    /// The fill and the bar of a row with the focus in it.
    pub fn lit_row(&mut self, r: R) -> bool {
        let lit = self.st.lit.is_some_and(|(k, y)| self.st.kbd == Some(k) && (y - r.y).abs() < 0.5);
        if lit {
            self.rect(R::new(r.x + 3.0, r.y + 3.0, r.w - 6.0, r.h - 6.0), 6.0, self.p.surface0);
            self.rect(R::new(r.x + 3.0, r.y + 12.0, 3.0, r.h - 24.0), 1.5, self.p.accent);
        }
        lit
    }

    /// A control that isn't drawn right now (scrolled away) but can still take the focus.
    pub fn virtual_focus(&mut self, k: Id) {
        self.order.push(k);
    }

    /// A clickable card or chip that Enter / Space can press too. Returns (hovered, pressed).
    pub fn press(&mut self, key: &str, r: R) -> (bool, bool) {
        let k = id(key);
        let (hov, clicked) = self.hit(k, r);
        let act = self.focusable(k, r);
        (hov, clicked || act == Some(Act::Activate))
    }

    /// Start a search-index row (label + description) covering `r`.
    pub fn index_row(&mut self, label: &str, desc: &str, r: R) {
        if let Some(ix) = self.index.as_mut() {
            ix.push(IndexRow { label: label.to_string(), desc: desc.to_string(), r, id: None });
        }
    }

    /// Register a hit area. Returns (hovered, clicked); a click is consumed by the first taker.
    pub fn hit(&mut self, id: Id, r: R) -> (bool, bool) {
        let hov = r.contains(self.inp.mouse);
        if hov {
            self.hovered = Some(id);
        }
        let clicked = match self.inp.click {
            Some(c) if r.contains(c) => {
                self.inp.click = None;
                true
            }
            _ => false,
        };
        (hov, clicked)
    }

    fn reach(&self, y: f64) {
        if y > self.bottom.get() {
            self.bottom.set(y);
        }
    }
    pub fn text(&self, f: &Font, s: &str, x: f64, cy: f64, c: Rgb) -> f64 {
        self.reach(cy + 10.0);
        f.draw(self.cr, s, x, cy, c)
    }
    pub fn text_right(&mut self, f: &Font, s: &str, right: f64, cy: f64, c: Rgb) -> f64 {
        let (w, _) = f.measure(self.cr, s);
        self.claim(right - w, cy);
        f.draw(self.cr, s, right - w, cy, c);
        w
    }
    #[allow(clippy::too_many_arguments)]
    /// Start a row's text: `label` (+ `desc` under it) from `x`, centred on `cy`. It's drawn by
    /// `flush_row`, clipped to end before the row's controls.
    pub fn row_text(&mut self, label: &str, desc: &str, x: f64, cy: f64, right: f64, (top, bottom): (f64, f64), lit: bool) {
        self.flush_row();
        self.pending = Some(RowText { label: label.into(), desc: desc.into(), x, cy, right, top, bottom, ctrl_x: right, lit });
    }

    /// Something drawn at `x` (vertical centre `cy`) inside the pending row: its text stops before it.
    fn claim(&mut self, x: f64, cy: f64) {
        if let Some(p) = self.pending.as_mut() {
            if cy >= p.top && cy <= p.bottom && x > p.x {
                p.ctrl_x = p.ctrl_x.min(x);
            }
        }
    }

    /// Draw the pending row's text. Called by the next row and at the end of every page.
    pub fn flush_row(&mut self) {
        let Some(t) = self.pending.take() else { return };
        let room = (t.ctrl_x.min(t.right) - 16.0 - t.x).max(40.0);
        let f = if t.lit { &self.f.bold } else { &self.f.body };
        if t.desc.is_empty() {
            f.draw_clipped(self.cr, &t.label, t.x, t.cy, room, self.p.text);
        } else {
            f.draw_clipped(self.cr, &t.label, t.x, t.cy - 8.0, room, self.p.text);
            self.f.small.draw_clipped(self.cr, &t.desc, t.x, t.cy + 9.0, room, if t.lit { self.p.subtext0 } else { self.p.overlay2 });
        }
    }

    /// A small turning arc: something is loading. (Frames keep coming while the work queue is busy.)
    pub fn spinner(&self, cx: f64, cy: f64, r: f64) {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let a = (ms % 1000) as f64 / 1000.0 * std::f64::consts::TAU;
        self.cr.set_line_width((r / 3.5).max(1.5));
        x::set(self.cr, self.p.surface1);
        self.cr.new_sub_path();
        self.cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
        let _ = self.cr.stroke();
        x::set(self.cr, self.p.accent);
        self.cr.new_sub_path();
        self.cr.arc(cx, cy, r, a, a + std::f64::consts::PI * 0.6);
        let _ = self.cr.stroke();
    }

    pub fn measure(&self, f: &Font, s: &str) -> f64 {
        f.measure(self.cr, s).0
    }
    pub fn rect(&self, r: R, rad: f64, c: Rgb) {
        self.reach(r.y + r.h);
        fill_rounded(self.cr, r.x, r.y, r.w, r.h, rad, c);
    }
    pub fn stroke(&self, r: R, rad: f64, c: Rgb, wdt: f64) {
        x::set(self.cr, c);
        self.cr.set_line_width(wdt);
        x::rounded(self.cr, r.x + wdt / 2.0, r.y + wdt / 2.0, r.w - wdt, r.h - wdt, rad);
        let _ = self.cr.stroke();
    }

    pub fn button(&mut self, key: &str, r: R, label: &str, primary: bool) -> bool {
        self.button_as(key, r, label, if primary { BtnKind::Main } else { BtnKind::Plain })
    }

    /// A button of any kind. With the keyboard focus it has a ring, in a row too (a row can have
    /// two of them).
    pub fn button_as(&mut self, key: &str, r: R, label: &str, kind: BtnKind) -> bool {
        let (hov, clicked) = self.press(key, r);
        self.rect(r, 8.0, self.p.surface0);
        self.f.k.btn(self.cr, (r.x, r.y, r.w, r.h), label, kind, hov, self.st.kbd == Some(id(key)));
        clicked
    }

    /// iOS-style switch, right edge at `right`.
    pub fn toggle(&mut self, key: &str, right: f64, cy: f64, v: &mut bool) -> bool {
        let (w, h) = (36.0, 20.0);
        let r = R::new(right - w, cy - h / 2.0, w, h);
        let (_, mut clicked) = self.hit(id(key), r);
        match self.focusable(id(key), r) {
            Some(Act::Activate) => clicked = true,
            Some(Act::Inc) => clicked = !*v,
            Some(Act::Dec) => clicked = *v,
            None => {}
        }
        if clicked {
            *v = !*v;
            self.changed = true;
        }
        self.f.k.switch(self.cr, r.x, r.y, *v);
        clicked
    }

    pub fn slider(&mut self, key: &str, r: R, v: &mut f64, min: f64, max: f64, step: f64) -> bool {
        let k = id(key);
        let (hov, clicked) = self.hit(k, R::new(r.x - 6.0, r.y - 8.0, r.w + 12.0, r.h + 16.0));
        if clicked {
            self.st.active = Some(k);
        }
        let mut changed = false;
        let step_by = match self.focusable(k, r) {
            Some(Act::Inc) => 1.0,
            Some(Act::Dec) => -1.0,
            _ => 0.0,
        };
        if step_by != 0.0 {
            let nv = ((*v + step_by * step) / step).round() * step;
            let nv = nv.clamp(min, max);
            if (nv - *v).abs() > 1e-9 {
                *v = nv;
                changed = true;
            }
        }
        if self.st.active == Some(k) && self.inp.down {
            let t = ((self.inp.mouse.0 - r.x) / r.w).clamp(0.0, 1.0);
            let nv = ((min + t * (max - min)) / step).round() * step;
            if (nv - *v).abs() > 1e-9 {
                *v = nv;
                changed = true;
            }
        }
        if hov && self.inp.wheel != 0 {
            let nv = (*v - self.inp.wheel as f64 * step).clamp(min, max);
            self.inp.wheel = 0;
            if (nv - *v).abs() > 1e-9 {
                *v = nv;
                changed = true;
            }
        }
        let t = ((*v - min) / (max - min)).clamp(0.0, 1.0);
        self.f.k.level(self.cr, r.x, r.y + r.h / 2.0, r.w, t, self.p.accent, true);
        self.changed |= changed;
        changed
    }

    /// [−] value [+], right edge at `right`. Scroll wheel works too.
    #[allow(clippy::too_many_arguments)]
    pub fn stepper(&mut self, key: &str, right: f64, cy: f64, v: &mut f64, min: f64, max: f64, step: f64, fmt: &dyn Fn(f64) -> String) -> bool {
        let bw = 32.0;
        let label_w = [min, *v, max].iter().map(|&n| self.measure(&self.f.bold, &fmt(n))).fold(0.0, f64::max);
        let vw = (label_w + 12.0).max(56.0).ceil();
        let x0 = right - bw * 2.0 - vw;
        let whole = R::new(x0, cy - 16.0, bw * 2.0 + vw, 32.0);
        let p = self.p;
        let hov = whole.contains(self.inp.mouse);
        let minus = R::new(x0, cy - 16.0, bw, 32.0);
        let plus = R::new(right - bw, cy - 16.0, bw, 32.0);
        let (hm, cm) = self.hit(id(&format!("{key}-")), minus);
        let (hp, cp) = self.hit(id(&format!("{key}+")), plus);
        let mut nv = *v;
        match self.focusable(id(key), whole) {
            Some(Act::Inc) | Some(Act::Activate) => nv += step,
            Some(Act::Dec) => nv -= step,
            None => {}
        }
        if cm {
            nv -= step;
        }
        if cp {
            nv += step;
        }
        if hov && self.inp.wheel != 0 {
            nv -= self.inp.wheel as f64 * step;
            self.inp.wheel = 0;
        }
        nv = nv.clamp(min, max);
        let changed = (nv - *v).abs() > 1e-9;
        *v = nv;
        self.rect(whole, 8.0, p.base);
        for (h, r) in [(hm, minus), (hp, plus)] {
            if h {
                self.rect(r, 8.0, p.surface1);
            }
        }
        self.f.k.t.draw_centered(self.cr, "−", minus.x + bw / 2.0, cy, if *v <= min { p.overlay0 } else { p.text });
        self.f.k.t.draw_centered(self.cr, "+", plus.x + bw / 2.0, cy, if *v >= max { p.overlay0 } else { p.text });
        let label = fmt(*v);
        let w = self.measure(&self.f.bold, &label);
        self.text(&self.f.bold, &label, x0 + bw + (vw - w) / 2.0, cy, p.text);
        self.changed |= changed;
        changed
    }

    /// Segmented control; `opts` = (value, label). Right edge at `right`.
    pub fn segmented(&mut self, key: &str, right: f64, cy: f64, v: &mut String, opts: &[(&str, &str)]) -> bool {
        let pad = 14.0;
        let widths: Vec<f64> = opts.iter().map(|(_, l)| self.measure(&self.f.body, l) + pad * 2.0).collect();
        let total: f64 = widths.iter().sum::<f64>() + 4.0;
        let p = self.p;
        let mut x = right - total;
        let whole = R::new(x, cy - 16.0, total, 32.0);
        let mut changed = false;
        // keys: h / l pick the previous / next option, Enter goes round
        if let Some(a) = self.focusable(id(key), whole) {
            let at = opts.iter().position(|(val, _)| v == val).unwrap_or(0) as isize;
            let n = opts.len() as isize;
            let to = match a {
                Act::Dec => (at - 1).max(0),
                Act::Inc => (at + 1).min(n - 1),
                Act::Activate => (at + 1) % n,
            };
            let val = opts[to as usize].0;
            if v != val {
                *v = val.to_string();
                changed = true;
            }
        }
        self.rect(whole, 8.0, p.base);
        x += 2.0;
        for ((val, label), w) in opts.iter().zip(widths) {
            let r = R::new(x, cy - 14.0, w, 28.0);
            let (hov, clicked) = self.hit(id(&format!("{key}/{val}")), r);
            if clicked && v != val {
                *v = val.to_string();
                changed = true;
            }
            let sel = v == val;
            if sel {
                self.rect(r, 6.0, p.surface1);
            } else if hov {
                self.rect(r, 6.0, p.surface0);
            }
            let f = if sel { &self.f.bold } else { &self.f.body };
            let tw = self.measure(f, label);
            self.text(f, label, x + (w - tw) / 2.0, cy, if sel { p.text } else { p.subtext0 });
            x += w;
        }
        self.changed |= changed;
        changed
    }

    /// Single-line text field. Returns true when the text changed.
    pub fn text_input(&mut self, key: &str, r: R, v: &mut String, placeholder: &str, secret: bool) -> bool {
        let k = id(key);
        let (hov, clicked) = self.hit(k, r);
        if clicked || self.focusable(k, r) == Some(Act::Activate) {
            self.st.focus = Some(k);
        }
        let focused = self.st.focus == Some(k);
        let mut changed = false;
        if focused {
            let keys = std::mem::take(&mut self.inp.keys);
            let mut rest = vec![];
            for (key, ctrl) in keys {
                match key {
                    Key::Char('u') if ctrl => {
                        v.clear();
                        changed = true;
                    }
                    Key::Char(c) if !ctrl => {
                        v.push(c);
                        changed = true;
                    }
                    Key::Backspace => {
                        changed |= v.pop().is_some();
                    }
                    Key::Escape | Key::Tab | Key::Enter => {
                        self.st.focus = None;
                        // Enter is also "do it" for fields with a button (font path)
                        if key == Key::Enter {
                            rest.push((key, ctrl));
                        }
                    }
                    other => rest.push((other, ctrl)),
                }
            }
            self.inp.keys = rest;
        }
        let p = self.p;
        self.rect(r, r.h / 2.0, p.crust);
        let (c, lw) = if focused { (p.accent, 2.0) } else { (if hov { p.overlay2 } else { p.overlay0 }, 1.0) };
        self.f.k.edge(self.cr, r.x, r.y, r.w, r.h, r.h / 2.0, c, lw);
        let cy = r.y + r.h / 2.0;
        let shown = if secret { "•".repeat(v.chars().count()) } else { v.clone() };
        if shown.is_empty() && !focused {
            self.f.body.draw_clipped(self.cr, placeholder, r.x + 14.0, cy, r.w - 28.0, p.overlay2);
        } else {
            // keep the end of long text visible
            let mut s = shown.clone();
            while self.measure(&self.f.body, &s) > r.w - 32.0 && !s.is_empty() {
                s.remove(0);
            }
            let w = self.text(&self.f.body, &s, r.x + 14.0, cy, p.text);
            if focused {
                self.f.k.caret(self.cr, r.x + 15.0 + w, cy);
            }
        }
        if changed && !secret {
            self.changed = true;
        }
        changed
    }

    /// How far apart the dots are.
    pub const DOT: f64 = 26.0;

    /// Row of colour dots; `names` are palette colour names.
    pub fn swatches(&mut self, key: &str, x: f64, cy: f64, v: &mut String, names: &[&str]) -> bool {
        let mut changed = false;
        let whole = R::new(x, cy - 10.0, names.len() as f64 * Self::DOT, 20.0);
        if let Some(a) = self.focusable(id(key), whole) {
            let at = names.iter().position(|n| v == n).unwrap_or(0) as isize;
            let to = match a {
                Act::Dec => (at - 1).max(0),
                Act::Inc => (at + 1).min(names.len() as isize - 1),
                Act::Activate => (at + 1) % names.len() as isize,
            };
            if v != names[to as usize] {
                *v = names[to as usize].to_string();
                changed = true;
            }
        }
        let all = self.p.named();
        for (i, n) in names.iter().enumerate() {
            let c = all.iter().find(|(k, _)| k == n).map(|x| x.1).unwrap_or(self.p.text);
            let cx = x + i as f64 * Self::DOT + Self::DOT / 2.0;
            let (hov, clicked) = self.hit(id(&format!("{key}/{n}")), R::new(cx - 13.0, cy - 13.0, 26.0, 26.0));
            if clicked && v != n {
                *v = n.to_string();
                changed = true;
            }
            if v == n {
                self.f.k.edge(self.cr, cx - 13.0, cy - 13.0, 26.0, 26.0, 13.0, self.p.text, 2.0);
            }
            self.cr.new_path();
            self.cr.arc(cx, cy, if hov { 9.0 } else { 8.0 }, 0.0, std::f64::consts::TAU);
            x::set(self.cr, c);
            let _ = self.cr.fill();
        }
        self.changed |= changed;
        changed
    }
}
