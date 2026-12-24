//! Eyedropper: freezes the screen and shows a magnifier under the pointer with the colour's
//! hex code. Click (or Enter / Space) copies `#rrggbb` to the clipboard and shows a
//! notification with a swatch; Esc, q or right click cancels.
//!
//!   dusk-pick color          (also: picker, eyedropper)
//!
//! Vim keys move the pointer one pixel at a time (h j k l, arrows too); with Shift, ten.

use crate::shot::capture;
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::time::Duration;

/// Pixels shown around the pointer (odd, so there is a centre pixel).
const CELLS: i32 = 15;
/// How much each pixel is blown up.
const ZOOM: f64 = 8.0;
const PAD: f64 = 6.0;
const LABEL_H: f64 = 28.0;
const GLASS: f64 = CELLS as f64 * ZOOM;
const LOUPE_W: f64 = GLASS + PAD * 2.0;
const LOUPE_H: f64 = GLASS + PAD * 3.0 + LABEL_H;
/// Gap between the pointer and the loupe.
const OFFSET: i32 = 22;

pub fn run(xc: Xc, cfg: &Config) -> Res<()> {
    let shot = capture(&xc)?;
    if let Some(c) = pick(&xc, &shot, &cfg.palette())? {
        deliver(c);
    }
    Ok(())
}

/// The frozen screenshot's pixels, read without going back to X.
pub struct Pixels {
    data: Vec<u8>,
    stride: usize,
    w: i32,
    h: i32,
}

impl Pixels {
    pub fn of(s: &cairo::ImageSurface) -> Res<Pixels> {
        s.flush();
        let mut data = vec![];
        s.with_data(|d| data = d.to_vec())?;
        Ok(Pixels { data, stride: s.stride() as usize, w: s.width(), h: s.height() })
    }

    /// RGB at (x, y); outside the screen is black.
    pub fn at(&self, x: i32, y: i32) -> (u8, u8, u8) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return (0, 0, 0);
        }
        // cairo RGB24 is native-endian 0x00RRGGBB, i.e. B G R x in memory on x86
        let i = y as usize * self.stride + x as usize * 4;
        (self.data[i + 2], self.data[i + 1], self.data[i])
    }
}

pub fn hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Black or white, whichever reads better on this colour.
fn ink((r, g, b): (u8, u8, u8)) -> Rgb {
    let lum = 0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64;
    if lum > 140.0 {
        Rgb(0, 0, 0)
    } else {
        Rgb(255, 255, 255)
    }
}

/// Where the loupe goes for a pointer at (px, py): down-right, flipped near the edges.
fn loupe_pos(px: i32, py: i32, sw: i32, sh: i32) -> (i32, i32) {
    let (w, h) = (LOUPE_W as i32, LOUPE_H as i32);
    let x = if px + OFFSET + w <= sw { px + OFFSET } else { px - OFFSET - w };
    let y = if py + OFFSET + h <= sh { py + OFFSET } else { py - OFFSET - h };
    (x.clamp(0, (sw - w).max(0)), y.clamp(0, (sh - h).max(0)))
}

fn draw_loupe(cr: &cairo::Context, (ox, oy): (f64, f64), px: &Pixels, (cx, cy): (i32, i32), p: &Palette, font: &Font) -> Res<()> {
    fill_rounded(cr, ox, oy, LOUPE_W, LOUPE_H, 12.0, p.base);
    x::set(cr, p.lavender.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, ox + 0.75, oy + 0.75, LOUPE_W - 1.5, LOUPE_H - 1.5, 11.25);
    cr.stroke()?;

    // the magnified pixels, clipped to a rounded square
    let (gx, gy) = (ox + PAD, oy + PAD);
    cr.save()?;
    x::rounded(cr, gx, gy, GLASS, GLASS, 8.0);
    cr.clip();
    let half = CELLS / 2;
    for j in 0..CELLS {
        for i in 0..CELLS {
            let (r, g, b) = px.at(cx - half + i, cy - half + j);
            cr.set_source_rgb(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
            cr.rectangle(gx + i as f64 * ZOOM, gy + j as f64 * ZOOM, ZOOM, ZOOM);
            cr.fill()?;
        }
    }
    // faint grid
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.12);
    cr.set_line_width(1.0);
    for k in 1..CELLS {
        let o = k as f64 * ZOOM + 0.5;
        cr.move_to(gx + o, gy);
        cr.line_to(gx + o, gy + GLASS);
        cr.move_to(gx, gy + o);
        cr.line_to(gx + GLASS, gy + o);
    }
    cr.stroke()?;
    cr.restore()?;

    // the centre pixel: dark then light outline so it shows on anything
    let (sx, sy) = (gx + half as f64 * ZOOM, gy + half as f64 * ZOOM);
    cr.set_line_width(1.0);
    cr.set_source_rgb(0.0, 0.0, 0.0);
    cr.rectangle(sx - 0.5, sy - 0.5, ZOOM + 1.0, ZOOM + 1.0);
    cr.stroke()?;
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.rectangle(sx - 1.5, sy - 1.5, ZOOM + 3.0, ZOOM + 3.0);
    cr.stroke()?;

    // swatch + hex
    let c = px.at(cx, cy);
    let ly = gy + GLASS + PAD;
    fill_rounded(cr, gx, ly, GLASS, LABEL_H, 8.0, Rgb(c.0, c.1, c.2));
    let label = hex(c);
    let (tw, _) = font.measure(cr, &label);
    font.draw(cr, &label, gx + (GLASS - tw) / 2.0, ly + LABEL_H / 2.0, ink(c));
    Ok(())
}

/// Show the frozen screen with the loupe; returns the picked colour.
pub fn pick(xc: &Xc, shot: &cairo::ImageSurface, p: &Palette) -> Res<Option<(u8, u8, u8)>> {
    let _exact = x::exact();
    let (sw, sh) = (xc.screen_w, xc.screen_h);
    let px = Pixels::of(shot)?;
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
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION),
    )?;
    xc.set_title(win, "dusk eyedropper", "dusk-pick")?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    // small crosshair ("tcross") from the core cursor font
    let cursor = (|| -> Res<u32> {
        let f = xc.conn.generate_id()?;
        xc.conn.open_font(f, b"cursor")?;
        let c = xc.conn.generate_id()?;
        xc.conn.create_glyph_cursor(c, f, f, 130, 131, 0xffff, 0xffff, 0xffff, 0, 0, 0)?;
        xc.conn.close_font(f)?;
        Ok(c)
    })()
    .unwrap_or(0);
    xc.conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().cursor(cursor))?;
    xc.conn.map_window(win)?;
    xc.conn.flush()?;
    for _ in 0..100 {
        let k = xc.conn.grab_keyboard(true, win, 0u32, GrabMode::ASYNC, GrabMode::ASYNC)?.reply()?;
        if k.status == GrabStatus::SUCCESS {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for _ in 0..100 {
        let g = xc
            .conn
            .grab_pointer(false, win, EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION, GrabMode::ASYNC, GrabMode::ASYNC, win, cursor, 0u32)?
            .reply()?;
        if g.status == GrabStatus::SUCCESS {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let keymap = Keymap::load(xc)?;
    let font = Font::new("monospace Bold 11");
    let (sw_i, sh_i) = (sw as i32, sh as i32);

    // Redraw only the box covering the old and the new loupe: the screenshot under it, then
    // the loupe on top, sent to X in one piece (no flicker).
    let paint = |old: Option<(i32, i32)>, cur: (i32, i32), full: bool| -> Res<(i32, i32)> {
        let at = loupe_pos(cur.0, cur.1, sw_i, sh_i);
        let (lw, lh) = (LOUPE_W as i32, LOUPE_H as i32);
        let (mut x0, mut y0, mut x1, mut y1) = (at.0, at.1, at.0 + lw, at.1 + lh);
        if full {
            (x0, y0, x1, y1) = (0, 0, sw_i, sh_i);
        } else if let Some(o) = old {
            (x0, y0, x1, y1) = (x0.min(o.0), y0.min(o.1), x1.max(o.0 + lw), y1.max(o.1 + lh));
        }
        let (bw, bh) = ((x1 - x0).max(1) as u16, (y1 - y0).max(1) as u16);
        let surf = x::new_surface(bw, bh);
        {
            let cr = cairo::Context::new(&surf)?;
            cr.set_source_surface(shot, -x0 as f64, -y0 as f64)?;
            cr.paint()?;
            draw_loupe(&cr, ((at.0 - x0) as f64, (at.1 - y0) as f64), &px, cur, p, &font)?;
        }
        xc.put_surface(win, gc, &surf, x0 as i16, y0 as i16)?;
        xc.conn.flush()?;
        Ok(at)
    };

    let q = xc.conn.query_pointer(xc.root)?.reply()?;
    let mut cur = (q.root_x as i32, q.root_y as i32);
    let mut drawn = Some(paint(None, cur, true)?);
    let result = loop {
        let mut ev = xc.conn.wait_for_event()?;
        if matches!(ev, Event::MotionNotify(_)) {
            while let Some(next) = xc.conn.poll_for_event()? {
                ev = next;
                if !matches!(ev, Event::MotionNotify(_)) {
                    break;
                }
            }
        }
        match ev {
            Event::Expose(e) if e.count == 0 => drawn = Some(paint(drawn, cur, true)?),
            Event::MotionNotify(e) => {
                cur = (e.root_x as i32, e.root_y as i32);
                drawn = Some(paint(drawn, cur, false)?);
            }
            Event::ButtonPress(e) if e.detail == 1 => break Some(px.at(e.root_x as i32, e.root_y as i32)),
            Event::ButtonPress(e) if e.detail == 3 => break None,
            Event::KeyPress(e) => {
                let step = if u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0 { 10 } else { 1 };
                let (dx, dy) = match keymap.lookup(e.detail, e.state).0 {
                    Key::Escape | Key::Char('q') => break None,
                    Key::Enter | Key::Char(' ') | Key::Char('y') => break Some(px.at(cur.0, cur.1)),
                    Key::Left | Key::Char('h') | Key::Char('H') => (-step, 0),
                    Key::Right | Key::Char('l') | Key::Char('L') => (step, 0),
                    Key::Up | Key::Char('k') | Key::Char('K') => (0, -step),
                    Key::Down | Key::Char('j') | Key::Char('J') => (0, step),
                    _ => continue,
                };
                let to = ((cur.0 + dx).clamp(0, sw_i - 1), (cur.1 + dy).clamp(0, sh_i - 1));
                // moving the real pointer sends a MotionNotify, which redraws
                xc.conn.warp_pointer(0u32, xc.root, 0, 0, 0, 0, to.0 as i16, to.1 as i16)?;
                xc.conn.flush()?;
            }
            _ => {}
        }
    };
    xc.conn.ungrab_keyboard(0u32)?;
    xc.conn.ungrab_pointer(0u32)?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    Ok(result)
}

/// Copy `#rrggbb`, print it, and notify with a little swatch.
pub fn deliver(c: (u8, u8, u8)) {
    let h = hex(c);
    crate::sources::copy_text(&h);
    println!("{h}");
    let icon = sys::cache_dir().join("eyedropper.png");
    let ok = (|| -> Res<()> {
        std::fs::create_dir_all(sys::cache_dir())?;
        let s = cairo::ImageSurface::create(cairo::Format::ARgb32, 64, 64)?;
        {
            let cr = cairo::Context::new(&s)?;
            cr.set_source_rgb(c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0);
            x::rounded(&cr, 2.0, 2.0, 60.0, 60.0, 12.0);
            cr.fill()?;
        }
        s.write_to_png(&mut std::fs::File::create(&icon)?)?;
        Ok(())
    })()
    .is_ok();
    let icon_arg = if ok { format!("-i '{}'", icon.display().to_string().replace('\'', r"'\''")) } else { "-i color-picker".into() };
    sys::spawn(&format!("notify-send -t 4000 {icon_arg} '{h}' 'rgb({}, {}, {}) · copied to the clipboard'", c.0, c.1, c.2));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_codes() {
        assert_eq!(hex((0, 0, 0)), "#000000");
        assert_eq!(hex((255, 16, 171)), "#ff10ab");
    }

    #[test]
    fn loupe_flips_at_edges() {
        let (w, h) = (LOUPE_W as i32, LOUPE_H as i32);
        assert_eq!(loupe_pos(100, 100, 1920, 1080), (100 + OFFSET, 100 + OFFSET));
        let (x, y) = loupe_pos(1910, 1070, 1920, 1080);
        assert_eq!((x, y), (1910 - OFFSET - w, 1070 - OFFSET - h));
        // never off screen, even on a tiny one
        let (x, y) = loupe_pos(5, 5, 100, 100);
        assert!(x >= 0 && y >= 0);
    }

    #[test]
    fn ink_contrast() {
        assert_eq!(ink((255, 255, 255)), Rgb(0, 0, 0));
        assert_eq!(ink((10, 10, 40)), Rgb(255, 255, 255));
    }
}
