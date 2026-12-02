//! dusk-lock — a calm lock screen. No ring, no flashing: a clock, your name, and a quiet
//! password field that shows dots.
//!
//! Started by xss-lock (idle, suspend, `loginctl lock-session`). Stays in the foreground
//! until the right password is entered, checked through PAM (`/etc/pam.d/dusk-lock`).
//!
//!   dusk-lock            lock now
//!   dusk-lock --preview  draw the lock screen, any password unlocks (for testing the look)

mod pam;

use chrono::{Local, Timelike};
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;

const PANEL_W: f64 = 420.0;
const PANEL_H: f64 = 380.0;

enum Msg {
    X(Event),
    AuthResult(bool),
}

#[derive(PartialEq)]
enum Status {
    Idle,
    Checking,
    Wrong(u32),
}

struct Ui {
    pal: Palette,
    clock: Font,
    date: Font,
    name: Font,
    body: Font,
    user: String,
    initial: String,
    avatar: Option<cairo::ImageSurface>,
    pass: String,
    caps: bool,
    status: Status,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dusk-lock: {e}");
        // Non-zero exit tells xss-lock the screen is NOT locked.
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    let preview = std::env::args().any(|a| a == "--preview");
    let cfg = Config::load();
    let pal = cfg.palette();
    let xc = Arc::new(Xc::connect()?);
    let (sw, sh) = (xc.screen_w, xc.screen_h);
    let mon = xc.primary_monitor();
    let (family, _) = cfg.font_parts();

    let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| dusk_core::sys::output("id", &["-un"]));
    let initial = user.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
    let mut ui = Ui {
        clock: Font::new(&format!("{family} Light 64")),
        date: Font::new(&format!("{family} 12")),
        name: Font::new(&format!("{family} Bold 12")),
        body: Font::new(&format!("{family} 11")),
        avatar: load_avatar(),
        user,
        initial,
        pass: String::new(),
        caps: false,
        status: Status::Idle,
        pal,
    };

    // ---- window over every monitor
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
            .background_pixel(rgb_pixel(ui.pal.base))
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::VISIBILITY_CHANGE)
            .cursor(invisible_cursor(&xc)?),
    )?;
    xc.set_title(win, "dusk-lock", "dusk-lock")?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    xc.conn.map_window(win)?;
    xc.conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
    xc.conn.flush()?;
    grab(&xc, win)?;

    // ---- background (once): blurred, dimmed wallpaper or plain base colour
    let bg = background(&cfg, &ui.pal, sw, sh, &xc.monitors());
    xc.put_surface(win, gc, &bg, 0, 0)?;
    let panel = (
        (mon.x as f64 + (mon.w as f64 - PANEL_W) / 2.0).round(),
        (mon.y as f64 + (mon.h as f64 - PANEL_H) / 2.0 - mon.h as f64 * 0.04).round(),
    );
    draw_panel(&xc, win, gc, &bg, panel, &ui)?;

    // Tell xss-lock we're up (it holds suspend until this fd is closed).
    release_sleep_lock();

    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel::<Msg>();
    {
        let (xc, tx) = (xc.clone(), tx.clone());
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
        });
    }

    let service = pam_service();
    loop {
        let now = Local::now();
        let to_minute = Duration::from_millis(((60 - now.second() as u64) * 1000).saturating_sub(now.nanosecond() as u64 / 1_000_000) + 30);
        let msg = match rx.recv_timeout(to_minute) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err("lost X connection".into()),
        };
        let mut redraw = msg.is_none(); // minute tick → clock
        match msg {
            Some(Msg::X(Event::Expose(e))) if e.count == 0 => {
                xc.put_surface(win, gc, &bg, 0, 0)?;
                redraw = true;
            }
            Some(Msg::X(Event::VisibilityNotify(v))) if v.state != Visibility::UNOBSCURED => {
                // Something popped up over us (a notification, a picker) — stay on top.
                xc.conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
                xc.conn.flush()?;
            }
            Some(Msg::X(Event::KeyPress(e))) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                ui.caps = e.state.contains(KeyButMask::LOCK);
                if ui.status == Status::Checking {
                    continue;
                }
                redraw = true;
                match k {
                    Key::Enter if !ui.pass.is_empty() => {
                        ui.status = Status::Checking;
                        let (user, pass, svc, tx) = (ui.user.clone(), std::mem::take(&mut ui.pass), service.clone(), tx.clone());
                        std::thread::spawn(move || {
                            let ok = preview || authenticate(&svc, &user, &pass);
                            drop(pass);
                            let _ = tx.send(Msg::AuthResult(ok));
                        });
                    }
                    Key::Escape => ui.pass.clear(),
                    Key::Char('u') if ctrl => ui.pass.clear(),
                    Key::Backspace => {
                        ui.pass.pop();
                    }
                    Key::Char(c) if !ctrl && ui.pass.len() < 512 => {
                        ui.pass.push(c);
                        if matches!(ui.status, Status::Wrong(_)) {
                            ui.status = Status::Idle;
                        }
                    }
                    _ => redraw = false,
                }
            }
            Some(Msg::AuthResult(true)) => break,
            Some(Msg::AuthResult(false)) => {
                let n = match ui.status {
                    Status::Wrong(n) => n + 1,
                    _ => 1,
                };
                ui.status = Status::Wrong(n);
                redraw = true;
            }
            _ => {}
        }
        if redraw {
            draw_panel(&xc, win, gc, &bg, panel, &ui)?;
        }
    }

    xc.conn.ungrab_keyboard(x11rb::CURRENT_TIME)?;
    xc.conn.ungrab_pointer(x11rb::CURRENT_TIME)?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    Ok(())
}

fn rgb_pixel(c: Rgb) -> u32 {
    ((c.0 as u32) << 16) | ((c.1 as u32) << 8) | c.2 as u32
}

fn invisible_cursor(xc: &Xc) -> Res<Cursor> {
    let pm = xc.conn.generate_id()?;
    xc.conn.create_pixmap(1, pm, xc.root, 1, 1)?;
    let cur = xc.conn.generate_id()?;
    xc.conn.create_cursor(cur, pm, pm, 0, 0, 0, 0, 0, 0, 0, 0)?;
    xc.conn.free_pixmap(pm)?;
    Ok(cur)
}

/// Grab keyboard + pointer. If we can't, we must not pretend the screen is locked.
fn grab(xc: &Xc, win: Window) -> Res<()> {
    let mut kb = false;
    let mut ptr = false;
    for _ in 0..200 {
        if !kb {
            kb = xc.conn.grab_keyboard(true, win, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?.reply()?.status == GrabStatus::SUCCESS;
        }
        if !ptr {
            ptr = xc
                .conn
                .grab_pointer(false, win, EventMask::NO_EVENT, GrabMode::ASYNC, GrabMode::ASYNC, win, x11rb::NONE, x11rb::CURRENT_TIME)?
                .reply()?
                .status
                == GrabStatus::SUCCESS;
        }
        if kb && ptr {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("could not grab keyboard/mouse (another app is holding it) — not locking".into())
}

fn release_sleep_lock() {
    if let Ok(fd) = std::env::var("XSS_SLEEP_LOCK_FD") {
        if let Ok(fd) = fd.parse::<i32>() {
            use std::os::fd::FromRawFd;
            // SAFETY: xss-lock passes us this fd for exactly this purpose: we close it once.
            drop(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) });
        }
    }
}

fn pam_service() -> String {
    for s in ["dusk-lock", "i3lock", "system-auth", "login"] {
        if std::path::Path::new(&format!("/etc/pam.d/{s}")).exists() {
            return s.to_string();
        }
    }
    "login".into()
}

fn authenticate(service: &str, user: &str, pass: &str) -> bool {
    pam::authenticate(service, user, pass)
}

fn load_avatar() -> Option<cairo::ImageSurface> {
    let home = dusk_core::config::home();
    let p = [".face", ".face.icon"].iter().map(|f| home.join(f)).find(|p| p.exists())?;
    let img = image::open(p).ok()?.to_rgba8();
    let size = 72u32;
    let img = image::imageops::resize(&img, size, size, image::imageops::FilterType::CatmullRom);
    rgba_to_surface(&img, Rgb(0, 0, 0))
}

fn rgba_to_surface(img: &image::RgbaImage, bg: Rgb) -> Option<cairo::ImageSurface> {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut s = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h).ok()?;
    let stride = s.stride() as usize;
    {
        let mut d = s.data().ok()?;
        for (y, row) in img.rows().enumerate() {
            for (x, px) in row.enumerate() {
                let a = px[3] as u32;
                let bl = |c: u8, b: u8| ((c as u32 * a + b as u32 * (255 - a)) / 255) as u8;
                let o = y * stride + x * 4;
                d[o] = bl(px[2], bg.2);
                d[o + 1] = bl(px[1], bg.1);
                d[o + 2] = bl(px[0], bg.0);
                d[o + 3] = 255;
            }
        }
    }
    Some(s)
}

/// Wallpaper (first frame), heavily blurred by down/up-scaling, then dimmed toward `base`.
fn background(cfg: &Config, p: &Palette, sw: u16, sh: u16, mons: &[x::Rect]) -> cairo::ImageSurface {
    let surf = x::new_surface(sw, sh);
    let cr = cairo::Context::new(&surf).expect("cairo");
    x::set(&cr, p.base);
    let _ = cr.paint();
    let img = cfg
        .lock
        .show_wallpaper
        .then(|| cfg.wallpaper.path.clone())
        .flatten()
        .map(|p| {
            let s = p.to_string_lossy();
            match s.strip_prefix("~/") {
                Some(r) => dusk_core::config::home().join(r),
                None => p,
            }
        })
        .and_then(|p| image::open(p).ok())
        .map(|i| i.to_rgba8());
    if let Some(img) = img {
        // 1/16 size → bilinear back up = a cheap, strong blur (and nothing private shows through).
        let small = image::imageops::resize(&img, (img.width() / 16).max(2), (img.height() / 16).max(2), image::imageops::FilterType::Triangle);
        if let Some(src) = rgba_to_surface(&small, p.base) {
            let (iw, ih) = (small.width() as f64, small.height() as f64);
            for m in mons {
                let (mw, mh) = (m.w as f64, m.h as f64);
                let s = (mw / iw).max(mh / ih);
                let _ = cr.save();
                cr.rectangle(m.x as f64, m.y as f64, mw, mh);
                cr.clip();
                cr.translate(m.x as f64 + (mw - iw * s) / 2.0, m.y as f64 + (mh - ih * s) / 2.0);
                cr.scale(s, s);
                let _ = cr.set_source_surface(&src, 0.0, 0.0);
                cr.source().set_filter(cairo::Filter::Bilinear);
                let _ = cr.paint();
                let _ = cr.restore();
            }
            let (r, g, b) = p.base.f();
            cr.set_source_rgba(r, g, b, 0.62);
            let _ = cr.paint();
        }
    }
    drop(cr);
    surf
}

fn draw_panel(xc: &Xc, win: Window, gc: Gcontext, bg: &cairo::ImageSurface, (px, py): (f64, f64), ui: &Ui) -> Res<()> {
    let (w, h) = (PANEL_W, PANEL_H);
    let surf = x::new_surface(w as u16, h as u16);
    {
        let cr = cairo::Context::new(&surf)?;
        // background slice under the panel
        cr.set_source_surface(bg, -px, -py)?;
        cr.paint()?;
        let p = &ui.pal;
        let cx = w / 2.0;
        let center = |f: &Font, t: &str, cy: f64, c: Rgb| {
            let (tw, _) = f.measure(&cr, t);
            f.draw(&cr, t, cx - tw / 2.0, cy, c);
        };

        let now = Local::now();
        center(&ui.clock, &now.format("%H:%M").to_string(), 50.0, p.text);
        center(&ui.date, &now.format("%A, %-d %B").to_string(), 106.0, p.subtext0);

        // avatar
        let ay = 168.0;
        let r = 34.0;
        cr.arc(cx, ay, r + 2.0, 0.0, std::f64::consts::TAU);
        x::set(&cr, p.accent);
        cr.fill()?;
        if let Some(a) = &ui.avatar {
            cr.save()?;
            cr.arc(cx, ay, r, 0.0, std::f64::consts::TAU);
            cr.clip();
            cr.set_source_surface(a, cx - a.width() as f64 / 2.0, ay - a.height() as f64 / 2.0)?;
            cr.paint()?;
            cr.restore()?;
        } else {
            cr.arc(cx, ay, r, 0.0, std::f64::consts::TAU);
            x::set(&cr, p.surface0);
            cr.fill()?;
            let big = ui.name.sized(2.0);
            center(&big, &ui.initial, ay, p.accent);
        }
        center(&ui.name, &ui.user, ay + r + 20.0, p.text);

        // password field
        let (fw, fh) = (240.0, 34.0);
        let fy = ay + r + 42.0;
        let fx = cx - fw / 2.0;
        let border = match ui.status {
            Status::Wrong(_) => p.red,
            Status::Checking => p.yellow,
            Status::Idle if !ui.pass.is_empty() => p.accent,
            Status::Idle => p.surface1,
        };
        fill_rounded(&cr, fx - 1.5, fy - 1.5, fw + 3.0, fh + 3.0, fh / 2.0 + 1.5, border);
        fill_rounded(&cr, fx, fy, fw, fh, fh / 2.0, p.mantle);
        let n = ui.pass.chars().count();
        if n == 0 {
            let hint = if ui.status == Status::Checking { "checking…" } else { "password" };
            center(&ui.body, hint, fy + fh / 2.0, p.overlay0);
        } else {
            // calm dots, capped so long passwords don't overflow (and length isn't exact past 16)
            let shown = n.min(16);
            let gap = 12.0;
            let start = cx - (shown as f64 - 1.0) * gap / 2.0;
            x::set(&cr, p.text);
            for i in 0..shown {
                cr.arc(start + i as f64 * gap, fy + fh / 2.0, 3.2, 0.0, std::f64::consts::TAU);
                cr.fill()?;
            }
        }

        // message line
        let my = fy + fh + 22.0;
        match ui.status {
            Status::Wrong(1) => center(&ui.body, "Wrong password", my, p.red),
            Status::Wrong(n) => center(&ui.body, &format!("Wrong password ({n} tries)"), my, p.red),
            _ if ui.caps => center(&ui.body, "Caps Lock is on", my, p.peach),
            _ => {}
        }
    }
    xc.put_surface(win, gc, &surf, px as i16, py as i16)?;
    xc.conn.flush()?;
    Ok(())
}
