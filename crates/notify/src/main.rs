//! dusk-notify — notification popups + a "now playing" card.
//!
//! * Implements org.freedesktop.Notifications: app icons (from your icon theme), pictures
//!   apps attach (album art, avatars), bold/italic text, action buttons.
//! * Popups stack at the top centre under the bar. Hovering pauses the countdown (the thin
//!   line at the bottom); click to dismiss (and trigger the app's default action);
//!   right-click dismisses everything. Critical ones stay until clicked.
//! * Media: follows MPRIS players (browsers, Spotify, mpv…) with `playerctl`. When a track
//!   starts or changes, a card with cover art and ⏮ ⏯ ⏭ buttons appears.
//! * Do-Not-Disturb (Settings → Panels & alerts) hides everything except critical ones.
//! * History: every notification (also the ones Do-Not-Disturb hid) goes to
//!   ~/.cache/dusk/notes for `dusk-pick notes` (mod+n). Apps can opt out with the
//!   "transient" hint; Settings → Panels & alerts turns it off.
//!
//! Idle cost: zero wake-ups — it sleeps until a message, a player change or an expiry.

use chrono::Local;
use dusk_core::x::{self, fill_rounded, Font, Res, Xc};
use dusk_core::{icons, sys, Config, Palette, Rgb};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use zbus::zvariant::OwnedValue;

const W: u16 = 380;
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";
const MEDIA_ID: u32 = u32::MAX;

/// Picture attached to a notification (raw pixels already decoded on the D-Bus thread).
#[derive(Clone)]
struct Pixels {
    w: u32,
    h: u32,
    rowstride: usize,
    channels: usize,
    data: Vec<u8>,
}

#[derive(Clone)]
struct Note {
    id: u32,
    app: String,
    summary: String,
    body: String,
    urgency: u8,
    timeout: Option<Duration>,
    actions: Vec<(String, String)>,
    icon: Option<String>,
    image: Option<Pixels>,
}

#[derive(Clone, Debug, PartialEq, Default)]
struct Track {
    player: String,
    playing: bool,
    artist: String,
    title: String,
    album: String,
    art: String,
}

enum Cmd {
    Show(Box<Note>),
    Close(u32),
    Media(Option<Track>),
    X(Event),
}

struct Server {
    tx: Sender<Cmd>,
    next: Arc<AtomicU32>,
    default_timeout: u32,
    /// Keep a history (Settings → Panels & alerts).
    history: bool,
    /// This run's id in the history (notification ids restart every run).
    sid: u64,
}

fn pixels(v: &OwnedValue) -> Option<Pixels> {
    let v = v.try_clone().ok()?;
    let (w, h, rowstride, _alpha, _bits, channels, data): (i32, i32, i32, bool, i32, i32, Vec<u8>) = v.try_into().ok()?;
    if w <= 0 || h <= 0 || !(3..=4).contains(&channels) {
        return None;
    }
    Some(Pixels { w: w as u32, h: h as u32, rowstride: rowstride as usize, channels: channels as usize, data })
}

fn hint_str(h: &HashMap<String, OwnedValue>, k: &str) -> Option<String> {
    h.get(k).and_then(|v| String::try_from(v.try_clone().ok()?).ok()).filter(|s| !s.is_empty())
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<String> {
        ["body", "body-markup", "actions", "icon-static", "persistence"].map(String::from).to_vec()
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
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
        let image = ["image-data", "image_data", "icon_data"].iter().find_map(|k| hints.get(*k).and_then(pixels));
        let icon = hint_str(&hints, "image-path")
            .or_else(|| hint_str(&hints, "image_path"))
            .or_else(|| (!app_icon.is_empty()).then(|| app_icon.clone()))
            .or_else(|| hint_str(&hints, "desktop-entry").and_then(|d| icons::desktop_icon(&d)));
        let transient = hints.get("transient").and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
        if self.history && !transient && !(summary.is_empty() && body.is_empty()) {
            let n = dusk_core::notes::Note {
                ms: now_ms(),
                sid: self.sid,
                id,
                urgency,
                missed: (urgency < 2 && dnd()) || locked(),
                app: app_name.clone(),
                summary: summary.clone(),
                body: body.clone(),
                icon: icon.clone().unwrap_or_default(),
            };
            let _ = dusk_core::notes::append(&sys::cache_dir().join("notes"), &n);
        }
        let actions = actions.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].clone(), c[1].clone())).collect();
        let _ = self.tx.send(Cmd::Show(Box::new(Note { id, app: app_name, summary, body, urgency, timeout, actions, icon, image })));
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

/// Keep the markup pango understands and the spec allows (b, i, u); escape the rest.
fn sanitize_markup(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&escape(&rest[..i]));
        let Some(j) = rest[i..].find('>') else {
            out.push_str(&escape(&rest[i..]));
            return out;
        };
        let tag = &rest[i + 1..i + j];
        let t = tag.trim().to_lowercase();
        if matches!(t.as_str(), "b" | "/b" | "i" | "/i" | "u" | "/u") {
            out.push('<');
            out.push_str(&t);
            out.push('>');
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(&escape(rest));
    out
}

fn escape(s: &str) -> String {
    // decode the entities apps send, then re-escape for pango
    let s = s.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'");
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn dnd() -> bool {
    sys::dnd_file().exists()
}

/// The lock screen is up (dusk-lock is running).
fn locked() -> bool {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "dusk-lock")
    })
}

enum Kind {
    Note(Box<Note>),
    Media(Track),
}

impl Kind {
    fn id(&self) -> u32 {
        match self {
            Kind::Note(n) => n.id,
            Kind::Media(_) => MEDIA_ID,
        }
    }
}

#[derive(Clone)]
enum Btn {
    Action(String),
    Player(&'static str),
    Close,
}

struct Popup {
    kind: Kind,
    win: Window,
    gc: Gcontext,
    h: u16,
    shown_at: String,
    /// Remaining time when not hovered; `deadline` is set while counting down.
    total: Option<Duration>,
    left: Option<Duration>,
    deadline: Option<Instant>,
    hovered: bool,
    /// The pointer, while it's over the popup (its buttons light up under it).
    mouse: Option<(f64, f64)>,
    pic: Option<cairo::ImageSurface>,
}

struct Fonts {
    title: Font,
    body: Font,
    small: Font,
    glyph: Font,
    big_glyph: Font,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dusk-notify: {e}");
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    sys::replace_previous_instance("dusk-notify");
    let cfg = Config::load();
    let (tx, rx) = channel::<Cmd>();
    let next = Arc::new(AtomicU32::new(1));
    let default_timeout = cfg.panels.notify_timeout.max(1);
    let (history, sid) = (cfg.panels.notify_history, now_ms());
    // The instance we just replaced may still hold the bus name for a moment.
    let mut conn = None;
    for _ in 0..30 {
        let server = Server { tx: tx.clone(), next: next.clone(), default_timeout, history, sid };
        match session_builder()?.name(IFACE)?.serve_at(PATH, server)?.build() {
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
    if cfg.panels.media_card {
        follow_players(tx.clone());
    }
    let pal = cfg.palette();
    let (fam, size) = cfg.font_parts();
    let f = Fonts {
        title: Font::new(&format!("{fam} Bold {}", size + 1.0)),
        body: Font::new(&format!("{fam} {size}")),
        small: Font::new(&format!("{fam} {}", (size - 1.0).max(7.0))),
        glyph: Font::new(&format!("{fam} {}", size + 3.0)),
        big_glyph: Font::new(&format!("{fam} {}", size + 11.0)),
    };
    let mon = xc.primary_monitor();
    let start_y = if cfg.bar.position == "bottom" { mon.y as i32 + 10 } else { mon.y as i32 + cfg.bar.height as i32 + 10 };
    let x0 = mon.x as i32 + (mon.w as i32 - W as i32) / 2;
    let media_timeout = Duration::from_secs(default_timeout as u64 + 3);

    let mut pops: Vec<Popup> = vec![];
    let mut last_track: Option<Track> = None;
    loop {
        // wake for the soonest expiry, or 5×/s while a countdown line is visible
        let soonest = pops.iter().filter_map(|p| p.deadline).min();
        let wait = soonest.map(|d| d.saturating_duration_since(Instant::now()).min(Duration::from_millis(200)));
        let msg = match wait {
            Some(w) => match rx.recv_timeout(w) {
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
                let expired: Vec<u32> = pops.iter().filter(|p| p.deadline.map(|d| d <= now).unwrap_or(false)).map(|p| p.kind.id()).collect();
                for id in &expired {
                    close(&xc, &conn, &mut pops, *id, 1);
                }
                if !expired.is_empty() {
                    relayout = true;
                } else {
                    for p in pops.iter().filter(|p| p.deadline.is_some()) {
                        draw(&xc, p, &pal, &f)?;
                    }
                }
            }
            Some(Cmd::Show(n)) => {
                // nothing over the lock screen (it would show for a moment before the lock
                // raises itself again); it's kept in the history as missed
                if (dnd() && n.urgency < 2) || locked() {
                    continue;
                }
                let pic = n.image.as_ref().and_then(|p| icons::from_rgba_rows(&p.data, p.w, p.h, p.rowstride, p.channels)).or_else(|| {
                    let name = n.icon.clone()?;
                    let path = icons::lookup(&name, 48, &icons::current_theme())?;
                    icons::load(&path, 48).or_else(|| load_raster(&path))
                });
                let kind = Kind::Note(n);
                upsert(&xc, &mut pops, kind, pic, &f, x0, start_y)?;
                relayout = true;
            }
            Some(Cmd::Media(None)) => {
                // player gone
                close(&xc, &conn, &mut pops, MEDIA_ID, 3);
                last_track = None;
                relayout = true;
            }
            Some(Cmd::Media(Some(t))) => {
                let same_song = last_track.as_ref().map(|l| l.title == t.title && l.artist == t.artist && l.player == t.player).unwrap_or(false);
                let started = last_track.as_ref().map(|l| !l.playing && t.playing).unwrap_or(t.playing);
                let visible = pops.iter().any(|p| p.kind.id() == MEDIA_ID);
                last_track = Some(t.clone());
                if ((!same_song && t.playing) || started) && !dnd() && !locked() {
                    let pic = cover(&t.art);
                    upsert(&xc, &mut pops, Kind::Media(t), pic, &f, x0, start_y)?;
                    if let Some(p) = pops.iter_mut().find(|p| p.kind.id() == MEDIA_ID) {
                        p.total = Some(media_timeout);
                        p.left = Some(media_timeout);
                        p.deadline = if p.hovered { None } else { Some(Instant::now() + media_timeout) };
                    }
                    relayout = true;
                } else if visible {
                    // play/pause toggled while the card is up: update it in place
                    if let Some(p) = pops.iter_mut().find(|p| p.kind.id() == MEDIA_ID) {
                        p.kind = Kind::Media(t);
                        draw(&xc, p, &pal, &f)?;
                    }
                }
            }
            Some(Cmd::Close(id)) => {
                close(&xc, &conn, &mut pops, id, 3);
                relayout = true;
            }
            Some(Cmd::X(Event::Expose(e))) => {
                if let Some(p) = pops.iter().find(|p| p.win == e.window) {
                    draw(&xc, p, &pal, &f)?;
                }
            }
            Some(Cmd::X(Event::EnterNotify(e))) => {
                if let Some(p) = pops.iter_mut().find(|p| p.win == e.event) {
                    p.hovered = true;
                    if let Some(d) = p.deadline.take() {
                        p.left = Some(d.saturating_duration_since(Instant::now()));
                    }
                    draw(&xc, p, &pal, &f)?;
                }
            }
            Some(Cmd::X(Event::LeaveNotify(e))) => {
                if let Some(p) = pops.iter_mut().find(|p| p.win == e.event) {
                    p.hovered = false;
                    p.mouse = None;
                    if let (Some(l), Some(t)) = (p.left, p.total) {
                        // give at least a couple of seconds after you move away
                        let l = l.max(Duration::from_secs(2)).min(t);
                        p.left = Some(l);
                        p.deadline = Some(Instant::now() + l);
                    }
                    draw(&xc, p, &pal, &f)?;
                }
            }
            Some(Cmd::X(Event::MotionNotify(e))) => {
                if let Some(p) = pops.iter_mut().find(|p| p.win == e.event) {
                    let m = (e.event_x as f64, e.event_y as f64);
                    // repaint only when the pointer moves onto another button (or off one)
                    let before = button_at(p.win, p.mouse);
                    p.mouse = Some(m);
                    if button_at(p.win, p.mouse) != before {
                        draw(&xc, p, &pal, &f)?;
                    }
                }
            }
            Some(Cmd::X(Event::ButtonPress(e))) => {
                if e.detail == 3 {
                    let ids: Vec<u32> = pops.iter().map(|p| p.kind.id()).collect();
                    for id in ids {
                        close(&xc, &conn, &mut pops, id, 2);
                    }
                    relayout = true;
                } else if let Some(p) = pops.iter().find(|p| p.win == e.event) {
                    let id = p.kind.id();
                    let (bx, by) = (e.event_x as f64, e.event_y as f64);
                    let btn = BUTTONS.with(|b| {
                        b.borrow().get(&p.win).and_then(|v| v.iter().find(|(x, y, w, h, _)| bx >= *x && bx < x + w && by >= *y && by < y + h).map(|b| b.4.clone()))
                    });
                    let player = match &p.kind {
                        Kind::Media(t) => t.player.clone(),
                        _ => String::new(),
                    };
                    let default = matches!(&p.kind, Kind::Note(n) if n.actions.iter().any(|(k, _)| k == "default"));
                    match btn {
                        Some(Btn::Player(cmd)) => {
                            sys::spawn(&format!("playerctl -p '{}' {cmd}", player.replace('\'', "")));
                        }
                        Some(Btn::Action(key)) => {
                            let _ = conn.emit_signal(None::<&str>, PATH, IFACE, "ActionInvoked", &(id, key.as_str()));
                            close(&xc, &conn, &mut pops, id, 2);
                            relayout = true;
                        }
                        Some(Btn::Close) => {
                            close(&xc, &conn, &mut pops, id, 2);
                            relayout = true;
                        }
                        None => {
                            if default {
                                let _ = conn.emit_signal(None::<&str>, PATH, IFACE, "ActionInvoked", &(id, "default"));
                            }
                            close(&xc, &conn, &mut pops, id, 2);
                            relayout = true;
                        }
                    }
                }
            }
            Some(Cmd::X(_)) => {}
        }
        if relayout {
            let mut y = start_y;
            for p in &pops {
                xc.conn.configure_window(p.win, &ConfigureWindowAux::new().x(x0).y(y).stack_mode(StackMode::ABOVE))?;
                xc.conn.map_window(p.win)?;
                draw(&xc, p, &pal, &f)?;
                y += p.h as i32 + 8;
            }
            xc.conn.flush()?;
        }
    }
    Ok(())
}

/// Create or replace the popup for this id (media card always sits on top).
fn upsert(xc: &Xc, pops: &mut Vec<Popup>, kind: Kind, pic: Option<cairo::ImageSurface>, f: &Fonts, x0: i32, y0: i32) -> Res<()> {
    let id = kind.id();
    let h = height(f, &kind);
    let total = match &kind {
        Kind::Note(n) => n.timeout,
        Kind::Media(_) => None,
    };
    if let Some(i) = pops.iter().position(|p| p.kind.id() == id) {
        let p = &mut pops[i];
        if p.h != h {
            xc.conn.configure_window(p.win, &ConfigureWindowAux::new().height(h as u32))?;
            let _ = xc.round_corners(p.win, W, h, 12);
            p.h = h;
        }
        p.kind = kind;
        p.pic = pic;
        p.total = total;
        p.left = total;
        p.deadline = if p.hovered { None } else { total.map(|t| Instant::now() + t) };
        p.shown_at = Local::now().format("%H:%M").to_string();
        return Ok(());
    }
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(
        xc.depth,
        win,
        xc.root,
        x0 as i16,
        y0 as i16,
        W,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        xc.visual,
        &CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0)
            .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::ENTER_WINDOW | EventMask::LEAVE_WINDOW | EventMask::POINTER_MOTION),
    )?;
    xc.set_title(win, "dusk notification", "dusk-notify")?;
    let _ = xc.round_corners(win, W, h, 12);
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    let popup = Popup {
        kind,
        win,
        gc,
        h,
        shown_at: Local::now().format("%H:%M").to_string(),
        total,
        left: total,
        deadline: total.map(|t| Instant::now() + t),
        hovered: false,
        mouse: None,
        pic,
    };
    if id == MEDIA_ID {
        pops.insert(0, popup);
    } else {
        let at = if pops.first().map(|p| p.kind.id() == MEDIA_ID).unwrap_or(false) { 1 } else { 0 };
        pops.insert(at, popup);
    }
    while pops.len() > 5 {
        let p = pops.pop().unwrap();
        let _ = xc.conn.destroy_window(p.win);
    }
    Ok(())
}

fn close(xc: &Xc, conn: &zbus::blocking::Connection, pops: &mut Vec<Popup>, id: u32, reason: u32) {
    if let Some(i) = pops.iter().position(|p| p.kind.id() == id) {
        let p = pops.remove(i);
        let _ = xc.conn.destroy_window(p.win);
        let _ = xc.conn.flush();
        BUTTONS.with(|b| b.borrow_mut().remove(&p.win));
        if id != MEDIA_ID {
            let _ = conn.emit_signal(None::<&str>, PATH, IFACE, "NotificationClosed", &(id, reason));
        }
    }
}

// ---------------------------------------------------------------- media

fn follow_players(tx: Sender<Cmd>) {
    std::thread::spawn(move || loop {
        let child = std::process::Command::new("playerctl")
            .args(["metadata", "--follow", "--format", "{{playerName}}\t{{status}}\t{{artist}}\t{{title}}\t{{album}}\t{{mpris:artUrl}}"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut c) = child else { return };
        if let Some(out) = c.stdout.take() {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let f: Vec<&str> = line.split('\t').collect();
                let get = |i: usize| f.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
                let t = Track { player: get(0), playing: get(1) == "Playing", artist: get(2), title: get(3), album: get(4), art: get(5) };
                let gone = t.player.is_empty() || get(1) == "Stopped" || (t.title.is_empty() && t.artist.is_empty());
                if tx.send(Cmd::Media(if gone { None } else { Some(t) })).is_err() {
                    return;
                }
            }
        }
        let _ = c.wait();
        std::thread::sleep(Duration::from_secs(2));
    });
}

/// Album art from an MPRIS artUrl (file:// directly, http(s) downloaded once into the cache).
fn cover(url: &str) -> Option<cairo::ImageSurface> {
    if url.is_empty() {
        return None;
    }
    let path = if let Some(p) = url.strip_prefix("file://") {
        std::path::PathBuf::from(percent_decode(p))
    } else if url.starts_with("http") {
        let dir = sys::cache_dir().join("covers");
        let _ = std::fs::create_dir_all(&dir);
        let name: String = url.chars().filter(|c| c.is_ascii_alphanumeric()).rev().take(48).collect();
        let p = dir.join(name);
        if !p.exists() && !sys::run_ok("curl", &["-sfL", "--max-time", "4", "-o", p.to_str()?, url]) {
            return None;
        }
        p
    } else {
        return None;
    };
    load_raster(&path)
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

/// JPEG/PNG via the image crate, scaled to fit 128 px.
fn load_raster(p: &std::path::Path) -> Option<cairo::ImageSurface> {
    let img = image::open(p).ok()?.thumbnail(128, 128).to_rgba8();
    icons::from_rgba_rows(img.as_raw(), img.width(), img.height(), img.width() as usize * 4, 4)
}

// ---------------------------------------------------------------- layout & drawing

fn layout(f: &Font, markup: &str, width: f64, max_lines: i32) -> pango::Layout {
    let surf = x::new_surface(4, 4);
    let cr = cairo::Context::new(&surf).expect("cairo");
    layout_on(&cr, f, markup, width, max_lines)
}

fn layout_on(cr: &cairo::Context, f: &Font, markup: &str, width: f64, max_lines: i32) -> pango::Layout {
    let l = pangocairo::functions::create_layout(cr);
    l.set_font_description(Some(&f.desc));
    l.set_width((width * pango::SCALE as f64) as i32);
    l.set_wrap(pango::WrapMode::WordChar);
    l.set_height(-max_lines);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_markup(markup);
    l
}

// Layout: a card with the app's icon in a rounded tile, then "app · time", the title and the
// body; action buttons under it; a small close button in the corner; a thin countdown line.
const PAD: f64 = 14.0;
const TILE: f64 = 40.0;
const CLOSE: f64 = 22.0;
const COVER: f64 = 80.0;
const ACTION_H: f64 = 28.0;

fn text_x() -> f64 {
    PAD + TILE + 12.0
}

fn text_w() -> f64 {
    W as f64 - text_x() - PAD
}

fn height(f: &Fonts, k: &Kind) -> u16 {
    match k {
        Kind::Media(_) => (PAD * 2.0 + COVER) as u16,
        Kind::Note(n) => {
            let body = sanitize_markup(n.body.trim());
            let body_h = if body.is_empty() { 0.0 } else { layout(&f.body, &body, text_w(), 4).pixel_size().1 as f64 + 4.0 };
            let actions = n.actions.iter().any(|(k, _)| k != "default");
            let h = PAD + 38.0 + body_h + if actions { ACTION_H + 10.0 } else { 0.0 } + PAD;
            h.max(PAD * 2.0 + TILE) as u16
        }
    }
}

/// `pic` scaled to cover a `size` square at (x, y) with rounded corners.
fn picture(cr: &cairo::Context, pic: &cairo::ImageSurface, x0: f64, y0: f64, size: f64, rad: f64) -> Res<()> {
    let s = (size / pic.width() as f64).max(size / pic.height() as f64);
    cr.save()?;
    x::rounded(cr, x0, y0, size, size, rad);
    cr.clip();
    cr.translate(x0 + size / 2.0 - pic.width() as f64 * s / 2.0, y0 + size / 2.0 - pic.height() as f64 * s / 2.0);
    cr.scale(s, s);
    cr.set_source_surface(pic, 0.0, 0.0)?;
    cr.source().set_filter(cairo::Filter::Good);
    cr.paint()?;
    cr.restore()?;
    Ok(())
}

fn circle(cr: &cairo::Context, cx: f64, cy: f64, r: f64, c: Rgb) {
    x::set(cr, c);
    cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();
}

fn draw(xc: &Xc, p: &Popup, pal: &Palette, f: &Fonts) -> Res<()> {
    let (w, h) = (W as f64, p.h as f64);
    let surf = x::new_surface(W, p.h);
    let mut buttons = vec![];
    {
        let cr = cairo::Context::new(&surf)?;
        let critical = matches!(&p.kind, Kind::Note(n) if n.urgency >= 2);
        let accent: Rgb = if critical { pal.red } else { pal.accent };
        // card with a 1.5 px border: accent-tinted under the pointer, red when critical
        x::panel_bg(&cr, w, h, pal.base, pal.base);
        let border = if critical { pal.red.mix(pal.base, 0.3) } else if p.hovered { accent.mix(pal.base, 0.45) } else { pal.surface1 };
        x::set(&cr, border);
        cr.set_line_width(1.5);
        x::rounded(&cr, 0.75, 0.75, w - 1.5, h - 1.5, 12.0);
        cr.stroke()?;

        // close: a faint × that becomes a button under the pointer
        let cb = (w - PAD - CLOSE + 4.0, PAD - 4.0, CLOSE, CLOSE);
        let close_hot = hot(p.mouse, cb);
        if close_hot {
            circle(&cr, cb.0 + CLOSE / 2.0, cb.1 + CLOSE / 2.0, CLOSE / 2.0, pal.surface1);
        }
        if p.hovered || close_hot {
            let (cw, _) = f.body.measure(&cr, "\u{f0156}");
            f.body.draw(&cr, "\u{f0156}", cb.0 + (CLOSE - cw) / 2.0, cb.1 + CLOSE / 2.0, if close_hot { pal.text } else { pal.overlay1 });
        }
        buttons.push((cb.0, cb.1, cb.2, cb.3, Btn::Close));

        let tx = text_x();
        match &p.kind {
            Kind::Note(n) => {
                // icon tile: the app's picture, or a bell on a tint of the accent
                let (ix, iy) = (PAD, PAD);
                match &p.pic {
                    Some(pic) => {
                        fill_rounded(&cr, ix, iy, TILE, TILE, 10.0, pal.surface0);
                        picture(&cr, pic, ix + 4.0, iy + 4.0, TILE - 8.0, 7.0)?;
                    }
                    None => {
                        fill_rounded(&cr, ix, iy, TILE, TILE, 10.0, accent.mix(pal.base, 0.8));
                        let g = if critical { "\u{f0026}" } else { "\u{f009a}" };
                        let (gw, _) = f.glyph.measure(&cr, g);
                        f.glyph.draw(&cr, g, ix + (TILE - gw) / 2.0, iy + TILE / 2.0, accent);
                    }
                }
                // app · time, then the title
                let meta = if n.app.is_empty() { p.shown_at.clone() } else { format!("{} · {}", n.app, p.shown_at) };
                f.small.draw_clipped(&cr, &meta, tx, PAD + 7.0, text_w() - CLOSE, if critical { pal.red } else { pal.overlay1 });
                let title = if n.summary.is_empty() { n.app.clone() } else { n.summary.clone() };
                f.title.draw_clipped(&cr, &title, tx, PAD + 26.0, text_w(), pal.text);
                let mut y = PAD + 38.0;
                let body = sanitize_markup(n.body.trim());
                if !body.is_empty() {
                    let l = layout_on(&cr, &f.body, &body, text_w(), 4);
                    x::set(&cr, pal.subtext0);
                    cr.move_to(tx, y);
                    pangocairo::functions::show_layout(&cr, &l);
                    y += l.pixel_size().1 as f64 + 4.0;
                }
                // actions: soft buttons that fill with the accent under the pointer
                let mut bx = tx;
                y += 10.0;
                for (key, label) in n.actions.iter().filter(|(k, _)| k != "default").take(3) {
                    let (lw, _) = f.small.measure(&cr, label);
                    let bw = (lw + 28.0).max(64.0);
                    let on = hot(p.mouse, (bx, y, bw, ACTION_H));
                    fill_rounded(&cr, bx, y, bw, ACTION_H, 8.0, if on { accent } else { pal.surface0 });
                    f.small.draw(&cr, label, bx + (bw - lw) / 2.0, y + ACTION_H / 2.0, if on { pal.base } else { pal.text });
                    buttons.push((bx, y, bw, ACTION_H, Btn::Action(key.clone())));
                    bx += bw + 6.0;
                }
            }
            Kind::Media(t) => {
                // cover art (or a note on a tint), then what's playing and the controls
                match &p.pic {
                    Some(pic) => picture(&cr, pic, PAD, PAD, COVER, 10.0)?,
                    None => {
                        fill_rounded(&cr, PAD, PAD, COVER, COVER, 10.0, accent.mix(pal.base, 0.8));
                        let g = "\u{f075a}";
                        let (gw, _) = f.big_glyph.measure(&cr, g);
                        f.big_glyph.draw(&cr, g, PAD + (COVER - gw) / 2.0, PAD + COVER / 2.0, accent);
                    }
                }
                let mx = PAD + COVER + 14.0;
                let mw = w - mx - PAD;
                let player = t.player.split('.').next().unwrap_or("").to_string();
                let state = if t.playing { "Now playing" } else { "Paused" };
                let meta = if player.is_empty() { state.to_string() } else { format!("{state} · {player}") };
                f.small.draw_clipped(&cr, &meta, mx, PAD + 7.0, mw - CLOSE, if t.playing { accent } else { pal.overlay1 });
                f.title.draw_clipped(&cr, &t.title, mx, PAD + 26.0, mw, pal.text);
                let sub = match (t.artist.is_empty(), t.album.is_empty()) {
                    (false, false) => format!("{} — {}", t.artist, t.album),
                    (false, true) => t.artist.clone(),
                    (true, false) => t.album.clone(),
                    _ => String::new(),
                };
                f.body.draw_clipped(&cr, &sub, mx, PAD + 44.0, mw, pal.subtext0);
                // ⏮ ⏯ ⏭ as round buttons; play/pause the big accent one
                let cy = PAD + COVER - 14.0;
                let btns = [("\u{f04ae}", "previous", 13.0), (if t.playing { "\u{f03e4}" } else { "\u{f040a}" }, "play-pause", 15.0), ("\u{f04ad}", "next", 13.0)];
                let mut bx = mx;
                for (g, cmd, r) in btns {
                    let mid = cmd == "play-pause";
                    let hit = (bx, cy - r, r * 2.0, r * 2.0);
                    let on = hot(p.mouse, hit);
                    let bg = match (mid, on) {
                        (true, true) => accent.mix(pal.text, 0.25),
                        (true, false) => accent,
                        (false, true) => pal.surface1,
                        (false, false) => pal.surface0,
                    };
                    circle(&cr, bx + r, cy, r, bg);
                    let (gw, _) = f.glyph.measure(&cr, g);
                    f.glyph.draw(&cr, g, bx + r - gw / 2.0, cy, if mid { pal.base } else { pal.text });
                    buttons.push((hit.0, hit.1, hit.2, hit.3, Btn::Player(cmd)));
                    bx += r * 2.0 + 8.0;
                }
            }
        }

        // countdown: a thin line along the bottom edge (paused while hovered)
        if let (Some(total), false) = (p.total, p.hovered) {
            let left = p.deadline.map(|d| d.saturating_duration_since(Instant::now())).unwrap_or(total);
            let frac = (left.as_secs_f64() / total.as_secs_f64().max(0.01)).clamp(0.0, 1.0);
            cr.save()?;
            x::rounded(&cr, 1.5, 1.5, w - 3.0, h - 3.0, 11.0);
            cr.clip();
            x::set(&cr, accent.mix(pal.base, 0.45));
            cr.rectangle(0.0, h - 3.5, w * frac, 2.0);
            cr.fill()?;
            cr.restore()?;
        }
    }
    // remember hit areas (draw only has &Popup; store through interior copy)
    BUTTONS.with(|b| b.borrow_mut().insert(p.win, buttons));
    xc.put_surface(p.win, p.gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// Is the pointer `m` inside (x, y, w, h)?
fn hot(m: Option<(f64, f64)>, (x, y, w, h): (f64, f64, f64, f64)) -> bool {
    m.is_some_and(|(mx, my)| mx >= x && mx < x + w && my >= y && my < y + h)
}

/// Which of the popup's buttons is under the pointer (its index), if any.
fn button_at(win: Window, m: Option<(f64, f64)>) -> Option<usize> {
    BUTTONS.with(|b| b.borrow().get(&win).and_then(|v| v.iter().position(|(x, y, w, h, _)| hot(m, (*x, *y, *w, *h)))))
}

thread_local! {
    static BUTTONS: std::cell::RefCell<HashMap<Window, Vec<(f64, f64, f64, f64, Btn)>>> = Default::default();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markup() {
        assert_eq!(sanitize_markup("<b>Hi</b> &amp; <a href='x'>bye</a> 1<2"), "<b>Hi</b> &amp; bye 1&lt;2");
        assert_eq!(percent_decode("/tmp/a%20b.png"), "/tmp/a b.png");
    }
}

/// The session bus on our own socket (see dusk_core::sys::bus_socket: no thread left waking).
fn session_builder<'a>() -> zbus::Result<zbus::blocking::connection::Builder<'a>> {
    match dusk_core::sys::bus_socket(false) {
        Ok(s) => Ok(zbus::blocking::connection::Builder::async_io_unix_stream(s)),
        Err(_) => zbus::blocking::connection::Builder::session(),
    }
}
