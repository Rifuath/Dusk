//! The graphical login screen: the lock screen's look (dusk-lock's `face`) on a display of its
//! own, started by `dusk-greet` through xinit as the unprivileged `greeter` user.
//!
//!   type, Enter     log in            ← →        another person (when there are several)
//!   Tab             another session   Esc        clear the password
//!   F11 / F12       shut down / restart (press twice), or click the buttons at the bottom
//!
//! Your picture and wallpaper come from the copies `dusk` keeps in /etc/dusk (the greeter
//! can't read your home folder).

use crate::{greetd_login, sessions, LoginError, Session, CACHE};
use dusk_core::x::{Key, Keymap, Res, Xc};
use dusk_core::config::greeter_file;
use dusk_core::Config;
use dusk_lock::face::{self, background, load_avatar, power_buttons, user_arrows, Login, Status, Ui, POWER, SHAKE};
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;


enum Msg {
    X(Event),
    Login(Result<(), LoginError>),
}

/// People who can log in: real accounts (uid 1000 and up) with a login shell.
pub fn people(passwd: &str) -> Vec<String> {
    passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            let shell = f.get(6).copied().unwrap_or("");
            ((1000..60000).contains(&uid) && !shell.ends_with("nologin") && !shell.ends_with("false")).then(|| f[0].to_string())
        })
        .collect()
}

fn avatar_of(user: &str) -> Option<cairo::ImageSurface> {
    load_avatar(&[greeter_file(&format!("faces/{user}")), PathBuf::from(format!("/var/lib/AccountsService/icons/{user}"))])
}

fn arrow_cursor(xc: &Xc) -> Res<Cursor> {
    let font = xc.conn.generate_id()?;
    xc.conn.open_font(font, b"cursor")?;
    let c = xc.conn.generate_id()?;
    // 68 = left_ptr in the X cursor font
    xc.conn.create_glyph_cursor(c, font, font, 68, 69, 0, 0, 0, 0xffff, 0xffff, 0xffff)?;
    xc.conn.close_font(font)?;
    Ok(c)
}

/// Run the login screen on the current display. Returns true once a session was started.
pub fn run(preview: bool) -> Res<bool> {
    let cfg = Config::load_from(greeter_file("config.toml"));
    let xc = Arc::new(Xc::connect()?);
    let (sw, sh) = (xc.screen_w, xc.screen_h);
    let mon = xc.primary_monitor();
    let (mw, mh) = (mon.w as f64, mon.h as f64);

    let people = {
        let mut v = people(&std::fs::read_to_string("/etc/passwd").unwrap_or_default());
        if preview && v.is_empty() {
            v.push(std::env::var("USER").unwrap_or_default());
        }
        v
    };
    if people.is_empty() {
        return Err("no one to log in".into());
    }
    let last = std::fs::read_to_string(CACHE).map(|s| s.trim().to_string()).unwrap_or_default();
    let mut who = people.iter().position(|u| *u == last).unwrap_or(0);
    let sessions: Vec<Session> = sessions();
    let mut sess = std::fs::read_to_string(format!("{CACHE}-session")).ok().and_then(|l| sessions.iter().position(|s| s.name == l.trim())).unwrap_or(0);
    let session_label = |i: usize| (sessions.len() > 1).then(|| sessions[i].name.clone());

    let wall_file = greeter_file("wallpaper");
    let wall = cfg.lock.show_wallpaper && wall_file.exists();
    let mut ui = Ui::new(&cfg, people[who].clone(), avatar_of(&people[who]), wall);
    ui.login = Some(Login { others: people.len() > 1, session: session_label(sess), hot: None, armed: None, nav: false, focus: None });

    let win = xc.conn.generate_id()?;
    let cursor = arrow_cursor(&xc)?;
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
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::BUTTON_PRESS | EventMask::POINTER_MOTION)
            .cursor(cursor),
    )?;
    xc.conn.change_window_attributes(xc.root, &ChangeWindowAttributesAux::new().cursor(cursor))?;
    xc.set_title(win, "dusk-greet", "dusk-greet")?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    xc.conn.map_window(win)?;
    xc.conn.flush()?;
    // the keyboard to us (with no window manager, focus has to be set by hand; retry briefly
    // while the window maps)
    for _ in 0..50 {
        let r = xc.conn.grab_keyboard(true, win, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?.reply()?;
        if r.status == GrabStatus::SUCCESS {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let bg = background(wall.then_some(wall_file.as_path()), cfg.lock.blur, &ui.pal, sw, sh, &xc.monitors());
    xc.put_surface(win, gc, &bg, 0, 0)?;
    ui.caps = xc.caps_lock();
    face::draw_screen(&xc, win, gc, &bg, &mon, &ui)?;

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

    let mut armed_at = Instant::now();
    let started = loop {
        let shaking = ui.shake.is_some_and(|t| t.elapsed() < SHAKE);
        if !shaking {
            ui.shake = None;
        }
        let msg = match rx.recv_timeout(if shaking { Duration::from_millis(16) } else { Duration::from_secs(15) }) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err("lost the display".into()),
        };
        // Caps Lock went on or off (it goes off when the key is let go): say so at once
        if let Some(Msg::X(Event::KeyPress(_) | Event::KeyRelease(_))) = &msg {
            let caps = xc.caps_lock();
            if caps != ui.caps {
                ui.caps = caps;
                face::draw_screen(&xc, win, gc, &bg, &mon, &ui)?;
            }
        }
        let login = ui.login.as_mut().expect("login");
        // an unanswered power button calms down after a few seconds
        if login.armed.is_some() && armed_at.elapsed() > Duration::from_secs(4) {
            login.armed = None;
        }
        let mut power: Option<usize> = None;
        let mut switch_user: Option<usize> = None;
        match msg {
            None | Some(Msg::X(Event::Expose(_))) => {}
            Some(Msg::X(Event::MotionNotify(e))) => {
                let (x0, y0) = (e.event_x as f64 - mon.x as f64, e.event_y as f64 - mon.y as f64);
                let hot = power_buttons(mw, mh).iter().position(|(bx, by, r)| (x0 - bx).hypot(y0 - by) <= *r + 4.0);
                if hot == login.hot {
                    continue;
                }
                login.hot = hot;
            }
            Some(Msg::X(Event::ButtonPress(e))) if e.detail == 1 => {
                let (x0, y0) = (e.event_x as f64 - mon.x as f64, e.event_y as f64 - mon.y as f64);
                if let Some(i) = power_buttons(mw, mh).iter().position(|(bx, by, r)| (x0 - bx).hypot(y0 - by) <= *r + 4.0) {
                    power = Some(i);
                } else if login.others {
                    let ((lx, ly), (rx2, ry)) = user_arrows(mw, mh);
                    if (x0 - lx).hypot(y0 - ly) <= 20.0 {
                        switch_user = Some((who + people.len() - 1) % people.len());
                    } else if (x0 - rx2).hypot(y0 - ry) <= 20.0 {
                        switch_user = Some((who + 1) % people.len());
                    }
                }
            }
            Some(Msg::X(Event::KeyPress(e))) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                // volume and brightness keys work here too: dusk-osd changes them and shows its card
                if let Key::Media(what, how) = k {
                    if let Ok(mut c) = std::process::Command::new("dusk-osd").args([what, how]).spawn() {
                        std::thread::spawn(move || c.wait()); // no zombies left behind
                    }
                    continue;
                }
                if ui.status == Status::Checking {
                    continue;
                }
                let login = ui.login.as_mut().expect("login");
                // moving with the keys (vim-style): Esc on an empty field starts it
                if login.nav {
                    let n = POWER.len();
                    if !matches!(k, Key::Enter | Key::Char(' ')) {
                        login.armed = None;
                    }
                    match (k, login.focus) {
                        (Key::Char('j') | Key::Down, None) => login.focus = Some(1),
                        (Key::Char('k') | Key::Up, Some(_)) => login.focus = None,
                        (Key::Char('h') | Key::Left, Some(i)) => login.focus = Some((i + n - 1) % n),
                        (Key::Char('l') | Key::Right, Some(i)) => login.focus = Some((i + 1) % n),
                        (Key::Char('h') | Key::Left, None) if people.len() > 1 => switch_user = Some((who + people.len() - 1) % people.len()),
                        (Key::Char('l') | Key::Right, None) if people.len() > 1 => switch_user = Some((who + 1) % people.len()),
                        (Key::Enter | Key::Char(' '), Some(i)) => power = Some(i),
                        (Key::Char('i' | 'a') | Key::Escape | Key::Enter, _) => {
                            login.nav = false;
                            login.focus = None;
                        }
                        (Key::Char('q'), _) if preview => break false,
                        (Key::Tab, _) if sessions.len() > 1 => {
                            sess = (sess + 1) % sessions.len();
                            login.session = session_label(sess);
                        }
                        _ => continue,
                    }
                } else {
                    if !matches!(k, Key::F(11) | Key::F(12)) {
                        login.armed = None;
                    }
                    match k {
                        Key::Enter if !ui.pass.is_empty() => {
                            ui.status = Status::Checking;
                            let (user, pass, tx) = (ui.user.clone(), std::mem::take(&mut ui.pass), tx.clone());
                            let s = sessions.get(sess).map(|s| Session { name: s.name.clone(), exec: s.exec.clone(), wayland: s.wayland, desktop: s.desktop.clone() });
                            std::thread::spawn(move || {
                                let r = if preview {
                                    std::thread::sleep(Duration::from_millis(300));
                                    if pass == "wrong" { Err(LoginError::WrongPassword) } else { Err(LoginError::Other("Preview: would log in now".into())) }
                                } else {
                                    greetd_login(&user, &pass, s.as_ref())
                                };
                                drop(pass);
                                let _ = tx.send(Msg::Login(r));
                            });
                        }
                        Key::Escape if ui.pass.is_empty() => {
                            login.nav = true;
                            login.focus = None;
                        }
                        Key::Escape => ui.pass.clear(),
                        Key::Char('u') if ctrl => ui.pass.clear(),
                        Key::Backspace => {
                            ui.pass.pop();
                        }
                        Key::Tab if sessions.len() > 1 => {
                            sess = (sess + 1) % sessions.len();
                            login.session = session_label(sess);
                        }
                        Key::Left if ui.pass.is_empty() && people.len() > 1 => switch_user = Some((who + people.len() - 1) % people.len()),
                        Key::Right if ui.pass.is_empty() && people.len() > 1 => switch_user = Some((who + 1) % people.len()),
                        Key::F(11) => power = Some(2),
                        Key::F(12) => power = Some(1),
                        Key::Char(c) if !ctrl && ui.pass.len() < 512 => {
                            ui.pass.push(c);
                            if matches!(ui.status, Status::Wrong(_) | Status::Failed(_)) {
                                ui.status = Status::Idle;
                            }
                        }
                        _ => continue,
                    }
                }
            }
            Some(Msg::Login(Ok(()))) => break true,
            Some(Msg::Login(Err(LoginError::WrongPassword))) => {
                ui.tries += 1;
                ui.status = Status::Wrong(ui.tries);
                ui.shake = Some(Instant::now());
            }
            Some(Msg::Login(Err(LoginError::Other(m)))) => {
                ui.status = Status::Failed(m);
                ui.shake = Some(Instant::now());
            }
            _ => continue,
        }
        // a power button: the first press asks, the second does it
        if let Some(i) = power {
            let login = ui.login.as_mut().expect("login");
            if login.armed == Some(i) {
                login.armed = None;
                if !preview {
                    let _ = std::process::Command::new("systemctl").arg(POWER[i].2).status();
                }
            } else {
                login.armed = Some(i);
                armed_at = Instant::now();
            }
        }
        if let Some(i) = switch_user {
            who = i;
            let login = ui.login.take();
            ui = Ui { login, caps: ui.caps, ..Ui::new(&cfg, people[who].clone(), avatar_of(&people[who]), wall) };
        }
        face::draw_screen(&xc, win, gc, &bg, &mon, &ui)?;
    };

    let _ = xc.conn.ungrab_keyboard(x11rb::CURRENT_TIME);
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    Ok(started)
}

#[cfg(test)]
mod tests {
    #[test]
    fn people_who_can_log_in() {
        let pw = "root:x:0:0::/root:/bin/bash\nrifey:x:1000:1000:Rifey:/home/rifey:/bin/zsh\ngreeter:x:965:965::/:/bin/bash\nnobody:x:65534:65534::/:/usr/bin/nologin\nguest:x:1001:1001::/home/guest:/usr/bin/nologin\nsam:x:1002:1002::/home/sam:/bin/bash\n";
        assert_eq!(super::people(pw), vec!["rifey", "sam"]);
    }
}
