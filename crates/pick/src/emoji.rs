//! Emoji picker: a grid of big emoji with category tabs, "Frequently used" first.
//!
//!   dusk-pick emoji
//!
//! Vim keys: h j k l (or arrows) move, Ctrl+d / Ctrl+u half a page, g / G first and last,
//! Tab / Shift+Tab next and previous category. Enter or Space copies the emoji and closes.
//! `/` starts a search (all words must be in the name); Enter keeps the results so you can
//! move through them, Esc drops them. q or Esc closes. Clicks and the wheel work too.

use crate::emojidata::{self as data, Emoji, Line};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette};
use std::collections::HashMap;

const COLS: usize = 9;
const CELL: f64 = 44.0;
const PAD: f64 = 14.0;
const SEARCH_H: f64 = 36.0;
const TABS_H: f64 = 36.0;
const HEAD_LINE: f64 = 26.0;
const VIEW_ROWS: f64 = 6.0;
const VIEW_H: f64 = VIEW_ROWS * CELL + HEAD_LINE;
const FOOT_H: f64 = 50.0;
const W: f64 = PAD * 2.0 + COLS as f64 * CELL;
const TABS_Y: f64 = PAD + SEARCH_H + 8.0;
const GRID_Y: f64 = TABS_Y + TABS_H + 8.0;
const FOOT_Y: f64 = GRID_Y + VIEW_H + 8.0;
const H: f64 = FOOT_Y + FOOT_H + PAD;
const RECENT: usize = COLS * 2;

struct State {
    lines: Vec<Line>,
    ys: Vec<f64>,
    /// Selected grid row (an index into `lines`) and column.
    row: Option<usize>,
    col: usize,
    scroll: f64,
    query: String,
    searching: bool,
    hover: Option<(usize, usize)>,
}

fn line_h(l: &Line) -> f64 {
    match l {
        Line::Head { .. } => HEAD_LINE,
        Line::Cells(_) => CELL,
    }
}

impl State {
    fn rebuild(&mut self, list: &[Emoji], recent: &[usize]) {
        self.lines = data::lines(list, recent, &self.query, COLS);
        let mut y = 0.0;
        self.ys = self
            .lines
            .iter()
            .map(|l| {
                let at = y;
                y += line_h(l);
                at
            })
            .collect();
        self.row = data::first_row(&self.lines);
        self.col = 0;
        self.scroll = 0.0;
        self.hover = None;
    }

    fn content_h(&self) -> f64 {
        self.lines.last().map(|l| self.ys[self.ys.len() - 1] + line_h(l)).unwrap_or(0.0)
    }

    fn row_len(&self, r: usize) -> usize {
        match &self.lines[r] {
            Line::Cells(v) => v.len(),
            _ => 0,
        }
    }

    fn selected(&self) -> Option<usize> {
        match self.lines.get(self.row?)? {
            Line::Cells(v) => v.get(self.col).copied(),
            _ => None,
        }
    }

    fn go(&mut self, r: Option<usize>, col: usize) {
        if let Some(r) = r {
            self.row = Some(r);
            self.col = col.min(self.row_len(r).saturating_sub(1));
            self.reveal();
        }
    }

    /// Scroll so the selected row shows (with its heading, when it's the first row).
    fn reveal(&mut self) {
        let Some(r) = self.row else { return };
        let mut top = self.ys[r];
        if r > 0 && matches!(self.lines[r - 1], Line::Head { .. }) {
            top = self.ys[r - 1];
        }
        if top < self.scroll {
            self.scroll = top;
        }
        if self.ys[r] + CELL > self.scroll + VIEW_H {
            self.scroll = self.ys[r] + CELL - VIEW_H;
        }
        self.clamp();
    }

    fn clamp(&mut self) {
        self.scroll = self.scroll.clamp(0.0, (self.content_h() - VIEW_H).max(0.0));
    }

    fn step(&mut self, dir: isize) {
        if let Some(r) = self.row.and_then(|r| data::row_step(&self.lines, r, dir)) {
            self.go(Some(r), self.col);
        }
    }

    fn next(&mut self) {
        let Some(r) = self.row else { return };
        if self.col + 1 < self.row_len(r) {
            self.col += 1;
        } else if let Some(n) = data::row_step(&self.lines, r, 1) {
            self.go(Some(n), 0);
        }
    }

    fn prev(&mut self) {
        let Some(r) = self.row else { return };
        if self.col > 0 {
            self.col -= 1;
        } else if let Some(p) = data::row_step(&self.lines, r, -1) {
            let last = self.row_len(p).saturating_sub(1);
            self.go(Some(p), last);
        }
    }

    /// Tab index: 0 is "Frequently used", 1.. are the groups.
    fn tab(&self) -> Option<usize> {
        if !self.query.is_empty() {
            return None;
        }
        Some(match data::group_of(&self.lines, self.row?) {
            Some(g) => g + 1,
            None => 0,
        })
    }

    fn jump_tab(&mut self, t: usize) {
        let r = if t == 0 { data::first_row(&self.lines) } else { data::row_of_group(&self.lines, t - 1) };
        if let Some(r) = r {
            self.row = Some(r);
            self.col = 0;
            // put the section at the top
            self.scroll = if r > 0 { self.ys[r - 1] } else { 0.0 };
            self.clamp();
        }
    }

    fn cycle_tab(&mut self, dir: isize) {
        let Some(cur) = self.tab() else { return };
        let mut t = cur as isize;
        for _ in 0..=data::GROUPS.len() {
            t = (t + dir).rem_euclid(data::GROUPS.len() as isize + 1);
            let has = if t == 0 { matches!(self.lines.first(), Some(Line::Head { group: None, .. })) } else { data::row_of_group(&self.lines, t as usize - 1).is_some() };
            if has {
                self.jump_tab(t as usize);
                return;
            }
        }
    }

    /// The grid cell under a point in the window.
    fn hit(&self, x: f64, y: f64) -> Option<(usize, usize)> {
        if !(GRID_Y..GRID_Y + VIEW_H).contains(&y) || x < PAD {
            return None;
        }
        let cy = y - GRID_Y + self.scroll;
        let i = self.ys.iter().rposition(|&ly| ly <= cy)?;
        let c = ((x - PAD) / CELL) as usize;
        (c < self.row_len(i)).then_some((i, c))
    }
}

fn tab_at(x: f64, y: f64) -> Option<usize> {
    if !(TABS_Y..TABS_Y + TABS_H).contains(&y) {
        return None;
    }
    let n = data::GROUPS.len() + 1;
    let tw = (W - PAD * 2.0) / n as f64;
    let t = ((x - PAD) / tw).floor();
    (t >= 0.0 && (t as usize) < n).then_some(t as usize)
}

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let list = data::load();
    // most used first
    let recent: Vec<usize> = {
        let at: HashMap<&str, usize> = list.iter().enumerate().map(|(i, e)| (e.e.as_str(), i)).collect();
        let mut used: Vec<(u32, usize)> = crate::sources::usage().into_iter().filter_map(|(k, n)| Some((n, *at.get(k.strip_prefix("emoji:")?)?))).collect();
        used.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        used.into_iter().take(RECENT).map(|(_, i)| i).collect()
    };
    let p = cfg.palette();
    let base = Font::new(&cfg.font);
    let fonts = Fonts { text: base.sized(1.0), bold: base.bold(), small: base.sized(0.88), emoji: base.sized(1.75), tab: base.sized(1.3), big: base.sized(2.2) };

    let mon = {
        let q = xc.conn.query_pointer(xc.root)?.reply()?;
        let (px, py) = (q.root_x as i32, q.root_y as i32);
        xc.monitors()
            .into_iter()
            .find(|m| px >= m.x as i32 && py >= m.y as i32 && px < m.x as i32 + m.w as i32 && py < m.y as i32 + m.h as i32)
            .unwrap_or_else(|| xc.primary_monitor())
    };
    let (w16, h16) = (W as u16, H as u16);
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - H) / 2.0) as i16, w: w16, h: h16 };
    let (win, gc) = xc.popup(rect, "dusk emoji")?;
    let keymap = Keymap::load(&xc)?;

    let mut st = State { lines: vec![], ys: vec![], row: None, col: 0, scroll: 0.0, query: String::new(), searching: false, hover: None };
    st.rebuild(&list, &recent);

    let draw = |st: &State| -> Res<()> {
        let surf = x::new_surface(w16, h16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &fonts, &p, st, &list)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(&st)?;
    let half = (VIEW_ROWS / 2.0) as usize;
    let chosen = loop {
        let before = (st.row, st.col, st.scroll, st.query.clone(), st.searching, st.hover);
        match xc.conn.wait_for_event()? {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                let shift = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
                st.hover = None;
                // moving works in both modes
                match (k, ctrl) {
                    (Key::Right, _) => st.next(),
                    (Key::Left, _) => st.prev(),
                    (Key::Down, _) => st.step(1),
                    (Key::Up, _) => st.step(-1),
                    (Key::PageDown, _) | (Key::Char('d'), true) => (0..half).for_each(|_| st.step(1)),
                    (Key::PageUp, _) => (0..half).for_each(|_| st.step(-1)),
                    (Key::Char('u'), true) if !st.searching => (0..half).for_each(|_| st.step(-1)),
                    (Key::Tab, _) if !st.searching => st.cycle_tab(if shift { -1 } else { 1 }),
                    _ if st.searching => match (k, ctrl) {
                        (Key::Escape, _) | (Key::Char('['), true) => {
                            st.query.clear();
                            st.searching = false;
                            st.rebuild(&list, &recent);
                        }
                        (Key::Enter, _) => st.searching = false,
                        (Key::Char('u'), true) => {
                            st.query.clear();
                            st.rebuild(&list, &recent);
                        }
                        (Key::Backspace, _) if st.query.is_empty() => st.searching = false,
                        (Key::Backspace, _) => {
                            st.query.pop();
                            st.rebuild(&list, &recent);
                        }
                        (Key::Char(c), false) if !c.is_control() => {
                            st.query.push(c);
                            st.rebuild(&list, &recent);
                        }
                        _ => {}
                    },
                    (Key::Char('/'), false) => st.searching = true,
                    (Key::Char('l'), false) => st.next(),
                    (Key::Char('h'), false) => st.prev(),
                    (Key::Char('j'), false) => st.step(1),
                    (Key::Char('k'), false) => st.step(-1),
                    (Key::Char('g'), false) | (Key::Home, _) => {
                        let r = data::first_row(&st.lines);
                        st.go(r, 0);
                    }
                    (Key::Char('G'), false) | (Key::End, _) => {
                        let r = data::last_row(&st.lines);
                        st.go(r, usize::MAX);
                    }
                    (Key::Enter, _) | (Key::Char(' '), false) => {
                        if let Some(i) = st.selected() {
                            break Some(i);
                        }
                    }
                    (Key::Escape, _) | (Key::Char('['), true) if !st.query.is_empty() => {
                        st.query.clear();
                        st.rebuild(&list, &recent);
                    }
                    (Key::Escape, _) | (Key::Char('q'), false) | (Key::Char('['), true) => break None,
                    _ => {}
                }
            }
            Event::MotionNotify(e) => st.hover = st.hit(e.event_x as f64, e.event_y as f64),
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                match e.detail {
                    4 => {
                        st.scroll -= CELL;
                        st.clamp();
                    }
                    5 => {
                        st.scroll += CELL;
                        st.clamp();
                    }
                    3 => break None,
                    _ if x < 0.0 || y < 0.0 || x > W || y > H => break None,
                    1 => {
                        if let Some((r, c)) = st.hit(x, y) {
                            st.row = Some(r);
                            st.col = c;
                            if let Some(i) = st.selected() {
                                break Some(i);
                            }
                        } else if let Some(t) = tab_at(x, y) {
                            if st.query.is_empty() {
                                st.jump_tab(t);
                            }
                        }
                    }
                    _ => {}
                }
                if matches!(e.detail, 4 | 5) {
                    st.hover = st.hit(x, y);
                }
            }
            _ => {}
        }
        if (st.row, st.col, st.scroll, st.query.clone(), st.searching, st.hover) != before {
            draw(&st)?;
        }
    };
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    if let Some(i) = chosen {
        let em = &list[i];
        crate::sources::copy_text(&em.e);
        crate::sources::bump_usage(&format!("emoji:{}", em.e));
        let _ = sys::run_ok("notify-send", &["-t", "1500", &format!("Copied {}", em.e), &em.name]);
    }
    Ok(())
}

struct Fonts {
    text: Font,
    bold: Font,
    small: Font,
    emoji: Font,
    tab: Font,
    big: Font,
}

fn paint(cr: &cairo::Context, f: &Fonts, p: &Palette, st: &State, list: &[Emoji]) -> Res<()> {
    x::panel_bg(cr, W, H, p.base, p.surface1);
    x::set(cr, p.lavender.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
    cr.stroke()?;

    // search
    let sw = W - PAD * 2.0;
    fill_rounded(cr, PAD, PAD, sw, SEARCH_H, 6.0, if st.searching { p.surface1 } else { p.surface0 });
    let cy = PAD + SEARCH_H / 2.0;
    if st.searching {
        x::set(cr, p.accent);
        cr.set_line_width(1.5);
        x::rounded(cr, PAD + 0.75, PAD + 0.75, sw - 1.5, SEARCH_H - 1.5, 6.0);
        cr.stroke()?;
        let tw = f.text.draw_clipped(cr, &format!("/{}", st.query), PAD + 12.0, cy, sw - 30.0, p.text);
        cr.rectangle(PAD + 14.0 + tw, PAD + 10.0, 1.5, SEARCH_H - 20.0);
        cr.fill()?;
    } else if !st.query.is_empty() {
        let tw = f.text.draw_clipped(cr, &format!("/{}", st.query), PAD + 12.0, cy, sw - 110.0, p.text);
        f.small.draw(cr, "Esc clears", PAD + 24.0 + tw, cy, p.overlay0);
    } else {
        f.small.draw_clipped(cr, "/ search   h j k l move   Tab category   Enter copy", PAD + 12.0, cy, sw - 24.0, p.subtext0);
    }

    // category tabs
    let n = data::GROUPS.len() + 1;
    let tw = sw / n as f64;
    let active = st.tab();
    for t in 0..n {
        let tx = PAD + t as f64 * tw;
        let glyph = if t == 0 { "\u{f02da}" } else { data::GROUPS[t - 1].1 };
        let on = active == Some(t);
        if on {
            fill_rounded(cr, tx + 2.0, TABS_Y, tw - 4.0, TABS_H, 6.0, p.surface0);
            fill_rounded(cr, tx + tw / 2.0 - 8.0, TABS_Y + TABS_H - 3.0, 16.0, 3.0, 1.5, p.accent);
        }
        if t == 0 {
            f.tab.draw_centered(cr, glyph, tx + tw / 2.0, TABS_Y + TABS_H / 2.0 - 1.0, if on { p.accent } else { p.overlay1 });
        } else {
            // dim the ones you're not in: paint, then a veil
            f.tab.draw_centered(cr, glyph, tx + tw / 2.0, TABS_Y + TABS_H / 2.0 - 1.0, p.text);
            if !on {
                cr.set_source_rgba(p.base.0 as f64 / 255.0, p.base.1 as f64 / 255.0, p.base.2 as f64 / 255.0, if active.is_none() { 0.65 } else { 0.45 });
                cr.rectangle(tx + 4.0, TABS_Y + 4.0, tw - 8.0, TABS_H - 8.0);
                cr.fill()?;
            }
        }
    }

    // the grid (only rows that can be seen)
    cr.save()?;
    cr.rectangle(PAD - 2.0, GRID_Y, sw + 4.0, VIEW_H);
    cr.clip();
    if st.lines.is_empty() {
        f.text.draw_centered(cr, "No emoji match", W / 2.0, GRID_Y + 40.0, p.subtext0);
    }
    for (i, l) in st.lines.iter().enumerate() {
        let y = GRID_Y + st.ys[i] - st.scroll;
        if y + line_h(l) < GRID_Y || y > GRID_Y + VIEW_H {
            continue;
        }
        match l {
            Line::Head { title, .. } => {
                f.bold.draw(cr, title, PAD + 4.0, y + HEAD_LINE / 2.0 + 2.0, p.subtext0);
            }
            Line::Cells(v) => {
                for (c, &ei) in v.iter().enumerate() {
                    let cx = PAD + c as f64 * CELL;
                    let sel = st.row == Some(i) && st.col == c;
                    if sel {
                        fill_rounded(cr, cx + 2.0, y + 2.0, CELL - 4.0, CELL - 4.0, 8.0, p.accent.mix(p.base, 0.7));
                        x::set(cr, p.accent);
                        cr.set_line_width(1.5);
                        x::rounded(cr, cx + 2.75, y + 2.75, CELL - 5.5, CELL - 5.5, 7.5);
                        cr.stroke()?;
                    } else if st.hover == Some((i, c)) {
                        fill_rounded(cr, cx + 2.0, y + 2.0, CELL - 4.0, CELL - 4.0, 8.0, p.surface0);
                    }
                    f.emoji.draw_centered(cr, &list[ei].e, cx + CELL / 2.0, y + CELL / 2.0, p.text);
                }
            }
        }
    }
    cr.restore()?;
    // a thin scrollbar
    let content = st.content_h();
    if content > VIEW_H {
        let thumb = (VIEW_H * VIEW_H / content).max(24.0);
        let at = GRID_Y + (VIEW_H - thumb) * (st.scroll / (content - VIEW_H)).clamp(0.0, 1.0);
        fill_rounded(cr, W - 8.0, at, 3.0, thumb, 1.5, p.overlay0);
    }

    // the emoji under the cursor (hover wins), bigger, with its name
    fill_rounded(cr, PAD, FOOT_Y, sw, FOOT_H, 8.0, p.surface0);
    let show = st.hover.and_then(|(r, c)| match &st.lines[r] {
        Line::Cells(v) => v.get(c).copied(),
        _ => None,
    });
    if let Some(i) = show.or_else(|| st.selected()) {
        let em = &list[i];
        f.big.draw_centered(cr, &em.e, PAD + FOOT_H / 2.0 + 2.0, FOOT_Y + FOOT_H / 2.0, p.text);
        let mut name = em.name.clone();
        if let Some(first) = name.get(..1) {
            name = first.to_uppercase() + &name[1..];
        }
        let tx = PAD + FOOT_H + 8.0;
        f.bold.draw_clipped(cr, &name, tx, FOOT_Y + FOOT_H / 2.0 - 9.0, sw - FOOT_H - 110.0, p.text);
        f.small.draw_clipped(cr, data::GROUPS[em.group].2, tx, FOOT_Y + FOOT_H / 2.0 + 10.0, sw - FOOT_H - 110.0, p.subtext0);
        let hint = "Enter copies";
        let (hw, _) = f.small.measure(cr, hint);
        f.small.draw(cr, hint, PAD + sw - hw - 12.0, FOOT_Y + FOOT_H / 2.0, p.overlay1);
    }
    Ok(())
}
