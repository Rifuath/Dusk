//! A tiny immediate-mode widget kit on cairo + pango. Every frame the whole window is
//! described from scratch; widgets read the pointer/keys and return whether they changed.
//! Frames are only drawn in response to input, so an idle Settings window costs nothing.
//!
//! Keyboard: every control registers itself as focusable while it's drawn (in drawing order).
//! The window moves the focus with j / k and sends the focused control an [`Act`] (h / l /
//! Enter); the control applies it the next time it's drawn.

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
}

impl Fonts {
    pub fn new(family: &str) -> Fonts {
        Fonts {
            body: Font::new(&format!("{family} 10")),
            small: Font::new(&format!("{family} 8.5")),
            bold: Font::new(&format!("{family} Bold 10")),
            title: Font::new(&format!("{family} Bold 14")),
            icon: Font::new(&format!("{family} 12")),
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
}

impl<'a> Ui<'a> {
    pub fn new(cr: &'a cairo::Context, p: &'a Palette, f: &'a Fonts, inp: &'a mut Input, st: &'a mut Persist) -> Ui<'a> {
        Ui { cr, p, f, inp, st, changed: false, hovered: None, order: vec![], row_r: None, kbd_r: None, index: None, again: false, pending: None, bottom: std::cell::Cell::new(0.0) }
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
        let p = self.p;
        let cy = r.y + r.h / 2.0;
        match self.row_r.filter(|rr| cy >= rr.y && cy <= rr.y + rr.h) {
            Some(rr) => {
                let (cr_, cg, cb) = p.accent.f();
                self.cr.set_source_rgba(cr_, cg, cb, 0.10);
                x::rounded(self.cr, rr.x, rr.y, rr.w, rr.h, 9.0);
                let _ = self.cr.fill();
                self.stroke(rr, 9.0, p.accent.mix(p.base, 0.35), 1.5);
                self.rect(R::new(rr.x, rr.y + 10.0, 3.0, rr.h - 20.0), 1.5, p.accent);
                self.kbd_r = Some(rr);
            }
            None => {
                let ring = R::new(r.x - 4.0, r.y - 4.0, r.w + 8.0, r.h + 8.0);
                self.stroke(ring, 9.0, p.accent, 2.0);
                self.kbd_r = Some(ring);
            }
        }
        self.st.act.take()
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
    /// Start a row's text: `label` (+ `desc` under it) from `x`, centred on `cy`. It's drawn by
    /// `flush_row`, clipped to end before the row's controls.
    pub fn row_text(&mut self, label: &str, desc: &str, x: f64, cy: f64, right: f64, (top, bottom): (f64, f64)) {
        self.flush_row();
        self.pending = Some(RowText { label: label.into(), desc: desc.into(), x, cy, right, top, bottom, ctrl_x: right });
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
        if t.desc.is_empty() {
            self.f.body.draw_clipped(self.cr, &t.label, t.x, t.cy, room, self.p.text);
        } else {
            self.f.body.draw_clipped(self.cr, &t.label, t.x, t.cy - 8.0, room, self.p.text);
            self.f.small.draw_clipped(self.cr, &t.desc, t.x, t.cy + 9.0, room, self.p.overlay1);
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
        let (hov, clicked) = self.press(key, r);
        let p = self.p;
        let (bg, fg) = if primary {
            (if hov { p.accent.mix(p.text, 0.15) } else { p.accent }, p.crust)
        } else {
            (if hov { p.surface1 } else { p.surface0 }, p.text)
        };
        self.rect(r, 6.0, bg);
        let w = self.measure(&self.f.bold, label);
        let f = if primary { &self.f.bold } else { &self.f.body };
        self.text(f, label, r.x + (r.w - w) / 2.0, r.y + r.h / 2.0, fg);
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
        let p = self.p;
        self.rect(r, h / 2.0, if *v { p.accent } else { p.surface1 });
        let kx = if *v { r.x + w - h + 3.0 } else { r.x + 3.0 };
        self.rect(R::new(kx, r.y + 3.0, h - 6.0, h - 6.0), (h - 6.0) / 2.0, if *v { p.crust } else { p.overlay1 });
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
        let p = self.p;
        let t = ((*v - min) / (max - min)).clamp(0.0, 1.0);
        let cy = r.y + r.h / 2.0;
        self.rect(R::new(r.x, cy - 2.0, r.w, 4.0), 2.0, p.surface1);
        self.rect(R::new(r.x, cy - 2.0, r.w * t, 4.0), 2.0, p.accent);
        let kx = r.x + r.w * t;
        let kr = if hov || self.st.active == Some(k) { 8.0 } else { 7.0 };
        self.cr.arc(kx, cy, kr, 0.0, std::f64::consts::TAU);
        x::set(self.cr, p.text);
        let _ = self.cr.fill();
        self.changed |= changed;
        changed
    }

    /// [−] value [+], right edge at `right`. Scroll wheel works too.
    #[allow(clippy::too_many_arguments)]
    pub fn stepper(&mut self, key: &str, right: f64, cy: f64, v: &mut f64, min: f64, max: f64, step: f64, fmt: &dyn Fn(f64) -> String) -> bool {
        let bw = 26.0;
        let vw = 64.0;
        let x0 = right - bw * 2.0 - vw;
        let whole = R::new(x0, cy - 13.0, bw * 2.0 + vw, 26.0);
        let p = self.p;
        self.rect(whole, 6.0, p.surface0);
        let (hov, _) = (whole.contains(self.inp.mouse), ());
        let minus = R::new(x0, cy - 13.0, bw, 26.0);
        let plus = R::new(right - bw, cy - 13.0, bw, 26.0);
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
        if hm {
            self.rect(minus, 6.0, p.surface1);
        }
        if hp {
            self.rect(plus, 6.0, p.surface1);
        }
        self.text(&self.f.bold, "−", minus.x + 9.0, cy, if *v <= min { p.overlay0 } else { p.text });
        self.text(&self.f.bold, "+", plus.x + 9.0, cy, if *v >= max { p.overlay0 } else { p.text });
        let label = fmt(*v);
        let w = self.measure(&self.f.body, &label);
        self.text(&self.f.body, &label, x0 + bw + (vw - w) / 2.0, cy, p.text);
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
        let whole = R::new(x, cy - 14.0, total, 28.0);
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
        self.rect(whole, 7.0, p.surface0);
        x += 2.0;
        for ((val, label), w) in opts.iter().zip(widths) {
            let r = R::new(x, cy - 12.0, w, 24.0);
            let (hov, clicked) = self.hit(id(&format!("{key}/{val}")), r);
            if clicked && v != val {
                *v = val.to_string();
                changed = true;
            }
            let sel = v == val;
            if sel {
                self.rect(r, 6.0, p.accent);
            } else if hov {
                self.rect(r, 6.0, p.surface1);
            }
            let f = if sel { &self.f.bold } else { &self.f.body };
            let tw = self.measure(f, label);
            self.text(f, label, x + (w - tw) / 2.0, cy, if sel { p.crust } else { p.subtext1 });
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
        self.rect(r, 6.0, p.surface0);
        if focused {
            self.stroke(r, 6.0, p.accent, 1.5);
        } else if hov {
            self.stroke(r, 6.0, p.surface2, 1.0);
        }
        let cy = r.y + r.h / 2.0;
        let shown = if secret { "•".repeat(v.chars().count()) } else { v.clone() };
        if shown.is_empty() && !focused {
            self.f.body.draw_clipped(self.cr, placeholder, r.x + 10.0, cy, r.w - 20.0, p.overlay0);
        } else {
            // keep the end of long text visible
            let mut s = shown.clone();
            while self.measure(&self.f.body, &s) > r.w - 22.0 && !s.is_empty() {
                s.remove(0);
            }
            let w = self.text(&self.f.body, &s, r.x + 10.0, cy, p.text);
            if focused {
                self.rect(R::new(r.x + 11.0 + w, r.y + 6.0, 1.5, r.h - 12.0), 0.0, p.rosewater);
            }
        }
        if changed && !secret {
            self.changed = true;
        }
        changed
    }

    /// Row of colour dots; `names` are palette colour names.
    pub fn swatches(&mut self, key: &str, x: f64, cy: f64, v: &mut String, names: &[&str]) -> bool {
        let mut changed = false;
        let whole = R::new(x, cy - 10.0, names.len() as f64 * 23.0, 20.0);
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
            let cx = x + i as f64 * 23.0 + 10.0;
            let (hov, clicked) = self.hit(id(&format!("{key}/{n}")), R::new(cx - 10.0, cy - 10.0, 21.0, 20.0));
            if clicked && v != n {
                *v = n.to_string();
                changed = true;
            }
            if v == n {
                self.cr.arc(cx, cy, 10.0, 0.0, std::f64::consts::TAU);
                x::set(self.cr, self.p.text);
                let _ = self.cr.fill();
            }
            self.cr.arc(cx, cy, if hov || v == n { 7.5 } else { 7.0 }, 0.0, std::f64::consts::TAU);
            x::set(self.cr, c);
            let _ = self.cr.fill();
        }
        self.changed |= changed;
        changed
    }
}
