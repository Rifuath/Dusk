//! The dark layer behind the password popup: every monitor goes dark, every other popup
//! included, except the bar, so the one thing asking for your password is the one you see.
//!
//! With a compositor it's a see-through black window (what's under it keeps moving); without
//! one, a darkened picture of the screen as it was.

use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::{ColormapAlloc, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, ImageFormat, Window, WindowClass};
use dusk_core::x::{self, Rect, Res, Xc};
use dusk_core::Config;

/// How dark: 0 = not at all, 1 = black.
const DARK: f64 = 0.55;

/// Where the dark goes on one monitor: all of it but the bar's strip (when the bar is there).
pub fn area(mon: Rect, bar: Option<(u16, bool)>) -> Rect {
    match bar {
        Some((h, bottom)) => {
            let h = h.min(mon.h);
            if bottom {
                Rect { h: mon.h - h, ..mon }
            } else {
                Rect { y: mon.y + h as i16, h: mon.h - h, ..mon }
            }
        }
        None => mon,
    }
}

/// Darken the screens; the windows go when the connection does (or with `close`).
pub fn open(xc: &Xc, cfg: &Config) -> Res<Vec<Window>> {
    let _exact = x::exact();
    let mons = xc.monitors_named();
    let multi = cfg.bar.all_monitors && mons.len() > 1;
    let bar = |primary: bool| (primary || multi).then_some((cfg.bar_px() as u16, cfg.bar.position == "bottom"));
    let see_through = if xc.compositor_running() { xc.argb_visual() } else { None };
    let mut out = vec![];
    for (i, (_, mon, primary)) in mons.iter().enumerate() {
        // no monitor marked primary: the first one has the bar
        let primary = *primary || (i == 0 && !mons.iter().any(|m| m.2));
        let r = area(*mon, bar(primary));
        if r.w == 0 || r.h == 0 {
            continue;
        }
        let win = xc.conn.generate_id()?;
        match see_through {
            Some(v) => {
                let cmap = xc.conn.generate_id()?;
                xc.conn.create_colormap(ColormapAlloc::NONE, cmap, xc.root, v)?;
                // premultiplied black at DARK
                let a = (DARK * 255.0).round() as u32;
                let aux = CreateWindowAux::new().override_redirect(1).colormap(cmap).border_pixel(0).background_pixel(a << 24);
                xc.conn.create_window(32, win, xc.root, r.x, r.y, r.w, r.h, 0, WindowClass::INPUT_OUTPUT, v, &aux)?;
                xc.set_title(win, "dusk dim", "dusk-pick")?;
                xc.conn.map_window(win)?;
            }
            None => {
                // a picture of what's there now, darker; drawn once and kept as the background
                let shot = xc.conn.get_image(ImageFormat::Z_PIXMAP, xc.root, r.x, r.y, r.w, r.h, !0)?.reply()?;
                let surf = x::new_surface(r.w, r.h);
                {
                    let cr = cairo::Context::new(&surf)?;
                    if let Ok(img) = picture(&shot.data, r.w, r.h) {
                        cr.set_source_surface(&img, 0.0, 0.0)?;
                        cr.paint()?;
                    }
                    cr.set_source_rgba(0.0, 0.0, 0.0, DARK);
                    cr.paint()?;
                }
                let pix = xc.conn.generate_id()?;
                xc.conn.create_pixmap(xc.depth, pix, xc.root, r.w, r.h)?;
                let gc = xc.conn.generate_id()?;
                xc.conn.create_gc(gc, pix, &CreateGCAux::new().graphics_exposures(0))?;
                xc.put_surface(pix, gc, &surf, 0, 0)?;
                let aux = CreateWindowAux::new().override_redirect(1).background_pixmap(pix).event_mask(EventMask::NO_EVENT);
                xc.conn.create_window(xc.depth, win, xc.root, r.x, r.y, r.w, r.h, 0, WindowClass::INPUT_OUTPUT, xc.visual, &aux)?;
                xc.set_title(win, "dusk dim", "dusk-pick")?;
                xc.conn.map_window(win)?;
                let _ = xc.conn.free_pixmap(pix);
                let _ = xc.conn.free_gc(gc);
            }
        }
        out.push(win);
    }
    xc.conn.flush()?;
    Ok(out)
}

/// The screen's pixels (32 bits each, BGRX) as a cairo picture.
fn picture(data: &[u8], w: u16, h: u16) -> Res<cairo::ImageSurface> {
    let (w, h) = (w as usize, h as usize);
    if data.len() < w * h * 4 {
        return Err("not a 32-bit screen".into());
    }
    let stride = cairo::Format::Rgb24.stride_for_width(w as u32)? as usize;
    let mut buf = vec![0u8; stride * h];
    let row = data.len() / h;
    for y in 0..h {
        buf[y * stride..y * stride + w * 4].copy_from_slice(&data[y * row..y * row + w * 4]);
    }
    Ok(cairo::ImageSurface::create_for_data(buf, cairo::Format::Rgb24, w as i32, h as i32, stride as i32)?)
}

pub fn close(xc: &Xc, wins: &[Window]) {
    for w in wins {
        let _ = xc.conn.destroy_window(*w);
    }
    let _ = xc.conn.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_the_bar_alone() {
        let mon = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        assert_eq!(area(mon, Some((32, false))), Rect { x: 0, y: 32, w: 1920, h: 1048 });
        assert_eq!(area(mon, Some((32, true))), Rect { x: 0, y: 0, w: 1920, h: 1048 });
        assert_eq!(area(mon, None), mon);
        let right = Rect { x: 1920, y: 0, w: 2560, h: 1440 };
        assert_eq!(area(right, Some((40, false))), Rect { x: 1920, y: 40, w: 2560, h: 1400 });
    }
}
