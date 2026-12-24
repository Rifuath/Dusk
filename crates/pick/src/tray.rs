//! The apps running in the background (the tray), top right under the bar: open one, go
//! through its menu, or quit it. From the bar's tray icon or `mod+t`.
//!
//!   j k / ↑ ↓   move          ⏎ / click        open the app
//!   m l → / right-click        its menu (j k, ⏎ choose, h ← Esc back)
//!   x x         quit it (its own Quit, after a second x)            q Esc   close

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, Kit, RowState, EDGE, FOOT, INSET, ROW, TOP};
use dusk_core::x::{self, Key, Keymap, Rect, Res, Xc};
use dusk_core::Config;
use dusk_tray::{Entry, Item};

const W: f64 = 356.0;
const HEAD: f64 = TOP;
const MROW: f64 = ui::ROW1;
const SEP: f64 = 16.0;
const PAD: f64 = 8.0;
const ICON: u32 = 26;

const G_LAYERS: &str = "\u{f0328}";
const G_CHECK: &str = "\u{f012c}";
const G_RADIO: &str = "\u{f0765}";
const G_BACK: &str = "\u{f0141}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("1-9", "that app")]),
    ("App", &[("⏎", "open it"), ("m/l", "its menu"), ("x", "quit it (twice)")]),
    ("Anywhere", ui::ANYWHERE),
];

/// Inside an app's menu: the app, the path into submenus, the rows shown, the cursor.
struct MenuView {
    app: usize,
    path: Vec<Entry>,
    rows: Vec<Entry>,
    sel: usize,
}

fn selectable(e: &Entry) -> bool {
    !e.separator && e.enabled
}

fn first(rows: &[Entry]) -> usize {
    rows.iter().position(selectable).unwrap_or(0)
}

fn list_h(n: usize) -> f64 {
    HEAD + n.max(1) as f64 * ROW + PAD + FOOT
}

fn menu_h(rows: &[Entry], sub: bool) -> f64 {
    HEAD + if sub { MROW } else { 0.0 } + rows.iter().map(|r| if r.separator { SEP } else { MROW }).sum::<f64>() + PAD + FOOT
}

/// Which menu row is at y (Some(None) = the back row of a submenu).
fn menu_row_at(rows: &[Entry], sub: bool, y: f64) -> Option<Option<usize>> {
    let mut top = HEAD;
    if sub {
        if (top..top + MROW).contains(&y) {
            return Some(None);
        }
        top += MROW;
    }
    for (i, r) in rows.iter().enumerate() {
        let h = if r.separator { SEP } else { MROW };
        if (top..top + h).contains(&y) {
            return (!r.separator).then_some(Some(i));
        }
        top += h;
    }
    None
}

fn app_at(n: usize, y: f64) -> Option<usize> {
    let i = ((y - HEAD) / ROW).floor();
    (y >= HEAD && (i as usize) < n).then_some(i as usize)
}

/// Top right, under (or over) the bar, like quick settings.
fn place_right(xc: &Xc, cfg: &Config, h: f64) -> Rect {
    let mon = xc.primary_monitor();
    let gap = (cfg.i3.gaps as i32).max(6);
    let bar = cfg.bar.height as i32;
    let x = mon.x as i32 + mon.w as i32 - gap - W as i32;
    let y = if cfg.bar.position == "bottom" { mon.y as i32 + mon.h as i32 - bar - gap - h as i32 } else { mon.y as i32 + bar + gap };
    Rect { x: x as i16, y: y as i16, w: W as u16, h: h as u16 }
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let conn = dusk_tray::zbus::blocking::Connection::session()?;
    let apps: Vec<Item> = dusk_tray::all(&conn, ICON).into_iter().filter(Item::shown).collect();
    let k = Kit::new(cfg);

    let mut h = list_h(apps.len());
    // from the bar: under its icon (kept inside the screen); from the keyboard: top right
    let mut rect = if args.x.is_some() { place(&xc, cfg, args, W as u16, h as u16) } else { place_right(&xc, cfg, h) };
    let (win, gc) = xc.popup(rect, "dusk tray")?;
    let keymap = Keymap::load(&xc)?;

    let mut sel = 0usize;
    let mut hover: Option<usize> = None;
    let mut menu: Option<MenuView> = None;
    // x pressed once on this app: the next x quits it
    let mut armed: Option<usize> = None;
    let mut note: Option<String> = None;

    let draw = |sel: usize, hover: Option<usize>, menu: &Option<MenuView>, armed: Option<usize>, note: &Option<String>, h: f64| -> Res<()> {
        let p = &k.p;
        let surf = x::new_surface(W as u16, h as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            k.frame(&cr, W, h);
            match menu {
                Some(m) => {
                    let a = &apps[m.app];
                    x::set(&cr, k.card);
                    cr.arc(40.0, 38.0, 20.0, 0.0, std::f64::consts::TAU);
                    cr.fill()?;
                    app_icon(&cr, &k, a, 40.0, 38.0)?;
                    let sub = if m.path.len() > 1 { m.path.last().map(|e| e.label.clone()).unwrap_or_default() } else { "Menu".into() };
                    k.head_text(&cr, W, &a.title, &sub, "");
                }
                None => {
                    let n = apps.len();
                    k.head(&cr, W, G_LAYERS, p.accent, "Background apps", &format!("{n} running"), "");
                }
            }

            match menu {
                None => {
                    if apps.is_empty() {
                        k.centred(&cr, &k.f, "Nothing is running in the background", W / 2.0, HEAD + ROW / 2.0, k.quiet);
                    }
                    for (i, a) in apps.iter().enumerate() {
                        let y = HEAD + i as f64 * ROW;
                        let st = RowState::of(i == sel, hover == Some(i));
                        k.row(&cr, INSET, y, W - INSET * 2.0, ROW, st);
                        let cy = y + ROW / 2.0;
                        app_icon(&cr, &k, a, EDGE + 16.0, cy)?;
                        let (sub, c) = if armed == Some(i) {
                            (format!("Quit {}?", a.title), p.red)
                        } else if a.status == "NeedsAttention" {
                            ("Wants your attention".to_string(), p.peach)
                        } else {
                            (if a.id.is_empty() || a.id == a.title || !a.id.chars().any(|c| c.is_alphabetic()) { "Running".to_string() } else { a.id.clone() }, k.quiet_on(st))
                        };
                        k.b.draw_clipped(&cr, &a.title, 64.0, cy - 8.0, W - 64.0 - EDGE - 20.0, p.text);
                        k.s.draw_clipped(&cr, &sub, 64.0, cy + 9.0, W - 64.0 - EDGE - 20.0, c);
                        if st != RowState::Rest {
                            k.f.draw_centered(&cr, ui::G_MORE, W - EDGE - 4.0, cy, k.quiet_on(st));
                        }
                    }
                }
                Some(m) => {
                    let mut y = HEAD;
                    if m.path.len() > 1 {
                        k.i.draw_centered(&cr, G_BACK, EDGE + 8.0, y + MROW / 2.0, k.quiet);
                        k.f.draw(&cr, "Back", 48.0, y + MROW / 2.0, p.subtext1);
                        y += MROW;
                    }
                    if m.rows.is_empty() {
                        k.f.draw(&cr, "Its menu is empty", EDGE, y + MROW / 2.0, k.quiet);
                    }
                    for (i, r) in m.rows.iter().enumerate() {
                        if r.separator {
                            y += SEP;
                            continue;
                        }
                        let st = RowState::of(i == m.sel && r.enabled, false);
                        k.row(&cr, INSET, y, W - INSET * 2.0, MROW, st);
                        let cy = y + MROW / 2.0;
                        if r.checked {
                            k.i.draw_centered(&cr, if r.toggle == "radio" { G_RADIO } else { G_CHECK }, EDGE + 8.0, cy, p.accent);
                        }
                        let max = W - 48.0 - EDGE - 24.0;
                        if r.enabled {
                            k.one(&cr, 48.0, cy, max, &r.label, st);
                        } else {
                            k.f.draw_clipped(&cr, &r.label, 48.0, cy, max, p.overlay1);
                        }
                        if !r.children.is_empty() {
                            k.f.draw_centered(&cr, ui::G_MORE, W - EDGE - 4.0, cy, k.quiet_on(st));
                        } else if r.checked {
                            k.right(&cr, "on", W - EDGE, cy, k.quiet_on(st));
                        }
                        y += MROW;
                    }
                }
            }

            // what the keys do (or what just happened)
            match (note, menu) {
                (Some(n), _) => k.foot(&cr, W, h, n, p.peach, &[("m", "menu")]),
                (None, None) if armed.is_some() => k.foot(&cr, W, h, "Press again", p.red, &[("x", "quit"), ("Esc", "keep")]),
                (None, None) if apps.is_empty() => k.foot(&cr, W, h, "", p.accent, &[("q", "close")]),
                (None, None) => k.foot(&cr, W, h, "", p.accent, &[("⏎", "open"), ("m", "menu"), ("x", "quit"), ("?", "all keys")]),
                (None, Some(_)) => k.foot(&cr, W, h, "", p.accent, &[("⏎", "choose"), ("h", "back")]),
            }
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    // what to do once the popup is gone (apps may open windows or menus of their own)
    enum After {
        Open(usize),
        Choose(usize, i32),
        Context(usize),
    }
    let mut after: Option<After> = None;
    draw(sel, hover, &menu, armed, &note, h)?;
    let kit = &k;
    loop {
        let Some(ev) = kit.event(&xc, &keymap, xc.conn.wait_for_event()?) else { continue };
        let before_h = h;
        let mut open_menu: Option<usize> = None;
        note = None;
        match ev {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if let Some(m) = menu.as_mut() {
                    match k {
                        Key::Escape | Key::Left | Key::Char('h' | 'q') | Key::Backspace => {
                            if m.path.len() > 1 {
                                let left = m.path.pop().map(|e| e.id);
                                m.rows = dusk_tray::rows(m.path.last().unwrap());
                                m.sel = m.rows.iter().position(|r| Some(r.id) == left).unwrap_or_else(|| first(&m.rows));
                            } else {
                                menu = None;
                            }
                        }
                        Key::Char('c' | '[') if ctrl => break,
                        Key::Down | Key::Char('j') | Key::Tab => {
                            if let Some(n) = (m.sel + 1..m.rows.len()).find(|&i| selectable(&m.rows[i])) {
                                m.sel = n;
                            }
                        }
                        Key::Up | Key::Char('k') => {
                            if let Some(n) = (0..m.sel).rev().find(|&i| selectable(&m.rows[i])) {
                                m.sel = n;
                            }
                        }
                        Key::Enter | Key::Right | Key::Char('l' | ' ') => {
                            if let Some(r) = m.rows.get(m.sel).filter(|r| selectable(r)).cloned() {
                                if r.children.is_empty() {
                                    after = Some(After::Choose(m.app, r.id));
                                    break;
                                }
                                m.path.push(r.clone());
                                m.rows = dusk_tray::rows(&r);
                                m.sel = first(&m.rows);
                            }
                        }
                        _ => {}
                    }
                } else {
                    let last = apps.len().saturating_sub(1);
                    let was = armed;
                    if !matches!(k, Key::Char('x')) {
                        armed = None;
                    }
                    match k {
                        // Esc keeps the app that was about to quit
                        Key::Escape if was.is_some() => {}
                        Key::Char('?') => kit.open_help(&xc, win, "Background apps", KEYS)?,
                        Key::Escape | Key::Char('q') => break,
                        Key::Char('c' | '[') if ctrl => break,
                        Key::Down | Key::Char('j') | Key::Tab => sel = (sel + 1).min(last),
                        Key::Up | Key::Char('k') => sel = sel.saturating_sub(1),
                        Key::Char('g') | Key::Home => sel = 0,
                        Key::Char('G') | Key::End => sel = last,
                        Key::Enter | Key::Char(' ' | 'o') if !apps.is_empty() => {
                            after = Some(After::Open(sel));
                            break;
                        }
                        Key::Char('m' | 'l') | Key::Right if !apps.is_empty() => open_menu = Some(sel),
                        Key::Char('x') if !apps.is_empty() => {
                            if armed == Some(sel) {
                                match dusk_tray::menu(&conn, &apps[sel]).as_ref().and_then(dusk_tray::quit_entry) {
                                    Some(id) => {
                                        after = Some(After::Choose(sel, id));
                                        break;
                                    }
                                    None => {
                                        armed = None;
                                        note = Some("It has no Quit of its own".into());
                                    }
                                }
                            } else {
                                armed = Some(sel);
                            }
                        }
                        Key::Char(d @ '1'..='9') => {
                            let i = d as usize - '1' as usize;
                            if i < apps.len() {
                                sel = i;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > h {
                    break; // click outside closes
                }
                if let Some(m) = menu.as_mut() {
                    match (e.detail, menu_row_at(&m.rows, m.path.len() > 1, y)) {
                        (3, _) | (1, Some(None)) => {
                            if m.path.len() > 1 {
                                m.path.pop();
                                m.rows = dusk_tray::rows(m.path.last().unwrap());
                                m.sel = first(&m.rows);
                            } else {
                                menu = None;
                            }
                        }
                        (1, Some(Some(i))) => {
                            let r = m.rows[i].clone();
                            if selectable(&r) {
                                if r.children.is_empty() {
                                    after = Some(After::Choose(m.app, r.id));
                                    break;
                                }
                                m.path.push(r.clone());
                                m.rows = dusk_tray::rows(&r);
                                m.sel = first(&m.rows);
                            }
                        }
                        _ => {}
                    }
                } else if let Some(i) = app_at(apps.len(), y) {
                    sel = i;
                    match e.detail {
                        1 => {
                            after = Some(After::Open(i));
                            break;
                        }
                        3 => open_menu = Some(i),
                        2 => {
                            dusk_tray::secondary(&conn, &apps[i], rect.x as i32, rect.y as i32);
                        }
                        _ => {}
                    }
                }
            }
            Event::MotionNotify(e) => {
                let y = e.event_y as f64;
                match menu.as_mut() {
                    Some(m) => {
                        if let Some(Some(i)) = menu_row_at(&m.rows, m.path.len() > 1, y) {
                            if selectable(&m.rows[i]) {
                                m.sel = i;
                            }
                        }
                    }
                    None => hover = app_at(apps.len(), y),
                }
            }
            _ => continue,
        }
        if let Some(i) = open_menu {
            match dusk_tray::menu(&conn, &apps[i]) {
                Some(root) => {
                    let rows = dusk_tray::rows(&root);
                    menu = Some(MenuView { app: i, sel: first(&rows), rows, path: vec![root] });
                }
                None => {
                    // no menu of ours to show: the app draws its own
                    after = Some(After::Context(i));
                    break;
                }
            }
        }
        // the popup fits what it shows
        h = match &menu {
            Some(m) => menu_h(&m.rows, m.path.len() > 1),
            None => list_h(apps.len()),
        };
        if h != before_h {
            if args.x.is_none() || cfg.bar.position == "bottom" {
                rect = if args.x.is_some() { place(&xc, cfg, args, W as u16, h as u16) } else { place_right(&xc, cfg, h) };
            }
            rect.h = h as u16;
            xc.conn.configure_window(win, &ConfigureWindowAux::new().y(rect.y as i32).height(h as u32))?;
            // the rounded-corner mask was made for the old size
            let _ = xc.round_corners(win, W as u16, h as u16, 12);
        }
        draw(sel, hover, &menu, armed, &note, h)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    let (ax, ay) = (rect.x as i32 + W as i32 / 2, rect.y as i32);
    match after {
        Some(After::Open(i)) => {
            // apps that are only a menu (or can't be "opened") show their menu instead
            if !dusk_tray::activate(&conn, &apps[i], ax, ay) {
                dusk_tray::context_menu(&conn, &apps[i], ax, ay);
            }
        }
        Some(After::Choose(i, id)) => dusk_tray::choose(&conn, &apps[i], id),
        Some(After::Context(i)) => dusk_tray::context_menu(&conn, &apps[i], ax, ay),
        None => {}
    }
    Ok(())
}

/// The app's icon (or its first letter) at (cx, cy).
fn app_icon(cr: &cairo::Context, k: &Kit, a: &Item, cx: f64, cy: f64) -> Res<()> {
    match a.icon.as_ref().and_then(|p| p.surface()) {
        Some(s) => {
            cr.set_source_surface(&s, (cx - ICON as f64 / 2.0).round(), (cy - ICON as f64 / 2.0).round())?;
            cr.paint()?;
        }
        None => {
            k.letter(cr, (cx, cy, 16.0), &a.title, k.p.mauve, k.p.base);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: i32, label: &str) -> Entry {
        Entry { id, label: label.into(), enabled: true, visible: true, ..Default::default() }
    }

    #[test]
    fn rows_are_found() {
        assert_eq!(app_at(3, HEAD + 5.0), Some(0));
        assert_eq!(app_at(3, HEAD + ROW * 2.0 + 5.0), Some(2));
        assert_eq!(app_at(3, HEAD + ROW * 3.0 + 5.0), None);
        assert_eq!(app_at(3, HEAD - 2.0), None);
        let sep = Entry { separator: true, visible: true, enabled: true, ..Default::default() };
        let rows = vec![e(1, "Show"), sep, e(2, "Quit")];
        assert_eq!(menu_row_at(&rows, false, HEAD + 5.0), Some(Some(0)));
        assert_eq!(menu_row_at(&rows, false, HEAD + MROW + 3.0), None);
        assert_eq!(menu_row_at(&rows, false, HEAD + MROW + SEP + 5.0), Some(Some(2)));
        assert_eq!(menu_row_at(&rows, true, HEAD + 5.0), Some(None));
        assert!(menu_h(&rows, false) > list_h(1));
    }
}
