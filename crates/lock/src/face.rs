//! The look shared by the lock screen and the login screen (dusk-greet): the wallpaper, your
//! picture and name in the middle, the password field (accent, shakes when wrong) with a tag
//! under it, the status line top-right (on its own dark shade), and what's playing.

use chrono::Local;
use dusk_core::x::{self, Font, Res, Xc};
use dusk_core::{glyphs, Palette, Rgb};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{Gcontext, Window};

pub const CARD_H: f64 = 84.0;

pub const G_ENTER: &str = "\u{f0054}";
/// How long a wrong password shakes the field.
pub const SHAKE: Duration = Duration::from_millis(480);
pub const G_MUSIC: &str = "\u{f075a}";
pub const G_SPOTIFY: &str = "\u{f04c7}";
pub const G_PLAY: &str = "\u{f040a}";
pub const G_PAUSE: &str = "\u{f03e4}";

pub struct Media {
    pub player: String,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub art: Option<cairo::ImageSurface>,
}

#[derive(PartialEq)]
pub enum Status {
    Idle,
    Checking,
    Wrong(u32),
    /// Something other than the password went wrong (the login screen: a session that
    /// wouldn't start…)
    Failed(String),
}

pub struct Ui {
    pub pal: Palette,
    /// Text over the wallpaper: white (or the theme's text without a wallpaper)
    pub fg: Rgb,
    pub dim: Rgb,
    /// a light glass over the wallpaper, a dark one without
    pub glass: Rgb,
    pub initial: Font,
    pub name: Font,
    pub hint: Font,
    pub bar: Font,
    pub glyph: Font,
    pub body: Font,
    pub small: Font,
    pub icon: Font,
    pub power: Font,
    /// "US", from the keyboard layout
    pub kb: String,
    pub shake: Option<Instant>,
    /// wrong passwords so far
    pub tries: u32,
    pub media: Option<Media>,
    pub user: String,
    /// The passwd "real name" when set, else the login name.
    pub display_name: String,
    pub clock_fmt: String,
    pub avatar: Option<cairo::ImageSurface>,
    pub pass: String,
    pub caps: bool,
    pub status: Status,
    /// On the login screen: people, session and power buttons.
    pub login: Option<Login>,
}

impl Ui {

    /// The look for `user` with your bar's font and colours; `wall` = a wallpaper is shown
    /// (white text over it, else the theme's text colours).
    pub fn new(cfg: &dusk_core::Config, user: String, avatar: Option<cairo::ImageSurface>, wall: bool) -> Ui {
        let pal = cfg.palette();
        let (family, bar_size) = cfg.font_parts();
        let (fg, dim, glass) = if wall { (Rgb(255, 255, 255), Rgb(228, 228, 234), Rgb(255, 255, 255)) } else { (pal.text, pal.subtext0, pal.text) };
        let kb = dusk_core::sys::output("setxkbmap", &["-query"]).lines().find_map(|l| l.strip_prefix("layout:")).map(|l| l.trim().split(',').next().unwrap_or("").to_uppercase()).unwrap_or_default();
        Ui {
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
            power: Font::new(&format!("{family} 19")),
            kb,
            shake: None,
            tries: 0,
            media: None,
            avatar,
            display_name: real_name(&user),
            clock_fmt: cfg.bar.clock_format.clone(),
            user,
            pass: String::new(),
            caps: false,
            status: Status::Idle,
            login: None,
            pal,
        }
    }
}

/// The login screen's extras: other people to pick, the session, and the power buttons.
pub struct Login {
    /// More than one person can log in: arrows either side of the picture.
    pub others: bool,
    /// The session to start, shown when there's a choice.
    pub session: Option<String>,
    /// The power button under the mouse, and the one asked about (press again to do it).
    pub hot: Option<usize>,
    pub armed: Option<usize>,
    /// Moving with the keys (vim-style) instead of typing; `focus` = the power button it's on,
    /// None = the password field.
    pub nav: bool,
    pub focus: Option<usize>,
}

/// The login screen's power buttons: (glyph, label, what it does).
pub const POWER: [(&str, &str, &str); 3] = [("\u{f04b2}", "Sleep", "suspend"), ("\u{f0709}", "Restart", "reboot"), ("\u{f0425}", "Shut Down", "poweroff")];
const POWER_R: f64 = 26.0;

/// Where each power button sits on a monitor of `mw` × `mh`: centre x, centre y, radius.
pub fn power_buttons(mw: f64, mh: f64) -> Vec<(f64, f64, f64)> {
    let gap = 112.0;
    let y = mh - 72.0 - POWER_R;
    let x0 = mw / 2.0 - gap * (POWER.len() - 1) as f64 / 2.0;
    (0..POWER.len()).map(|i| (x0 + gap * i as f64, y, POWER_R)).collect()
}

/// The arrows either side of the picture (to pick another person): centre of ‹ and of ›.
pub fn user_arrows(mw: f64, mh: f64) -> ((f64, f64), (f64, f64)) {
    let (r, ay) = avatar_at(mh);
    ((mw / 2.0 - r - 40.0, ay), (mw / 2.0 + r + 40.0, ay))
}

/// The picture's radius and centre y.
fn avatar_at(mh: f64) -> (f64, f64) {
    ((mh * 0.052).clamp(40.0, 64.0).round(), (mh * 0.47).round() - name_gap(mh))
}

/// The room between your name and the password field: the picture and the name sit this much
/// higher, the field stays where it is.
fn name_gap(mh: f64) -> f64 {
    (mh * 0.04).round()
}

/// Your passwd "real name" (the GECOS field) when set, else the login name.
pub fn real_name(user: &str) -> String {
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

/// Your picture, from the first of `paths` that exists (~/.face for the lock screen, the copy
/// in /etc/dusk/faces for the login screen).
pub fn load_avatar(paths: &[PathBuf]) -> Option<cairo::ImageSurface> {
    let p = paths.iter().find(|p| p.exists())?;
    // ~/.face has no extension: tell the format from the bytes
    let img = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?.to_rgba8();
    let size = 224u32;
    let img = image::imageops::resize(&img, size, size, image::imageops::FilterType::CatmullRom);
    rgba_to_surface(&img, Rgb(0, 0, 0))
}

pub fn rgba_to_surface(img: &image::RgbaImage, bg: Rgb) -> Option<cairo::ImageSurface> {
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
/// text reads on any picture: sharp, or blurred (`blur`). Plain `base` without a wallpaper.
pub fn background(wall: Option<&std::path::Path>, blur: bool, p: &Palette, sw: u16, sh: u16, mons: &[x::Rect]) -> cairo::ImageSurface {
    let surf = x::new_surface(sw, sh);
    let cr = cairo::Context::new(&surf).expect("cairo");
    x::set(&cr, p.base);
    let _ = cr.paint();
    // by what's in the file, not its name (the login screen's copy has no extension)
    let img = wall.and_then(|p| image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()).map(|i| i.to_rgba8());
    // blurred: 1/16 size, a small gaussian on the tiny copy, then smoothly scaled back up
    // (cheap and strong, and nothing private in the picture shows through)
    let img = img.map(|i| if blur { image::imageops::blur(&image::imageops::resize(&i, (i.width() / 16).max(2), (i.height() / 16).max(2), image::imageops::FilterType::Triangle), 1.6) } else { i });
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
                cr.source().set_filter(if blur { cairo::Filter::Bilinear } else { cairo::Filter::Good });
                let _ = cr.paint();
                let _ = cr.restore();
            }
            // a blur turns the picture into mid-tones: darken it more so white text stands out
            cr.set_source_rgba(0.0, 0.0, 0.0, if blur { 0.34 } else { 0.18 });
            let _ = cr.paint();
        }
    }
    drop(cr);
    surf
}

pub fn rgba(cr: &cairo::Context, c: Rgb, a: f64) {
    let (r, g, b) = c.f();
    cr.set_source_rgba(r, g, b, a);
}

// Layout, relative to the primary monitor: you in the middle, the status line top-right,
// the music card near the bottom.
pub const PILL_W: f64 = 250.0;
pub const PILL_H: f64 = 38.0;
pub const CARD_W: f64 = 400.0;

/// White text with a soft dark shadow under it, so it reads on any picture.
pub fn lifted(cr: &cairo::Context, font: &Font, text: &str, cx: f64, cy: f64, c: Rgb) {
    font.draw_centered(cr, text, cx, cy + 1.0, Rgb(0, 0, 0));
    font.draw_centered(cr, text, cx, cy, c);
}

/// The status line's date and time in your bar's style: "Tue Dec 8  9:21 AM" or "… 21:21".
pub fn status_time(fmt: &str) -> String {
    let twelve = fmt.contains("%I") || fmt.contains("%l") || fmt.contains("%-I") || fmt.contains("%p") || fmt.contains("%r");
    Local::now().format(if twelve { "%a %b %-d   %-I:%M %p" } else { "%a %b %-d   %H:%M" }).to_string()
}

/// Wi-Fi: None without a Wi-Fi card, Some(None) when not connected, else the signal (0–100).
pub fn wifi_signal() -> Option<Option<u8>> {
    let card = std::fs::read_dir("/sys/class/net").ok()?.flatten().find(|e| e.path().join("wireless").exists())?;
    let up = std::fs::read_to_string(card.path().join("operstate")).is_ok_and(|s| s.trim() == "up");
    if !up {
        return Some(None);
    }
    // /proc/net/wireless: "wlo1: 0000   39.  -71. …", link quality out of 70: 110 + dBm.
    // Ten more is NetworkManager's percent, which the bar shows.
    let q = std::fs::read_to_string("/proc/net/wireless").ok().and_then(|t| t.lines().nth(2)?.split_whitespace().nth(2)?.trim_end_matches('.').parse::<f64>().ok());
    Some(Some(q.map(|q| (q + 10.0).clamp(0.0, 100.0) as u8).unwrap_or(100)))
}

/// How far the field is pushed sideways `t` into a shake: quick swings that settle.
pub fn shake_offset(t: Duration) -> f64 {
    let f = t.as_secs_f64() / SHAKE.as_secs_f64();
    if f >= 1.0 {
        return 0.0;
    }
    14.0 * (1.0 - f) * (f * std::f64::consts::TAU * 4.0).sin()
}

/// Paint `img` as a circle of radius r centred at (cx, cy).
pub fn circle_image(cr: &cairo::Context, img: &cairo::ImageSurface, cx: f64, cy: f64, r: f64) -> Res<()> {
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

/// The top-right corner: keyboard layout, battery, Wi-Fi, time, on a dark shade so they read
/// over any wallpaper.
pub fn draw_status(cr: &cairo::Context, ui: &Ui, mw: f64) {
    // (text, its font, the gap after it), left to right
    let mut parts: Vec<(String, &Font, f64)> = vec![];
    if !ui.kb.is_empty() {
        parts.push((ui.kb.clone(), &ui.bar, 14.0));
    }
    if let Some(b) = dusk_core::sys::battery() {
        parts.push((glyphs::battery(b.percent, b.charging).to_string(), &ui.glyph, 5.0));
        parts.push((format!("{} %", b.percent), &ui.bar, 14.0));
    }
    let wifi = wifi_signal();
    if let Some(w) = wifi {
        parts.push((if w.is_some() { glyphs::WIFI } else { glyphs::WIFI_OFF }.to_string(), &ui.glyph, 14.0));
    }
    parts.push((status_time(&ui.clock_fmt), &ui.bar, 0.0));
    let total: f64 = parts.iter().map(|(t, f, gap)| f.measure(cr, t).0 + gap).sum();
    let (w, h) = (total + 32.0, 32.0);
    let (x0, y0) = (mw - 12.0 - w, 12.0);
    rgba(cr, ui.pal.crust, 0.62);
    x::rounded(cr, x0, y0, w, h, h / 2.0);
    let _ = cr.fill();
    let mut x = x0 + 16.0;
    for (t, f, gap) in &parts {
        if t == glyphs::WIFI {
            dusk_core::ui::wifi(cr, f, (x, y0 + h / 2.0), wifi.flatten().unwrap_or(0), ui.fg, ui.fg.mix(ui.pal.crust, 0.68));
            x += f.measure(cr, t).0 + gap;
        } else {
            x += f.draw(cr, t, x, y0 + h / 2.0, ui.fg) + gap;
        }
    }
}

pub fn draw_screen(xc: &Xc, win: Window, gc: Gcontext, bg: &cairo::ImageSurface, mon: &x::Rect, ui: &Ui) -> Res<()> {
    let surf = paint_screen(bg, mon, ui)?;
    xc.put_surface(win, gc, &surf, mon.x, mon.y)?;
    xc.conn.flush()?;
    Ok(())
}

/// The lock (or login) screen of one monitor, drawn into a picture.
pub fn paint_screen(bg: &cairo::ImageSurface, mon: &x::Rect, ui: &Ui) -> Res<cairo::ImageSurface> {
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
        let (r, ay) = avatar_at(mh);
        rgba(&cr, Rgb(0, 0, 0), 0.18);
        cr.arc(cx, ay, r + 3.0, 0.0, std::f64::consts::TAU);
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

        let fy = ny + 34.0 + name_gap(mh);
        let dx = ui.shake.map(|t| shake_offset(t.elapsed())).unwrap_or(0.0);
        let typing = !ui.pass.is_empty() || ui.status == Status::Checking;
        // the field, always there: a dark glass pill. Empty, it says "Enter Password" (or what
        // went wrong); typing, its edge turns your accent and accent dots fill it, with a round
        // accent → on the right.
        let checking = ui.status == Status::Checking;
        let wrong = matches!(ui.status, Status::Wrong(_) | Status::Failed(_));
        let (px, py) = (cx - PILL_W / 2.0 + dx, fy - PILL_H / 2.0);
        rgba(&cr, p.crust, 0.62);
        x::rounded(&cr, px, py, PILL_W, PILL_H, PILL_H / 2.0);
        cr.fill()?;
        match (typing, wrong) {
            (true, _) => rgba(&cr, p.accent, if checking { 0.5 } else { 0.95 }),
            (false, true) => rgba(&cr, p.red, 0.8),
            // moving with the keys: bright when the field is the one picked, faint when a button is
            (false, false) => match ui.login.as_ref().filter(|l| l.nav) {
                Some(l) if l.focus.is_some() => rgba(&cr, ui.glass, 0.22),
                Some(_) => rgba(&cr, p.accent, 0.95),
                None => rgba(&cr, p.accent, 0.7),
            },
        }
        cr.set_line_width(2.0);
        x::rounded(&cr, px + 1.0, py + 1.0, PILL_W - 2.0, PILL_H - 2.0, PILL_H / 2.0 - 1.0);
        cr.stroke()?;
        let (bx, br) = (px + PILL_W - PILL_H / 2.0, PILL_H / 2.0 - 6.0);
        let end = bx - br - 8.0;
        if typing {
            rgba(&cr, p.accent, if checking { 0.45 } else { 1.0 });
            cr.arc(bx, fy, br, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            ui.small.draw_centered(&cr, G_ENTER, bx, fy, p.crust);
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
        let caps = if ui.caps { " · Caps Lock is on" } else { "" };
        let tag = match ui.status {
            Status::Checking => Some(("Checking…".to_string(), ui.dim)),
            Status::Wrong(1) if !typing => Some((format!("Wrong password{caps}"), p.red)),
            Status::Wrong(n) if !typing => Some((format!("Wrong password · {n} tries{caps}"), p.red)),
            Status::Failed(ref m) if !typing => Some((m.clone(), p.red)),
            _ if ui.caps => Some(("Caps Lock is on".to_string(), p.peach)),
            _ => None,
        };
        if let Some((text, c)) = tag {
            let (tw, _) = ui.small.measure(&cr, &text);
            let dot = ui.status != Status::Checking;
            let w = tw + 24.0 + if dot { 20.0 } else { 0.0 };
            let (tx0, ty) = (cx - w / 2.0, fy + PILL_H / 2.0 + 10.0);
            rgba(&cr, p.crust, 0.72);
            x::rounded(&cr, tx0, ty, w, 26.0, 13.0);
            cr.fill()?;
            let mut x0 = tx0 + 12.0;
            if dot {
                // a sign as well as a colour
                ui.small.draw_centered(&cr, dusk_core::ui::G_ALERT, x0 + 7.0, ty + 13.0, c);
                x0 += 20.0;
            }
            ui.small.draw(&cr, &text, x0, ty + 13.0, if dot { c } else { ui.fg });
        }

        if let Some(l) = &ui.login {
            draw_login(&cr, ui, l, mw, mh)?;
        }

        // ---- now playing, near the bottom
        if let Some(m) = &ui.media {
            let card_y = (mh - CARD_H - 48.0).max(fy + 70.0);
            draw_media(&cr, ui, m, cx - CARD_W / 2.0, card_y)?;
        }
    }
    Ok(surf)
}

/// The login screen's extras: ‹ › around the picture when others can log in, the session in
/// the bottom-left corner, and round Sleep / Restart / Shut Down buttons at the bottom.
fn draw_login(cr: &cairo::Context, ui: &Ui, l: &Login, mw: f64, mh: f64) -> Res<()> {
    let p = &ui.pal;
    if l.others {
        let ((lx, ly), (rx, ry)) = user_arrows(mw, mh);
        for (x0, y0, g) in [(lx, ly, "\u{f0141}"), (rx, ry, "\u{f0142}")] {
            rgba(cr, p.crust, 0.45);
            cr.arc(x0, y0, 16.0, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            ui.icon.draw_centered(cr, g, x0, y0, ui.fg);
        }
    }
    if let Some(s) = &l.session {
        let text = format!("\u{f0379}  {s}");
        let (tw, _) = ui.small.measure(cr, &text);
        rgba(cr, p.crust, 0.55);
        x::rounded(cr, 20.0, mh - 44.0, tw + 56.0, 26.0, 13.0);
        cr.fill()?;
        ui.small.draw(cr, &text, 32.0, mh - 31.0, ui.fg);
        ui.small.draw(cr, "Tab", 32.0 + tw + 10.0, mh - 31.0, ui.dim);
    }
    // a soft dark band along the bottom, so the buttons read on any wallpaper
    let band = 170.0;
    let g = cairo::LinearGradient::new(0.0, mh - band, 0.0, mh);
    let (r0, g0, b0) = p.crust.f();
    g.add_color_stop_rgba(0.0, r0, g0, b0, 0.0);
    g.add_color_stop_rgba(1.0, r0, g0, b0, 0.55);
    cr.set_source(&g)?;
    cr.rectangle(0.0, mh - band, mw, band);
    cr.fill()?;
    for (i, (x0, y0, r)) in power_buttons(mw, mh).into_iter().enumerate() {
        let (g, label, _) = POWER[i];
        let armed = l.armed == Some(i);
        let focused = l.nav && l.focus == Some(i);
        rgba(cr, if armed { p.red } else { p.crust }, if armed { 0.9 } else if l.hot == Some(i) || focused { 0.92 } else { 0.78 });
        cr.arc(x0, y0, r, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        if focused {
            x::set(cr, p.accent);
            cr.set_line_width(2.0);
            cr.arc(x0, y0, r + 3.0, 0.0, std::f64::consts::TAU);
        } else {
            rgba(cr, ui.glass, 0.35);
            cr.set_line_width(1.2);
            cr.arc(x0, y0, r - 0.6, 0.0, std::f64::consts::TAU);
        }
        cr.stroke()?;
        ui.power.draw_centered(cr, g, x0, y0, if armed { p.crust } else { Rgb(255, 255, 255) });
        // asked: the button says what it will do ("Restart?"), in white like the others
        let text = if armed { format!("{label}?") } else { label.to_string() };
        let bold = ui.body.bold();
        lifted(cr, if armed { &bold } else { &ui.body }, &text, x0, y0 + r + 18.0, Rgb(255, 255, 255));
    }
    // and a clear line above the buttons: what pressing it again does, and how not to
    if let Some(i) = l.armed {
        let (_, label, _) = POWER[i];
        let (x0, y0, r) = power_buttons(mw, mh)[i];
        let _ = x0;
        let what = match label {
            "Sleep" => "Press Sleep again to sleep now",
            "Restart" => "Press Restart again to restart now",
            _ => "Press Shut Down again to turn the computer off",
        };
        let keys = "Esc or wait to cancel";
        let (tw, th) = ui.body.measure(cr, what);
        let (kw, _) = ui.small.measure(cr, keys);
        let pw = tw + kw + 72.0;
        let (px, py) = (mw / 2.0 - pw / 2.0, y0 - r - 30.0 - th - 12.0);
        let ph = th + 16.0;
        rgba(cr, p.crust, 0.88);
        x::rounded(cr, px, py, pw, ph, ph / 2.0);
        cr.fill()?;
        x::set(cr, p.red.mix(p.crust, 0.3));
        cr.set_line_width(1.5);
        x::rounded(cr, px + 0.75, py + 0.75, pw - 1.5, ph - 1.5, ph / 2.0 - 0.75);
        cr.stroke()?;
        x::set(cr, p.red);
        cr.arc(px + 18.0, py + ph / 2.0, 4.0, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        ui.body.draw(cr, what, px + 32.0, py + ph / 2.0, Rgb(255, 255, 255));
        ui.small.draw(cr, keys, px + 32.0 + tw + 20.0, py + ph / 2.0, ui.dim);
    }
    // the keys, bottom-right
    let hint = if l.nav { "h j k l  move   ⏎  press   i  type" } else { "Esc  move with h j k l" };
    let (hw, _) = ui.small.measure(cr, hint);
    ui.small.draw(cr, hint, mw - 20.0 - hw, mh - 31.0 + 1.0, Rgb(0, 0, 0));
    ui.small.draw(cr, hint, mw - 20.0 - hw, mh - 31.0, ui.dim);
    Ok(())
}

pub fn draw_media(cr: &cairo::Context, ui: &Ui, m: &Media, x0: f64, y0: f64) -> Res<()> {
    let p = &ui.pal;
    let w = CARD_W;
    rgba(cr, p.crust, 0.72);
    x::rounded(cr, x0, y0, w, CARD_H, 16.0);
    cr.fill()?;
    rgba(cr, ui.glass, 0.14);
    cr.set_line_width(1.0);
    x::rounded(cr, x0 + 0.5, y0 + 0.5, w - 1.0, CARD_H - 1.0, 15.5);
    cr.stroke()?;

    let art = 60.0;
    let (ax, ay) = (x0 + 12.0, y0 + (CARD_H - art) / 2.0);
    cr.save()?;
    x::rounded(cr, ax, ay, art, art, 8.0);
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
pub fn player_name(raw: &str) -> String {
    let base = raw.split('.').next().unwrap_or(raw);
    let mut c = base.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => "Media".into(),
    }
}


#[cfg(test)]
mod picture {
    use super::*;

    /// The lock screen as it looks, with a made-up person, over a wallpaper:
    /// DUSK_LOCK_PNG=out.png [DUSK_LOCK_WALL=wall.jpg] [DUSK_LOCK_FACE=face.png] cargo test -p dusk-lock lock_picture
    #[test]
    fn lock_picture() {
        let Ok(out) = std::env::var("DUSK_LOCK_PNG") else { return };
        let cfg = dusk_core::Config::load();
        let wall = std::env::var("DUSK_LOCK_WALL").ok().map(std::path::PathBuf::from).or_else(|| cfg.lock_wallpaper());
        // a plain made-up picture: a silhouette on a soft gradient
        let face = std::env::var("DUSK_LOCK_FACE").ok().and_then(|f| load_avatar(&[f.into()])).or_else(|| {
            let img = cairo::ImageSurface::create(cairo::Format::ARgb32, 256, 256).ok()?;
            let cr = cairo::Context::new(&img).ok()?;
            let g = cairo::LinearGradient::new(0.0, 0.0, 256.0, 256.0);
            g.add_color_stop_rgb(0.0, 0.55, 0.62, 0.86);
            g.add_color_stop_rgb(1.0, 0.86, 0.6, 0.72);
            cr.set_source(&g).ok()?;
            cr.paint().ok()?;
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.85);
            cr.arc(128.0, 104.0, 46.0, 0.0, std::f64::consts::TAU);
            cr.fill().ok()?;
            cr.arc(128.0, 262.0, 92.0, std::f64::consts::PI, 0.0);
            cr.fill().ok()?;
            drop(cr);
            Some(img)
        });
        let mut ui = Ui::new(&cfg, "alex".into(), face, wall.is_some());
        ui.display_name = "Alex Rivera".into();
        if std::env::var("DUSK_LOCK_CAPS").is_ok() {
            (ui.caps, ui.pass) = (true, "example".into());
            if std::env::var("DUSK_LOCK_WRONG").is_ok() {
                (ui.status, ui.pass) = (Status::Wrong(2), String::new());
            }
            ui.media = Some(Media { player: "mpv".into(), playing: true, title: "Weightless".into(), artist: "Marconi Union".into(), art: None });
        }
        let mon = x::Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let bg = background(wall.as_deref(), cfg.lock.blur, &ui.pal, 1920, 1080, &[mon]);
        let surf = paint_screen(&bg, &mon, &ui).unwrap();
        surf.write_to_png(&mut std::fs::File::create(out).unwrap()).unwrap();
    }

    /// The login screen's power buttons with Restart asked about:
    /// DUSK_FACE_PNG=/some/file.png cargo test -p dusk-lock confirm_picture
    #[test]
    fn confirm_picture() {
        let Ok(out) = std::env::var("DUSK_FACE_PNG") else { return };
        let ui = Ui::new(&dusk_core::Config::default(), "rifey".into(), None, true);
        let (w, h) = (1280.0, 720.0);
        let surf = cairo::ImageSurface::create(cairo::Format::Rgb24, w as i32, h as i32).unwrap();
        let cr = cairo::Context::new(&surf).unwrap();
        let g = cairo::LinearGradient::new(0.0, 0.0, w, h);
        g.add_color_stop_rgb(0.0, 0.35, 0.3, 0.55);
        g.add_color_stop_rgb(1.0, 0.85, 0.6, 0.5);
        cr.set_source(&g).unwrap();
        cr.paint().unwrap();
        let l = Login { others: false, session: Some("i3".into()), hot: None, armed: Some(1), nav: true, focus: Some(1) };
        draw_login(&cr, &ui, &l, w, h).unwrap();
        drop(cr);
        surf.write_to_png(&mut std::fs::File::create(out).unwrap()).unwrap();
    }
}
