//! dusk-lock — a calm lock screen. No ring, no flashing: the wallpaper blurred edge to edge,
//! the date and a big clock near the top, your picture and name in the middle over a quiet
//! password pill that shows dots, and what's playing near the bottom.
//!
//! Started by xss-lock (idle, suspend, `loginctl lock-session`). Stays in the foreground
//! until the right password is entered, checked through PAM (`/etc/pam.d/dusk-lock`).
//!
//!   dusk-lock            lock now
//!   dusk-lock --preview  draw the lock screen, any password unlocks (for testing the look)

mod pam;

use chrono::{Local, Timelike};
use dusk_core::x::{self, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;

const CARD_H: f64 = 84.0;

const G_ENTER: &str = "\u{f0054}";
const G_LOCK: &str = "\u{f033e}";
const G_MUSIC: &str = "\u{f075a}";
const G_SPOTIFY: &str = "\u{f04c7}";
const G_PLAY: &str = "\u{f040a}";
const G_PAUSE: &str = "\u{f03e4}";

enum Msg {
    X(Event),
    AuthResult(bool),
    Media(Option<Track>),
}

/// The current MPRIS track. Cover art arrives already decoded (surfaces can't cross threads).
struct Track {
    player: String,
    playing: bool,
    title: String,
    artist: String,
    art: Option<image::RgbaImage>,
}

struct Media {
    player: String,
    playing: bool,
    title: String,
    artist: String,
    art: Option<cairo::ImageSurface>,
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
    ampm: Font,
    initial: Font,
    date: Font,
    name: Font,
    body: Font,
    small: Font,
    icon: Font,
    media: Option<Media>,
    user: String,
    /// The passwd "real name" when set, else the login name.
    display_name: String,
    clock_fmt: String,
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
    let mut ui = Ui {
        clock: Font::new(&format!("{family} Bold 76")),
        ampm: Font::new(&format!("{family} Bold 18")),
        initial: Font::new(&format!("{family} Bold 40")),
        date: Font::new(&format!("{family} 15")),
        name: Font::new(&format!("{family} Bold 15")),
        body: Font::new(&format!("{family} 11")),
        small: Font::new(&format!("{family} 9.5")),
        icon: Font::new(&format!("{family} 15")),
        media: None,
        avatar: load_avatar(),
        display_name: real_name(&user),
        clock_fmt: cfg.bar.clock_format.clone(),
        user,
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
    draw_screen(&xc, win, gc, &bg, &mon, &ui)?;

    // Tell xss-lock we're up (it holds suspend until this fd is closed).
    release_sleep_lock();

    // the password vault locks with the screen (rbw: Bitwarden, see dusk-pick vault)
    if !preview {
        let _ = std::process::Command::new("rbw").arg("lock").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
    }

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

    let player = if cfg.lock.show_media { follow_media(tx.clone()) } else { None };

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
            Some(Msg::Media(t)) => {
                ui.media = t.map(|t| Media {
                    art: t.art.as_ref().and_then(|a| rgba_to_surface(a, ui.pal.mantle)),
                    player: t.player,
                    playing: t.playing,
                    title: t.title,
                    artist: t.artist,
                });
                redraw = true;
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
            draw_screen(&xc, win, gc, &bg, &mon, &ui)?;
        }
    }

    if let Some(pid) = player {
        // SAFETY: plain kill(2) on the playerctl child we started.
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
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

/// Your passwd "real name" (the GECOS field) when set, else the login name.
fn real_name(user: &str) -> String {
    let real = std::fs::read_to_string("/etc/passwd").ok().and_then(|pw| {
        pw.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.first() == Some(&user)).then(|| f.get(4).and_then(|g| g.split(',').next()).unwrap_or("").trim().to_string())
        })
    });
    match real {
        Some(r) if !r.is_empty() => r,
        _ => user.to_string(),
    }
}

fn load_avatar() -> Option<cairo::ImageSurface> {
    let home = dusk_core::config::home();
    let p = [".face", ".face.icon"].iter().map(|f| home.join(f)).find(|p| p.exists())?;
    // ~/.face has no extension: tell the format from the bytes
    let img = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?.to_rgba8();
    let size = 224u32;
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
        // a small gaussian on the tiny copy smooths away the blocky look of the upscale
        let small = image::imageops::blur(&small, 1.6);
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
            cr.set_source_rgba(r, g, b, 0.38);
            let _ = cr.paint();
        }
    }
    drop(cr);
    surf
}

fn rgba(cr: &cairo::Context, c: Rgb, a: f64) {
    let (r, g, b) = c.f();
    cr.set_source_rgba(r, g, b, a);
}

// Layout, relative to the primary monitor. The clock sits in the upper part of the screen,
// you (avatar, name, password) a little below the middle, the music card near the bottom.
const AVATAR_R: f64 = 50.0;
/// Date line to the bottom of the password pill: one group, centred (a little high) on screen.
const STACK_H: f64 = 66.0 + 44.0 + 64.0 + 2.0 * AVATAR_R + 30.0 + 42.0 + 44.0;
const PILL_W: f64 = 300.0;
const CARD_W: f64 = 360.0;

/// The clock in your bar's style: 12-hour ("3:41" + "PM") when your clock format is.
fn clock_text(fmt: &str) -> (String, Option<String>) {
    let now = Local::now();
    if fmt.contains("%I") || fmt.contains("%l") || fmt.contains("%-I") || fmt.contains("%p") || fmt.contains("%r") {
        (now.format("%-I:%M").to_string(), Some(now.format("%p").to_string()))
    } else {
        (now.format("%H:%M").to_string(), None)
    }
}

/// Paint `img` as a circle of radius r centred at (cx, cy).
fn circle_image(cr: &cairo::Context, img: &cairo::ImageSurface, cx: f64, cy: f64, r: f64) -> Res<()> {
    cr.save()?;
    cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
    cr.clip();
    let s = (2.0 * r) / img.width().min(img.height()) as f64;
    cr.translate(cx - img.width() as f64 * s / 2.0, cy - img.height() as f64 * s / 2.0);
    cr.scale(s, s);
    cr.set_source_surface(img, 0.0, 0.0)?;
    cr.source().set_filter(cairo::Filter::Good);
    cr.paint()?;
    cr.restore()?;
    Ok(())
}

fn draw_screen(xc: &Xc, win: Window, gc: Gcontext, bg: &cairo::ImageSurface, mon: &x::Rect, ui: &Ui) -> Res<()> {
    let (mw, mh) = (mon.w as f64, mon.h as f64);
    let surf = x::new_surface(mon.w, mon.h);
    {
        let cr = cairo::Context::new(&surf)?;
        cr.set_source_surface(bg, -(mon.x as f64), -(mon.y as f64))?;
        cr.paint()?;
        let p = &ui.pal;
        let cx = mw / 2.0;

        // ---- date and clock
        let top = ((mh - STACK_H) / 2.0 - mh * 0.04).max(40.0).round();
        ui.date.draw_centered(&cr, &Local::now().format("%A, %B %-d").to_string(), cx, top, p.subtext1);
        let (time, ampm) = clock_text(&ui.clock_fmt);
        let (tw, _) = ui.clock.measure(&cr, &time);
        let aw = ampm.as_ref().map(|a| ui.ampm.measure(&cr, a).0 + 10.0).unwrap_or(0.0);
        let tx = cx - (tw + aw) / 2.0;
        let ty = top + 66.0;
        ui.clock.draw(&cr, &time, tx, ty, p.text);
        if let Some(a) = &ampm {
            ui.ampm.draw(&cr, a, tx + tw + 10.0, ty + 18.0, p.subtext0);
        }

        // ---- you: avatar, name, password
        let ay = ty + 44.0 + 64.0 + AVATAR_R;
        // soft halo, then the picture (or your initial) in a ring
        rgba(&cr, p.crust, 0.35);
        cr.arc(cx, ay + 3.0, AVATAR_R + 6.0, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        match &ui.avatar {
            Some(a) => circle_image(&cr, a, cx, ay, AVATAR_R)?,
            None => {
                x::set(&cr, p.accent.mix(p.base, 0.25));
                cr.arc(cx, ay, AVATAR_R, 0.0, std::f64::consts::TAU);
                cr.fill()?;
                let initial: String = ui.user.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                ui.initial.draw_centered(&cr, &initial, cx, ay, p.crust);
            }
        }
        rgba(&cr, p.text, 0.22);
        cr.set_line_width(2.0);
        cr.arc(cx, ay, AVATAR_R + 1.0, 0.0, std::f64::consts::TAU);
        cr.stroke()?;
        let ny = ay + AVATAR_R + 30.0;
        ui.name.draw_centered(&cr, &ui.display_name, cx, ny, p.text);

        // the password pill: lock icon, dots or a hint, and a round ⏎ button
        let (px, py, ph) = (cx - PILL_W / 2.0, ny + 42.0, 44.0);
        let edge = match ui.status {
            Status::Wrong(_) => Some(p.red),
            Status::Checking => Some(p.yellow),
            Status::Idle if !ui.pass.is_empty() => Some(p.accent),
            Status::Idle => None,
        };
        rgba(&cr, p.base, 0.55);
        x::rounded(&cr, px, py, PILL_W, ph, ph / 2.0);
        cr.fill()?;
        match edge {
            Some(c) => rgba(&cr, c, 0.85),
            None => rgba(&cr, p.text, 0.12),
        }
        cr.set_line_width(if edge.is_some() { 1.5 } else { 1.0 });
        x::rounded(&cr, px + 0.5, py + 0.5, PILL_W - 1.0, ph - 1.0, ph / 2.0);
        cr.stroke()?;
        let pcy = py + ph / 2.0;
        ui.icon.draw_centered(&cr, G_LOCK, px + 24.0, pcy, edge.unwrap_or(p.overlay1));
        // ⏎ button on the right
        let (bx, br) = (px + PILL_W - ph / 2.0, ph / 2.0 - 6.0);
        let ready = !ui.pass.is_empty() && ui.status != Status::Checking;
        if ready {
            x::set(&cr, p.accent);
        } else {
            rgba(&cr, p.surface1, 0.6);
        }
        cr.arc(bx, pcy, br, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        ui.icon.draw_centered(&cr, G_ENTER, bx, pcy, if ready { p.crust } else { p.overlay1 });
        let tx = px + 46.0;
        let n = ui.pass.chars().count();
        if n == 0 {
            let hint = if ui.status == Status::Checking { "Checking…" } else { "Password" };
            ui.body.draw(&cr, hint, tx, pcy, p.overlay1);
        } else {
            // calm dots, capped so long passwords don't overflow (and the length isn't exact past it)
            let gap = 13.0;
            let shown = n.min(((bx - br - 10.0 - tx) / gap) as usize);
            x::set(&cr, p.text);
            for i in 0..shown {
                cr.arc(tx + 4.0 + i as f64 * gap, pcy, 3.6, 0.0, std::f64::consts::TAU);
                cr.fill()?;
            }
        }

        // what happened / caps lock, under the pill
        let msg = match ui.status {
            Status::Wrong(1) => Some(("Wrong password, try again".to_string(), p.red)),
            Status::Wrong(n) => Some((format!("Wrong password ({n} tries)"), p.red)),
            _ if ui.caps => Some(("Caps Lock is on".to_string(), p.peach)),
            _ => None,
        };
        if let Some((m, c)) = msg {
            ui.small.draw_centered(&cr, &m, cx, py + ph + 20.0, c);
        }

        // ---- now playing, near the bottom
        if let Some(m) = &ui.media {
            let card_y = (mh - CARD_H - 56.0).max(py + ph + 44.0);
            draw_media(&cr, ui, m, cx - CARD_W / 2.0, card_y)?;
        }
    }
    xc.put_surface(win, gc, &surf, mon.x, mon.y)?;
    xc.conn.flush()?;
    Ok(())
}

fn draw_media(cr: &cairo::Context, ui: &Ui, m: &Media, x0: f64, y0: f64) -> Res<()> {
    let p = &ui.pal;
    let w = CARD_W;
    rgba(cr, p.base, 0.55);
    x::rounded(cr, x0, y0, w, CARD_H, 18.0);
    cr.fill()?;
    rgba(cr, p.text, 0.08);
    cr.set_line_width(1.0);
    x::rounded(cr, x0 + 0.5, y0 + 0.5, w - 1.0, CARD_H - 1.0, 18.0);
    cr.stroke()?;

    let art = 60.0;
    let (ax, ay) = (x0 + 12.0, y0 + (CARD_H - art) / 2.0);
    cr.save()?;
    x::rounded(cr, ax, ay, art, art, 12.0);
    cr.clip();
    match &m.art {
        Some(a) => {
            // cover-fit the square
            let s = (art / a.width() as f64).max(art / a.height() as f64);
            cr.translate(ax + (art - a.width() as f64 * s) / 2.0, ay + (art - a.height() as f64 * s) / 2.0);
            cr.scale(s, s);
            cr.set_source_surface(a, 0.0, 0.0)?;
            cr.source().set_filter(cairo::Filter::Good);
            cr.paint()?;
        }
        None => {
            x::set(cr, p.surface0);
            cr.paint()?;
            ui.icon.draw_centered(cr, G_MUSIC, ax + art / 2.0, ay + art / 2.0, p.lavender);
        }
    }
    cr.restore()?;

    let tx = ax + art + 14.0;
    let tw = x0 + w - tx - 44.0;
    let spotify = m.player.to_lowercase().contains("spotify");
    let (glyph, gc) = if spotify { (G_SPOTIFY, p.green) } else { (G_MUSIC, p.lavender) };
    let gw = ui.small.draw(cr, glyph, tx, y0 + 22.0, gc);
    ui.small.draw(cr, &player_name(&m.player), tx + gw + 6.0, y0 + 22.0, p.subtext0);
    ui.name.draw_clipped(cr, &m.title, tx, y0 + 43.0, tw, p.text);
    ui.body.draw_clipped(cr, &m.artist, tx, y0 + 62.0, tw, p.subtext0);
    // playing / paused in a soft circle on the right
    let (bx, by) = (x0 + w - 28.0, y0 + CARD_H / 2.0);
    rgba(cr, p.surface1, 0.6);
    cr.arc(bx, by, 15.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.small.draw_centered(cr, if m.playing { G_PAUSE } else { G_PLAY }, bx, by, p.text);
    Ok(())
}

/// "spotify" → "Spotify", "firefox.instance_1_42" → "Firefox".
fn player_name(raw: &str) -> String {
    let base = raw.split('.').next().unwrap_or(raw);
    let mut c = base.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => "Media".into(),
    }
}

// ---------------------------------------------------------------- now playing

/// Follow MPRIS players with `playerctl --follow` (one line per change). Returns the child's
/// pid so it can be stopped on unlock; None when playerctl isn't installed.
fn follow_media(tx: Sender<Msg>) -> Option<u32> {
    use std::io::{BufRead, BufReader};
    let mut child = std::process::Command::new("playerctl")
        .args(["metadata", "--follow", "--format", "{{playerName}}\t{{status}}\t{{artist}}\t{{title}}\t{{mpris:artUrl}}"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let pid = child.id();
    let out = child.stdout.take()?;
    std::thread::spawn(move || {
        let mut last: (String, Option<image::RgbaImage>) = (String::new(), None);
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let f: Vec<&str> = line.split('\t').collect();
            let get = |i: usize| f.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
            let (player, status, artist, title, url) = (get(0), get(1), get(2), get(3), get(4));
            let gone = player.is_empty() || status == "Stopped" || (title.is_empty() && artist.is_empty());
            let t = if gone {
                None
            } else {
                if url != last.0 {
                    last = (url.clone(), cover(&url));
                }
                Some(Track { player, playing: status == "Playing", title, artist, art: last.1.clone() })
            };
            if tx.send(Msg::Media(t)).is_err() {
                break;
            }
        }
        let _ = child.wait();
    });
    Some(pid)
}

/// Album art from an MPRIS artUrl (file:// directly, http(s) downloaded once into the cache).
fn cover(url: &str) -> Option<image::RgbaImage> {
    let path = if let Some(p) = url.strip_prefix("file://") {
        std::path::PathBuf::from(percent_decode(p))
    } else if url.starts_with("http") {
        let dir = dusk_core::sys::cache_dir().join("covers");
        let _ = std::fs::create_dir_all(&dir);
        let name: String = url.chars().filter(|c| c.is_ascii_alphanumeric()).rev().take(48).collect();
        let p = dir.join(name);
        if !p.exists() && !dusk_core::sys::run_ok("curl", &["-sfL", "--max-time", "4", "-o", p.to_str()?, url]) {
            return None;
        }
        p
    } else {
        return None;
    };
    Some(image::open(path).ok()?.thumbnail(128, 128).to_rgba8())
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_names() {
        assert_eq!(player_name("spotify"), "Spotify");
        assert_eq!(player_name("firefox.instance_1_42"), "Firefox");
        assert_eq!(player_name(""), "Media");
    }

    #[test]
    fn decodes_and_formats() {
        assert_eq!(percent_decode("/a%20b.jpg"), "/a b.jpg");
    }
}
