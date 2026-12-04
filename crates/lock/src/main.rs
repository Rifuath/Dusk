//! dusk-lock — a calm lock screen. No ring, no flashing: the wallpaper blurred edge to edge,
//! and one frosted panel in the middle with a welcome, the clock, your name, a quiet password
//! pill that shows dots, and what's playing.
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

const PANEL_W: f64 = 380.0;
/// Room reserved for the panel; it grows inside this when a player shows up.
const REGION_H: f64 = 460.0;
const PAD: f64 = 30.0;
const PILL_H: f64 = 46.0;
const CARD_H: f64 = 84.0;

const G_USER: &str = "\u{f0004}";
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
    welcome: Font,
    clock: Font,
    date: Font,
    name: Font,
    body: Font,
    small: Font,
    icon: Font,
    media: Option<Media>,
    user: String,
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
        welcome: Font::new(&format!("{family} Bold 20")),
        clock: Font::new(&format!("{family} Bold 60")),
        date: Font::new(&format!("{family} 13")),
        name: Font::new(&format!("{family} Bold 12")),
        body: Font::new(&format!("{family} 11")),
        small: Font::new(&format!("{family} 9.5")),
        icon: Font::new(&format!("{family} 15")),
        media: None,
        avatar: load_avatar(),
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
    let panel = (
        (mon.x as f64 + (mon.w as f64 - PANEL_W) / 2.0).round(),
        (mon.y as f64 + (mon.h as f64 - REGION_H) / 2.0).round(),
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
            draw_panel(&xc, win, gc, &bg, panel, &ui)?;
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

fn load_avatar() -> Option<cairo::ImageSurface> {
    let home = dusk_core::config::home();
    let p = [".face", ".face.icon"].iter().map(|f| home.join(f)).find(|p| p.exists())?;
    // ~/.face has no extension: tell the format from the bytes
    let img = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?.to_rgba8();
    let size = 64u32;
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

// Panel layout, top to bottom (y relative to the panel's top edge).
const WELCOME_Y: f64 = PAD + 14.0;
const CLOCK_Y: f64 = 106.0;
const DATE_Y: f64 = 160.0;
const USER_Y: f64 = 186.0;
const PASS_Y: f64 = USER_Y + PILL_H + 12.0;
const MSG_Y: f64 = PASS_Y + PILL_H + 18.0;
const CARD_Y: f64 = MSG_Y + 18.0;

fn panel_h(ui: &Ui) -> f64 {
    if ui.media.is_some() {
        CARD_Y + CARD_H + PAD
    } else {
        MSG_Y + 14.0 + PAD - 6.0
    }
}

/// Round icon cell at the left of a pill.
fn pill_icon(cr: &cairo::Context, ui: &Ui, cx: f64, cy: f64, glyph: &str, c: Rgb) -> Res<()> {
    rgba(cr, ui.pal.crust, 0.55);
    cr.arc(cx, cy, 16.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.icon.draw_centered(cr, glyph, cx, cy, c);
    Ok(())
}

fn pill(cr: &cairo::Context, ui: &Ui, y: f64, border: Option<Rgb>) -> Res<()> {
    let w = PANEL_W - 2.0 * PAD;
    rgba(cr, ui.pal.surface0, 0.55);
    x::rounded(cr, PAD, y, w, PILL_H, PILL_H / 2.0);
    cr.fill()?;
    match border {
        Some(c) => rgba(cr, c, 0.9),
        None => rgba(cr, ui.pal.text, 0.07),
    }
    cr.set_line_width(if border.is_some() { 1.5 } else { 1.0 });
    x::rounded(cr, PAD + 0.5, y + 0.5, w - 1.0, PILL_H - 1.0, PILL_H / 2.0);
    cr.stroke()?;
    Ok(())
}

fn draw_panel(xc: &Xc, win: Window, gc: Gcontext, bg: &cairo::ImageSurface, (px, py): (f64, f64), ui: &Ui) -> Res<()> {
    let surf = x::new_surface(PANEL_W as u16, REGION_H as u16);
    {
        let cr = cairo::Context::new(&surf)?;
        // the blurred wallpaper under the whole region (the panel grows and shrinks inside it)
        cr.set_source_surface(bg, -px, -py)?;
        cr.paint()?;
        let p = &ui.pal;
        let h = panel_h(ui);
        cr.translate(0.0, ((REGION_H - h) / 2.0).round());

        // frosted glass: a tinted, slightly lighter sheet with a hairline edge
        rgba(&cr, p.base, 0.52);
        x::rounded(&cr, 0.0, 0.0, PANEL_W, h, 22.0);
        cr.fill()?;
        rgba(&cr, p.text, 0.10);
        cr.set_line_width(1.0);
        x::rounded(&cr, 0.5, 0.5, PANEL_W - 1.0, h - 1.0, 22.0);
        cr.stroke()?;

        let now = Local::now();
        ui.welcome.draw(&cr, "Welcome!", PAD, WELCOME_Y, p.text);
        ui.clock.draw(&cr, &now.format("%H:%M").to_string(), PAD - 3.0, CLOCK_Y, p.text);
        ui.date.draw(&cr, &now.format("%A, %B %-d").to_string(), PAD, DATE_Y, p.subtext0);

        // user pill: avatar (or a person glyph) + name
        pill(&cr, ui, USER_Y, None)?;
        let (icx, ucy) = (PAD + 23.0, USER_Y + PILL_H / 2.0);
        match &ui.avatar {
            Some(a) => {
                cr.save()?;
                cr.arc(icx, ucy, 16.0, 0.0, std::f64::consts::TAU);
                cr.clip();
                let s = 32.0 / a.width() as f64;
                cr.translate(icx - 16.0, ucy - 16.0);
                cr.scale(s, s);
                cr.set_source_surface(a, 0.0, 0.0)?;
                cr.source().set_filter(cairo::Filter::Good);
                cr.paint()?;
                cr.restore()?;
            }
            None => pill_icon(&cr, ui, icx, ucy, G_USER, p.accent)?,
        }
        let tx = PAD + 50.0;
        ui.name.draw_clipped(&cr, &ui.user, tx, ucy, PANEL_W - PAD - tx - 16.0, p.text);

        // password pill
        let border = match ui.status {
            Status::Wrong(_) => Some(p.red),
            Status::Checking => Some(p.yellow),
            Status::Idle if !ui.pass.is_empty() => Some(p.accent),
            Status::Idle => None,
        };
        pill(&cr, ui, PASS_Y, border)?;
        let pcy = PASS_Y + PILL_H / 2.0;
        pill_icon(&cr, ui, icx, pcy, G_LOCK, border.unwrap_or(p.overlay2))?;
        let n = ui.pass.chars().count();
        if n == 0 {
            let hint = if ui.status == Status::Checking { "Checking…" } else { "Enter password" };
            ui.body.draw(&cr, hint, tx, pcy, p.overlay1);
        } else {
            // calm dots, capped so long passwords don't overflow (and length isn't exact past the cap)
            let gap = 12.0;
            let shown = n.min(((PANEL_W - PAD - tx - 20.0) / gap) as usize);
            x::set(&cr, p.text);
            for i in 0..shown {
                cr.arc(tx + 4.0 + i as f64 * gap, pcy, 3.4, 0.0, std::f64::consts::TAU);
                cr.fill()?;
            }
        }

        // message line
        let msg = match ui.status {
            Status::Wrong(1) => Some(("Wrong password".to_string(), p.red)),
            Status::Wrong(n) => Some((format!("Wrong password ({n} tries)"), p.red)),
            _ if ui.caps => Some(("Caps Lock is on".to_string(), p.peach)),
            _ => None,
        };
        if let Some((m, c)) = msg {
            ui.small.draw(&cr, &m, PAD + 18.0, MSG_Y, c);
        }

        if let Some(m) = &ui.media {
            draw_media(&cr, ui, m)?;
        }
    }
    xc.put_surface(win, gc, &surf, px as i16, py as i16)?;
    xc.conn.flush()?;
    Ok(())
}

fn draw_media(cr: &cairo::Context, ui: &Ui, m: &Media) -> Res<()> {
    let p = &ui.pal;
    let (x0, y0, w) = (PAD, CARD_Y, PANEL_W - 2.0 * PAD);
    rgba(cr, p.crust, 0.45);
    x::rounded(cr, x0, y0, w, CARD_H, 16.0);
    cr.fill()?;

    let art = 60.0;
    let (ax, ay) = (x0 + 12.0, y0 + (CARD_H - art) / 2.0);
    cr.save()?;
    x::rounded(cr, ax, ay, art, art, 10.0);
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
            x::set(cr, p.surface1);
            cr.paint()?;
            ui.icon.draw_centered(cr, G_MUSIC, ax + art / 2.0, ay + art / 2.0, p.lavender);
        }
    }
    cr.restore()?;

    let tx = ax + art + 14.0;
    let tw = x0 + w - tx - 14.0;
    let spotify = m.player.to_lowercase().contains("spotify");
    let (glyph, gc) = if spotify { (G_SPOTIFY, p.green) } else { (G_MUSIC, p.lavender) };
    let name = player_name(&m.player);
    let gw = ui.small.draw(cr, glyph, tx, y0 + 20.0, gc);
    ui.small.draw(cr, &name, tx + gw + 6.0, y0 + 20.0, p.subtext0);
    ui.small.draw_centered(cr, if m.playing { G_PLAY } else { G_PAUSE }, x0 + w - 20.0, y0 + 20.0, p.overlay1);
    ui.name.draw_clipped(cr, &m.title, tx, y0 + 43.0, tw, p.text);
    ui.body.draw_clipped(cr, &m.artist, tx, y0 + 63.0, tw, p.subtext0);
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
    fn layout_fits() {
        // the panel with a now-playing card must fit the reserved region
        const { assert!(CARD_Y + CARD_H + PAD <= REGION_H) };
        assert_eq!(percent_decode("/a%20b.jpg"), "/a b.jpg");
    }
}
