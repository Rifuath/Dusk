//! dusk-notify — notification popups (the freedesktop.org Notifications D-Bus service).
//!
//! Popups stack at the top centre, under the bar, in the dusk colours. Click one to dismiss
//! it (and trigger its default action). Normal ones fade out after `notify_timeout` seconds;
//! critical ones stay. With Do-Not-Disturb on (dashboard bell), only critical ones show.
//!
//! Idle cost: zero wake-ups — the UI thread sleeps until a message or the next expiry.

use chrono::Local;
use dusk_core::x::{self, Font, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use zbus::zvariant::OwnedValue;

const W: u16 = 340;
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";

#[derive(Debug, Clone)]
struct Note {
    id: u32,
    app: String,
    summary: String,
    body: String,
    urgency: u8,
    timeout: Option<Duration>,
    default_action: bool,
}

enum Cmd {
    Show(Note),
    Close(u32),
    X(Event),
}

struct Server {
    tx: Sender<Cmd>,
    next: Arc<AtomicU32>,
    default_timeout: u32,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<String> {
        vec!["body".into(), "actions".into(), "persistence".into()]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 { replaces_id } else { self.next.fetch_add(1, Ordering::SeqCst) };
        let urgency = hints.get("urgency").and_then(|v| u8::try_from(v).ok()).unwrap_or(1);
        let timeout = match expire_timeout {
            0 => None,
            t if t > 0 => Some(Duration::from_millis(t as u64)),
            _ if urgency >= 2 => None,
            _ => Some(Duration::from_secs(self.default_timeout as u64)),
        };
        let default_action = actions.chunks(2).any(|c| c[0] == "default");
        let _ = self.tx.send(Cmd::Show(Note { id, app: app_name, summary, body: strip_markup(&body), urgency, timeout, default_action }));
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.tx.send(Cmd::Close(id));
    }

    #[zbus(out_args("name", "vendor", "version", "spec_version"))]
    fn get_server_information(&self) -> (String, String, String, String) {
        ("dusk-notify".into(), "dusk".into(), env!("CARGO_PKG_VERSION").into(), "1.2".into())
    }
}

/// Bodies may contain a small HTML subset; we show plain text.
fn strip_markup(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'")
}

fn dnd() -> bool {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".cache"));
    base.join("dusk/dnd").exists()
}

struct Popup {
    note: Note,
    win: Window,
    gc: Gcontext,
    h: u16,
    shown_at: String,
    expires: Option<Instant>,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dusk-notify: {e}");
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    dusk_core::sys::replace_previous_instance("dusk-notify");
    let cfg = Config::load();
    let (tx, rx) = channel::<Cmd>();
    let server = Server { tx: tx.clone(), next: Arc::new(AtomicU32::new(1)), default_timeout: cfg.panels.notify_timeout.max(1) };
    // Give the previous instance a moment to drop the bus name after being replaced.
    let mut conn = None;
    for _ in 0..20 {
        match zbus::blocking::connection::Builder::session()?.name(IFACE)?.serve_at(PATH, Server { tx: tx.clone(), next: server.next.clone(), default_timeout: server.default_timeout })?.build() {
            Ok(c) => {
                conn = Some(c);
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let Some(conn) = conn else {
        return Err("another notification daemon owns org.freedesktop.Notifications (dunst? mako?)".into());
    };

    let xc = Arc::new(Xc::connect()?);
    {
        let (xc, tx) = (xc.clone(), tx.clone());
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(Cmd::X(e)).is_err() {
                    break;
                }
            }
        });
    }
    let pal = cfg.palette();
    let (fam, _) = cfg.font_parts();
    let fonts = (Font::new(&format!("{fam} Bold 10")), Font::new(&format!("{fam} 9")), Font::new(&format!("{fam} 8")), Font::new(&format!("{fam} 12")));
    let top = xc.primary_monitor();
    let start_y = if cfg.bar.position == "bottom" { top.y as i32 + 8 } else { top.y as i32 + cfg.bar.height as i32 + 8 };
    let x0 = top.x as i32 + (top.w as i32 - W as i32) / 2;

    let mut pops: Vec<Popup> = vec![];
    loop {
        let next = pops.iter().filter_map(|p| p.expires).min();
        let msg = match next {
            Some(t) => match rx.recv_timeout(t.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(_) => break,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            },
        };
        let mut relayout = false;
        match msg {
            None => {
                let now = Instant::now();
                let expired: Vec<u32> = pops.iter().filter(|p| p.expires.map(|e| e <= now).unwrap_or(false)).map(|p| p.note.id).collect();
                for id in expired {
                    close(&xc, &conn, &mut pops, id, 1);
                }
                relayout = true;
            }
            Some(Cmd::Show(n)) => {
                if dnd() && n.urgency < 2 {
                    continue;
                }
                let expires = n.timeout.map(|t| Instant::now() + t);
                if let Some(p) = pops.iter_mut().find(|p| p.note.id == n.id) {
                    p.note = n;
                    p.expires = expires;
                } else {
                    let h = height(&xc, &fonts, &n);
                    let win = xc.conn.generate_id()?;
                    xc.conn.create_window(
                        xc.depth,
                        win,
                        xc.root,
                        x0 as i16,
                        start_y as i16,
                        W,
                        h,
                        0,
                        WindowClass::INPUT_OUTPUT,
                        xc.visual,
                        &CreateWindowAux::new().override_redirect(1).background_pixel(0).event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS),
                    )?;
                    xc.set_title(win, "dusk notification", "dusk-notify")?;
                    let _ = xc.round_corners(win, W, h, 12);
                    let gc = xc.conn.generate_id()?;
                    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
                    pops.insert(0, Popup { note: n, win, gc, h, shown_at: Local::now().format("%H:%M").to_string(), expires });
                    // keep at most 5 on screen
                    while pops.len() > 5 {
                        let id = pops.last().unwrap().note.id;
                        close(&xc, &conn, &mut pops, id, 1);
                    }
                }
                relayout = true;
            }
            Some(Cmd::Close(id)) => {
                close(&xc, &conn, &mut pops, id, 3);
                relayout = true;
            }
            Some(Cmd::X(Event::Expose(e))) => {
                if let Some(p) = pops.iter().find(|p| p.win == e.window) {
                    draw(&xc, p, &pal, &fonts)?;
                }
            }
            Some(Cmd::X(Event::ButtonPress(e))) => {
                if let Some(p) = pops.iter().find(|p| p.win == e.event) {
                    let id = p.note.id;
                    if p.note.default_action && e.detail == 1 && (e.event_x as u16) < W - 30 {
                        let _ = conn.emit_signal(None::<&str>, PATH, IFACE, "ActionInvoked", &(id, "default"));
                    }
                    close(&xc, &conn, &mut pops, id, 2);
                    relayout = true;
                }
            }
            Some(Cmd::X(_)) => {}
        }
        if relayout {
            let mut y = start_y;
            for p in &pops {
                xc.conn.configure_window(p.win, &ConfigureWindowAux::new().x(x0).y(y).stack_mode(StackMode::ABOVE))?;
                xc.conn.map_window(p.win)?;
                draw(&xc, p, &pal, &fonts)?;
                y += p.h as i32 + 8;
            }
            xc.conn.flush()?;
        }
    }
    Ok(())
}

fn close(xc: &Xc, conn: &zbus::blocking::Connection, pops: &mut Vec<Popup>, id: u32, reason: u32) {
    if let Some(i) = pops.iter().position(|p| p.note.id == id) {
        let p = pops.remove(i);
        let _ = xc.conn.destroy_window(p.win);
        let _ = xc.conn.flush();
        let _ = conn.emit_signal(None::<&str>, PATH, IFACE, "NotificationClosed", &(id, reason));
    }
}

type Fonts = (Font, Font, Font, Font);

fn body_lines(n: &Note) -> String {
    // at most 3 lines of body, roughly 44 chars each
    let mut out = String::new();
    for (i, l) in n.body.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        if i >= 3 {
            break;
        }
        if i > 0 {
            out.push('\n');
        }
        out.push_str(l.trim());
    }
    out
}

fn height(_xc: &Xc, f: &Fonts, n: &Note) -> u16 {
    let surf = x::new_surface(4, 4);
    let cr = cairo::Context::new(&surf).expect("cairo");
    let body = body_lines(n);
    let lines = if body.is_empty() {
        0.0
    } else {
        let layout = pangocairo_layout(&cr, &f.1, &body, (W as f64 - 64.0) as i32);
        layout.line_count().min(4) as f64
    };
    (42.0 + lines * 15.0).max(54.0) as u16
}

fn pangocairo_layout(cr: &cairo::Context, f: &Font, text: &str, width: i32) -> pango::Layout {
    let l = pangocairo::functions::create_layout(cr);
    l.set_font_description(Some(&f.desc));
    l.set_width(width * pango::SCALE);
    l.set_wrap(pango::WrapMode::WordChar);
    l.set_height(-4);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_text(text);
    l
}

fn draw(xc: &Xc, p: &Popup, pal: &Palette, f: &Fonts) -> Res<()> {
    let (w, h) = (W as f64, p.h as f64);
    let surf = x::new_surface(W, p.h);
    {
        let cr = cairo::Context::new(&surf)?;
        let strip: Rgb = if p.note.urgency >= 2 { pal.red } else { pal.accent };
        x::panel_bg(&cr, w, h, pal.mantle, pal.surface0);
        // right strip with a close mark (like the reference look)
        cr.save()?;
        x::rounded(&cr, 0.0, 0.0, w, h, 12.0);
        cr.clip();
        x::set(&cr, strip);
        cr.rectangle(w - 28.0, 0.0, 28.0, h);
        cr.fill()?;
        cr.restore()?;
        let (cw, _) = f.3.measure(&cr, "\u{f0156}");
        f.3.draw(&cr, "\u{f0156}", w - 14.0 - cw / 2.0, h / 2.0, pal.crust);

        let icon = if p.note.urgency >= 2 { "\u{f0026}" } else { "\u{f02fc}" };
        f.3.draw(&cr, icon, 12.0, 20.0, strip);
        let title = if p.note.summary.is_empty() { p.note.app.clone() } else { p.note.summary.clone() };
        let (tw, _) = f.2.measure(&cr, &p.shown_at);
        f.0.draw_clipped(&cr, &title, 36.0, 20.0, w - 76.0 - tw, pal.text);
        f.2.draw(&cr, &p.shown_at, w - 36.0 - tw, 20.0, pal.overlay1);
        let body = body_lines(&p.note);
        if !body.is_empty() {
            let l = pangocairo_layout(&cr, &f.1, &body, (w - 64.0) as i32);
            x::set(&cr, pal.subtext0);
            cr.move_to(36.0, 31.0);
            pangocairo::functions::show_layout(&cr, &l);
        } else if !p.note.app.is_empty() && !p.note.summary.is_empty() {
            f.2.draw(&cr, &p.note.app, 36.0, 38.0, pal.overlay1);
        }
    }
    xc.put_surface(p.win, p.gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markup() {
        assert_eq!(strip_markup("<b>Hi</b> &amp; bye"), "Hi & bye");
    }
}
