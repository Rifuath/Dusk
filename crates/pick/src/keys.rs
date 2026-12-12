//! Keyboard shortcuts: a cheat sheet built from the bindings i3 is running right now (asked
//! over i3's socket; ~/.config/i3/config if that fails), so it is never out of date — change
//! a binding, reload i3, and it shows here.
//!
//!   dusk-pick keys
//!
//! Vim keys: j / k scroll a line, Ctrl+d / Ctrl+u half a page, Ctrl+f / Ctrl+b a page, g / G
//! top and bottom (arrows, Page Up/Down and the wheel too). `/` starts a search (descriptions and
//! keys); Enter keeps the results, Esc drops them. q or Esc closes. Nothing is loaded but the
//! config text, so it opens at once.

use crate::keyparse::{self, Group, Row};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, FieldState, Kit, FOOT, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Rect, Res, Xc};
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

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "scroll"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up"), ("Ctrl+F", "a page down"), ("Ctrl+B", "a page up"), ("g/G", "top, bottom")]),
    ("Find", &[("/", "search shortcuts")]),
    ("Anywhere", ui::ANYWHERE),
];

fn load_config() -> String {
    if let Ok(c) = dusk_core::i3::I3::connect().and_then(|mut i| i.config()) {
        if !c.trim().is_empty() {
            return c;
        }
    }
    std::fs::read_to_string(dusk_core::config::config_dir().join("i3/config")).unwrap_or_default()
}

#[derive(Clone, PartialEq)]
struct State {
    query: String,
    /// Typing goes into the search (after `/`, until Enter or Esc).
    searching: bool,
    scroll: f64,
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

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let groups = keyparse::parse(&load_config());
    let k = Kit::new(cfg);
    let p = &k.p;

    // measure once on a scratch surface
    let (key_w, desc_w) = {
        let s = x::new_surface(1, 1);
        let cr = cairo::Context::new(&s)?;
        let rows = groups.iter().flat_map(|g| g.rows.iter());
        let kw = rows.clone().map(|r| keys_width(&cr, &k, r)).fold(0.0, f64::max);
        let dw = rows.map(|r| k.f.measure(&cr, &r.desc).0).fold(0.0, f64::max).min(MAX_DESC);
        (kw.max(80.0), dw.max(120.0))
    };
    let col_w = key_w + KEY_GAP + desc_w;

    let mon = {
        let q = xc.conn.query_pointer(xc.root)?.reply()?;
        let (px, py) = (q.root_x as i32, q.root_y as i32);
        xc.monitors()
            .into_iter()
            .find(|m| px >= m.x as i32 && py >= m.y as i32 && px < m.x as i32 + m.w as i32 && py < m.y as i32 + m.h as i32)
            .unwrap_or_else(|| xc.primary_monitor())
    };
    let width_for = |c: usize| PAD * 2.0 + c as f64 * col_w + (c - 1) as f64 * COL_GAP;
    let content_for = |gs: &[Group], c: usize| columns(gs, c).iter().map(|c| col_height(c)).fold(0.0, f64::max);
    let top = TOP;
    let max_h = (mon.h as f64 * 0.85).floor();
    let max_cols = (1..=4).filter(|&c| width_for(c) <= mon.w as f64 - 60.0).max().unwrap_or(1);
    // fewest columns that fit the height; otherwise as many as fit the width, and it scrolls
    let cols = (1..=max_cols).find(|&c| top + content_for(&groups, c) + 12.0 + FOOT <= max_h).unwrap_or(max_cols);
    let w = width_for(cols).max(560.0);
    let h = (top + content_for(&groups, cols) + 12.0 + FOOT).clamp(260.0, max_h);
    let view_h = h - top - 12.0 - FOOT;
    let (w16, h16) = (w as u16, h as u16);
    let rect = Rect { x: mon.x + ((mon.w as f64 - w) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.0) as i16, w: w16, h: h16 };
    let (win, gc) = xc.popup(rect, "dusk keys")?;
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
        (content_for(&shown, cols.min(shown.len().max(1))) - view_h).max(0.0)
    };

    let draw = |st: &State| -> Res<()> {
        let surf = x::new_surface(w16, h16);
        {
            let cr = cairo::Context::new(&surf)?;
            k.frame(&cr, w, h);
            let n: usize = groups.iter().map(|g| g.rows.len()).sum();
            k.head(&cr, w, ui::G_KEYS, p.accent, "Keyboard shortcuts", &format!("{n} shortcuts, as i3 has them now"), "");
            let fw = 250.0f64.min(w / 2.0 - PAD);
            k.field(&cr, w - PAD - fw, 20.0, fw, ui::G_SEARCH, &st.query, "Search", if st.searching { FieldState::Typing } else { FieldState::Rest });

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

    let mut st = State { query: String::new(), searching: false, scroll: 0.0 };
    draw(&st)?;
    loop {
        let before = st.clone();
        let Some(ev) = k.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        match ev {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                let half = (view_h / 2.0).max(ROW_H);
                // keys that scroll in both modes
                match (key, ctrl) {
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
                    (Key::Char('?'), false) => k.open_help(&xc, win, "Keyboard shortcuts", KEYS)?,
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
                    _ if x < 0.0 || y < 0.0 || x > w || y > h => break,
                    _ => {}
                }
            }
            _ => {}
        }
        st.scroll = st.scroll.clamp(0.0, max_scroll(&st.query));
        if st != before {
            draw(&st)?;
        }
    }
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    Ok(())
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
