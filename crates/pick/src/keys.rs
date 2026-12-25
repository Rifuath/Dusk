//! Everything in Dusk, in two tabs.
//!
//! Popups: each by group with a letter that opens it (or h j k l and Enter, or a click), and the
//! key that opens it directly the next time.
//!
//! Shortcuts: a cheat sheet built from the bindings i3 is running right now (asked over i3's
//! socket; ~/.config/i3/config if that fails), so it is never out of date — change a binding,
//! reload i3, and it shows here.
//!
//!   dusk-pick keys
//!
//! Vim keys in Shortcuts: j / k scroll a line, Ctrl+d / Ctrl+u half a page, Ctrl+f / Ctrl+b a page, g / G
//! top and bottom (arrows, Page Up/Down and the wheel too). `/` starts a search in either tab;
//! Enter opens the lit popup, or keeps the shortcuts found, Esc drops them. q or Esc closes. Nothing is loaded but the
//! config text, so it opens at once.

use crate::keyparse::{self, Group, Row};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::groups;
use dusk_core::ui::{self, FieldState, Kit, RowState, FOOT, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::Config;

const PAD: f64 = ui::EDGE;
const ROW_H: f64 = 26.0;
const GROUP_H: f64 = 32.0;
const GROUP_GAP: f64 = 10.0;
const COL_GAP: f64 = 30.0;
const KEY_GAP: f64 = 16.0;
const CHIP_H: f64 = 20.0;
const CHIP_PAD: f64 = 7.0;
const MAX_DESC: f64 = 250.0;
/// Under the tabs.
const BODY: f64 = TOP + 32.0 + 14.0;
/// The Popups tab: its width, a popup's row, and the strip of those that stand alone.
const W: f64 = 860.0;
const CELL_H: f64 = 30.0;
const ALONE_Y: f64 = BODY + 26.0 + 4.0 * CELL_H + 14.0;
const ALONE_H: f64 = 44.0;
const H: f64 = ALONE_Y + ALONE_H + 12.0 + FOOT;

const KEYS: &[ui::Keys] = &[
    ("Popups", &[("a – z", "open the one with this letter"), ("h/j/k/l", "move"), ("⏎", "open the lit one"), ("Tab", "the shortcuts, and back"), ("/", "search"), ("Ctrl+H/L", "the popups next to this one")]),
    ("Shortcuts", &[("j/k", "scroll"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up"), ("Ctrl+F", "a page down"), ("Ctrl+B", "a page up"), ("g/G", "top, bottom")]),
    ("Anywhere", ui::ANYWHERE),
];

pub fn load_config() -> String {
    if let Ok(c) = dusk_core::i3::I3::connect().and_then(|mut i| i.config()) {
        if !c.trim().is_empty() {
            return c;
        }
    }
    std::fs::read_to_string(dusk_core::config::config_dir().join("i3/config")).unwrap_or_default()
}

#[derive(Clone, Default, PartialEq)]
struct State {
    /// On the shortcuts (else the popups).
    shortcuts: bool,
    /// The lit popup, in `cells`.
    lit: usize,
    query: String,
    /// Typing goes into the search (after `/`, until Enter or Esc).
    searching: bool,
    scroll: f64,
}

/// The shortcuts' tab: a column's keys, words and width, how many columns, its size, and the
/// height that scrolls.
struct Lay {
    key_w: f64,
    desc_w: f64,
    col_w: f64,
    cols: usize,
    w: f64,
    h: f64,
    view_h: f64,
}

/// A popup in the first tab: what it is, its key, and where it's drawn (x, y, width).
struct Cell {
    popup: &'static groups::Popup,
    key: Option<String>,
    x: f64,
    y: f64,
    w: f64,
    /// In the strip of those that stand alone.
    alone: bool,
}

impl Cell {
    /// What its chip says: its letter, or the key it has.
    fn chip(&self) -> &str {
        if self.popup.letter.is_empty() { self.key.as_deref().unwrap_or("⏎") } else { self.popup.letter }
    }

    fn fits(&self, query: &str) -> bool {
        query.is_empty() || crate::sources::popup_score(self.popup, query).is_some()
    }
}

/// Every popup in its place: a column for each group, then the strip.
fn cells(cr: &cairo::Context, k: &Kit, conf: &str) -> Vec<Cell> {
    let col = (W - PAD * 2.0) / groups::GROUPS.len() as f64;
    let execs = dusk_core::i3::execs(conf);
    let mut v = vec![];
    for (g, group) in groups::GROUPS.iter().enumerate() {
        for (i, popup) in group.popups.iter().enumerate() {
            v.push(Cell { popup, key: popup.key(&execs), x: PAD + g as f64 * col, y: BODY + 26.0 + i as f64 * CELL_H, w: col - 8.0, alone: false });
        }
    }
    let mut x = PAD + 12.0 + k.sb.measure(cr, "ON THEIR OWN").0 + 14.0;
    for popup in &groups::ALONE {
        let mut c = Cell { popup, key: popup.key(&execs), x, y: ALONE_Y + (ALONE_H - CELL_H) / 2.0, w: 0.0, alone: true };
        c.w = 8.0 + k.key_w(cr, c.chip()) + 7.0 + k.sb.measure(cr, popup.name).0 + 8.0;
        x += c.w + 4.0;
        v.push(c);
    }
    v
}

/// The popup to light after `from`, one step in a direction: the nearest that way. Up and down
/// also go between the groups and the strip under them.
fn beside(cells: &[Cell], from: usize, (dx, dy): (f64, f64), query: &str) -> usize {
    let Some(at) = cells.get(from) else { return 0 };
    // (`x` and not the middle: the strip's are as wide as their names)
    let far = |c: &Cell| {
        let (x, y) = (c.x - at.x, c.y - at.y);
        let (along, across) = if dx != 0.0 { (x * dx, y.abs()) } else { (y * dy, x.abs()) };
        (along > 1.0 && (dy != 0.0 || c.alone == at.alone)).then_some(along + across * 4.0)
    };
    let near = cells.iter().enumerate().filter(|(_, c)| c.fits(query)).filter_map(|(i, c)| Some((i, far(c)?)));
    near.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(from, |(i, _)| i)
}

/// The popups by group, with their letters.
fn draw_popups(cr: &cairo::Context, k: &Kit, cells: &[Cell], st: &State) {
    let p = &k.p;
    let found = cells.iter().filter(|c| c.fits(&st.query)).count();
    if found == 0 {
        k.empty(cr, W, (BODY + H - FOOT) / 2.0 - 10.0, ui::G_SEARCH, &format!("No popup called “{}”", st.query), "Tab looks in the shortcuts");
    } else {
        let col = (W - PAD * 2.0) / groups::GROUPS.len() as f64;
        let any = |of: &[groups::Popup]| cells.iter().any(|c| c.fits(&st.query) && of.iter().any(|p| std::ptr::eq(p, c.popup)));
        for (g, group) in groups::GROUPS.iter().enumerate().filter(|(_, g)| any(g.popups)) {
            k.caption(cr, PAD + 8.0 + g as f64 * col, BODY + 10.0, group.name);
        }
        if any(&groups::ALONE) {
            k.card(cr, PAD, ALONE_Y, W - PAD * 2.0, ALONE_H);
            k.caption(cr, PAD + 12.0, ALONE_Y + ALONE_H / 2.0, "On their own");
        }
    }
    for (i, c) in cells.iter().enumerate().filter(|(_, c)| c.fits(&st.query)) {
        let (s, cy) = (RowState::of(i == st.lit, false), c.y + CELL_H / 2.0);
        k.row(cr, c.x, c.y + 1.0, c.w, CELL_H - 2.0, s);
        let kw = k.key(cr, c.x + 8.0, cy, c.chip());
        // the names of a column start together
        let x = c.x + 8.0 + if c.alone { kw + 7.0 } else { kw.max(18.0) + 8.0 };
        (if s.lit() { &k.b } else if c.alone { &k.s } else { &k.f }).draw_clipped(cr, c.popup.name, x, cy, c.x + c.w - x, if s.lit() { p.text } else { p.subtext1 });
    }
    // what the lit one is, and how to get there without this popup
    let lit = cells.get(st.lit).filter(|c| c.fits(&st.query));
    let left = lit.map_or(String::new(), |c| match &c.key {
        Some(key) => format!("{}: next time, {key}", c.popup.name),
        None => format!("{}: {}", c.popup.name, c.popup.what),
    });
    let keys: &[(&str, &str)] = if found == 0 { &[("Tab", "shortcuts"), ("Esc", "clear")] } else if st.searching { &[("⏎", "open"), ("Esc", "clear")] } else { &[("⏎", "open"), ("/", "search"), ("?", "all keys")] };
    k.foot(cr, W, H, &left, p.accent, keys);
}

/// The title, the search field and the two tabs.
fn draw_top(cr: &cairo::Context, k: &Kit, w: f64, st: &State, sub: &str) {
    k.head(cr, w, "\u{f003b}", k.p.accent, "Everything in Dusk", sub, "");
    let fw = 250.0f64.min(w / 2.0 - PAD);
    k.field(cr, w - PAD - fw, 20.0, fw, ui::G_SEARCH, &st.query, "Search", if st.searching { FieldState::Typing } else { FieldState::Rest });
    k.tabs(cr, PAD, TOP, w - PAD * 2.0, &[("Popups", String::new()), ("Shortcuts", String::new())], st.shortcuts as usize, None);
}

fn is_modifier(k: &str) -> bool {
    matches!(k, "Super" | "Alt" | "Ctrl" | "Shift" | "AltGr")
}

/// Width of a row's key chips ("or" between alternatives).
fn keys_width(cr: &cairo::Context, k: &Kit, r: &Row) -> f64 {
    let (or_w, _) = k.s.measure(cr, "or");
    let mut w = 0.0;
    for (i, combo) in r.keys.iter().enumerate() {
        if i > 0 {
            w += or_w + 12.0;
        }
        for (j, t) in combo.iter().enumerate() {
            if j > 0 {
                w += 4.0;
            }
            w += k.s.measure(cr, t).0 + CHIP_PAD * 2.0;
        }
    }
    w
}

fn group_height(g: &Group) -> f64 {
    GROUP_H + g.rows.len() as f64 * ROW_H + GROUP_GAP
}

/// Split groups (in order) into `cols` columns of about equal height.
fn columns(groups: &[Group], cols: usize) -> Vec<Vec<&Group>> {
    let total: f64 = groups.iter().map(group_height).sum();
    let target = total / cols as f64;
    let mut out: Vec<Vec<&Group>> = vec![vec![]];
    let mut h = 0.0;
    for (i, g) in groups.iter().enumerate() {
        let gh = group_height(g);
        let left = groups.len() - i;
        let cols_left = cols - out.len();
        // start a new column when this one is full (or the rest must spread out)
        if !out.last().unwrap().is_empty() && cols_left > 0 && (h + gh / 2.0 > target || left <= cols_left) {
            out.push(vec![]);
            h = 0.0;
        }
        out.last_mut().unwrap().push(g);
        h += gh;
    }
    out
}

fn col_height(c: &[&Group]) -> f64 {
    c.iter().map(|g| group_height(g)).sum::<f64>() - GROUP_GAP
}

pub fn run(xc: Xc, cfg: &Config, args: &crate::Args) -> Res<()> {
    let conf = load_config();
    let groups = keyparse::parse(&conf);
    let k = Kit::new(cfg);
    let p = &k.p;

    let cr = cairo::Context::new(x::new_surface(1, 1))?;
    let cells = cells(&cr, &k, &conf);
    let mon = xc.pointer_monitor();
    let content_for = |gs: &[Group], c: usize| columns(gs, c).iter().map(|c| col_height(c)).fold(0.0, f64::max);
    let top = BODY;
    // the shortcuts' tab, measured the first time it's opened: there are many
    let lay = std::cell::LazyCell::new(|| {
        let rows = groups.iter().flat_map(|g| g.rows.iter());
        let kw = rows.clone().map(|r| keys_width(&cr, &k, r)).fold(0.0, f64::max);
        let dw = rows.map(|r| k.f.measure(&cr, &r.desc).0).fold(0.0, f64::max).min(MAX_DESC);
        let (key_w, desc_w) = (kw.max(80.0), dw.max(120.0));
        let col_w = key_w + KEY_GAP + desc_w;
        let width_for = |c: usize| PAD * 2.0 + c as f64 * col_w + (c - 1) as f64 * COL_GAP;
        let max_h = (mon.h as f64 * 0.85).floor();
        let max_cols = (1..=4).filter(|&c| width_for(c) <= mon.w as f64 - 60.0).max().unwrap_or(1);
        // fewest columns that fit the height; otherwise as many as fit the width, and it scrolls
        let cols = (1..=max_cols).find(|&c| top + content_for(&groups, c) + 12.0 + FOOT <= max_h).unwrap_or(max_cols);
        let h = (top + content_for(&groups, cols) + 12.0 + FOOT).clamp(260.0, max_h);
        Lay { key_w, desc_w, col_w, cols, w: width_for(cols).max(560.0), h, view_h: h - top - 12.0 - FOOT }
    });
    let size = |st: &State| if st.shortcuts { (lay.w, lay.h) } else { (W, H) };
    let at = |st: &State| crate::place(&xc, cfg, args, size(st).0 as u16, size(st).1 as u16);
    let mut st = State::default();
    let (win, gc) = xc.popup(at(&st), "dusk keys")?;
    let keymap = Keymap::load(&xc)?;

    let filtered = |query: &str| -> Vec<Group> {
        if query.is_empty() {
            return groups.clone();
        }
        let q = query.to_lowercase();
        groups
            .iter()
            .filter_map(|g| {
                let rows: Vec<Row> = g.rows.iter().filter(|r| keyparse::matches(r, query) || g.title.to_lowercase().contains(&q)).cloned().collect();
                (!rows.is_empty()).then(|| Group { title: g.title.clone(), rows })
            })
            .collect()
    };
    let max_scroll = |query: &str| -> f64 {
        let shown = filtered(query);
        (content_for(&shown, lay.cols.min(shown.len().max(1))) - lay.view_h).max(0.0)
    };

    let draw = |st: &State| -> Res<()> {
        let surf = x::new_surface(size(st).0 as u16, size(st).1 as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            k.frame(&cr, size(st).0, size(st).1);
        }
        if !st.shortcuts {
            let cr = cairo::Context::new(&surf)?;
            draw_top(&cr, &k, W, st, "Press a letter, or / to search");
            draw_popups(&cr, &k, &cells, st);
        } else {
            let Lay { key_w, desc_w, col_w, cols, w, h, view_h } = *lay;
            let cr = cairo::Context::new(&surf)?;
            let n: usize = groups.iter().map(|g| g.rows.len()).sum();
            draw_top(&cr, &k, w, st, &format!("{n} shortcuts, as i3 has them now"));

            let shown = filtered(&st.query);
            let hits: usize = shown.iter().map(|g| g.rows.len()).sum();
            let left = if st.query.is_empty() { String::new() } else { format!("{hits} found") };
            if st.searching {
                k.foot(&cr, w, h, &left, p.subtext0, &[("⏎", "keep results"), ("Esc", "clear")]);
            } else {
                k.foot(&cr, w, h, &left, p.subtext0, &[("j/k", "scroll"), ("/", "search"), ("?", "all keys")]);
            }
            if shown.is_empty() {
                k.empty(&cr, w, top + view_h / 2.0, ui::G_SEARCH, &format!("No shortcut matches “{}”", st.query), "Try a key (Super) or a word (volume)");
            }
            let cols_now = cols.min(shown.len().max(1));
            cr.save()?;
            cr.rectangle(0.0, top - 4.0, w, view_h + 8.0);
            cr.clip();
            for (ci, col) in columns(&shown, cols_now).iter().enumerate() {
                let x0 = PAD + ci as f64 * (col_w + COL_GAP);
                let mut y = top - st.scroll;
                for g in col {
                    k.caption(&cr, x0, y + GROUP_H / 2.0, &g.title);
                    y += GROUP_H;
                    for r in &g.rows {
                        // only what can be seen
                        if y + ROW_H > top - 4.0 && y < top + view_h + 4.0 {
                            draw_keys(&cr, &k, r, x0, y + ROW_H / 2.0)?;
                            k.f.draw_clipped(&cr, &r.desc, x0 + key_w + KEY_GAP, y + ROW_H / 2.0, desc_w, p.subtext1);
                        }
                        y += ROW_H;
                    }
                    y += GROUP_GAP;
                }
            }
            cr.restore()?;
            // scrollbar when there is more than fits
            let content = content_for(&shown, cols_now);
            k.scroll_px(&cr, w, top, view_h, st.scroll, content);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(&st)?;
    loop {
        let before = st.clone();
        let mut open = None;
        let Some(ev) = k.event(&xc, &keymap, xc.wait()?) else { continue };
        match ev {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                let view_h = if st.shortcuts { lay.view_h } else { 0.0 };
                let half = (view_h / 2.0).max(ROW_H);
                match (key, ctrl) {
                    (Key::Tab, _) => {
                        st.shortcuts = !st.shortcuts;
                        st.scroll = 0.0;
                    }
                    // typing: the same in both tabs, but for Enter
                    (Key::Enter, _) if !st.shortcuts => open = Some(st.lit),
                    (Key::Down, _) if !st.shortcuts => st.lit = beside(&cells, st.lit, (0.0, 1.0), &st.query),
                    (Key::Up, _) if !st.shortcuts => st.lit = beside(&cells, st.lit, (0.0, -1.0), &st.query),
                    (Key::Right, _) if !st.shortcuts => st.lit = beside(&cells, st.lit, (1.0, 0.0), &st.query),
                    (Key::Left, _) if !st.shortcuts => st.lit = beside(&cells, st.lit, (-1.0, 0.0), &st.query),
                    (Key::Char(c), false) if !st.shortcuts && !st.searching && !matches!(c, '/' | '?' | 'q') => match c {
                        'j' => st.lit = beside(&cells, st.lit, (0.0, 1.0), &st.query),
                        'k' => st.lit = beside(&cells, st.lit, (0.0, -1.0), &st.query),
                        'l' => st.lit = beside(&cells, st.lit, (1.0, 0.0), &st.query),
                        'h' => st.lit = beside(&cells, st.lit, (-1.0, 0.0), &st.query),
                        ' ' => open = Some(st.lit),
                        c => open = cells.iter().position(|x| x.popup.letter == c.to_lowercase().to_string()),
                    },
                    // keys that scroll in both modes
                    (Key::Down, _) => st.scroll += ROW_H,
                    (Key::Up, _) => st.scroll -= ROW_H,
                    (Key::PageDown, _) | (Key::Char('d'), true) => st.scroll += half,
                    (Key::PageUp, _) | (Key::Char('u'), true) if !st.searching => st.scroll -= half,
                    (Key::Char('f'), true) => st.scroll += view_h,
                    (Key::Char('b'), true) => st.scroll -= view_h,
                    _ if st.searching => match (key, ctrl) {
                        (Key::Escape, _) | (Key::Char('['), true) => {
                            st.query.clear();
                            st.searching = false;
                        }
                        (Key::Enter, _) => st.searching = false,
                        (Key::Char('u'), true) => st.query.clear(),
                        (Key::Backspace, _) if st.query.is_empty() => st.searching = false,
                        (Key::Backspace, _) => {
                            st.query.pop();
                        }
                        (Key::Char(c), false) if !c.is_control() => {
                            st.query.push(c);
                            st.scroll = 0.0;
                        }
                        _ => {}
                    },
                    (Key::Char('/'), false) => st.searching = true,
                    (Key::Char('?'), false) => k.open_help(&xc, win, "everything", KEYS)?,
                    (Key::Char('j'), false) => st.scroll += ROW_H,
                    (Key::Char('k'), false) => st.scroll -= ROW_H,
                    (Key::Char('g'), false) | (Key::Home, _) => st.scroll = 0.0,
                    (Key::Char('G'), false) | (Key::End, _) => st.scroll = f64::MAX,
                    (Key::Escape, _) | (Key::Char('['), true) if !st.query.is_empty() => {
                        st.query.clear();
                        st.scroll = 0.0;
                    }
                    (Key::Escape, _) | (Key::Char('q'), false) | (Key::Char('['), true) => break,
                    _ => {}
                }
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                match e.detail {
                    4 => st.scroll -= ROW_H * 3.0,
                    5 => st.scroll += ROW_H * 3.0,
                    3 => break,
                    _ if x < 0.0 || y < 0.0 || x > size(&st).0 || y > size(&st).1 => break,
                    1 => {
                        if let Some(t) = Kit::tab_at(PAD, TOP, size(&st).0 - PAD * 2.0, 2, x, y) {
                            st.shortcuts = t == 1;
                            st.scroll = 0.0;
                        } else if !st.shortcuts {
                            open = cell_at(&cells, x, y, &st.query);
                        }
                    }
                    _ => {}
                }
            }
            Event::MotionNotify(e) if !st.shortcuts => st.lit = cell_at(&cells, e.event_x as f64, e.event_y as f64, &st.query).unwrap_or(st.lit),
            _ => {}
        }
        if st.query != before.query {
            // the best match, not the first
            let score = |c: &Cell| crate::sources::popup_score(c.popup, &st.query);
            st.lit = (0..cells.len()).rev().filter(|&i| score(&cells[i]).is_some()).max_by_key(|&i| score(&cells[i])).unwrap_or(0);
        }
        if let Some(c) = open.and_then(|i| cells.get(i)).filter(|c| c.fits(&st.query)) {
            // (this popup's own row: its other tab)
            if c.popup.kinds.contains(&"keys") {
                (st.shortcuts, st.scroll) = (true, 0.0);
            } else {
                groups::go(c.popup.kinds[0]);
                break;
            }
        }
        st.scroll = if st.shortcuts { st.scroll.clamp(0.0, max_scroll(&st.query)) } else { 0.0 };
        if st.shortcuts != before.shortcuts {
            xc.resize(win, at(&st))?;
        }
        if st != before {
            draw(&st)?;
        }
    }
    xc.close(win);
    Ok(())
}

fn cell_at(cells: &[Cell], x: f64, y: f64, query: &str) -> Option<usize> {
    cells.iter().position(|c| c.fits(query) && x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + CELL_H)
}

fn draw_keys(cr: &cairo::Context, k: &Kit, r: &Row, x0: f64, cy: f64) -> Res<()> {
    let p = &k.p;
    let mut x = x0;
    for (i, combo) in r.keys.iter().enumerate() {
        if i > 0 {
            x += 6.0;
            x += k.s.draw(cr, "or", x, cy, k.quiet);
            x += 6.0;
        }
        for (j, t) in combo.iter().enumerate() {
            if j > 0 {
                x += 4.0;
            }
            let (tw, _) = k.s.measure(cr, t);
            let cw = tw + CHIP_PAD * 2.0;
            let (bg, fg) = if is_modifier(t) { (p.accent.mix(p.base, 0.78), p.accent) } else { (p.surface0, p.text) };
            fill_rounded(cr, x, cy - CHIP_H / 2.0, cw, CHIP_H, 5.0, bg);
            k.s.draw(cr, t, x + CHIP_PAD, cy, fg);
            x += cw;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// To see it: DUSK_KEYS_PNG=dir cargo test -p dusk-pick everything_in_dusk
    #[test]
    fn everything_in_dusk() {
        let conf = "bindsym Mod4+Shift+d exec dusk-pick storage\nbindsym Mod4+d exec dusk-pick apps\nbindsym Print exec dusk-pick screenshot\nbindsym Mod4+p exec dusk-pick color\nbindsym Mod4+Escape exec dusk-pick power";
        let k = Kit::with(dusk_core::Palette::theme("mocha", 0.6), "JetBrainsMono Nerd Font 9");
        let all = cells(&cairo::Context::new(x::new_surface(1, 1)).unwrap(), &k, conf);
        let at = |kind: &str| all.iter().position(|c| c.popup.kinds[0] == kind).unwrap();
        assert!(all.iter().all(|c| c.x + c.w <= W - PAD), "the strip is too long");
        let go = |from: &str, way| all[beside(&all, at(from), way, "")].popup.kinds[0];
        let (left, right, up, down) = ((-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0));
        assert_eq!((go("apps", right), go("apps", down), go("apps", left), go("apps", up)), ("now", "clip", "apps", "apps"));
        assert_eq!(go("vault", right), "notes"); // a shorter column: its last one
        assert_eq!(go("keys", down), "windows"); // the strip
        assert_eq!((go("windows", right), go("windows", up)), ("packages", "day"));
        assert_eq!(all[cell_at(&all, all[7].x + 20.0, all[7].y + 5.0, "").unwrap()].popup.name, all[7].popup.name);
        if let Ok(out) = std::env::var("DUSK_KEYS_PNG") {
            for (name, st) in [("popups", State { lit: at("storage"), ..State::default() }), ("search", State { lit: at("clip"), query: "clip".into(), searching: true, ..State::default() }), ("none", State { query: "zz".into(), ..State::default() })] {
                let surf = x::new_surface(W as u16, H as u16);
                let cr = cairo::Context::new(&surf).unwrap();
                k.frame(&cr, W, H);
                draw_top(&cr, &k, W, &st, "Press a letter, or / to search");
                draw_popups(&cr, &k, &all, &st);
                drop(cr);
                surf.write_to_png(&mut std::fs::File::create(format!("{out}/keys-{name}.png")).unwrap()).unwrap();
            }
        }
    }

    fn g(n: usize) -> Group {
        Group { title: format!("g{n}"), rows: vec![Row { keys: vec![], desc: String::new() }; n] }
    }

    #[test]
    fn columns_balance_and_keep_order() {
        let gs = vec![g(9), g(4), g(14), g(2), g(6), g(3), g(5)];
        for c in 1..=4 {
            let cols = columns(&gs, c);
            assert!(cols.len() <= c && !cols.is_empty());
            let flat: Vec<&str> = cols.iter().flatten().map(|g| g.title.as_str()).collect();
            assert_eq!(flat, ["g9", "g4", "g14", "g2", "g6", "g3", "g5"]);
        }
        assert_eq!(columns(&gs, 3).len(), 3);
        assert_eq!(columns(&[g(3)], 3).len(), 1);
    }
}
