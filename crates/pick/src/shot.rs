//! Screenshot tool: a small panel with five big buttons — whole screen, an area you drag,
//! the whole screen in 5 s or 10 s, and the eyedropper (copies a colour's hex code). Saves a PNG to ~/Pictures/Screenshots, copies it to
//! the clipboard and shows a notification.
//!
//!   dusk-pick screenshot                      (the panel)
//!   dusk-pick screenshot --mode screen|area|5|10|color   (skip the panel, e.g. from a key binding)
//!
//! Capturing is plain X11 (GetImage on the root window) and the PNG is written by cairo, so
//! no extra programs are needed. Area selection freezes the screen first, then you drag a
//! rectangle over the frozen picture (click without dragging = the monitor under the pointer).

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette};
use std::path::{Path, PathBuf};
use std::time::Duration;

// The panel: a header (what it does, where pictures go), five tiles, a line of hints.
const W: f64 = 480.0;
const PAD: f64 = 16.0;
const HEAD: f64 = 44.0;
const TILE_Y: f64 = PAD + HEAD + 14.0;
const TILE_H: f64 = 96.0;
const TGAP: f64 = 8.0;
const H: f64 = TILE_Y + TILE_H + 38.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Screen,
    Area,
    Delay(u64),
    Color,
}

/// (mode, icon, tile label, what it does)
const MODES: [(Mode, &str, &str, &str); 5] = [
    (Mode::Screen, "\u{f0379}", "Screen", "The whole screen, now"),
    (Mode::Area, "\u{f019e}", "Area", "Drag a box (a click takes that monitor)"),
    (Mode::Delay(5), "\u{f051b}", "In 5 s", "The whole screen in 5 seconds"),
    (Mode::Delay(10), "\u{f0150}", "In 10 s", "The whole screen in 10 seconds"),
    (Mode::Color, "\u{f020a}", "Colour", "Pick a colour: its hex code is copied"),
];

fn tile_w() -> f64 {
    (W - PAD * 2.0 - TGAP * 4.0) / 5.0
}

fn parse_mode(s: &str) -> Option<Mode> {
    match s {
        "screen" | "full" | "desktop" => Some(Mode::Screen),
        "area" | "region" | "select" => Some(Mode::Area),
        "color" | "colour" | "picker" | "eyedropper" => Some(Mode::Color),
        n => n.trim_end_matches('s').parse().ok().map(Mode::Delay),
    }
}

/// ~/Pictures/Screenshots (honours XDG_PICTURES_DIR from user-dirs.dirs).
pub fn shots_dir() -> PathBuf {
    let home = dusk_core::config::home();
    let pics = std::fs::read_to_string(dusk_core::config::config_dir().join("user-dirs.dirs"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                let v = l.strip_prefix("XDG_PICTURES_DIR=")?.trim().trim_matches('"');
                Some(PathBuf::from(v.replace("$HOME", &home.to_string_lossy())))
            })
        })
        .unwrap_or_else(|| home.join("Pictures"));
    pics.join("Screenshots")
}

/// "/home/me/Pictures/x" → "~/Pictures/x"
fn tilde(p: &Path) -> String {
    let home = dusk_core::config::home();
    match p.strip_prefix(&home) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let mode = match args.mode.as_deref() {
        Some(m) => parse_mode(m).ok_or("mode is screen, area, 5, 10 or color")?,
        None => match panel(&xc, cfg, args)? {
            Some(m) => m,
            None => return Ok(()),
        },
    };
    take(&xc, cfg, mode)
}

// ---------------------------------------------------------------- the panel

fn panel(xc: &Xc, cfg: &Config, args: &Args) -> Res<Option<Mode>> {
    let p = cfg.palette();
    let font = Font::new(&cfg.font);
    let bold = font.bold();
    let small = font.sized(0.85);
    let big = font.sized(1.9);
    let (w, h) = (W as u16, H as u16);
    let rect = place(xc, args, w, h);
    let (win, gc) = xc.popup(rect, "dusk screenshot")?;
    let keymap = Keymap::load(xc)?;
    let dir = tilde(&shots_dir());
    let colours = [p.sky, p.lavender, p.peach, p.yellow, p.pink];
    let btn = |i: usize| -> (f64, f64) { (PAD + i as f64 * (tile_w() + TGAP), TILE_Y) };

    let draw = |hover: Option<usize>, sel: usize| -> Res<()> {
        let surf = x::new_surface(w, h);
        {
            let cr = cairo::Context::new(&surf)?;
            x::panel_bg(&cr, W, H, p.base, p.surface1);
            x::set(&cr, p.lavender.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
            cr.stroke()?;
            let lit = hover.unwrap_or(sel);

            // header: the camera in an accent circle, the title, where pictures go; Esc on the right
            let (ax, ay, ar) = (PAD + 20.0, PAD + HEAD / 2.0, 20.0);
            x::set(&cr, p.accent);
            cr.arc(ax, ay, ar, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            font.sized(1.3).draw_centered(&cr, "\u{f0e51}", ax, ay, p.crust);
            bold.draw(&cr, "Screenshot", ax + ar + 12.0, ay - 9.0, p.text);
            small.draw_clipped(&cr, &format!("Saved to {dir} and copied"), ax + ar + 12.0, ay + 10.0, W - ax - ar - 110.0, p.overlay1);
            let (kw, _) = small.measure(&cr, "Esc");
            let (cw, _) = small.measure(&cr, "close");
            let kx = W - PAD - cw - 6.0 - kw - 10.0;
            fill_rounded(&cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
            small.draw(&cr, "Esc", kx + 5.0, ay, p.subtext1);
            small.draw(&cr, "close", kx + kw + 16.0, ay, p.overlay1);

            // the tiles: icon in a soft circle of its colour, a label, its number key
            let tw = tile_w();
            for (i, (_, icon, label, _)) in MODES.iter().enumerate() {
                let (tx, ty) = btn(i);
                let c = colours[i];
                let on = i == lit;
                let bg = if on { p.surface0 } else { p.mantle };
                fill_rounded(&cr, tx, ty, tw, TILE_H, 14.0, bg);
                if on {
                    x::set(&cr, c.mix(p.base, 0.35));
                    cr.set_line_width(1.5);
                    x::rounded(&cr, tx + 0.75, ty + 0.75, tw - 1.5, TILE_H - 1.5, 14.0);
                    cr.stroke()?;
                }
                let (icx, icy) = (tx + tw / 2.0, ty + 38.0);
                x::set(&cr, c.mix(bg, if on { 0.78 } else { 0.85 }));
                cr.arc(icx, icy, 22.0, 0.0, std::f64::consts::TAU);
                cr.fill()?;
                big.draw_centered(&cr, icon, icx, icy, if on { c } else { c.mix(p.overlay2, 0.35) });
                let lf = if on { &bold } else { &font };
                let (lw, _) = lf.measure(&cr, label);
                lf.draw(&cr, label, tx + (tw - lw) / 2.0, ty + 76.0, if on { p.text } else { p.subtext0 });
                small.draw(&cr, &(i + 1).to_string(), tx + tw - 14.0, ty + 12.0, p.overlay0);
            }

            // what the lit tile does
            let line = MODES[lit].3;
            let (lw, _) = small.measure(&cr, line);
            small.draw(&cr, line, (W - lw) / 2.0, H - PAD - 4.0, colours[lit].mix(p.overlay1, 0.4));
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    let at = |x: f64, y: f64| -> Option<usize> {
        (0..MODES.len()).find(|&i| {
            let (bx, by) = btn(i);
            x >= bx && x < bx + tile_w() && y >= by && y < by + TILE_H
        })
    };

    let (mut hover, mut sel) = (None::<usize>, 0usize);
    draw(hover, sel)?;
    let mut chosen = None;
    loop {
        let before = (hover, sel);
        match xc.conn.wait_for_event()? {
            Event::Expose(_) => draw(hover, sel)?,
            Event::KeyPress(e) => match keymap.lookup(e.detail, e.state).0 {
                Key::Escape | Key::Char('q') => break,
                Key::Left | Key::Char('h') => {
                    sel = (sel + MODES.len() - 1) % MODES.len();
                    hover = None;
                }
                Key::Right | Key::Char('l') | Key::Tab => {
                    sel = (sel + 1) % MODES.len();
                    hover = None;
                }
                Key::Enter | Key::Char(' ') => {
                    chosen = Some(MODES[hover.unwrap_or(sel)].0);
                    break;
                }
                Key::Char(c @ '1'..='5') => {
                    chosen = Some(MODES[c as usize - '1' as usize].0);
                    break;
                }
                _ => {}
            },
            Event::ButtonPress(e) if e.detail == 1 => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > w as f64 || y > h as f64 {
                    break; // click outside closes
                }
                if let Some(i) = at(x, y) {
                    chosen = Some(MODES[i].0);
                    break;
                }
            }
            Event::ButtonPress(_) => {}
            Event::MotionNotify(e) => hover = at(e.event_x as f64, e.event_y as f64),
            _ => {}
        }
        if (hover, sel) != before {
            draw(hover, sel)?;
        }
    }
    // get the panel off the screen before anything is captured
    xc.conn.ungrab_keyboard(x11rb_now())?;
    xc.conn.ungrab_pointer(x11rb_now())?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    if chosen.is_some() {
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(chosen)
}

fn x11rb_now() -> u32 {
    0 // CurrentTime
}

// ---------------------------------------------------------------- capture + save

fn take(xc: &Xc, cfg: &Config, mode: Mode) -> Res<()> {
    let shot = match mode {
        Mode::Screen => capture(xc)?,
        Mode::Delay(n) => {
            sys::spawn(&format!("notify-send -t {} -i camera-photo 'Screenshot in {n} s' 'Get the screen ready'", (n * 1000).saturating_sub(700).max(800)));
            std::thread::sleep(Duration::from_secs(n));
            capture(xc)?
        }
        Mode::Color => {
            let full = capture(xc)?;
            if let Some(c) = crate::color::pick(xc, &full, &cfg.palette())? {
                crate::color::deliver(c);
            }
            return Ok(());
        }
        Mode::Area => {
            let full = capture(xc)?;
            match select(xc, &full, &cfg.palette())? {
                Some(r) => crop(&full, r)?,
                None => return Ok(()),
            }
        }
    };
    // during a session: into the day's Screenshots folder, named after the session (or what
    // you call it, when the session asks)
    let path = match dusk_core::ctx::shot_target() {
        Some((dir, session, ask)) => {
            let label = if ask { crate::ctx::ask_label(xc, cfg, &session, &shot)? } else { None };
            let base = label.unwrap_or_else(|| dusk_core::ctx::shot_name(&session));
            save_in(&shot, &dir, &base)?
        }
        None => save(&shot)?,
    };
    let q = shell_quote(&path.display().to_string());
    // xclip keeps running in the background to serve the clipboard (detached by spawn)
    sys::spawn(&format!("xclip -selection clipboard -t image/png -i {q}"));
    sys::spawn(&format!(
        "notify-send -t 5000 -i {q} 'Screenshot saved' {}",
        shell_quote(&format!("{} · copied to the clipboard", tilde(&path)))
    ));
    println!("{}", path.display());
    Ok(())
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The whole screen as a cairo RGB24 surface (X's 32-bit ZPixmap is the same BGRX layout).
pub(crate) fn capture(xc: &Xc) -> Res<cairo::ImageSurface> {
    let (w, h) = (xc.screen_w, xc.screen_h);
    let bpp = xc.conn.setup().pixmap_formats.iter().find(|f| f.depth == xc.depth).map(|f| f.bits_per_pixel).unwrap_or(0);
    if bpp != 32 {
        return Err(format!("screen depth {} ({bpp} bpp) isn't supported", xc.depth).into());
    }
    let mut surf = cairo::ImageSurface::create(cairo::Format::Rgb24, w as i32, h as i32)?;
    let stride = surf.stride() as usize;
    // in strips, so no single reply is huge
    let strip = 128u16;
    {
        let mut data = surf.data()?;
        let mut y = 0u16;
        while y < h {
            let n = strip.min(h - y);
            let r = xc.conn.get_image(ImageFormat::Z_PIXMAP, xc.root, 0, y as i16, w, n, !0)?.reply()?;
            let row_bytes = r.data.len() / n as usize;
            for k in 0..n as usize {
                let src = &r.data[k * row_bytes..k * row_bytes + w as usize * 4];
                let dst = (y as usize + k) * stride;
                data[dst..dst + w as usize * 4].copy_from_slice(src);
            }
            y += n;
        }
    }
    Ok(surf)
}

fn crop(full: &cairo::ImageSurface, r: Rect) -> Res<cairo::ImageSurface> {
    let out = cairo::ImageSurface::create(cairo::Format::Rgb24, r.w as i32, r.h as i32)?;
    {
        let cr = cairo::Context::new(&out)?;
        cr.set_source_surface(full, -(r.x as f64), -(r.y as f64))?;
        cr.paint()?;
    }
    Ok(out)
}

fn save(s: &cairo::ImageSurface) -> Res<PathBuf> {
    let base = chrono::Local::now().format("Screenshot_%Y-%m-%d_%H-%M-%S").to_string();
    save_in(s, &shots_dir(), &base)
}

/// `dir/base.png` (or `base_2.png`… when taken).
fn save_in(s: &cairo::ImageSurface, dir: &Path, base: &str) -> Res<PathBuf> {
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(&dir)?;
    let mut path = dir.join(format!("{base}.png"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}_{n}.png"));
        n += 1;
    }
    let mut f = std::fs::File::create(&path)?;
    s.write_to_png(&mut f)?;
    Ok(path)
}

// ---------------------------------------------------------------- area selection

/// Show the frozen screen, dimmed; drag a rectangle. Esc / right click cancels; a click
/// without dragging picks the monitor under the pointer.
fn select(xc: &Xc, shot: &cairo::ImageSurface, p: &Palette) -> Res<Option<Rect>> {
    let (sw, sh) = (xc.screen_w, xc.screen_h);
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(
        xc.depth,
        win,
        xc.root,
        0,
        0,
        sw,
        sh,
        0,
        WindowClass::INPUT_OUTPUT,
        xc.visual,
        &CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0)
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION),
    )?;
    xc.set_title(win, "dusk screenshot area", "dusk-pick")?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    // crosshair cursor from the core cursor font
    let cursor = (|| -> Res<u32> {
        let f = xc.conn.generate_id()?;
        xc.conn.open_font(f, b"cursor")?;
        let c = xc.conn.generate_id()?;
        xc.conn.create_glyph_cursor(c, f, f, 34, 35, 0xffff, 0xffff, 0xffff, 0, 0, 0)?;
        xc.conn.close_font(f)?;
        Ok(c)
    })()
    .unwrap_or(x11rb_none());
    xc.conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().cursor(cursor))?;
    xc.conn.map_window(win)?;
    xc.conn.flush()?;
    for _ in 0..100 {
        let k = xc.conn.grab_keyboard(true, win, x11rb_now(), GrabMode::ASYNC, GrabMode::ASYNC)?.reply()?;
        if k.status == GrabStatus::SUCCESS {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for _ in 0..100 {
        let g = xc
            .conn
            .grab_pointer(false, win, EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION, GrabMode::ASYNC, GrabMode::ASYNC, win, cursor, x11rb_now())?
            .reply()?;
        if g.status == GrabStatus::SUCCESS {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let keymap = Keymap::load(xc)?;
    let font = Font::new("monospace Bold 10");

    // the dimmed backdrop is made once
    let dim = x::new_surface(sw, sh);
    {
        let cr = cairo::Context::new(&dim)?;
        cr.set_source_surface(shot, 0.0, 0.0)?;
        cr.paint()?;
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.45);
        cr.paint()?;
    }
    let frame = x::new_surface(sw, sh);
    let draw = |sel: Option<Rect>| -> Res<()> {
        {
            let cr = cairo::Context::new(&frame)?;
            cr.set_source_surface(&dim, 0.0, 0.0)?;
            cr.paint()?;
            if let Some(r) = sel.filter(|r| r.w > 0 && r.h > 0) {
                let (x0, y0, w, h) = (r.x as f64, r.y as f64, r.w as f64, r.h as f64);
                cr.save()?;
                cr.rectangle(x0, y0, w, h);
                cr.clip();
                cr.set_source_surface(shot, 0.0, 0.0)?;
                cr.paint()?;
                cr.restore()?;
                x::set(&cr, p.accent);
                cr.set_line_width(2.0);
                cr.rectangle(x0 - 1.0, y0 - 1.0, w + 2.0, h + 2.0);
                cr.stroke()?;
                let label = format!("{} × {}", r.w, r.h);
                let (tw, th) = font.measure(&cr, &label);
                let ly = if y0 > th + 14.0 { y0 - th - 10.0 } else { y0 + h + 6.0 };
                fill_rounded(&cr, x0, ly, tw + 14.0, th + 6.0, 4.0, p.crust);
                font.draw(&cr, &label, x0 + 7.0, ly + (th + 6.0) / 2.0, p.text);
            }
        }
        xc.put_surface(win, gc, &frame, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    let rect_of = |a: (i16, i16), b: (i16, i16)| -> Rect {
        let (x0, x1) = (a.0.min(b.0).max(0), a.0.max(b.0).min(sw as i16));
        let (y0, y1) = (a.1.min(b.1).max(0), a.1.max(b.1).min(sh as i16));
        Rect { x: x0, y: y0, w: (x1 - x0).max(0) as u16, h: (y1 - y0).max(0) as u16 }
    };

    draw(None)?;
    let mut start: Option<(i16, i16)> = None;
    let mut cur = (0i16, 0i16);
    let result = loop {
        let mut ev = xc.conn.wait_for_event()?;
        // only the newest pointer position matters: skip queued motion
        if matches!(ev, Event::MotionNotify(_)) {
            while let Some(next) = xc.conn.poll_for_event()? {
                ev = next;
                if !matches!(ev, Event::MotionNotify(_)) {
                    break;
                }
            }
        }
        match ev {
            Event::Expose(_) => draw(start.map(|s| rect_of(s, cur)))?,
            Event::KeyPress(e) => {
                if matches!(keymap.lookup(e.detail, e.state).0, Key::Escape | Key::Char('q')) {
                    break None;
                }
            }
            Event::ButtonPress(e) if e.detail == 1 => {
                start = Some((e.root_x, e.root_y));
                cur = (e.root_x, e.root_y);
            }
            Event::ButtonPress(e) if e.detail == 3 => break None,
            Event::MotionNotify(e) => {
                cur = (e.root_x, e.root_y);
                if let Some(s) = start {
                    draw(Some(rect_of(s, cur)))?;
                }
            }
            Event::ButtonRelease(e) if e.detail == 1 => {
                let Some(s) = start else { continue };
                let r = rect_of(s, (e.root_x, e.root_y));
                if r.w >= 4 && r.h >= 4 {
                    break Some(r);
                }
                // a click: the monitor under the pointer
                let (px, py) = (e.root_x, e.root_y);
                break xc
                    .monitors()
                    .into_iter()
                    .find(|m| px >= m.x && py >= m.y && (px as i32) < m.x as i32 + m.w as i32 && (py as i32) < m.y as i32 + m.h as i32)
                    .or(Some(Rect { x: 0, y: 0, w: sw, h: sh }));
            }
            _ => {}
        }
    };
    xc.conn.ungrab_keyboard(x11rb_now())?;
    xc.conn.ungrab_pointer(x11rb_now())?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    Ok(result)
}

fn x11rb_none() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(parse_mode("area"), Some(Mode::Area));
        assert_eq!(parse_mode("full"), Some(Mode::Screen));
        assert_eq!(parse_mode("5"), Some(Mode::Delay(5)));
        assert_eq!(parse_mode("10s"), Some(Mode::Delay(10)));
        assert_eq!(parse_mode("color"), Some(Mode::Color));
        assert_eq!(parse_mode("nope"), None);
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("/a b/it's.png"), r"'/a b/it'\''s.png'");
    }
}
