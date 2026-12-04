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
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{Config, Palette};

const PAD: f64 = 18.0;
const HEAD: f64 = 36.0;
const ROW_H: f64 = 26.0;
const GROUP_H: f64 = 32.0;
const GROUP_GAP: f64 = 10.0;
const COL_GAP: f64 = 30.0;
const KEY_GAP: f64 = 16.0;
const CHIP_H: f64 = 20.0;
const CHIP_PAD: f64 = 7.0;
const MAX_DESC: f64 = 250.0;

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

struct Fonts {
    text: Font,
    bold: Font,
    chip: Font,
    big: Font,
}

fn is_modifier(k: &str) -> bool {
    matches!(k, "Super" | "Alt" | "Ctrl" | "Shift" | "AltGr")
}

/// Width of a row's key chips ("or" between alternatives).
fn keys_width(cr: &cairo::Context, f: &Fonts, r: &Row) -> f64 {
    let (or_w, _) = f.chip.measure(cr, "or");
    let mut w = 0.0;
    for (i, combo) in r.keys.iter().enumerate() {
        if i > 0 {
            w += or_w + 12.0;
        }
        for (j, k) in combo.iter().enumerate() {
            if j > 0 {
                w += 4.0;
            }
            w += f.chip.measure(cr, k).0 + CHIP_PAD * 2.0;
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
    let p = cfg.palette();
    let base = Font::new(&cfg.font);
    let f = Fonts { text: base.sized(1.0), bold: base.bold(), chip: base.sized(0.88), big: base.bold().sized(1.15) };

    // measure once on a scratch surface
    let (key_w, desc_w) = {
        let s = x::new_surface(1, 1);
        let cr = cairo::Context::new(&s)?;
        let rows = groups.iter().flat_map(|g| g.rows.iter());
        let kw = rows.clone().map(|r| keys_width(&cr, &f, r)).fold(0.0, f64::max);
        let dw = rows.map(|r| f.text.measure(&cr, &r.desc).0).fold(0.0, f64::max).min(MAX_DESC);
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
    let top = PAD + HEAD + 14.0;
    let max_h = (mon.h as f64 * 0.85).floor();
    let max_cols = (1..=4).filter(|&c| width_for(c) <= mon.w as f64 - 60.0).max().unwrap_or(1);
    // fewest columns that fit the height; otherwise as many as fit the width, and it scrolls
    let cols = (1..=max_cols).find(|&c| top + content_for(&groups, c) + PAD <= max_h).unwrap_or(max_cols);
    let w = width_for(cols).max(420.0);
    let h = (top + content_for(&groups, cols) + PAD).clamp(160.0, max_h);
    let view_h = h - top - PAD;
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
            x::panel_bg(&cr, w, h, p.base, p.surface1);
            x::set(&cr, p.lavender.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, w - 1.5, h - 1.5, 12.0);
            cr.stroke()?;
            draw_header(&cr, &f, &p, w, st)?;

            let shown = filtered(&st.query);
            if shown.is_empty() {
                f.text.draw_centered(&cr, "No shortcuts match", w / 2.0, top + 40.0, p.subtext0);
            }
            let cols_now = cols.min(shown.len().max(1));
            cr.save()?;
            cr.rectangle(0.0, top - 4.0, w, view_h + 8.0);
            cr.clip();
            for (ci, col) in columns(&shown, cols_now).iter().enumerate() {
                let x0 = PAD + ci as f64 * (col_w + COL_GAP);
                let mut y = top - st.scroll;
                for g in col {
                    // group title with a rule after it
                    let tw = f.bold.draw(&cr, &g.title, x0, y + GROUP_H / 2.0 - 2.0, p.accent);
                    x::set(&cr, p.surface1);
                    cr.rectangle(x0 + tw + 10.0, (y + GROUP_H / 2.0 - 2.0).round() + 0.5, (col_w - tw - 10.0).max(0.0), 1.0);
                    cr.fill()?;
                    y += GROUP_H;
                    for r in &g.rows {
                        // only what can be seen
                        if y + ROW_H > top - 4.0 && y < top + view_h + 4.0 {
                            draw_keys(&cr, &f, &p, r, x0, y + ROW_H / 2.0)?;
                            f.text.draw_clipped(&cr, &r.desc, x0 + key_w + KEY_GAP, y + ROW_H / 2.0, desc_w, p.subtext1);
                        }
                        y += ROW_H;
                    }
                    y += GROUP_GAP;
                }
            }
            cr.restore()?;
            // scrollbar when there is more than fits
            let content = content_for(&shown, cols_now);
            if content > view_h + 0.5 {
                let thumb = (view_h * view_h / content).max(24.0);
                let at = top + (view_h - thumb) * (st.scroll / (content - view_h)).clamp(0.0, 1.0);
                fill_rounded(&cr, w - 8.0, top, 3.0, view_h, 1.5, p.surface0);
                fill_rounded(&cr, w - 8.0, at, 3.0, thumb, 1.5, p.overlay0);
            }
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    let mut st = State { query: String::new(), searching: false, scroll: 0.0 };
    draw(&st)?;
    loop {
        let before = st.clone();
        match xc.conn.wait_for_event()? {
            Event::Expose(e) if e.count == 0 => draw(&st)?,
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                let half = (view_h / 2.0).max(ROW_H);
                // keys that scroll in both modes
                match (k, ctrl) {
                    (Key::Down, _) => st.scroll += ROW_H,
                    (Key::Up, _) => st.scroll -= ROW_H,
                    (Key::PageDown, _) | (Key::Char('d'), true) => st.scroll += half,
                    (Key::PageUp, _) | (Key::Char('u'), true) if !st.searching => st.scroll -= half,
                    (Key::Char('f'), true) => st.scroll += view_h,
                    (Key::Char('b'), true) => st.scroll -= view_h,
                    _ if st.searching => match (k, ctrl) {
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

fn draw_header(cr: &cairo::Context, f: &Fonts, p: &Palette, w: f64, st: &State) -> Res<()> {
    fill_rounded(cr, PAD, PAD, HEAD, HEAD, 6.0, p.accent);
    f.text.sized(1.3).draw_centered(cr, "\u{f030c}", PAD + HEAD / 2.0, PAD + HEAD / 2.0, p.crust);
    f.big.draw(cr, "Keyboard shortcuts", PAD + HEAD + 12.0, PAD + HEAD / 2.0, p.text);
    // search pill on the right: lit while typing into it
    let pill_w = 250.0f64.min(w / 2.0 - PAD);
    let px = w - PAD - pill_w;
    fill_rounded(cr, px, PAD, pill_w, HEAD, 6.0, if st.searching { p.surface1 } else { p.surface0 });
    if st.searching {
        x::set(cr, p.accent);
        cr.set_line_width(1.5);
        x::rounded(cr, px + 0.75, PAD + 0.75, pill_w - 1.5, HEAD - 1.5, 6.0);
        cr.stroke()?;
        let tw = f.text.draw_clipped(cr, &format!("/{}", st.query), px + 12.0, PAD + HEAD / 2.0, pill_w - 30.0, p.text);
        cr.rectangle(px + 14.0 + tw, PAD + 10.0, 1.5, HEAD - 20.0);
        cr.fill()?;
    } else if !st.query.is_empty() {
        let tw = f.text.draw_clipped(cr, &format!("/{}", st.query), px + 12.0, PAD + HEAD / 2.0, pill_w - 110.0, p.text);
        f.chip.draw(cr, "Esc clears", px + 24.0 + tw, PAD + HEAD / 2.0, p.overlay0);
    } else {
        f.chip.draw_clipped(cr, "/ search   j k scroll   q close", px + 12.0, PAD + HEAD / 2.0, pill_w - 24.0, p.subtext0);
    }
    Ok(())
}

fn draw_keys(cr: &cairo::Context, f: &Fonts, p: &Palette, r: &Row, x0: f64, cy: f64) -> Res<()> {
    let mut x = x0;
    for (i, combo) in r.keys.iter().enumerate() {
        if i > 0 {
            x += 6.0;
            x += f.chip.draw(cr, "or", x, cy, p.overlay0);
            x += 6.0;
        }
        for (j, k) in combo.iter().enumerate() {
            if j > 0 {
                x += 4.0;
            }
            let (tw, _) = f.chip.measure(cr, k);
            let cw = tw + CHIP_PAD * 2.0;
            let (bg, fg) = if is_modifier(k) { (p.accent.mix(p.base, 0.78), p.accent) } else { (p.surface0, p.text) };
            fill_rounded(cr, x, cy - CHIP_H / 2.0, cw, CHIP_H, 5.0, bg);
            f.chip.draw(cr, k, x + CHIP_PAD, cy, fg);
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
