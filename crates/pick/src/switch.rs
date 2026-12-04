//! Window switcher: a strip of big app icons in the middle of the screen, the window you were
//! just in already chosen. Hold Alt (or your mod key), press Tab to move along, let go to switch.
//!
//!   dusk-pick windows
//!
//! Made to open fast: the window list is one i3 request, and the icons come from the windows
//! themselves (`_NET_WM_ICON`, all asked for at once) instead of searching the icon theme.
//! Only windows that don't carry an icon fall back to the theme, after the first paint.
//!
//! Keys: Tab / l / → next, Shift+Tab / h / ← back, j / k a row down / up, Enter or Space
//! switches, Esc / q closes; a click on a tile switches too.

use dusk_core::i3::{self, WinInfo};
use dusk_core::x::x11rb;
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{Config, Rgb};

const TILE: f64 = 108.0;
const ICON: u32 = 56;
const GAP: f64 = 10.0;
const PAD: f64 = 16.0;
const INFO_H: f64 = 50.0;
const MAX_COLS: usize = 8;

struct Win {
    info: WinInfo,
    ws: String,
    icon: Option<cairo::ImageSurface>,
}

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let mut i3c = i3::I3::connect()?;
    let tree = i3c.tree()?;
    let mut wins: Vec<Win> = i3::windows_mru(&tree).into_iter().map(|(info, ws)| Win { info, ws, icon: None }).collect();
    if wins.is_empty() {
        return Ok(());
    }
    let mut sel = if wins.len() > 1 { 1 } else { 0 };

    // Alt+Tab tapped and already let go: switch straight away, nothing to draw.
    let mod_keys = held_mod_keys(&xc);
    if !mod_keys.is_empty() && !any_down(&xc, &mod_keys) {
        return focus(&mut i3c, &wins[sel].info);
    }

    window_icons(&xc, &mut wins);

    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let title_font = font.bold().sized(1.1);
    let small = font.sized(0.85);

    // the monitor under the pointer
    let mon = {
        let q = xc.conn.query_pointer(xc.root)?.reply()?;
        let (px, py) = (q.root_x as i32, q.root_y as i32);
        xc.monitors()
            .into_iter()
            .find(|m| px >= m.x as i32 && py >= m.y as i32 && px < m.x as i32 + m.w as i32 && py < m.y as i32 + m.h as i32)
            .unwrap_or_else(|| xc.primary_monitor())
    };
    let fit = ((mon.w as f64 - 80.0 - PAD * 2.0 + GAP) / (TILE + GAP)).floor().max(1.0) as usize;
    let cols = wins.len().min(MAX_COLS).min(fit);
    let rows = wins.len().div_ceil(cols);
    let grid_w = cols as f64 * TILE + (cols - 1) as f64 * GAP;
    let w = (PAD * 2.0 + grid_w).max(380.0);
    let h = PAD * 2.0 + rows as f64 * TILE + (rows - 1) as f64 * GAP + GAP + INFO_H;
    let (w16, h16) = (w as u16, h as u16);
    let rect = Rect { x: mon.x + ((mon.w as f64 - w) / 2.0) as i16, y: mon.y + ((mon.h as f64 - h) / 2.0) as i16, w: w16, h: h16 };
    let (win, gc) = xc.popup(rect, "dusk windows")?;
    let keymap = Keymap::load(&xc)?;

    let count = wins.len();
    // tile i's top-left; a short last row is centred
    let tile_at = |i: usize| -> (f64, f64) {
        let (r, c) = (i / cols, i % cols);
        let in_row = if r == rows - 1 { count - r * cols } else { cols };
        let row_w = in_row as f64 * TILE + (in_row - 1) as f64 * GAP;
        let x0 = (w - row_w) / 2.0;
        (x0 + c as f64 * (TILE + GAP), PAD + r as f64 * (TILE + GAP))
    };
    let hit = |x: f64, y: f64| -> Option<usize> {
        (0..count).find(|&i| {
            let (tx, ty) = tile_at(i);
            x >= tx && x < tx + TILE && y >= ty && y < ty + TILE
        })
    };

    let draw = |wins: &[Win], sel: usize, hover: Option<usize>| -> Res<()> {
        let surf = x::new_surface(w16, h16);
        {
            let cr = cairo::Context::new(&surf)?;
            x::panel_bg(&cr, w, h, p.base, p.surface1);
            x::set(&cr, p.lavender.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, w - 1.5, h - 1.5, 12.0);
            cr.stroke()?;

            for (i, wn) in wins.iter().enumerate() {
                let (tx, ty) = tile_at(i);
                let on = i == sel;
                let bg = if on { p.accent.mix(p.base, 0.72) } else if hover == Some(i) { p.surface0 } else { p.base };
                fill_rounded(&cr, tx, ty, TILE, TILE, 10.0, bg);
                if on || wn.info.urgent {
                    x::set(&cr, if on { p.accent } else { p.peach });
                    cr.set_line_width(2.0);
                    x::rounded(&cr, tx + 1.0, ty + 1.0, TILE - 2.0, TILE - 2.0, 9.0);
                    cr.stroke()?;
                }
                // the icon (or the app's first letter)
                let (ix, iy) = (tx + (TILE - ICON as f64) / 2.0, ty + 14.0);
                match &wn.icon {
                    Some(s) => {
                        cr.set_source_surface(s, ix, iy)?;
                        cr.paint()?;
                    }
                    None => {
                        let (c, l) = letter(&wn.info);
                        fill_rounded(&cr, ix, iy, ICON as f64, ICON as f64, 12.0, tint(&p, c));
                        title_font.sized(1.6).draw_centered(&cr, &l, ix + ICON as f64 / 2.0, iy + ICON as f64 / 2.0, p.crust);
                    }
                }
                // app name under it
                let name = app_name(&wn.info);
                let (nw, _) = small.measure(&cr, &name);
                let max = TILE - 14.0;
                small.draw_clipped(&cr, &name, tx + ((TILE - nw.min(max)) / 2.0), ty + TILE - 20.0, max, if on { p.text } else { p.subtext0 });
                // workspace badge
                if !wn.ws.is_empty() {
                    let (bw, _) = small.measure(&cr, &wn.ws);
                    let bw = (bw + 10.0).max(18.0);
                    fill_rounded(&cr, tx + TILE - bw - 6.0, ty + 6.0, bw, 18.0, 9.0, if on { p.accent } else { p.surface1 });
                    small.draw_centered(&cr, &wn.ws, tx + TILE - bw / 2.0 - 6.0, ty + 15.0, if on { p.crust } else { p.subtext1 });
                }
            }

            // what the chosen tile is
            let lit = &wins[hover.unwrap_or(sel)];
            let iy = h - PAD - INFO_H / 2.0;
            let title = if lit.info.title.is_empty() { app_name(&lit.info) } else { lit.info.title.clone() };
            let (tw, _) = title_font.measure(&cr, &title);
            let max = w - PAD * 2.0;
            title_font.draw_clipped(&cr, &title, (w - tw.min(max)) / 2.0, iy - 9.0, max, p.text);
            let sub = format!("{} · workspace {}", app_name(&lit.info), lit.ws);
            let (sw, _) = small.measure(&cr, &sub);
            small.draw_clipped(&cr, &sub, (w - sw.min(max)) / 2.0, iy + 13.0, max, p.subtext0);
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    draw(&wins, sel, None)?;
    // windows without their own icon: try the icon theme now that the switcher is showing
    if wins.iter().any(|w| w.icon.is_none()) {
        let theme = if cfg.gtk.icon_theme.is_empty() { dusk_core::icons::current_theme() } else { cfg.gtk.icon_theme.clone() };
        for wn in wins.iter_mut().filter(|w| w.icon.is_none() && !w.info.class.is_empty()) {
            // Dusk Settings has no icon of its own: use the theme's settings icon
            let names: &[&str] = if wn.info.class == "dusk-settings" { &["preferences-system", "preferences-desktop", "settings"] } else { &[] };
            let class = wn.info.class.to_lowercase();
            wn.icon = std::iter::once(class.as_str())
                .chain(names.iter().copied())
                .find_map(|n| dusk_core::icons::lookup(n, ICON, &theme))
                .and_then(|f| dusk_core::icons::load(&f, ICON));
        }
        draw(&wins, sel, None)?;
    }

    let n = count;
    let mut hover = None;
    let chosen = loop {
        let before = (sel, hover);
        match xc.conn.wait_for_event()? {
            Event::Expose(e) if e.count == 0 => draw(&wins, sel, hover)?,
            Event::KeyRelease(e) if mod_keys.contains(&e.detail) => break Some(sel),
            Event::KeyPress(e) => {
                let shift = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
                hover = None;
                match keymap.lookup(e.detail, e.state).0 {
                    Key::Escape | Key::Char('q') => break None,
                    Key::Enter | Key::Char(' ') => break Some(sel),
                    Key::Tab if shift => sel = (sel + n - 1) % n,
                    Key::Tab | Key::Right | Key::Char('l') => sel = (sel + 1) % n,
                    Key::Left | Key::Char('h') => sel = (sel + n - 1) % n,
                    Key::Down | Key::Char('j') => sel = (sel + cols).min(n - 1),
                    Key::Up | Key::Char('k') => sel = sel.saturating_sub(cols),
                    Key::Home | Key::Char('g') => sel = 0,
                    Key::End | Key::Char('G') => sel = n - 1,
                    _ => {}
                }
            }
            Event::ButtonPress(e) if e.detail == 1 => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > w || y > h {
                    break None;
                }
                if let Some(i) = hit(x, y) {
                    break Some(i);
                }
            }
            Event::ButtonPress(e) if e.detail == 3 => break None,
            Event::MotionNotify(e) => hover = hit(e.event_x as f64, e.event_y as f64),
            _ => {}
        }
        if (sel, hover) != before {
            draw(&wins, sel, hover)?;
        }
    };
    xc.conn.ungrab_keyboard(x11rb::CURRENT_TIME)?;
    xc.conn.ungrab_pointer(x11rb::CURRENT_TIME)?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    match chosen {
        Some(i) => focus(&mut i3c, &wins[i].info),
        None => Ok(()),
    }
}


fn focus(i3c: &mut i3::I3, w: &WinInfo) -> Res<()> {
    i3c.command(&format!("[con_id={}] focus", w.id))?;
    Ok(())
}

/// "firefox" / "org.gnome.Nautilus" → "Firefox" / "Nautilus"
fn app_name(w: &WinInfo) -> String {
    if w.class == "dusk-settings" {
        return "Dusk Settings".into();
    }
    let c = w.class.rsplit('.').next().unwrap_or("");
    if c.is_empty() {
        return if w.title.is_empty() { "Window".into() } else { w.title.clone() };
    }
    let mut ch = c.chars();
    ch.next().map(|f| f.to_uppercase().chain(ch).collect()).unwrap_or_default()
}

/// First letter and a stable colour index for windows with no icon at all.
fn letter(w: &WinInfo) -> (usize, String) {
    let name = app_name(w);
    let l = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
    let h = name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
    (h, l)
}

fn tint(p: &dusk_core::Palette, i: usize) -> Rgb {
    let all = [p.blue, p.mauve, p.peach, p.green, p.pink, p.teal, p.yellow, p.sky];
    all[i % all.len()]
}

// ---------------------------------------------------------------- icons from the windows

/// Ask every window for `_NET_WM_ICON` in one go (requests first, then the replies).
fn window_icons(xc: &Xc, wins: &mut [Win]) {
    let Ok(Ok(atom)) = xc.conn.intern_atom(false, b"_NET_WM_ICON").map(|c| c.reply()) else { return };
    let cookies: Vec<_> = wins.iter().map(|w| xc.conn.get_property(false, w.info.xid, atom.atom, AtomEnum::CARDINAL, 0, 1 << 20).ok()).collect();
    for (w, c) in wins.iter_mut().zip(cookies) {
        let Some(r) = c.and_then(|c| c.reply().ok()) else { continue };
        let Some(vals) = r.value32() else { continue };
        let vals: Vec<u32> = vals.collect();
        w.icon = best_icon(&vals, ICON).and_then(|(iw, ih, px)| to_surface(iw, ih, px, ICON));
    }
}

/// `_NET_WM_ICON` is [w, h, w*h ARGB pixels]* — pick the smallest that's at least `want`,
/// else the biggest.
fn best_icon(v: &[u32], want: u32) -> Option<(u32, u32, &[u32])> {
    let mut i = 0;
    let mut best: Option<(u32, u32, &[u32])> = None;
    while i + 2 <= v.len() {
        let (w, h) = (v[i], v[i + 1]);
        let n = (w as usize).checked_mul(h as usize)?;
        if w == 0 || h == 0 || i + 2 + n > v.len() {
            break;
        }
        let px = &v[i + 2..i + 2 + n];
        best = match best {
            None => Some((w, h, px)),
            Some(b) => {
                let better = if b.0 >= want { w >= want && w < b.0 } else { w > b.0 };
                Some(if better { (w, h, px) } else { b })
            }
        };
        i += 2 + n;
    }
    best
}

/// Straight ARGB → cairo's premultiplied ARGB32, scaled to size×size.
fn to_surface(w: u32, h: u32, px: &[u32], size: u32) -> Option<cairo::ImageSurface> {
    let mut src = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    let stride = src.stride() as usize;
    {
        let mut d = src.data().ok()?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let p = px[y * w as usize + x];
                let a = p >> 24;
                let pm = |c: u32| (c * a + 127) / 255;
                let v = (a << 24) | (pm((p >> 16) & 0xff) << 16) | (pm((p >> 8) & 0xff) << 8) | pm(p & 0xff);
                let o = y * stride + x * 4;
                d[o..o + 4].copy_from_slice(&v.to_ne_bytes());
            }
        }
    }
    let out = cairo::ImageSurface::create(cairo::Format::ARgb32, size as i32, size as i32).ok()?;
    {
        let cr = cairo::Context::new(&out).ok()?;
        let s = (size as f64 / w as f64).min(size as f64 / h as f64);
        cr.translate((size as f64 - w as f64 * s) / 2.0, (size as f64 - h as f64 * s) / 2.0);
        cr.scale(s, s);
        cr.set_source_surface(&src, 0.0, 0.0).ok()?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok()?;
    }
    Some(out)
}

// ---------------------------------------------------------------- holding Alt

/// Keycodes of Alt (Mod1) and Super (Mod4).
fn held_mod_keys(xc: &Xc) -> Vec<u8> {
    let Ok(Ok(m)) = xc.conn.get_modifier_mapping().map(|c| c.reply()) else { return vec![] };
    let per = m.keycodes.len() / 8;
    [3usize, 6].iter().flat_map(|&i| m.keycodes[i * per..(i + 1) * per].iter().copied()).filter(|&k| k != 0).collect()
}

fn any_down(xc: &Xc, keys: &[u8]) -> bool {
    let Ok(Ok(km)) = xc.conn.query_keymap().map(|c| c.reply()) else { return true };
    keys.iter().any(|&k| km.keys[k as usize / 8] & (1 << (k % 8)) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wi(class: &str, title: &str) -> WinInfo {
        WinInfo { id: 1, xid: 1, class: class.into(), title: title.into(), focused: false, urgent: false }
    }

    #[test]
    fn names() {
        assert_eq!(app_name(&wi("firefox", "x")), "Firefox");
        assert_eq!(app_name(&wi("org.gnome.Nautilus", "x")), "Nautilus");
        assert_eq!(app_name(&wi("", "Untitled")), "Untitled");
        assert_eq!(app_name(&wi("dusk-settings", "Dusk Settings")), "Dusk Settings");
    }

    #[test]
    fn icon_choice() {
        // a 2×2 and a 4×4 icon
        let mut v = vec![2, 2];
        v.extend([0u32; 4]);
        v.extend([4, 4]);
        v.extend([0u32; 16]);
        assert_eq!(best_icon(&v, 3).map(|b| b.0), Some(4));
        assert_eq!(best_icon(&v, 2).map(|b| b.0), Some(2));
        assert_eq!(best_icon(&v, 64).map(|b| b.0), Some(4));
        // truncated data is ignored, not a panic
        assert_eq!(best_icon(&[8, 8, 1, 2], 8), None);
    }
}
