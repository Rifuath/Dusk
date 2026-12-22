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

use dusk_lock::face::*;

use chrono::{Local, Timelike};
use dusk_core::x::{Key, Keymap, Res, Xc};
use dusk_core::{Config, Rgb};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;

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

fn main() {
    // your password in your first keyboard language (English), whatever you were typing in;
    // yours again once you're back
    let langs = Config::load().keyboard.layouts;
    let was = dusk_core::keyboard::current();
    let switched = langs.len() > 1 && langs.first().is_some_and(|f| *f != was) && !std::env::args().any(|a| a == "--preview");
    if switched {
        let _ = dusk_core::keyboard::set(&langs[0]);
    }
    let r = run();
    if switched {
        let _ = dusk_core::keyboard::set(&was);
    }
    if let Err(e) = r {
        eprintln!("dusk-lock: {e}");
        // Non-zero exit tells xss-lock the screen is NOT locked.
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    let preview = std::env::args().any(|a| a == "--preview");
    let cfg = Config::load();
    let xc = Arc::new(Xc::connect()?);
    let (sw, sh) = (xc.screen_w, xc.screen_h);
    let mon = xc.primary_monitor();

    let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| dusk_core::sys::output("id", &["-un"]));
    let home = dusk_core::config::home();
    let wall_path = cfg.lock_wallpaper();
    let mut ui = Ui::new(&cfg, user, load_avatar(&[home.join(".face"), home.join(".face.icon")]), wall_path.is_some());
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
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::VISIBILITY_CHANGE)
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
    let bg = background(wall_path.as_deref(), cfg.lock.blur, &ui.pal, sw, sh, &xc.monitors());
    xc.put_surface(win, gc, &bg, 0, 0)?;
    ui.caps = xc.caps_lock();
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
    // while dusk-osd's card is up we let it sit above us; then we go back on top
    let mut osd_until: Option<Instant> = None;
    loop {
        let now = Local::now();
        let to_minute = Duration::from_millis(((60 - now.second() as u64) * 1000).saturating_sub(now.nanosecond() as u64 / 1_000_000) + 30);
        // while the field shakes: a frame every 16 ms
        let shaking = ui.shake.is_some_and(|t| t.elapsed() < SHAKE);
        if !shaking {
            ui.shake = None;
        }
        let mut wait = if shaking { Duration::from_millis(16) } else { to_minute };
        if let Some(t) = osd_until {
            if t <= Instant::now() {
                osd_until = None;
                xc.conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
                xc.conn.flush()?;
            } else {
                wait = wait.min(t - Instant::now());
            }
        }
        let msg = match rx.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err("lost X connection".into()),
        };
        // Caps Lock went on or off (it goes off when the key is let go): say so at once
        if let Some(Msg::X(Event::KeyPress(_) | Event::KeyRelease(_))) = &msg {
            let caps = xc.caps_lock();
            if caps != ui.caps {
                ui.caps = caps;
                draw_screen(&xc, win, gc, &bg, &mon, &ui)?;
            }
        }
        let mut redraw = msg.is_none(); // minute tick (the time) or a shake frame
        match msg {
            Some(Msg::X(Event::Expose(e))) if e.count == 0 => {
                xc.put_surface(win, gc, &bg, 0, 0)?;
                redraw = true;
            }
            Some(Msg::X(Event::VisibilityNotify(v))) if v.state != Visibility::UNOBSCURED && osd_until.is_none() => {
                // Something popped up over us (a notification, a picker) — stay on top.
                xc.conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
                xc.conn.flush()?;
            }
            Some(Msg::X(Event::KeyPress(e))) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                // the lock grabs the keyboard, so i3's media bindings never fire: hand them to dusk-osd
                if let Key::Media(what, how) = k {
                    if let Ok(mut c) = std::process::Command::new("dusk-osd").args([what, how]).spawn() {
                        std::thread::spawn(move || c.wait()); // no zombies left behind
                    }
                    osd_until = Some(Instant::now() + Duration::from_millis(1700)); // dusk-osd shows its card 1.5 s
                    continue;
                }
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

// ---------------------------------------------------------------- now playing

/// Follow MPRIS players with `playerctl --follow` (one line per change). Returns the child's
/// pid so it can be stopped on unlock; None when playerctl isn't installed.
fn follow_media(tx: Sender<Msg>) -> Option<u32> {
    use std::io::{BufRead, BufReader};
    // the one the bar shows first (by name: `--follow` sorts without the instance)
    // shortcut: it stays that one until it goes, follow the bar's file if another can start while locked
    let player = dusk_core::sys::player();
    let player = format!("{},%any", player.split(['.', ',']).next().unwrap_or(""));
    let mut child = dusk_core::sys::dies_with_parent(&mut std::process::Command::new("playerctl"))
        .args(["-p", &player, "metadata", "--follow", "--format", "{{playerName}}\t{{status}}\t{{artist}}\t{{title}}\t{{mpris:artUrl}}"])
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

/// Album art from an MPRIS artUrl.
fn cover(url: &str) -> Option<image::RgbaImage> {
    let p = dusk_core::sys::cover_file(url)?;
    Some(image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?.thumbnail(128, 128).to_rgba8())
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
    fn cover_from_data_url() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(160, 80).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        let alpha = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut b64 = String::new();
        for c in bytes.chunks(3) {
            let n = ((c[0] as u32) << 16) | ((*c.get(1).unwrap_or(&0) as u32) << 8) | (*c.get(2).unwrap_or(&0) as u32);
            b64.push(alpha[((n >> 18) & 63) as usize] as char);
            b64.push(alpha[((n >> 12) & 63) as usize] as char);
            b64.push(if c.len() > 1 { alpha[((n >> 6) & 63) as usize] as char } else { '=' });
            b64.push(if c.len() > 2 { alpha[(n & 63) as usize] as char } else { '=' });
        }
        let url = format!("data:image/png;base64,{b64}");
        let img = cover(&url);
        if let Some(p) = dusk_core::sys::cover_file(&url) {
            let _ = std::fs::remove_file(p);
        }
        let img = img.expect("data: URL cover should decode from extensionless cache file");
        assert_eq!(img.dimensions(), (128, 64));
    }
}
