//! dusk-lock — the lock screen, laid out like a Mac's: your wallpaper as it is (only a little
//! darker), your picture and name in the middle with "Enter Password" under it, a small
//! status line in the top-right corner (keyboard layout, battery, Wi-Fi, date and time), and
//! what's playing near the bottom. The password field shows up once you type; a wrong
//! password shakes it.
//!
//! Started by xss-lock (idle, suspend, `loginctl lock-session`). Stays in the foreground
//! until the right password is entered, checked through PAM (`/etc/pam.d/dusk-lock`).
//!
//!   dusk-lock            lock now
//!   dusk-lock --preview  draw the lock screen; any password unlocks but "wrong" (to see the shake)

mod pam;

use chrono::{Local, Timelike};
use dusk_core::x::{self, Font, Key, Keymap, Res, Xc};
use dusk_core::{glyphs, Config, Palette, Rgb};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;

const CARD_H: f64 = 84.0;

const G_ENTER: &str = "\u{f0054}";
const G_CAPS: &str = "\u{f0632}";
/// How long a wrong password shakes the field.
const SHAKE: Duration = Duration::from_millis(480);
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
    /// Text over the wallpaper: white (or the theme's text without a wallpaper)
    fg: Rgb,
    dim: Rgb,
    /// a light glass over the wallpaper, a dark one without
    glass: Rgb,
    initial: Font,
    name: Font,
    hint: Font,
    bar: Font,
    glyph: Font,
    body: Font,
    small: Font,
    icon: Font,
    /// "US", from the keyboard layout
    kb: String,
    shake: Option<Instant>,
    /// wrong passwords so far
    tries: u32,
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
    // the bar's font for everything (the status line at the bar's own sizes)
    let bar_size = cfg.font_parts().1;
    let wall = cfg.lock.show_wallpaper && cfg.wallpaper.path.is_some();
    let (fg, dim, glass) = if wall { (Rgb(255, 255, 255), Rgb(228, 228, 234), Rgb(255, 255, 255)) } else { (pal.text, pal.subtext0, pal.text) };
    let kb = dusk_core::sys::output("setxkbmap", &["-query"]).lines().find_map(|l| l.strip_prefix("layout:")).map(|l| l.trim().split(',').next().unwrap_or("").to_uppercase()).unwrap_or_default();
    let mut ui = Ui {
        fg,
        dim,
        glass,
        initial: Font::new(&format!("{family} Bold 34")),
        name: Font::new(&format!("{family} Bold 15")),
        hint: Font::new(&format!("{family} 11")),
        bar: Font::new(&cfg.font),
        glyph: Font::new(&format!("{family} {}", bar_size + 2.0)),
        body: Font::new(&format!("{family} 11")),
        small: Font::new(&format!("{family} 9.5")),
        icon: Font::new(&format!("{family} 14")),
        kb,
        shake: None,
        tries: 0,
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
        // while the field shakes: a frame every 16 ms
        let shaking = ui.shake.is_some_and(|t| t.elapsed() < SHAKE);
        if !shaking {
            ui.shake = None;
        }
        let wait = if shaking { Duration::from_millis(16) } else { to_minute };
        let msg = match rx.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err("lost X connection".into()),
        };
        let mut redraw = msg.is_none(); // minute tick (the time) or a shake frame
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
                            let ok = if preview { pass != "wrong" } else { authenticate(&svc, &user, &pass) };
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
                ui.tries += 1;
                ui.status = Status::Wrong(ui.tries);
                ui.shake = Some(Instant::now());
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

/// The wallpaper (first frame), cover-fit on each monitor and a little darker so the white
/// text reads on any picture: sharp, or blurred when the lock's `blur` is on.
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
    // blurred: 1/16 size, a small gaussian on the tiny copy, then smoothly scaled back up
    // (cheap and strong, and nothing private in the picture shows through)
    let img = img.map(|i| if cfg.lock.blur { image::imageops::blur(&image::imageops::resize(&i, (i.width() / 16).max(2), (i.height() / 16).max(2), image::imageops::FilterType::Triangle), 1.6) } else { i });
    if let Some(img) = img {
        if let Some(src) = rgba_to_surface(&img, p.base) {
            let (iw, ih) = (img.width() as f64, img.height() as f64);
            for m in mons {
                let (mw, mh) = (m.w as f64, m.h as f64);
                let s = (mw / iw).max(mh / ih);
                let _ = cr.save();
                cr.rectangle(m.x as f64, m.y as f64, mw, mh);
                cr.clip();
                cr.translate(m.x as f64 + (mw - iw * s) / 2.0, m.y as f64 + (mh - ih * s) / 2.0);
                cr.scale(s, s);
                let _ = cr.set_source_surface(&src, 0.0, 0.0);
                cr.source().set_filter(if cfg.lock.blur { cairo::Filter::Bilinear } else { cairo::Filter::Good });
                let _ = cr.paint();
                let _ = cr.restore();
            }
            // a blur turns the picture into mid-tones: darken it more so white text stands out
            cr.set_source_rgba(0.0, 0.0, 0.0, if cfg.lock.blur { 0.34 } else { 0.18 });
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

// Layout, relative to the primary monitor: you in the middle, the status line top-right,
// the music card near the bottom.
const PILL_W: f64 = 250.0;
const PILL_H: f64 = 38.0;
const CARD_W: f64 = 400.0;

/// White text with a soft dark shadow under it, so it reads on any picture.
fn lifted(cr: &cairo::Context, font: &Font, text: &str, cx: f64, cy: f64, c: Rgb) {
    font.draw_centered(cr, text, cx, cy + 1.0, Rgb(0, 0, 0));
    font.draw_centered(cr, text, cx, cy, c);
}

/// The status line's date and time in your bar's style: "Tue Dec 8  9:21 AM" or "… 21:21".
fn status_time(fmt: &str) -> String {
    let twelve = fmt.contains("%I") || fmt.contains("%l") || fmt.contains("%-I") || fmt.contains("%p") || fmt.contains("%r");
    Local::now().format(if twelve { "%a %b %-d   %-I:%M %p" } else { "%a %b %-d   %H:%M" }).to_string()
}

/// Wi-Fi: None without a Wi-Fi card, Some(None) when not connected, else the signal (0–100).
fn wifi_signal() -> Option<Option<u8>> {
    let card = std::fs::read_dir("/sys/class/net").ok()?.flatten().find(|e| e.path().join("wireless").exists())?;
    let up = std::fs::read_to_string(card.path().join("operstate")).is_ok_and(|s| s.trim() == "up");
    if !up {
        return Some(None);
    }
    // /proc/net/wireless: "wlo1: 0000   39.  -71. …", link quality out of 70
    let q = std::fs::read_to_string("/proc/net/wireless").ok().and_then(|t| t.lines().nth(2)?.split_whitespace().nth(2)?.trim_end_matches('.').parse::<f64>().ok());
    Some(Some(q.map(|q| (q / 70.0 * 100.0).clamp(0.0, 100.0) as u8).unwrap_or(100)))
}

/// How far the field is pushed sideways `t` into a shake: quick swings that settle.
fn shake_offset(t: Duration) -> f64 {
    let f = t.as_secs_f64() / SHAKE.as_secs_f64();
    if f >= 1.0 {
        return 0.0;
    }
    14.0 * (1.0 - f) * (f * std::f64::consts::TAU * 4.0).sin()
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

/// The top-right corner, drawn right to left: time, Wi-Fi, battery, keyboard layout.
fn draw_status(cr: &cairo::Context, ui: &Ui, mw: f64) {
    let y = 16.0;
    let mut x = mw - 16.0;
    let mut put = |text: &str, font: &Font, gap: f64| {
        let (w, _) = font.measure(cr, text);
        x -= w;
        font.draw(cr, text, x, y + 1.0, Rgb(0, 0, 0));
        font.draw(cr, text, x, y, ui.fg);
        x -= gap;
    };
    put(&status_time(&ui.clock_fmt), &ui.bar, 18.0);
    if let Some(w) = wifi_signal() {
        put(w.map(glyphs::wifi).unwrap_or(glyphs::WIFI_OFF), &ui.glyph, 16.0);
    }
    if let Some(b) = dusk_core::sys::battery() {
        put(&format!("{}%", b.percent), &ui.bar, 7.0);
        put(glyphs::battery(b.percent, b.charging), &ui.glyph, 16.0);
    }
    if !ui.kb.is_empty() {
        put(&ui.kb, &ui.bar, 0.0);
    }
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

        draw_status(&cr, ui, mw);

        // ---- you, in the middle: picture, name, then the hint or the password field
        let r = (mh * 0.052).clamp(40.0, 64.0).round();
        let ay = (mh * 0.47).round();
        rgba(&cr, Rgb(0, 0, 0), 0.18);
        cr.arc(cx, ay + 2.0, r + 3.0, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        match &ui.avatar {
            Some(a) => circle_image(&cr, a, cx, ay, r)?,
            None => {
                rgba(&cr, ui.glass, 0.28);
                cr.arc(cx, ay, r, 0.0, std::f64::consts::TAU);
                cr.fill()?;
                let initial: String = ui.display_name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                ui.initial.draw_centered(&cr, &initial, cx, ay, ui.fg);
            }
        }
        let ny = ay + r + 22.0;
        lifted(&cr, &ui.name, &ui.display_name, cx, ny, ui.fg);

        let fy = ny + 34.0;
        let dx = ui.shake.map(|t| shake_offset(t.elapsed())).unwrap_or(0.0);
        let typing = !ui.pass.is_empty() || ui.status == Status::Checking;
        // the field, always there: a dark glass pill. Empty, it says "Enter Password" (or what
        // went wrong); typing, its edge turns your accent and accent dots fill it, with a round
        // accent → on the right.
        let checking = ui.status == Status::Checking;
        let wrong = matches!(ui.status, Status::Wrong(_));
        let (px, py) = (cx - PILL_W / 2.0 + dx, fy - PILL_H / 2.0);
        rgba(&cr, p.crust, 0.62);
        x::rounded(&cr, px, py, PILL_W, PILL_H, PILL_H / 2.0);
        cr.fill()?;
        match (typing, wrong) {
            (true, _) => rgba(&cr, p.accent, if checking { 0.5 } else { 0.95 }),
            (false, true) => rgba(&cr, p.red, 0.8),
            (false, false) => rgba(&cr, p.accent, 0.45),
        }
        cr.set_line_width(1.5);
        x::rounded(&cr, px + 0.75, py + 0.75, PILL_W - 1.5, PILL_H - 1.5, PILL_H / 2.0);
        cr.stroke()?;
        let (bx, br) = (px + PILL_W - PILL_H / 2.0, PILL_H / 2.0 - 6.0);
        let mut end = bx - br - 8.0;
        if typing {
            rgba(&cr, p.accent, if checking { 0.45 } else { 1.0 });
            cr.arc(bx, fy, br, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            ui.small.draw_centered(&cr, G_ENTER, bx, fy, p.crust);
        }
        if ui.caps {
            let (w, _) = ui.small.measure(&cr, G_CAPS);
            ui.small.draw(&cr, G_CAPS, end - w, fy, p.peach);
            end -= w + 8.0;
        }
        if !typing {
            ui.hint.draw_centered(&cr, "Enter Password", cx + dx, fy, ui.dim);
        } else {
            let (tx, gap) = (px + 18.0, 12.0);
            let n = ui.pass.chars().count();
            let shown = n.min(((end - tx) / gap).max(0.0) as usize);
            rgba(&cr, p.accent, if checking { 0.5 } else { 1.0 });
            for i in 0..shown {
                cr.arc(tx + i as f64 * gap, fy, 4.0, 0.0, std::f64::consts::TAU);
                cr.fill()?;
            }
        }
        // under it, in a small dark tag: what went wrong, caps lock, checking
        let tag = match ui.status {
            Status::Checking => Some(("Checking…".to_string(), ui.dim)),
            Status::Wrong(1) if !typing => Some(("Wrong password".to_string(), p.red)),
            Status::Wrong(n) if !typing => Some((format!("Wrong password · {n} tries"), p.red)),
            _ if ui.caps => Some(("Caps Lock is on".to_string(), p.peach)),
            _ => None,
        };
        if let Some((text, c)) = tag {
            let (tw, _) = ui.small.measure(&cr, &text);
            let dot = c != ui.dim;
            let w = tw + 24.0 + if dot { 12.0 } else { 0.0 };
            let (tx0, ty) = (cx - w / 2.0, fy + PILL_H / 2.0 + 10.0);
            rgba(&cr, p.crust, 0.62);
            x::rounded(&cr, tx0, ty, w, 24.0, 12.0);
            cr.fill()?;
            let mut x0 = tx0 + 12.0;
            if dot {
                x::set(&cr, c);
                cr.arc(x0 + 3.0, ty + 12.0, 3.0, 0.0, std::f64::consts::TAU);
                cr.fill()?;
                x0 += 12.0;
            }
            ui.small.draw(&cr, &text, x0, ty + 12.0, ui.fg);
        }

        // ---- now playing, near the bottom
        if let Some(m) = &ui.media {
            let card_y = (mh - CARD_H - 48.0).max(fy + 70.0);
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
    rgba(cr, p.crust, 0.66);
    x::rounded(cr, x0, y0, w, CARD_H, 18.0);
    cr.fill()?;
    rgba(cr, ui.glass, 0.14);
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
    ui.small.draw(cr, &player_name(&m.player), tx + gw + 6.0, y0 + 22.0, ui.dim);
    ui.name.draw_clipped(cr, &m.title, tx, y0 + 43.0, tw, ui.fg);
    ui.body.draw_clipped(cr, &m.artist, tx, y0 + 62.0, tw, ui.dim);
    // playing / paused in a soft circle on the right
    let (bx, by) = (x0 + w - 28.0, y0 + CARD_H / 2.0);
    rgba(cr, ui.glass, 0.18);
    cr.arc(bx, by, 15.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.small.draw_centered(cr, if m.playing { G_PAUSE } else { G_PLAY }, bx, by, ui.fg);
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
