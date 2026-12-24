//! dusk-notify — notification popups + a "now playing" card.
//!
//! * Implements org.freedesktop.Notifications: app icons (from your icon theme), pictures
//!   apps attach (album art, avatars), bold/italic text, action buttons.
//! * Popups stack at the top centre under the bar. Hovering pauses the countdown (the thin
//!   line at the bottom); click to dismiss (and trigger the app's default action);
//!   right-click dismisses everything. Critical ones stay until clicked.
//! * Keys: popups never take the keyboard by themselves. `dusk-notify focus` (mod+g) hands it
//!   to the newest one that asks something: Enter presses the lit button, h l choose, y n
//!   accept / decline, j k the next popup, x closes it, Esc lets go.
//! * Media: follows MPRIS players (browsers, Spotify, mpv…) with `playerctl`. When a new track
//!   plays (not the same one after a pause), a card with cover art and ⏮ ⏯ ⏭ buttons appears,
//!   with a line for what was paused for it.
//! * Do-Not-Disturb (Settings → Panels & alerts) hides everything except critical ones.
//! * History: every notification (also the ones Do-Not-Disturb hid) goes to
//!   ~/.cache/dusk/notes for `dusk-pick notes` (mod+g with nothing on screen). Apps can opt out with the
//!   "transient" hint; Settings → Panels & alerts turns it off.
//!
//! Idle cost: zero wake-ups — it sleeps until a message, a player change or an expiry.

use chrono::Local;
use dusk_core::ui::{self, BtnKind, Kit};
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::theme::{Palette, Rgb};
use dusk_core::{glyphs, icons, sys, Config};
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
const KEYS_PATH: &str = "/org/dusk/Notify";
const KEYS_IFACE: &str = "org.dusk.Notify";
/// The keyboard is let go after this long without a key: the lock screen can't lock while
/// something else holds it.
const KEYS_IDLE: Duration = Duration::from_secs(15);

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
    /// The app asked for no sound (the `suppress-sound` hint).
    quiet: bool,
    /// Something's wrong: it has its own sound.
    alert: bool,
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
    /// Hand the keyboard to a popup (mod+g).
    Focus,
    X(Event),
}

/// `dusk-notify focus` asks the running one through this.
struct Keys(std::sync::Mutex<Sender<Cmd>>);

#[zbus::interface(name = "org.dusk.Notify")]
impl Keys {
    fn focus(&self) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send(Cmd::Focus);
        }
    }
}

/// The popup that has the keyboard, and which of its buttons is lit.
struct Focus {
    id: u32,
    sel: usize,
    until: Instant,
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
                missed: (urgency < 2 && dnd()) || sys::locked(),
                app: app_name.clone(),
                summary: summary.clone(),
                body: body.clone(),
                icon: icon.clone().unwrap_or_default(),
                key: hint_str(&hints, "x-dusk-key").unwrap_or_default(),
                got: hint_str(&hints, "x-dusk-received").and_then(|s| dusk_core::notes::Received::decode(&s)),
            };
            let _ = dusk_core::notes::append(&sys::cache_dir().join("notes"), &n);
        }
        let quiet = hints.get("suppress-sound").and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
        let alert = is_alert(urgency, icon.as_deref(), hint_str(&hints, "sound-name").as_deref());
        let actions = actions.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].clone(), c[1].clone())).collect();
        let _ = self.tx.send(Cmd::Show(Box::new(Note { id, app: app_name, summary, body, urgency, timeout, actions, icon, image, quiet, alert })));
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

/// Something's wrong: it's urgent, or its icon or `sound-name` (names from the freedesktop
/// specs) says so.
fn is_alert(urgency: u8, icon: Option<&str>, sound: Option<&str>) -> bool {
    const NAMES: [&str; 7] = ["dialog-error", "dialog-warning", "battery-caution", "battery-low", "battery-empty", "power-unplug", "device-removed"];
    urgency >= 2 || [icon, sound].into_iter().flatten().any(|n| NAMES.iter().any(|a| n.starts_with(a)))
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

enum Kind {
    Note(Box<Note>),
    /// What's playing, and what was paused for it.
    Media(Track, Option<Track>),
}

impl Kind {
    fn id(&self) -> u32 {
        match self {
            Kind::Note(n) => n.id,
            Kind::Media(..) => MEDIA_ID,
        }
    }
}

#[derive(Clone)]
enum Btn {
    Action(String),
    Player(&'static str),
    /// Play the one that was paused.
    Rest,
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
    /// It has the keyboard: which of its buttons is lit.
    sel: Option<usize>,
    pic: Option<cairo::ImageSurface>,
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("focus") {
        let asked = session_builder().and_then(|b| b.build()).and_then(|c| c.call_method(Some(IFACE), KEYS_PATH, Some(KEYS_IFACE), "Focus", &()).map(|_| ()));
        if let Err(e) = asked {
            // notifications are off: the history is all there is
            eprintln!("dusk-notify: couldn't reach the running dusk-notify: {e}");
            sys::spawn("dusk-pick notes");
        }
        return;
    }
    if let Err(e) = run() {
        eprintln!("dusk-notify: {e}");
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    sys::replace_previous_instance("dusk-notify");
    let cfg = Config::load();
    x::comfort(&cfg);
    let (tx, rx) = channel::<Cmd>();
    let next = Arc::new(AtomicU32::new(1));
    let default_timeout = cfg.panels.notify_timeout.max(1);
    let (history, sid) = (cfg.panels.notify_history, now_ms());
    // The instance we just replaced may still hold the bus name for a moment.
    let mut conn = None;
    for _ in 0..30 {
        let server = Server { tx: tx.clone(), next: next.clone(), default_timeout, history, sid };
        let keys = Keys(std::sync::Mutex::new(tx.clone()));
        match session_builder()?.name(IFACE)?.serve_at(PATH, server)?.serve_at(KEYS_PATH, keys)?.build() {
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
    let k = Kit::new(&cfg);
    let mon = xc.primary_monitor();
    let start_y = if cfg.bar.position == "bottom" { mon.y as i32 + 10 } else { mon.y as i32 + x::units(cfg.bar_px()).ceil() as i32 + 10 };
    let x0 = mon.x as i32 + (mon.w as i32 - W as i32) / 2;
    let media_timeout = Duration::from_secs(default_timeout as u64 + 3);

    let mut pops: Vec<Popup> = vec![];
    // the last song each player played
    let mut heard: HashMap<String, (String, String)> = HashMap::new();
    // the player that started last, and the one that played before it
    let (mut current, mut before) = (String::new(), String::new());
    let mut focus: Option<Focus> = None;
    let mut keymap = Keymap::load(&xc)?;
    loop {
        // wake for the soonest expiry, or 5×/s while a countdown line is visible
        let soonest = pops.iter().filter_map(|p| p.deadline).min();
        let wait = soonest.map(|d| d.saturating_duration_since(Instant::now()).min(Duration::from_millis(200)));
        let wait = match &focus {
            Some(f) => {
                let left = f.until.saturating_duration_since(Instant::now());
                Some(wait.map_or(left, |w| w.min(left)))
            }
            None => wait,
        };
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
                        draw(&xc, p, &k)?;
                    }
                }
            }
            Some(Cmd::Show(n)) => {
                // nothing over the lock screen (it would show for a moment before the lock
                // raises itself again); it's kept in the history as missed
                if (dnd() && n.urgency < 2) || sys::locked() {
                    continue;
                }
                let pic = n.image.as_ref().and_then(|p| icons::from_rgba_rows(&p.data, p.w, p.h, p.rowstride, p.channels)).or_else(|| {
                    let name = n.icon.clone()?;
                    if power_glyph(&name, &k.p).is_some() {
                        return None;
                    }
                    let path = icons::lookup(&name, 48, &icons::current_theme())?;
                    icons::load(&path, 48).or_else(|| load_raster(&path))
                });
                // once per notification: not again for each update of it (a progress bar), unless
                // that one says it went wrong
                let shown = pops.iter().find_map(|p| match &p.kind {
                    Kind::Note(o) if o.id == n.id => Some(o.alert),
                    _ => None,
                });
                match (shown, n.alert) {
                    _ if n.quiet => {}
                    (None | Some(false), true) => dusk_core::volume::alert_sound(),
                    (None, false) => dusk_core::volume::note_sound(),
                    _ => {}
                }
                let kind = Kind::Note(n);
                upsert(&xc, &mut pops, kind, pic, &k, x0, start_y)?;
                relayout = true;
            }
            Some(Cmd::Focus) => {
                // the newest one that asks something, or else the newest, or else the music
                let asks = |p: &&Popup| matches!(&p.kind, Kind::Note(n) if n.actions.iter().any(|(k, _)| k != "default"));
                let note = |p: &&Popup| matches!(p.kind, Kind::Note(_));
                let to = pops.iter().find(asks).or_else(|| pops.iter().find(note)).or(pops.first()).map(|p| p.kind.id());
                if let Some(id) = to {
                    keymap = Keymap::load(&xc)?;
                    take_keys(&xc, &mut pops, &mut focus, id)?;
                    relayout = true;
                } else {
                    // nothing on screen to answer: the history
                    sys::spawn("dusk-pick notes");
                }
            }
            Some(Cmd::X(Event::KeyPress(e))) if focus.is_some() => {
                let (id, sel) = focus.as_ref().map(|f| (f.id, f.sel)).unwrap_or_default();
                let (key, ctrl) = keymap.lookup(e.detail, e.state);
                let btns = buttons_of(&pops, id);
                if let Some(f) = focus.as_mut() {
                    f.until = Instant::now() + KEYS_IDLE;
                }
                let held = e.state.intersects(KeyButMask::MOD1 | KeyButMask::MOD4);
                // what to press (None: the popup itself, as a click on it)
                let mut press: Option<Option<Btn>> = None;
                let mut step = 0i32;
                match (key, ctrl) {
                    (Key::Escape | Key::Char('q'), false) | (Key::Char('[' | 'c'), true) => let_go(&xc, &mut pops, &mut focus)?,
                    // mod+g again
                    (Key::Char('g'), false) if held => let_go(&xc, &mut pops, &mut focus)?,
                    _ if held || ctrl => {}
                    (Key::Enter | Key::Char(' '), _) => press = Some(btns.get(sel).cloned()),
                    (Key::Char(c @ '1'..='9'), _) => press = btns.get(c as usize - '1' as usize).cloned().map(Some),
                    (Key::Char(c @ ('y' | 'n')), _) => press = answer(&pops, id, c == 'y').map(|key| Some(Btn::Action(key))),
                    (Key::Char('x') | Key::Delete, _) => press = Some(Some(Btn::Close)),
                    (Key::Char('h') | Key::Left, _) => step = -1,
                    (Key::Char('l') | Key::Right | Key::Tab, _) => step = 1,
                    (Key::Char(c @ ('j' | 'k')), _) => {
                        move_focus(&xc, &mut pops, &mut focus, c == 'j')?;
                    }
                    (Key::Down, _) => move_focus(&xc, &mut pops, &mut focus, true)?,
                    (Key::Up, _) => move_focus(&xc, &mut pops, &mut focus, false)?,
                    _ => {}
                }
                if let (true, Some(f)) = (step != 0 && !btns.is_empty(), focus.as_mut()) {
                    f.sel = (sel as i32 + step).clamp(0, btns.len() as i32 - 1) as usize;
                }
                if let Some(b) = press {
                    let at = pops.iter().position(|p| p.kind.id() == id).unwrap_or(0);
                    let closing = matches!(b, Some(Btn::Close));
                    act(&xc, &conn, &mut pops, id, b);
                    // closed with x: on to the one that took its place
                    if closing && !pops.is_empty() {
                        let next = pops[at.min(pops.len() - 1)].kind.id();
                        take_keys(&xc, &mut pops, &mut focus, next)?;
                    }
                }
                relayout = true;
            }
            Some(Cmd::Media(None)) => {
                // player gone
                close(&xc, &conn, &mut pops, MEDIA_ID, 3);
                relayout = true;
            }
            Some(Cmd::Media(Some(t))) => {
                if t.playing && t.player != current {
                    before = std::mem::replace(&mut current, t.player.clone());
                }
                if new_song(&mut heard, &t) && !dnd() && !sys::locked() {
                    let pic = cover(&t.art);
                    let rest = pops.iter().find_map(|p| match &p.kind {
                        Kind::Media(on, rest) if on.player == t.player => rest.clone(),
                        _ => None,
                    });
                    upsert(&xc, &mut pops, Kind::Media(t, rest), pic, &k, x0, start_y)?;
                    if let Some(p) = pops.iter_mut().find(|p| p.kind.id() == MEDIA_ID) {
                        p.total = Some(media_timeout);
                        p.left = Some(media_timeout);
                        p.deadline = if p.hovered || p.sel.is_some() { None } else { Some(Instant::now() + media_timeout) };
                    }
                    relayout = true;
                } else if let Some(p) = pops.iter_mut().find(|p| p.kind.id() == MEDIA_ID) {
                    if let Kind::Media(on, rest) = &mut p.kind {
                        let art = on.art.clone();
                        update_card(on, rest, t, &before);
                        if on.art != art {
                            p.pic = cover(&on.art);
                        }
                    }
                    fit(&xc, p, &k)?;
                    relayout = true;
                }
            }
            Some(Cmd::Close(id)) => {
                close(&xc, &conn, &mut pops, id, 3);
                relayout = true;
            }
            Some(Cmd::X(Event::Expose(e))) => {
                if let Some(p) = pops.iter().find(|p| p.win == e.window) {
                    draw(&xc, p, &k)?;
                }
            }
            // (a grab makes such events too, without the pointer moving: not those)
            Some(Cmd::X(Event::EnterNotify(e))) if e.mode == NotifyMode::NORMAL => {
                if let Some(p) = pops.iter_mut().find(|p| p.win == e.event) {
                    p.hovered = true;
                    if let Some(d) = p.deadline.take() {
                        p.left = Some(d.saturating_duration_since(Instant::now()));
                    }
                    draw(&xc, p, &k)?;
                }
            }
            Some(Cmd::X(Event::LeaveNotify(e))) if e.mode == NotifyMode::NORMAL => {
                if let Some(p) = pops.iter_mut().find(|p| p.win == e.event) {
                    p.hovered = false;
                    p.mouse = None;
                    if let (Some(l), Some(t)) = (p.left, p.total) {
                        // give at least a couple of seconds after you move away
                        let l = l.max(Duration::from_secs(2)).min(t);
                        p.left = Some(l);
                        p.deadline = p.sel.is_none().then(|| Instant::now() + l);
                    }
                    draw(&xc, p, &k)?;
                }
            }
            Some(Cmd::X(Event::MotionNotify(e))) => {
                if let Some(p) = pops.iter_mut().find(|p| p.win == e.event) {
                    let m = (x::units(e.event_x as i32), x::units(e.event_y as i32));
                    // repaint only when the pointer moves onto another button (or off one)
                    let before = button_at(p.win, p.mouse);
                    p.mouse = Some(m);
                    if button_at(p.win, p.mouse) != before {
                        draw(&xc, p, &k)?;
                    }
                }
            }
            Some(Cmd::X(Event::ButtonPress(e))) => {
                let (bx, by) = (x::units(e.event_x as i32), x::units(e.event_y as i32));
                let on = pops.iter().find(|p| p.win == e.event && hot(Some((bx, by)), (0.0, 0.0, W as f64, p.h as f64))).map(|p| (p.kind.id(), p.win));
                match on {
                    // beside the popups, while one has the keyboard: let go
                    None => let_go(&xc, &mut pops, &mut focus)?,
                    Some(_) if e.detail == 3 => {
                        let ids: Vec<u32> = pops.iter().map(|p| p.kind.id()).collect();
                        for id in ids {
                            close(&xc, &conn, &mut pops, id, 2);
                        }
                    }
                    Some((id, win)) => {
                        let btn = BUTTONS.with(|b| b.borrow().get(&win).and_then(|v| v.iter().find(|(x, y, w, h, _)| hot(Some((bx, by)), (*x, *y, *w, *h))).map(|b| b.4.clone())));
                        act(&xc, &conn, &mut pops, id, btn);
                    }
                }
                relayout = true;
            }
            Some(Cmd::X(_)) => {}
        }
        // the popup with the keyboard is gone, or nothing was pressed for a while
        if focus.as_ref().is_some_and(|f| f.until <= Instant::now() || !pops.iter().any(|p| p.kind.id() == f.id)) {
            let_go(&xc, &mut pops, &mut focus)?;
            relayout = true;
        }
        for p in pops.iter_mut() {
            p.sel = focus.as_ref().filter(|f| f.id == p.kind.id()).map(|f| f.sel);
        }
        if relayout {
            let mut y = start_y;
            for p in &pops {
                xc.conn.configure_window(p.win, &ConfigureWindowAux::new().x(x::px(x0 as f64)).y(x::px(y as f64)).stack_mode(StackMode::ABOVE))?;
                xc.conn.map_window(p.win)?;
                draw(&xc, p, &k)?;
                y += p.h as i32 + 8;
            }
            xc.conn.flush()?;
        }
    }
    Ok(())
}
/// The buttons of a popup, without its close button.
fn buttons_of(pops: &[Popup], id: u32) -> Vec<Btn> {
    let Some(p) = pops.iter().find(|p| p.kind.id() == id) else { return vec![] };
    BUTTONS.with(|b| b.borrow().get(&p.win).map(|v| v.iter().map(|b| b.4.clone()).filter(|b| !matches!(b, Btn::Close)).collect()).unwrap_or_default())
}

/// What `y` or `n` presses: only on a popup with two answers, the second one a refusal
/// ("Accept", "Decline").
fn answer(pops: &[Popup], id: u32, yes: bool) -> Option<String> {
    let Kind::Note(n) = &pops.iter().find(|p| p.kind.id() == id)?.kind else { return None };
    yes_no(&n.actions).map(|(y, n)| if yes { y } else { n }.to_string())
}

fn yes_no(actions: &[(String, String)]) -> Option<(&str, &str)> {
    let mut a = actions.iter().filter(|(k, _)| k != "default");
    let (yes, no) = (a.next()?, a.next()?);
    let refuses = ["decline", "deny", "reject", "refuse", "cancel", "ignore", "dismiss", "no", "not now"].contains(&no.1.to_lowercase().as_str());
    (a.next().is_none() && refuses).then_some((yes.0.as_str(), no.0.as_str()))
}

/// Give the keyboard to the popup `id`; its countdown waits meanwhile.
fn take_keys(xc: &Xc, pops: &mut [Popup], focus: &mut Option<Focus>, id: u32) -> Res<()> {
    let Some(win) = pops.iter().find(|p| p.kind.id() == id).map(|p| p.win) else { return Ok(()) };
    // i3 holds the keyboard until mod+g is let go
    let mut got = false;
    for _ in 0..40 {
        if xc.try_grab(win)? {
            got = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if !got {
        xc.ungrab()?;
    }
    resume(pops, focus);
    if !got {
        return Ok(());
    }
    if let Some(p) = pops.iter_mut().find(|p| p.kind.id() == id) {
        if let Some(d) = p.deadline.take() {
            p.left = Some(d.saturating_duration_since(Instant::now()));
        }
        // music: play / pause is the one in the middle
        let sel = usize::from(id == MEDIA_ID);
        p.sel = Some(sel);
        *focus = Some(Focus { id, sel, until: Instant::now() + KEYS_IDLE });
    }
    Ok(())
}

/// The popup that had the keyboard counts down again.
fn resume(pops: &mut [Popup], focus: &mut Option<Focus>) {
    let Some(f) = focus.take() else { return };
    if let Some(p) = pops.iter_mut().find(|p| p.kind.id() == f.id) {
        p.sel = None;
        if let (Some(l), Some(t), false) = (p.left, p.total, p.hovered) {
            let l = l.max(Duration::from_secs(2)).min(t);
            p.left = Some(l);
            p.deadline = Some(Instant::now() + l);
        }
    }
}

fn let_go(xc: &Xc, pops: &mut [Popup], focus: &mut Option<Focus>) -> Res<()> {
    if focus.is_some() {
        xc.ungrab()?;
        resume(pops, focus);
    }
    Ok(())
}

/// The keyboard to the popup below (or above).
fn move_focus(xc: &Xc, pops: &mut [Popup], focus: &mut Option<Focus>, down: bool) -> Res<()> {
    let Some(at) = focus.as_ref().and_then(|f| pops.iter().position(|p| p.kind.id() == f.id)) else { return Ok(()) };
    let to = if down { (at + 1).min(pops.len() - 1) } else { at.saturating_sub(1) };
    if to != at {
        take_keys(xc, pops, focus, pops[to].kind.id())?;
    }
    Ok(())
}

/// Press a button of the popup `id` (None: the popup itself).
fn act(xc: &Xc, conn: &zbus::blocking::Connection, pops: &mut Vec<Popup>, id: u32, btn: Option<Btn>) {
    let Some(p) = pops.iter().find(|p| p.kind.id() == id) else { return };
    let invoke = |key: &str| {
        let _ = conn.emit_signal(None::<&str>, PATH, IFACE, "ActionInvoked", &(id, key));
    };
    match (btn, &p.kind) {
        (Some(Btn::Player(cmd)), Kind::Media(t, _)) => {
            sys::spawn(&format!("playerctl -p '{}' {cmd}", t.player.replace('\'', "")));
            return;
        }
        (Some(Btn::Rest), Kind::Media(_, Some(t))) => {
            sys::spawn(&format!("playerctl -p '{}' play", t.player.replace('\'', "")));
            return;
        }
        (Some(Btn::Action(key)), _) => invoke(&key),
        (None, Kind::Note(n)) if n.actions.iter().any(|(k, _)| k == "default") => invoke("default"),
        _ => {}
    }
    close(xc, conn, pops, id, 2);
}

/// Make the popup's window as high as what's in it.
fn fit(xc: &Xc, p: &mut Popup, k: &Kit) -> Res<()> {
    let h = height(k, &p.kind);
    if p.h != h {
        let (w_px, h_px) = (x::px(W as f64), x::px(h as f64));
        xc.conn.configure_window(p.win, &ConfigureWindowAux::new().height(h_px as u32))?;
        let _ = xc.round_corners(p.win, w_px as u16, h_px as u16, x::px(12.0) as u16);
        p.h = h;
    }
    Ok(())
}

/// Create or replace the popup for this id (media card always sits on top).
fn upsert(xc: &Xc, pops: &mut Vec<Popup>, kind: Kind, pic: Option<cairo::ImageSurface>, k: &Kit, x0: i32, y0: i32) -> Res<()> {
    let id = kind.id();
    let h = height(k, &kind);
    let total = match &kind {
        Kind::Note(n) => n.timeout,
        Kind::Media(..) => None,
    };
    if let Some(i) = pops.iter().position(|p| p.kind.id() == id) {
        let p = &mut pops[i];
        p.kind = kind;
        fit(xc, p, k)?;
        p.pic = pic;
        p.total = total;
        p.left = total;
        p.deadline = if p.hovered || p.sel.is_some() { None } else { total.map(|t| Instant::now() + t) };
        p.shown_at = Local::now().format("%H:%M").to_string();
        return Ok(());
    }
    let win = xc.conn.generate_id()?;
    let (w_px, h_px) = (x::px(W as f64) as u16, x::px(h as f64) as u16);
    xc.conn.create_window(
        xc.depth,
        win,
        xc.root,
        x::px(x0 as f64) as i16,
        x::px(y0 as f64) as i16,
        w_px,
        h_px,
        0,
        WindowClass::INPUT_OUTPUT,
        xc.visual,
        &CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0)
            .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::ENTER_WINDOW | EventMask::LEAVE_WINDOW | EventMask::POINTER_MOTION),
    )?;
    xc.set_title(win, "dusk notification", "dusk-notify")?;
    let _ = xc.round_corners(win, w_px, h_px, x::px(12.0) as u16);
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
        sel: None,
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
        let child = dusk_core::sys::dies_with_parent(&mut std::process::Command::new("playerctl"))
            .args(["metadata", "--follow", "--format", "{{playerInstance}}\t{{status}}\t{{artist}}\t{{title}}\t{{album}}\t{{mpris:artUrl}}"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut c) = child else { return };
        if let Some(out) = c.stdout.take() {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let f: Vec<&str> = line.split('\t').collect();
                let get = |i: usize| f.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
                let t = Track { player: get(0), playing: get(1) == "Playing" && on_bar(&get(0)), artist: get(2), title: get(3), album: get(4), art: get(5) };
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

/// Is `player` the one the bar shows? It gets a second to see that it started. If not, it's a
/// tab of a browser that shows up only because the bar is pausing them all.
fn on_bar(player: &str) -> bool {
    (0..20).any(|i| {
        std::thread::sleep(Duration::from_millis(if i == 0 { 0 } else { 50 }));
        std::fs::read_to_string(sys::player_file()).is_ok_and(|p| p.trim() == player)
    })
}

/// Does `t` play another song than the last one its player played? Pausing and playing the
/// same one isn't news.
fn new_song(heard: &mut HashMap<String, (String, String)>, t: &Track) -> bool {
    let song = (t.title.clone(), t.artist.clone());
    t.playing && heard.insert(t.player.clone(), song.clone()) != Some(song)
}

/// News of a player while the card is up: `on` plays, `rest` was paused for it, and `before`
/// is the player that played before it.
fn update_card(on: &mut Track, rest: &mut Option<Track>, t: Track, before: &str) {
    if t.player == on.player {
        // play / pause, or its cover came
        *on = t;
    } else if t.playing && rest.as_ref().is_some_and(|r| r.player == t.player) {
        // the paused one plays again, so this one is paused now: they swap
        *rest = Some(std::mem::replace(on, t));
    } else if !t.playing && t.player == before {
        *rest = Some(t);
    }
}

/// Album art from an MPRIS artUrl.
fn cover(url: &str) -> Option<cairo::ImageSurface> {
    if url.is_empty() {
        return None;
    }
    load_raster(&sys::cover_file(url)?)
}

/// JPEG/PNG/WebP via the image crate (by content, not extension), scaled to fit 128 px.
fn load_raster(p: &std::path::Path) -> Option<cairo::ImageSurface> {
    let img = image::ImageReader::open(p).ok()?.with_guessed_format().ok()?.decode().ok()?.thumbnail(128, 128).to_rgba8();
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

/// Battery and power icons are drawn as the bar's own glyphs: the icon themes' are dark
/// and busy on the panel.
fn power_glyph(icon: &str, pal: &Palette) -> Option<(&'static str, Rgb)> {
    if icon.starts_with("power-profile-power-saver") {
        return Some(("\u{f032a}", pal.green));
    }
    let rest = icon.strip_prefix("battery")?;
    if !rest.is_empty() && !rest.starts_with('-') {
        return None;
    }
    Some(if rest.contains("charging") || rest.contains("charged") {
        (glyphs::battery(100, true), pal.green)
    } else if ["caution", "low", "empty"].iter().any(|w| rest.contains(w)) {
        ("\u{f0083}", pal.peach)
    } else {
        (glyphs::battery(100, false), pal.green)
    })
}

// Layout: the app's icon in a circle, then the title, the text, and "app · time" last; action
// buttons under it; a close button while the pointer is on it; a thin countdown line.
const TEXT_X: f64 = 66.0;
const TEXT_W: f64 = W as f64 - TEXT_X - 20.0;
const COVER: f64 = 84.0;
const ACTION_H: f64 = 32.0;
const MEDIA_H: u16 = 108;
/// The line under the music card, for what was paused.
const REST_H: u16 = 44;

/// The text's height (0 without one) and where the "app · time" line is.
fn body_h(k: &Kit, n: &Note) -> (f64, f64) {
    let body = sanitize_markup(n.body.trim());
    if body.is_empty() {
        return (0.0, 46.0);
    }
    let h = layout(&k.f, &body, TEXT_W, 4).pixel_size().1 as f64;
    (h, 36.0 + h + 10.0)
}

fn height(k: &Kit, kind: &Kind) -> u16 {
    match kind {
        Kind::Media(_, rest) => MEDIA_H + if rest.is_some() { REST_H } else { 0 },
        Kind::Note(n) => {
            let meta = body_h(k, n).1;
            let actions = n.actions.iter().any(|(k, _)| k != "default");
            (meta + if actions { 16.0 + ACTION_H + 14.0 } else { 18.0 }).max(76.0) as u16
        }
    }
}

/// `pic` scaled to cover a `size` square at (x, y) with rounded corners.
fn picture(cr: &cairo::Context, pic: &cairo::ImageSurface, x0: f64, y0: f64, size: f64, rad: f64) -> Res<()> {
    let one = pic.device_scale().0;
    let (pw, ph) = (pic.width() as f64 / one, pic.height() as f64 / one);
    let s = (size / pw).max(size / ph);
    cr.save()?;
    x::rounded(cr, x0, y0, size, size, rad);
    cr.clip();
    cr.translate(x0 + size / 2.0 - pw * s / 2.0, y0 + size / 2.0 - ph * s / 2.0);
    cr.scale(s, s);
    cr.set_source_surface(pic, 0.0, 0.0)?;
    cr.source().set_filter(cairo::Filter::Good);
    cr.paint()?;
    cr.restore()?;
    Ok(())
}

fn draw(xc: &Xc, p: &Popup, k: &Kit) -> Res<()> {
    let left = p.deadline.map(|d| d.saturating_duration_since(Instant::now())).or(p.total);
    let frac = match (left, p.total) {
        (Some(l), Some(t)) if !p.hovered => Some((l.as_secs_f64() / t.as_secs_f64().max(0.01)).clamp(0.0, 1.0)),
        _ => None,
    };
    let (surf, buttons) = render(k, &p.kind, p.pic.as_ref(), p.h, &p.shown_at, p.hovered, p.mouse, p.sel, frac)?;
    // remember hit areas (draw only has &Popup; store through interior copy)
    BUTTONS.with(|b| b.borrow_mut().insert(p.win, buttons));
    xc.put_surface(p.win, p.gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

type Hits = Vec<(f64, f64, f64, f64, Btn)>;

/// The picture of a popup and what can be clicked on it. `left`: how much of its time is left.
#[allow(clippy::too_many_arguments)]
fn render(k: &Kit, kind: &Kind, pic: Option<&cairo::ImageSurface>, h: u16, at: &str, hovered: bool, mouse: Option<(f64, f64)>, sel: Option<usize>, left: Option<f64>) -> Res<(cairo::ImageSurface, Hits)> {
    let pal = &k.p;
    let surf = x::new_surface(W, h);
    let (w, h) = (W as f64, h as f64);
    let mut buttons = vec![];
    let cr = cairo::Context::new(&surf)?;
    let critical = matches!(kind, Kind::Note(n) if n.urgency >= 2);
    let accent = if critical { pal.red } else { pal.accent };
    x::panel_bg(&cr, w, h, pal.base, pal.base);

    match kind {
        Kind::Note(n) => {
            // the app's icon on a card, a picture of someone in the whole circle, or a bell
            match pic {
                Some(pic) if n.image.is_some() => picture(&cr, pic, 16.0, 20.0, 36.0, 18.0)?,
                Some(pic) => {
                    fill_rounded(&cr, 16.0, 20.0, 36.0, 36.0, 18.0, k.card);
                    picture(&cr, pic, 23.0, 27.0, 22.0, 4.0)?;
                }
                None => {
                    let own = n.icon.as_deref().and_then(|i| power_glyph(i, pal));
                    let (g, c) = own.unwrap_or((if critical { ui::G_ALERT } else { "\u{f009a}" }, accent));
                    k.circle(&cr, (34.0, 38.0, 18.0), g, if critical { accent } else { c }, pal.base)
                }
            }
            let title = if n.summary.is_empty() { &n.app } else { &n.summary };
            // it ends where the close button can appear
            k.t.draw_clipped(&cr, title, TEXT_X, 24.0, w - 40.0 - TEXT_X, pal.text);
            let (bh, meta_y) = body_h(k, n);
            if bh > 0.0 {
                let l = layout_on(&cr, &k.f, &sanitize_markup(n.body.trim()), TEXT_W, 4);
                x::set(&cr, pal.subtext0);
                cr.move_to(TEXT_X, 36.0);
                pangocairo::functions::show_layout(&cr, &l);
            }
            let mut meta = if n.app.is_empty() { at.to_string() } else { format!("{} · {at}", n.app) };
            if critical && n.timeout.is_none() {
                meta.push_str(" · stays until you close it");
            }
            let shown: Vec<&str> = n.actions.iter().filter(|(k, _)| k != "default").take(3).map(|(_, l)| l.as_str()).collect();
            if let Some(i) = sel {
                // what Enter will do, then the other keys
                let enter = match shown.get(i) {
                    Some(l) => l,
                    None if n.actions.is_empty() => "close",
                    None => "open",
                };
                let more = if yes_no(&n.actions).is_some() { " · y / n" } else if shown.len() > 1 { " · h l choose" } else { "" };
                let close = if enter == "close" { "" } else { " · x close" };
                meta = format!("⏎ {enter}{more}{close} · Esc");
            } else if !shown.is_empty() {
                meta.push_str(" · mod+g for keys");
            }
            k.s.draw_clipped(&cr, &meta, TEXT_X, meta_y, TEXT_W, if sel.is_some() { pal.subtext1 } else { k.quiet });
            // the first one is what it's asking for
            let mut bx = TEXT_X;
            let by = meta_y + 16.0;
            for (i, (key, label)) in n.actions.iter().filter(|(k, _)| k != "default").take(3).enumerate() {
                let bw = (k.b.measure(&cr, label).0 + 28.0).max(64.0).min(w - 14.0 - bx);
                if bw < 40.0 {
                    break;
                }
                let r = (bx, by, bw, ACTION_H);
                k.btn(&cr, r, label, if i == 0 { BtnKind::Main } else { BtnKind::Plain }, hot(mouse, r), sel == Some(i));
                buttons.push((r.0, r.1, r.2, r.3, Btn::Action(key.clone())));
                bx += bw + 8.0;
            }
        }
        Kind::Media(t, rest) => {
            // cover art (or a note on a tint), then what's playing and the controls
            match pic {
                Some(pic) => picture(&cr, pic, 12.0, 12.0, COVER, 8.0)?,
                None => {
                    fill_rounded(&cr, 12.0, 12.0, COVER, COVER, 8.0, pal.lavender.mix(pal.base, 0.7));
                    k.hero.draw_centered(&cr, "\u{f075a}", 54.0, 54.0, pal.lavender);
                }
            }
            let mx = 112.0;
            k.t.draw_clipped(&cr, &t.title, mx, 28.0, w - 40.0 - mx, pal.text);
            let sub: Vec<&str> = [t.artist.as_str(), t.album.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
            k.f.draw_clipped(&cr, &sub.join(" · "), mx, 48.0, w - 20.0 - mx, pal.subtext0);
            // ⏮ ⏯ ⏭ as round buttons; play/pause the accent one
            for (i, (g, cmd)) in [("\u{f04ae}", "previous"), (if t.playing { "\u{f03e4}" } else { "\u{f040a}" }, "play-pause"), ("\u{f04ad}", "next")].into_iter().enumerate() {
                let r = (mx + i as f64 * 42.0, 62.0, 34.0, 34.0);
                let on = hot(mouse, r);
                let bg = match (i == 1, on) {
                    (true, true) => pal.accent.mix(pal.text, 0.15),
                    (true, false) => pal.accent,
                    (false, true) => pal.surface1,
                    (false, false) => pal.surface0,
                };
                fill_rounded(&cr, r.0, r.1, r.2, r.3, 17.0, bg);
                if sel == Some(i) {
                    k.ring(&cr, r.0, r.1, r.2, r.3, 17.0);
                }
                k.i.draw_centered(&cr, g, r.0 + 17.0, r.1 + 17.0, if i == 1 { pal.crust } else { pal.text });
                buttons.push((r.0, r.1, r.2, r.3, Btn::Player(cmd)));
            }
            let player = t.player.split('.').next().unwrap_or("");
            k.s.draw_clipped(&cr, if t.playing { player } else { "Paused" }, mx + 138.0, 79.0, w - 20.0 - mx - 138.0, k.quiet);
            // what was paused for it, and a button to play that again
            if let Some(r) = rest {
                let (top, cy) = (MEDIA_H as f64, MEDIA_H as f64 + REST_H as f64 / 2.0);
                x::set(&cr, pal.surface0);
                cr.rectangle(12.0, top, w - 24.0, 1.0);
                cr.fill()?;
                k.s.draw(&cr, "Paused", 12.0, cy, k.quiet);
                let b = (w - 48.0, cy - 14.0, 28.0, 28.0);
                let what: Vec<&str> = [r.title.as_str(), r.artist.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
                k.f.draw_clipped(&cr, &what.join(" · "), mx, cy, b.0 - 10.0 - mx, pal.subtext0);
                fill_rounded(&cr, b.0, b.1, b.2, b.3, 14.0, if hot(mouse, b) { pal.surface1 } else { pal.surface0 });
                if sel == Some(3) {
                    k.ring(&cr, b.0, b.1, b.2, b.3, 14.0);
                }
                k.i.draw_centered(&cr, "\u{f040a}", b.0 + 14.0, cy, pal.text);
                buttons.push((b.0, b.1, b.2, b.3, Btn::Rest));
            }
        }
    }

    // close: there while the pointer is on the popup
    let cb = (w - 36.0, 12.0, 24.0, 24.0);
    if hovered {
        fill_rounded(&cr, cb.0, cb.1, cb.2, cb.3, 12.0, if hot(mouse, cb) { pal.surface1 } else { pal.surface0 });
        k.f.draw_centered(&cr, "\u{f0156}", cb.0 + 12.0, cb.1 + 12.0, pal.text);
    }
    buttons.push((cb.0, cb.1, cb.2, cb.3, Btn::Close));

    // countdown: a thin line along the bottom edge (paused while hovered)
    if let Some(frac) = left {
        cr.save()?;
        x::rounded(&cr, 1.5, 1.5, w - 3.0, h - 3.0, 11.0);
        cr.clip();
        x::set(&cr, accent.mix(pal.base, 0.45));
        cr.rectangle(0.0, h - 3.5, w * frac, 2.0);
        cr.fill()?;
        cr.restore()?;
    }
    // urgent: a red edge and bar, so it isn't only the colour of the icon
    if critical {
        fill_rounded(&cr, 0.0, 20.0, 3.0, 36.0, 1.5, pal.red);
    }
    let edge = if critical { pal.red.mix(pal.base, 0.2) } else if sel.is_some() { pal.lavender } else if hovered { pal.overlay0 } else { pal.surface1 };
    k.edge(&cr, 0.0, 0.0, w, h, ui::RADIUS, edge, 1.5);
    drop(cr);
    Ok((surf, buttons))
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
        }

    #[test]
    fn songs() {
        let mut heard = HashMap::new();
        let mut plays = |player: &str, title: &str, playing| new_song(&mut heard, &Track { player: player.into(), title: title.into(), playing, ..Default::default() });
        assert!(plays("mpv", "Weightless", true));
        // paused, and on again
        assert!(!plays("mpv", "Weightless", false));
        assert!(!plays("mpv", "Weightless", true));
        // another player in between
        assert!(plays("firefox.instance_1_42", "A video", true));
        assert!(!plays("mpv", "Weightless", true));
        assert!(!plays("firefox.instance_1_42", "A video", true));
        // the next one, chosen while paused: when it plays
        assert!(!plays("mpv", "Signal", false));
        assert!(plays("mpv", "Signal", true));
    }

    #[test]
    fn paused_line() {
        let t = |player: &str, title: &str, playing| Track { player: player.into(), title: title.into(), playing, ..Default::default() };
        let (mut on, mut rest) = (t("firefox", "A video", true), None);
        // the music was paused for the video
        update_card(&mut on, &mut rest, t("mpv", "Weightless", false), "mpv");
        assert_eq!((&on, &rest), (&t("firefox", "A video", true), &Some(t("mpv", "Weightless", false))));
        // the video is paused too: still the video's card
        update_card(&mut on, &mut rest, t("firefox", "A video", false), "mpv");
        assert_eq!((on.title.as_str(), on.playing, rest.is_some()), ("A video", false, true));
        // the music plays again: they swap
        update_card(&mut on, &mut rest, t("mpv", "Weightless", true), "firefox");
        update_card(&mut on, &mut rest, t("firefox", "A video", false), "firefox");
        assert_eq!((&on, &rest), (&t("mpv", "Weightless", true), &Some(t("firefox", "A video", false))));
        // one that was paused all along says something: not its card
        let was = rest.clone();
        update_card(&mut on, &mut rest, t("vlc", "Old film", false), "firefox");
        assert_eq!(rest, was);
    }

    #[test]
    fn alerts() {
        assert!(is_alert(2, None, None));
        assert!(is_alert(1, Some("dialog-error"), None));
        assert!(is_alert(1, Some("battery-caution-symbolic"), None));
        assert!(is_alert(1, Some("folder"), Some("dialog-error")));
        assert!(is_alert(1, Some("audio-headset"), Some("device-removed")));
        assert!(!is_alert(1, None, None));
        assert!(!is_alert(1, Some("battery-good-charging"), Some("message-new-instant")));
        assert!(!is_alert(0, Some("dialog-information"), None));
    }

    #[test]
    fn yes_and_no() {
        let a = |v: &[(&str, &str)]| v.iter().map(|(k, l)| (k.to_string(), l.to_string())).collect::<Vec<_>>();
        assert_eq!(yes_no(&a(&[("accept", "Accept"), ("decline", "Decline")])), Some(("accept", "decline")));
        assert_eq!(yes_no(&a(&[("open", "Open"), ("folder", "Folder")])), None);
        assert_eq!(yes_no(&a(&[("copy", "Copy")])), None);
    }

    #[test]
    fn raster_without_extension() {
        let base = std::env::temp_dir().join(format!("dusk-notify-cover-{}", std::process::id()));
        for (i, fmt) in [image::ImageFormat::Png, image::ImageFormat::Jpeg].into_iter().enumerate() {
            let p = base.with_file_name(format!("dusk-notify-cover-{}-{i}", std::process::id()));
            let mut f = std::fs::File::create(&p).unwrap();
            image::DynamicImage::new_rgb8(160, 80).write_to(&mut f, fmt).unwrap();
            drop(f);
            let surf = load_raster(&p);
            let _ = std::fs::remove_file(&p);
            let surf = surf.expect("extensionless cached cover should decode");
            assert_eq!((surf.width(), surf.height()), (128, 64));
        }
    }

    /// DUSK_NOTIFY_PNG=dir cargo test -p dusk-notify pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_NOTIFY_PNG") else { return };
        let k = Kit::new(&Config::load());
        let note = |summary: &str, body: &str, urgency, actions: &[(&str, &str)]| {
            let actions = actions.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            Kind::Note(Box::new(Note { id: 1, app: "LocalSend".into(), summary: summary.into(), body: body.into(), urgency, timeout: (urgency < 2).then_some(Duration::from_secs(6)), actions, icon: None, image: None, quiet: false, alert: false }))
        };
        let track = Track { player: "mpv".into(), playing: true, artist: "Marconi Union".into(), title: "Weightless".into(), album: "Ambient".into(), art: String::new() };
        let video = Track { player: "firefox.instance_1_42".into(), playing: true, artist: "Slow Travel".into(), title: "A night in the valley".into(), ..Default::default() };
        let ask = [("a", "Accept"), ("d", "Decline")];
        let power = |summary: &str, body: &str, urgency, icon: &str| {
            let Kind::Note(mut n) = note(summary, body, urgency, &[]) else { unreachable!() };
            (n.app, n.icon) = ("Power".into(), Some(icon.into()));
            Kind::Note(n)
        };
        let all = [
            ("7-charging", power("Charging", "Battery at 64%", 1, "battery-good-charging"), false, Some(0.6)),
            ("8-unplugged", power("On battery", "Battery at 84% · Eco mode", 1, "battery-good"), false, Some(0.6)),
            ("9-low", power("Battery at 20%", "Consider plugging in.", 1, "battery-caution"), false, Some(0.6)),
            ("10-critical", power("Battery at 5%", "Plug in now.", 2, "battery-caution"), false, None),
            ("1-ask", note("Pixel 8 wants to send 3 photos", "12.4 MB", 1, &ask), false, Some(0.6)),
            ("2-hover", note("Pixel 8 wants to send 3 photos", "12.4 MB", 1, &ask), true, None),
            ("3-urgent", note("Battery is at 5 %", "Plug in now, or it will suspend.", 2, &[]), false, None),
            ("4-long", note("A longer message with a title that doesn't fit", "The text wraps over <b>several</b> lines when an app has a lot to say, up to four of them, and then it ends with dots so the popup never grows without an end. There is more here that you can't see.", 1, &[]), false, Some(0.3)),
            ("5-title", note("Only a title", "", 1, &[]), false, Some(0.9)),
            ("14-music-paused", Kind::Media(video.clone(), Some(track.clone())), false, Some(0.8)),
            ("15-music-paused-long", Kind::Media(track.clone(), Some(Track { title: "A video with a title that doesn't fit in the line".into(), ..video.clone() })), false, Some(0.8)),
            ("6-music", Kind::Media(track.clone(), None), false, Some(0.8)),
        ];
        let keys = [("11-keys", note("Pixel 8 wants to send 1 video", "VID_2041.mp4 · 48.2 MB", 1, &ask)), ("12-keys-plain", note("Only a title", "", 1, &[])), ("13-keys-music", Kind::Media(Track { playing: true, title: "Weightless".into(), player: "mpv".into(), ..Default::default() }, None)), ("16-keys-rest", Kind::Media(video, Some(track)))];
        for (n, kind) in keys {
            let (s, _) = render(&k, &kind, None, height(&k, &kind), "18:54", false, None, Some(if n.ends_with("rest") { 3 } else { usize::from(n.ends_with("music")) }), None).unwrap();
            s.write_to_png(&mut std::fs::File::create(format!("{out}/{n}.png")).unwrap()).unwrap();
        }
        for (n, kind, hover, left) in all {
            let (s, _) = render(&k, &kind, None, height(&k, &kind), "18:54", hover, hover.then_some((90.0, 95.0)), None, left).unwrap();
            s.write_to_png(&mut std::fs::File::create(format!("{out}/{n}.png")).unwrap()).unwrap();
        }
}
}

/// The session bus on our own socket (see dusk_core::sys::bus_socket: no thread left waking).
fn session_builder<'a>() -> zbus::Result<zbus::blocking::connection::Builder<'a>> {
    match dusk_core::sys::bus_socket(false) {
        Ok(s) => Ok(zbus::blocking::connection::Builder::async_io_unix_stream(s)),
        Err(_) => zbus::blocking::connection::Builder::session(),
    }
}
