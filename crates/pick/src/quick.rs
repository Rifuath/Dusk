//! Quick settings: a panel on the right edge with toggle tiles (Wi-Fi, Bluetooth, Hotspot, Do
//! not disturb, keep awake, night light, power saver, microphone, and the NVIDIA card on hybrid
//! laptops), volume and brightness
//! sliders, what's playing with ⏮ ⏯ ⏭, and Screenshot / Settings / Lock / Power.
//!
//! Wi-Fi, Bluetooth, Hotspot and GPU also have a details page inside the panel (the › on the
//! tile): networks or devices to connect to, the connected network as a QR code to share,
//! the hotspot's name, password and QR code, its lock and data limit, and who's on it.
//!
//! Keys are vim-style:
//!   h j k l (or arrows)  move; on a slider h / l change it by 5 (H / L by 1)
//!   Enter / Space        toggle or press (on a slider: mute)
//!   o                    open the details page (Wi-Fi, Bluetooth, Hotspot) or the audio picker
//!   m                    mute / unmute (volume or mic)
//!   g / G                first / last row
//!   ?                    every key
//!   q / Esc              close
//! On a details page:
//!   j k / g G / Ctrl-d Ctrl-u   move           Enter / l   connect, edit, switch
//!   h / Esc / Backspace         back           t           on / off
//!   s                           share as QR    r           scan again
//!   dd                          forget         y           copy the password (QR view)
//!   h l / H L on the data limit: less, more (Esc goes back)
//!   q                           close the panel
//! Mouse works too: click, drag or scroll the sliders, click a tile's › or right-click it for
//! its details.

use crate::hotspot::{self, StartErr};
use crate::sources::{self, Kind, Outcome};
use crate::{qr, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, FieldState, Glide, Kit, FRAME, RowState, EDGE, FOOT, INSET, ROW1, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Rect, Res, Xc};
use dusk_core::{msi, gpu, sys, Config, Palette, Rgb};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 356.0;
/// The grid of tiles: two columns, rows 8 apart, groups of two rows 16 apart.
const TILE_W: f64 = 154.0;
const TILE_H: f64 = 56.0;
const COL: f64 = 162.0;
const GAP: f64 = 8.0;
const SLIDER_H: f64 = 40.0;
const MEDIA_H: f64 = 88.0;
const LAST_H: f64 = 52.0;
/// Width of the › area on tiles that have a details page.
const MORE_W: f64 = 28.0;
/// A details page: rows, the text entry block, and how tall it is on its own.
const ROW_H: f64 = ROW1;
/// The data limit's slider, between its name and its value.
const LIMIT_X: f64 = 136.0;
const LIMIT_W: f64 = 124.0;
const INPUT_H: f64 = 72.0;
const PAGE_H: f64 = 388.0;
/// Corner radius of every tile, slider and button.
const RAD: f64 = 12.0;

const KEYS: &[ui::Keys] = &[
    ("Move", &[("h/l", "left, right"), ("j/k", "down, up"), ("g/G", "first, last row")]),
    ("Do", &[("⏎", "on, off or open"), ("o", "its details"), ("h/l", "a level, by 5"), ("H/L", "a level, by 1"), ("m", "mute")]),
    ("Anywhere", &[("?", "this list"), ("Esc", "close"), ("q", "close")]),
];
const PAGE_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("h", "back")]),
    ("Do", &[("⏎", "join, change, pause"), ("h/l", "the data limit"), ("t", "on, off"), ("r", "scan again"), ("s", "share as QR code"), ("y", "copy its password"), ("dd", "forget it")]),
    ("Anywhere", ui::ANYWHERE),
];

const G_QUICK: &str = "\u{f062e}";
const G_WIFI: &str = "\u{f05a9}";
const G_WIFI_OFF: &str = "\u{f05aa}";
const G_BT: &str = "\u{f00af}";
const G_BT_OFF: &str = "\u{f00b2}";
const G_HOTSPOT: &str = "\u{f0003}";
const G_DND: &str = "\u{f009b}";
const G_DND_OFF: &str = "\u{f009a}";
const G_AWAKE: &str = "\u{f0176}";
const G_AWAKE_OFF: &str = "\u{f06ca}";
const G_MIC: &str = "\u{f036c}";
const G_MIC_OFF: &str = "\u{f036d}";
const G_SHOT: &str = "\u{f0e51}";
const G_NIGHT: &str = "\u{f0594}";
const G_NIGHT_OFF: &str = "\u{f05a8}";
const G_SAVER: &str = "\u{f032a}";
const G_MUSIC: &str = "\u{f075a}";
const G_PREV: &str = "\u{f04ae}";
const G_PLAY: &str = "\u{f040a}";
const G_PAUSE: &str = "\u{f03e4}";
const G_NEXT: &str = "\u{f04ad}";
const G_COG: &str = "\u{f0493}";
const G_LOCK: &str = "\u{f033e}";
const G_POWER: &str = "\u{f0425}";
const G_QR: &str = "\u{f0432}";
const G_PENCIL: &str = "\u{f03eb}";
const G_KEY: &str = "\u{f0306}";
const G_WARN: &str = "\u{f0026}";
const G_UNLOCK: &str = "\u{f0fc6}";
const G_LIMIT: &str = "\u{f04c5}";
const G_PHONE: &str = "\u{f011c}";
const G_LAPTOP: &str = "\u{f0322}";
const G_GPU: &str = "\u{f08ae}";
const G_SEND: &str = "\u{f048a}";
const G_VAULT: &str = "\u{f0306}";
const G_INFO: &str = "\u{f02fc}";
const G_FAN: &str = "\u{f0210}";
const G_SPEED: &str = "\u{f04c5}";
const G_BATT: &str = "\u{f0079}";
const G_ROCKET: &str = "\u{f0463}";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Wifi,
    Bt,
    Hotspot,
    Dnd,
    Awake,
    Mic,
    Night,
    Saver,
    /// The NVIDIA card (only shown when there is one, or we turned it off).
    Gpu,
    /// LocalSend: receiving on/off; › opens the send popup.
    Send,
    /// The password vault (Bitwarden): unlocked or locked; opens it.
    Vault,
    /// MSI laptops: performance mode, fans, temperatures (Enter: Cooler Boost on / off; › the page).
    Fans,
    Vol,
    Light,
    Prev,
    Play,
    Next,
    Shot,
    Settings,
    Lock,
    Power,
}

struct Media {
    player: String,
    playing: bool,
    title: String,
    artist: String,
    /// seconds in, and how long (0: a stream, no end), as read at `at`
    pos: f64,
    len: f64,
    at: Instant,
    /// MPRIS artUrl, and its picture at 48 px (None: no cover, the icon shows)
    art: String,
    pic: Option<cairo::ImageSurface>,
}

impl Media {
    /// Where it is now: counted on from the last read while it plays.
    fn now(&self) -> f64 {
        let p = self.pos + if self.playing { self.at.elapsed().as_secs_f64() } else { 0.0 };
        if self.len > 0.0 { p.min(self.len) } else { p }
    }
}

/// ms until the music card's next frame (0: nothing moves, the thread sleeps); set as it's drawn.
static FRAME_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FRAMES: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();

fn spawn_frames(tx: Sender<Msg>) {
    let t = std::thread::spawn(move || loop {
        let ms = FRAME_MS.swap(0, Ordering::Relaxed);
        if ms == 0 {
            std::thread::park();
            continue;
        }
        std::thread::sleep(Duration::from_millis(ms));
        if tx.send(Msg::Frame).is_err() {
            return;
        }
    });
    let _ = FRAMES.set(t.thread().clone());
}

/// A drawn frame asks for the next one, `ms` from now.
fn next_frame(ms: u64) {
    FRAME_MS.store(ms, Ordering::Relaxed);
    if let Some(t) = FRAMES.get() {
        t.unpark();
    }
}

/// Seek by `by` seconds, or to `to` seconds.
fn seek(st: &mut State, by: Option<f64>, to: Option<f64>) -> bool {
    let Some(m) = st.media.as_mut().filter(|m| m.len > 0.0) else { return false };
    let at = to.unwrap_or_else(|| m.now() + by.unwrap_or(0.0)).clamp(0.0, m.len);
    sys::run_ok("playerctl", &["-p", &sys::player(), "position", &format!("{at:.1}")]);
    (m.pos, m.at) = (at, Instant::now());
    true
}

/// The progress line of the music card (card top `y`): x from, x to, centre y.
fn strip(y: f64) -> (f64, f64, f64) {
    (EDGE + 12.0 + 44.0, W - EDGE - 12.0 - 44.0, y + 72.0)
}

/// Where in the song a click at (x, y) is, if it's on the progress line.
fn strip_at(st: &State, rows: &[Vec<(Item, x::Rect)>], x: f64, y: f64) -> Option<f64> {
    let m = st.media.as_ref().filter(|m| m.len > 0.0)?;
    let card = rows.iter().flatten().find(|(i, _)| *i == Item::Prev)?.1.y as f64 - 15.0;
    let (x0, x1, cy) = strip(card);
    ((y - cy).abs() <= 10.0 && x >= x0 - 6.0 && x <= x1 + 6.0).then(|| ((x - x0) / (x1 - x0)).clamp(0.0, 1.0) * m.len)
}

/// 3:07, 1:02:33
fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Everything the panel shows, read once when it opens and updated as you change things.
struct State {
    wifi: sys::WifiStatus,
    /// None = no Bluetooth adapter
    bt: Option<(bool, Option<String>)>,
    /// The connected device's battery (earbuds…), read with `bt`.
    bt_bat: Option<u8>,
    dnd: bool,
    awake: bool,
    night: bool,
    saver: bool,
    mic: Option<(u8, bool)>,
    vol: Option<(u8, bool)>,
    light: Option<u8>,
    /// Where their sliders are drawn: on the way to `vol` and `light`, or under the mouse.
    vol_at: Glide,
    light_at: Glide,
    /// The line across the speaker: 0 to 1 when it's muted.
    mute_at: Glide,
    media: Option<Media>,
    /// Networks / devices for the details pages, filled in the background once one opens.
    nets: Vec<sources::Item>,
    scanning: bool,
    devs: Vec<sources::Item>,
    bt_scanning: bool,
    hs_on: bool,
    /// Starting or stopping (takes a few seconds).
    hs_busy: bool,
    /// Name and password, read when the hotspot page opens.
    hs: Option<hotspot::Hotspot>,
    hsp: HsPage,
    gpu: gpu::State,
    /// Turning the card on or off (~30 s: the boot image is rebuilt).
    gpu_busy: bool,
    /// dusk-send is receiving.
    send_on: bool,
    /// The password vault: None = rbw isn't installed / set up, Some(unlocked).
    vault: Option<bool>,
    /// An MSI laptop (the Fans tile shows), and what msi-ec says (None: no driver yet).
    msi_laptop: bool,
    msi: Option<msi::State>,
    /// CPU temperature, from msi-ec or the kernel's sensors.
    cpu_temp: Option<u32>,
    /// The last change asked for (redone with the password the first time).
    msi_pending: Option<(String, String)>,
}

/// The hotspot's devices, lock and data limit.
#[derive(Default)]
struct HsPage {
    live: hotspot::Live,
    /// The data limit in MB as the slider shows it (0: none).
    limit: u64,
    /// It was changed but isn't in use yet: it is once you stop moving it.
    dirty: bool,
    /// Counts the changes, so only the last one is put to use.
    change: u32,
    /// The page is open: keep `live` fresh.
    watch: Arc<AtomicBool>,
    watching: bool,
    /// The last thing asked for was turning it off (when sudo wants the password).
    turn_off: bool,
}

impl State {
    fn read() -> State {
        let (vol, light) = (dusk_core::volume::get(), sys::brightness());
        State {
            wifi: sys::wifi_status(),
            bt: sys::bluetooth(),
            bt_bat: sys::bt_connected_battery(),
            dnd: sys::dnd_file().exists(),
            awake: sys::caffeine_file().exists(),
            night: dusk_core::gamma::night_wanted(&Config::load().night),
            saver: dusk_core::gamma::saver_on(),
            mic: sys::mic(),
            vol,
            light,
            vol_at: Glide::at(vol.map_or(0.0, |v| v.0 as f64)),
            light_at: Glide::at(light.unwrap_or(0) as f64),
            mute_at: Glide::at(vol.is_some_and(|v| v.1) as u8 as f64),
            media: media(None),
            nets: vec![],
            scanning: false,
            devs: vec![],
            bt_scanning: false,
            hs_on: hotspot::is_on(),
            hs_busy: false,
            hs: None,
            hsp: HsPage { limit: hotspot::limit_mb(), ..HsPage::default() },
            gpu: gpu::state(),
            gpu_busy: false,
            send_on: send_running(),
            vault: vault_state(),
            msi_laptop: msi::is_msi(),
            msi: msi::state(),
            cpu_temp: msi::state().and_then(|m| m.cpu_temp).or_else(msi::cpu_temp),
            msi_pending: None,
        }
    }
}

impl State {
    /// Send the sliders to the volume and brightness they show, when those changed (keys, wheel).
    fn follow(&mut self) {
        for (g, v) in [(&mut self.vol_at, self.vol.map(|v| v.0)), (&mut self.light_at, self.light), (&mut self.mute_at, self.vol.map(|v| v.1 as u8))] {
            if let Some(v) = v.filter(|v| g.to().round() != *v as f64) {
                g.go(v as f64);
            }
        }
    }

    fn gliding(&self) -> bool {
        [self.vol_at, self.light_at, self.mute_at].iter().any(Glide::moving)
    }

    /// sudo's password is for something about the running hotspot: an older Dusk started it, so
    /// it has to start again with this one's helper.
    fn hs_restart(&self) -> bool {
        self.hs_on && !self.hsp.turn_off
    }
}

/// What's playing; `prev` keeps its picture when the cover is the same.
fn media(prev: Option<&Media>) -> Option<Media> {
    let s = sys::output("playerctl", &["-p", &sys::player(), "metadata", "--format", "{{playerName}}\t{{status}}\t{{artist}}\t{{title}}\t{{position}}\t{{mpris:length}}\t{{mpris:artUrl}}"]);
    let f: Vec<&str> = s.trim_end_matches('\n').split('\t').collect();
    let get = |i: usize| f.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
    let (player, status, artist, title) = (get(0), get(1), get(2), get(3));
    if player.is_empty() || status == "Stopped" || (title.is_empty() && artist.is_empty()) {
        return None;
    }
    let secs = |i: usize| get(i).parse::<f64>().map_or(0.0, |us| us / 1e6);
    let art = get(6);
    // shortcut: an uncached http cover is fetched here (up to 4 s); usually notify has cached it already
    let pic = match prev {
        Some(p) if p.art == art => p.pic.clone(),
        _ => cover(&art),
    };
    Some(Media { player, playing: status == "Playing", title, artist, pos: secs(4), len: secs(5), at: Instant::now(), art, pic })
}

/// Album art from an MPRIS artUrl, decoded by content (cached covers have no extension), 48 px.
fn cover(url: &str) -> Option<cairo::ImageSurface> {
    let img = image::ImageReader::open(sys::cover_file(url)?).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let img = img.resize_to_fill(48, 48, image::imageops::FilterType::Triangle).to_rgba8();
    dusk_core::icons::from_rgba_rows(img.as_raw(), img.width(), img.height(), img.width() as usize * 4, 4)
}

/// What a press on the main page leads to.
enum Press {
    Stay,
    /// Close the panel, then run this (things that open their own window or grab the screen).
    Run(String),
    /// Open this details page.
    Open(Page),
}

/// Results from background work (scans, connecting, the hotspot).
enum Msg {
    X(Event),
    /// (items, scan finished)
    Nets(Vec<sources::Item>, bool),
    Devs(Vec<sources::Item>, bool),
    Wifi(sys::WifiStatus),
    Bt(Option<(bool, Option<String>)>),
    Hs(hotspot::Hotspot),
    HsLive(hotspot::Live),
    /// The data limit hasn't moved for a moment (which change it was).
    HsLimit(u32),
    /// An action finished: Ok(message) or Err(message) for the status line.
    Done(Result<String, String>),
    NeedNetPassword(sources::Item),
    /// sudo wants the user's password (the first time) for what this page does.
    NeedSudo(Page),
    /// The NVIDIA card's state after turning it on or off.
    Gpu(gpu::State),
    /// msi-ec's state (every couple of seconds while the Fans page is open).
    Msi(Option<msi::State>),
    /// Time for the music card to move on (only sent while something plays).
    Frame,
}

/// Focusable things, row by row (rows drive j / k; columns drive h / l).
fn layout(st: &State) -> (Vec<Vec<(Item, x::Rect)>>, f64) {
    let r = |x: f64, y: f64, w: f64, h: f64| x::Rect { x: x as i16, y: y as i16, w: w as u16, h: h as u16 };
    let inner = W - EDGE * 2.0;
    let mut rows = vec![];
    let mut y = TOP;
    let mut pairs = vec![[Item::Wifi, Item::Bt], [Item::Hotspot, Item::Mic], [Item::Dnd, Item::Awake], [Item::Night, Item::Saver], [Item::Send, Item::Vault]];
    // the NVIDIA card and the MSI fans share a row (whichever this laptop has)
    let extra: Vec<Item> = [(st.gpu != gpu::State::None, Item::Gpu), (st.msi_laptop, Item::Fans)].iter().filter(|(on, _)| *on).map(|(_, it)| *it).collect();
    if let [a, b] = extra.as_slice() {
        pairs.push([*a, *b]);
    }
    // connect · focus · tools, two rows each
    for (i, p) in pairs.iter().enumerate() {
        rows.push(vec![(p[0], r(EDGE, y, TILE_W, TILE_H)), (p[1], r(EDGE + COL, y, TILE_W, TILE_H))]);
        y += TILE_H + if i % 2 == 0 { GAP } else { GAP * 2.0 };
    }
    if let [a] = extra.as_slice() {
        rows.push(vec![(*a, r(EDGE, y, inner, TILE_H))]);
        y += TILE_H + GAP * 2.0;
    } else if extra.is_empty() {
        y += GAP;
    }
    rows.push(vec![(Item::Vol, r(EDGE, y, inner, SLIDER_H))]);
    y += SLIDER_H + GAP;
    if st.light.is_some() {
        rows.push(vec![(Item::Light, r(EDGE, y, inner, SLIDER_H))]);
        y += SLIDER_H + GAP;
    }
    y += GAP;
    if st.media.is_some() {
        // the three buttons at the right of the card
        let b = |i: f64| r(EDGE + 181.0 + i * 42.0, y + 15.0, 34.0, 34.0);
        rows.push(vec![(Item::Prev, b(0.0)), (Item::Play, b(1.0)), (Item::Next, b(2.0))]);
        y += MEDIA_H + GAP * 2.0;
    }
    rows.push([Item::Shot, Item::Settings, Item::Lock, Item::Power].iter().enumerate().map(|(i, it)| (*it, r(EDGE + i as f64 * 81.0, y, 73.0, LAST_H))).collect());
    y += LAST_H + 16.0 + FOOT;
    (rows, y)
}

/// Right edge of the primary monitor, just under (or above) the bar, lined up with the window gaps.
pub(crate) fn place_right(xc: &Xc, cfg: &Config, h: u16) -> Rect {
    place_right_w(xc, cfg, W as u16, h)
}

/// The same spot for a panel of another width (the clock panel opened by a key).
pub(crate) fn place_right_w(xc: &Xc, cfg: &Config, w: u16, h: u16) -> Rect {
    let mon = xc.primary_monitor();
    let gap = (cfg.i3.gaps as i32).max(6);
    let bar = cfg.bar.height as i32;
    let x = mon.x as i32 + mon.w as i32 - gap - w as i32;
    let y = if cfg.bar.position == "bottom" { mon.y as i32 + mon.h as i32 - bar - gap - h as i32 } else { mon.y as i32 + bar + gap };
    Rect { x: x as i16, y: y as i16, w, h }
}

/// `page`: open straight on that details page ("wifi", "bluetooth", "hotspot", "gpu");
/// back (h / Esc) still goes to the main panel.
pub fn run(xc: Xc, cfg: &Config, _args: &Args, page: Option<&str>) -> Res<()> {
    let kit = Kit::new(cfg);
    let p = kit.p.clone();
    let mut st = State::read();
    let (mut rows, h) = layout(&st);
    let page = match page {
        Some("wifi") => Some(Page::Wifi),
        Some("bluetooth") if st.bt.is_some() => Some(Page::Bt),
        Some("hotspot") => Some(Page::Hotspot),
        Some("gpu") if st.gpu != gpu::State::None => Some(Page::Gpu),
        _ => None,
    };
    // The panel keeps its size while open (media can't appear mid-way and shift things). A page
    // opened on its own starts small and only grows, when its list needs it.
    let mut rect = place_right(&xc, cfg, if page.is_some() { PAGE_H.min(h) } else { h } as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk quick settings")?;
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
    spawn_frames(tx.clone());
    let (mut row, mut col) = (0usize, 0usize);
    let mut dragging: Option<Item> = None;
    let mut detail: Option<Detail> = page.map(|pg| Detail { direct: true, ..open_page(pg, &mut st, &tx, &p) });
    if st.hs_on {
        // who's on it, for the tile
        bg(&tx, |tx| {
            let _ = tx.send(Msg::HsLive(hotspot::live()));
        });
    }
    let mut after: Option<String> = None;
    let paint = |st: &State, rows: &[Vec<(Item, x::Rect)>], d: Option<&Detail>, focus: (usize, usize), h: u16| match d {
        Some(d) => draw_detail(&xc, win, gc, &kit, st, d, h),
        None => draw(&xc, win, gc, &kit, st, rows, h, focus),
    };
    paint(&st, &rows, detail.as_ref(), (row, col), rect.h)?;

    let mut next: Option<Msg> = None;
    let mut moved = Instant::now();
    loop {
        let gliding = st.gliding();
        let Some(m) = next.take().or_else(|| wait(&rx, gliding, || Msg::Frame)) else { break };
        let before = (row, col);
        let mut redraw = false;
        let focused = rows[row][col].0;
        let m = match m {
            Msg::X(e) => match kit.event(&xc, &keymap, e) {
                Some(e) => Msg::X(e),
                None => continue,
            },
            m => m,
        };
        let m = match m {
            Msg::X(Event::MotionNotify(e)) if dragging.is_some() => {
                let (e, after) = newest(&rx, &mut moved, e, |m| match m {
                    Msg::X(Event::MotionNotify(e)) => Ok(e),
                    m => Err(m),
                });
                next = after;
                Msg::X(Event::MotionNotify(e))
            }
            m => m,
        };
        match m {
            Msg::X(Event::Expose(_)) => redraw = true,
            Msg::X(Event::KeyPress(e)) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if k == Key::Char('?') && detail.as_ref().is_none_or(|d| d.input.is_none()) {
                    match &detail {
                        Some(d) => kit.open_help(&xc, win, d.page.name(), PAGE_KEYS)?,
                        None => kit.open_help(&xc, win, "Quick settings", KEYS)?,
                    }
                    continue;
                }
                if let Some(d) = detail.as_mut() {
                    redraw = true;
                    match detail_key(d, &mut st, k, ctrl, &tx, &p, rect.h as f64) {
                        Flow::Stay => {}
                        Flow::Back => detail = None,
                        Flow::Close => break,
                    }
                } else {
                    let slider = matches!(focused, Item::Vol | Item::Light);
                    let music = matches!(focused, Item::Prev | Item::Play | Item::Next);
                    match k {
                        Key::Escape | Key::Char('q') => break,
                        Key::Char('c') | Key::Char('[') if ctrl => break,
                        Key::Left | Key::Char('h') if slider => redraw = nudge(&mut st, focused, -5),
                        Key::Right | Key::Char('l') if slider => redraw = nudge(&mut st, focused, 5),
                        Key::Char('H') if slider => redraw = nudge(&mut st, focused, -1),
                        Key::Char('L') if slider => redraw = nudge(&mut st, focused, 1),
                        Key::Char('H') if music => redraw = seek(&mut st, Some(-10.0), None),
                        Key::Char('L') if music => redraw = seek(&mut st, Some(10.0), None),
                        Key::Left | Key::Char('h') => col = col.saturating_sub(1),
                        Key::Right | Key::Char('l') => col = (col + 1).min(rows[row].len() - 1),
                        Key::Down | Key::Char('j') => {
                            let t = row + 1;
                            move_row(&rows, &mut row, &mut col, t)
                        }
                        Key::Up | Key::Char('k') => {
                            let t = row.saturating_sub(1);
                            move_row(&rows, &mut row, &mut col, t)
                        }
                        Key::Tab => {
                            let t = (row + 1) % rows.len();
                            move_row(&rows, &mut row, &mut col, t)
                        }
                        Key::Char('g') | Key::Home => move_row(&rows, &mut row, &mut col, 0),
                        Key::Char('G') | Key::End => move_row(&rows, &mut row, &mut col, rows.len() - 1),
                        Key::Char('m') => {
                            let it = if focused == Item::Mic { Item::Mic } else { Item::Vol };
                            redraw = toggle_mute(&mut st, it);
                        }
                        Key::Char('o') => {
                            if let Some(pg) = page_for(focused) {
                                detail = Some(open_page(pg, &mut st, &tx, &p));
                                redraw = true;
                            } else if let Some(cmd) = picker_for(focused) {
                                after = Some(cmd.into());
                                break;
                            }
                        }
                        Key::Enter | Key::Char(' ') => match activate(&mut st, focused, &tx) {
                            Press::Run(cmd) => {
                                after = Some(cmd);
                                break;
                            }
                            Press::Open(pg) => {
                                detail = Some(open_page(pg, &mut st, &tx, &p));
                                redraw = true;
                            }
                            Press::Stay => redraw = true,
                        },
                        _ => {}
                    }
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > rect.h as f64 {
                    break; // click outside closes
                }
                if let Some(d) = detail.as_mut() {
                    match detail_click(d, &mut st, x, y, e.detail, &tx, &p, rect.h as f64) {
                        Flow::Stay => {}
                        Flow::Back => detail = None,
                        Flow::Close => break,
                    }
                    redraw = true;
                } else if let Some(at) = strip_at(&st, &rows, x, y).filter(|_| e.detail == 1) {
                    // a click on the music's progress goes there
                    redraw = seek(&mut st, None, Some(at));
                } else {
                    let Some((r, c)) = hit(&rows, x, y) else { continue };
                    (row, col) = (r, c);
                    let (it, rr) = rows[r][c];
                    let slider = matches!(it, Item::Vol | Item::Light);
                    let on_more = has_more(it) && x >= rr.x as f64 + rr.w as f64 - MORE_W;
                    match e.detail {
                        1 if slider && x < rr.x as f64 + 44.0 => redraw = toggle_mute(&mut st, it),
                        1 if slider => {
                            dragging = Some(it);
                            redraw = set_from_x(&mut st, it, rr, x, false);
                        }
                        1 if on_more => {
                            if let Some(pg) = page_for(it) {
                                detail = Some(open_page(pg, &mut st, &tx, &p));
                                redraw = true;
                            } else if let Some(cmd) = picker_for(it) {
                                after = Some(cmd.into());
                                break;
                            }
                        }
                        1 => match activate(&mut st, it, &tx) {
                            Press::Run(cmd) => {
                                after = Some(cmd);
                                break;
                            }
                            Press::Open(pg) => {
                                detail = Some(open_page(pg, &mut st, &tx, &p));
                                redraw = true;
                            }
                            Press::Stay => redraw = true,
                        },
                        3 => {
                            if let Some(pg) = page_for(it) {
                                detail = Some(open_page(pg, &mut st, &tx, &p));
                                redraw = true;
                            } else if let Some(cmd) = picker_for(it) {
                                after = Some(cmd.into());
                                break;
                            }
                        }
                        4 if slider => redraw = nudge(&mut st, it, 5),
                        5 if slider => redraw = nudge(&mut st, it, -5),
                        _ => {}
                    }
                }
            }
            Msg::X(Event::MotionNotify(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if let Some(d) = detail.as_mut().filter(|d| d.drag) {
                    d.drag = e.state.contains(KeyButMask::BUTTON1);
                    if d.drag {
                        redraw = set_hs_limit(&mut st, hotspot::limit_at((x - LIMIT_X) / LIMIT_W), &tx);
                    }
                } else if let Some(d) = detail.as_mut() {
                    redraw = detail_hover(d, &st, &p, x, y, rect.h as f64);
                } else {
                    let held = e.state.contains(KeyButMask::BUTTON1);
                    match dragging {
                        Some(it) if held => {
                            if let Some(rr) = rows.iter().flatten().find(|(i, _)| *i == it).map(|(_, r)| *r) {
                                redraw = set_from_x(&mut st, it, rr, x, true);
                            }
                        }
                        _ => {
                            dragging = None;
                            if let Some((r, c)) = hit(&rows, x, y) {
                                (row, col) = (r, c);
                            }
                        }
                    }
                }
            }
            Msg::X(_) => {}
            Msg::Frame => {
                // now and then, read it again: the next song, or a seek from elsewhere
                if st.media.as_ref().is_some_and(|m| m.at.elapsed() > Duration::from_secs(3)) {
                    if let Some(m) = media(st.media.as_ref()) {
                        st.media = Some(m);
                    }
                }
                redraw = detail.is_none();
            }
            Msg::HsLimit(n) => {
                if st.hsp.dirty && n == st.hsp.change {
                    commit_hs_limit(&mut st, &tx);
                }
            }
            Msg::NeedSudo(pg) => {
                st.hs_busy = false;
                st.gpu_busy = false;
                let d = detail.get_or_insert_with(|| open_page(pg, &mut st, &tx, &p));
                if d.page != pg {
                    *d = open_page(pg, &mut st, &tx, &p);
                }
                d.busy = false;
                d.status.clear();
                d.input = Some((Input::Sudo, String::new()));
                redraw = true;
            }
            other => {
                apply(other, &mut st, detail.as_mut(), &p);
                redraw = true;
            }
        }
        // media buttons may have changed what's playing; keep rows valid if a player vanished
        let (new_rows, _) = layout(&st);
        if new_rows.len() != rows.len() {
            rows = new_rows;
            row = row.min(rows.len() - 1);
            col = col.min(rows[row].len() - 1);
            redraw = true;
        }
        st.hsp.watch.store(detail.as_ref().is_some_and(|d| d.page == Page::Hotspot), Ordering::Relaxed);
        // a page opened on its own grows with its list; the main page has its own height
        let want = match &detail {
            Some(d) => (rect.h as f64).max((TOP + detail_rows(d, &st, &p).len() as f64 * ROW_H + 8.0 + FOOT + if d.input.is_some() { INPUT_H } else { 0.0 }).min(h)),
            None => h,
        } as u16;
        if want != rect.h {
            rect = place_right(&xc, cfg, want);
            xc.conn.configure_window(win, &ConfigureWindowAux::new().y(rect.y as i32).height(want as u32))?;
            let _ = xc.round_corners(win, W as u16, want, 12);
            redraw = true;
        }
        st.follow();
        // (also the frame after a glide ends, whatever came in then: it's drawn where it stopped)
        if redraw || gliding || (row, col) != before {
            paint(&st, &rows, detail.as_ref(), (row, col), rect.h)?;
        }
    }

    xc.conn.ungrab_keyboard(0u32)?;
    xc.conn.ungrab_pointer(0u32)?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    if st.hsp.dirty {
        // closed right after moving the slider
        let _ = hotspot::set_limit(st.hsp.limit);
    }
    if let Some(cmd) = after {
        std::thread::sleep(Duration::from_millis(120));
        sys::spawn(&cmd);
    }
    Ok(())
}

/// The next message; while something glides, `frame` when a frame's time passes without one.
pub(crate) fn wait<M>(rx: &Receiver<M>, gliding: bool, frame: impl Fn() -> M) -> Option<M> {
    if !gliding {
        return rx.recv().ok();
    }
    match rx.recv_timeout(FRAME) {
        Ok(m) => Some(m),
        Err(RecvTimeoutError::Timeout) => Some(frame()),
        Err(RecvTimeoutError::Disconnected) => None,
    }
}

/// While dragging: a mouse moves far more often than the screen shows a frame, so wait for the
/// next frame and take the newest of the moves (`motion`) that came in. The first message that
/// isn't one comes back too.
pub(crate) fn newest<E, M>(rx: &Receiver<M>, last: &mut Instant, first: E, motion: impl Fn(M) -> Result<E, M>) -> (E, Option<M>) {
    std::thread::sleep(FRAME.saturating_sub(last.elapsed()));
    *last = Instant::now();
    let mut e = first;
    while let Ok(m) = rx.try_recv() {
        match motion(m) {
            Ok(newer) => e = newer,
            Err(other) => return (e, Some(other)),
        }
    }
    (e, None)
}

/// Apply a background result to the state (and the open details page).
fn apply(m: Msg, st: &mut State, d: Option<&mut Detail>, p: &Palette) {
    let listed = |d: &Detail, st: &State| detail_rows(d, st, p).iter().any(|r| matches!(r.act, Act::Net(_) | Act::Dev(_)));
    let had = d.as_ref().is_some_and(|d| listed(d, st));
    let keep = d.as_ref().and_then(|d| detail_rows(d, st, p).get(d.sel).map(|r| r.key()));
    match m {
        Msg::Nets(mut n, done) => {
            // our own hotspot may show up in the scan
            if let Some(hs) = &st.hs {
                n.retain(|i| i.id != hs.ssid);
            }
            // the list can see the network joined before `wifi_status` did: the header, the tile
            // and Share go by st.wifi, so it follows the list
            if let Some(a) = n.iter().find(|i| i.active) {
                st.wifi.ssid = Some(a.id.clone());
            }
            st.nets = n;
            st.scanning &= !done;
        }
        Msg::Devs(n, done) => {
            st.devs = n;
            st.bt_scanning &= !done;
        }
        Msg::Wifi(w) => st.wifi = w,
        Msg::Bt(b) => {
            st.bt_bat = if b.as_ref().is_some_and(|b| b.1.is_some()) { sys::bt_connected_battery() } else { None };
            st.bt = b;
        }
        Msg::Hs(h) => {
            st.hs_on = h.on;
            st.hs = Some(h);
            st.hs_busy = false;
        }
        Msg::HsLive(l) => st.hsp.live = l,
        Msg::Gpu(g) => {
            st.gpu = g;
            st.gpu_busy = false;
        }
        Msg::Msi(m) => {
            st.cpu_temp = m.as_ref().and_then(|m| m.cpu_temp).or_else(msi::cpu_temp);
            st.msi = m;
        }
        Msg::Done(r) => {
            st.hs_busy = false;
            st.gpu_busy = false;
            if let Some(d) = d {
                d.busy = false;
                (d.status, d.status_err) = match r {
                    Ok(s) => (s, false),
                    Err(s) => (s, true),
                };
            } else if let Err(e) = r {
                // the page was closed: say it in a notification instead
                let _ = sys::run_ok("notify-send", &["-t", "4000", "-h", dusk_core::volume::ERROR_HINT, "Quick settings", &e]);
            }
            return;
        }
        Msg::NeedNetPassword(it) => {
            if let Some(d) = d {
                d.busy = false;
                d.status.clear();
                d.input = Some((Input::NetPassword(it), String::new()));
            }
            return;
        }
        Msg::X(_) | Msg::NeedSudo(_) | Msg::HsLimit(_) | Msg::Frame => return,
    }
    // keep the cursor on the same network / device when the list changes under it
    if let (Some(d), Some(k)) = (d, keep) {
        let rows = detail_rows(d, st, p);
        if !had && listed(d, st) {
            // the first list: the cursor goes on something you could join
            d.sel = rows.iter().position(|r| matches!(r.act, Act::Net(_) | Act::Dev(_)) && !r.active).unwrap_or(0);
        } else if let Some(i) = rows.iter().position(|r| r.key() == k) {
            d.sel = i;
        }
        fix_sel(d, &rows, 1);
    }
}

/// Run `f` on a worker thread; it reports back through `tx`.
fn bg(tx: &Sender<Msg>, f: impl FnOnce(&Sender<Msg>) + Send + 'static) {
    let tx = tx.clone();
    std::thread::spawn(move || f(&tx));
}

/// Move to another row, keeping roughly the same horizontal position.
fn move_row(rows: &[Vec<(Item, x::Rect)>], row: &mut usize, col: &mut usize, to: usize) {
    let to = to.min(rows.len() - 1);
    let (from_n, to_n) = (rows[*row].len(), rows[to].len());
    *col = if from_n <= 1 || to_n <= 1 { (*col).min(to_n - 1) } else { ((*col as f64) * (to_n - 1) as f64 / (from_n - 1) as f64).round() as usize };
    *row = to;
}

fn hit(rows: &[Vec<(Item, x::Rect)>], x: f64, y: f64) -> Option<(usize, usize)> {
    for (ri, r) in rows.iter().enumerate() {
        for (ci, (_, rr)) in r.iter().enumerate() {
            if x >= rr.x as f64 && x < rr.x as f64 + rr.w as f64 && y >= rr.y as f64 && y < rr.y as f64 + rr.h as f64 {
                return Some((ri, ci));
            }
        }
    }
    None
}

fn page_for(it: Item) -> Option<Page> {
    match it {
        Item::Wifi => Some(Page::Wifi),
        Item::Bt => Some(Page::Bt),
        Item::Hotspot => Some(Page::Hotspot),
        Item::Gpu => Some(Page::Gpu),
        Item::Fans => Some(Page::Fans),
        _ => None,
    }
}

/// Tiles with a › on the right (a details page, or a popup of their own).
fn has_more(it: Item) -> bool {
    page_for(it).is_some() || matches!(it, Item::Send | Item::Vault)
}

/// The vault through rbw: None when rbw isn't installed or has no account yet.
fn vault_state() -> Option<bool> {
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("rbw").is_file()));
    if !on_path {
        return None;
    }
    let cfg = dusk_core::config::home().join(".config/rbw/config.json");
    let set_up = std::fs::read_to_string(cfg).is_ok_and(|s| s.contains('@'));
    set_up.then(|| sys::run_ok("rbw", &["unlocked"]))
}

/// dusk-send takes a moment to start (its certificate, the first time): wait up to 2 s.
fn wait_for_send() -> bool {
    (0..20).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        send_running()
    })
}

/// Is dusk-send receiving? (its pid file names a live dusk-send)
fn send_running() -> bool {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let Some(pid) = std::fs::read_to_string(format!("{dir}/dusk-send.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok()) else { return false };
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-send")
}

fn picker_for(it: Item) -> Option<&'static str> {
    match it {
        Item::Vol | Item::Mic => Some("dusk-pick audio"),
        Item::Send => Some("dusk-pick send"),
        Item::Vault => Some("dusk-pick vault"),
        _ => None,
    }
}

fn set_wifi(st: &mut State, on: bool) {
    sys::run_ok("nmcli", &["radio", "wifi", if on { "on" } else { "off" }]);
    st.wifi.enabled = on;
    if !on {
        st.wifi.ssid = None;
        st.nets.clear();
        // the radio going off takes the hotspot with it
        if st.hs_on {
            std::thread::spawn(|| hotspot::stop(None));
        }
        st.hs_on = false;
    }
    sys::poke_bar();
}

fn set_bt(st: &mut State, on: bool, tx: &Sender<Msg>, p: Option<&Palette>) {
    if let Some((cur, dev)) = &mut st.bt {
        *cur = on;
        if !on {
            *dev = None;
            st.devs.clear();
        }
        st.bt_scanning = on && p.is_some();
        let p = p.cloned();
        // powering the adapter takes a moment
        bg(tx, move |tx| {
            sources::set_toggle(Kind::Bluetooth, on);
            sys::poke_bar();
            let _ = tx.send(Msg::Bt(sys::bluetooth()));
            if let (true, Some(p)) = (on, p) {
                let _ = tx.send(Msg::Devs(sources::bluetooth(&p), false));
                let _ = tx.send(Msg::Devs(sources::refresh(Kind::Bluetooth, &p).unwrap_or_default(), true));
            }
        });
    }
}

/// Start or stop the hotspot in the background. `password` is for sudo, when it asked.
fn toggle_hotspot(st: &mut State, tx: &Sender<Msg>, password: Option<String>) {
    if st.hs_busy {
        return;
    }
    if st.hsp.dirty {
        // it starts with the limit you see
        st.hsp.dirty = false;
        let _ = hotspot::set_limit(st.hsp.limit);
    }
    st.hs_busy = true;
    let on = st.hs_on;
    st.hsp.turn_off = on;
    bg(tx, move |tx| {
        let r = if on { hotspot::stop(password.as_deref()) } else { hotspot::start(password.as_deref()) };
        let r = match r {
            Ok(()) => Ok(if on { "Hotspot off" } else { "Hotspot on" }.to_string()),
            Err(StartErr::NeedPassword) => {
                let _ = tx.send(Msg::NeedSudo(Page::Hotspot));
                return;
            }
            Err(StartErr::Msg(m)) => Err(m),
        };
        let _ = tx.send(Msg::Hs(hotspot::read()));
        let _ = tx.send(Msg::HsLive(hotspot::live()));
        let _ = tx.send(Msg::Done(r));
    });
}

/// Change something about the running hotspot in the background; `ok` is what to say after.
fn hs_do(st: &mut State, tx: &Sender<Msg>, ok: String, f: impl FnOnce() -> Result<(), StartErr> + Send + 'static) {
    st.hsp.turn_off = false;
    bg(tx, move |tx| {
        let r = match f() {
            Ok(()) => Ok(ok),
            // Dusk was updated while it was on: the new helper has to be installed first
            Err(StartErr::NeedPassword) => {
                let _ = tx.send(Msg::NeedSudo(Page::Hotspot));
                return;
            }
            Err(StartErr::Msg(m)) => Err(m),
        };
        let _ = tx.send(Msg::HsLive(hotspot::live()));
        let _ = tx.send(Msg::Done(r));
    });
}

/// Show a new data limit, and use it once it has stayed there for a moment.
fn set_hs_limit(st: &mut State, mb: u64, tx: &Sender<Msg>) -> bool {
    if st.hsp.limit == mb {
        return false;
    }
    st.hsp.limit = mb;
    st.hsp.dirty = true;
    st.hsp.change += 1;
    let n = st.hsp.change;
    bg(tx, move |tx| {
        std::thread::sleep(Duration::from_millis(500));
        let _ = tx.send(Msg::HsLimit(n));
    });
    true
}

fn commit_hs_limit(st: &mut State, tx: &Sender<Msg>) {
    st.hsp.dirty = false;
    let mb = st.hsp.limit;
    let ok = if mb == 0 { "No data limit".to_string() } else { format!("Stops at {}", hotspot::limit_label(mb)) };
    hs_do(st, tx, ok, move || hotspot::set_limit(mb));
}

/// Turn the NVIDIA card on or off in the background. `password` is for sudo, when it asked.
fn toggle_gpu(st: &mut State, tx: &Sender<Msg>, password: Option<String>) {
    if st.gpu_busy || st.gpu == gpu::State::None {
        return;
    }
    st.gpu_busy = true;
    let on = st.gpu.is_off();
    bg(tx, move |tx| {
        let r = match gpu::set(on, password.as_deref()) {
            Ok(m) => Ok(m),
            Err(StartErr::NeedPassword) => {
                let _ = tx.send(Msg::NeedSudo(Page::Gpu));
                return;
            }
            Err(StartErr::Msg(m)) => Err(m),
        };
        let _ = tx.send(Msg::Gpu(gpu::state()));
        let _ = tx.send(Msg::Done(r));
    });
}

/// Press / toggle a main-page item.
fn activate(st: &mut State, it: Item, tx: &Sender<Msg>) -> Press {
    match it {
        Item::Wifi => {
            let on = !st.wifi.enabled;
            set_wifi(st, on);
        }
        Item::Bt => {
            let on = st.bt.as_ref().map(|b| !b.0).unwrap_or(false);
            set_bt(st, on, tx, None);
        }
        Item::Hotspot => toggle_hotspot(st, tx, None),
        // takes a logout and ~30 s: the page says so before anything happens
        Item::Gpu => return Press::Open(Page::Gpu),
        Item::Dnd => {
            let f = sys::dnd_file();
            if st.dnd {
                let _ = std::fs::remove_file(&f);
            } else {
                let _ = std::fs::create_dir_all(sys::cache_dir());
                let _ = std::fs::write(&f, "");
            }
            st.dnd = !st.dnd;
        }
        Item::Awake => {
            st.awake = !st.awake;
            sys::set_caffeine(st.awake, &Config::load());
            sys::poke_bar();
        }
        Item::Mic => {
            toggle_mute(st, Item::Mic);
        }
        // opens the vault (it asks for the master password when locked)
        Item::Vault => return Press::Run("dusk-pick vault".into()),
        // Cooler Boost on (nothing else), off and the fans back to Auto; the mode stays as picked.
        // Without the driver, the page says how to get it.
        Item::Fans => match &st.msi {
            Some(m) if m.boost => {
                msi_set(st, tx, "boost", "off", None);
                msi_set(st, tx, "fan", "auto", None);
            }
            Some(_) => msi_set(st, tx, "boost", "on", None),
            None => return Press::Open(Page::Fans),
        },
        Item::Send => {
            let on = !st.send_on;
            let _ = std::process::Command::new("dusk-send").arg(if on { "on" } else { "off" }).status();
            st.send_on = if on { wait_for_send() } else { false };
        }
        Item::Night => {
            st.night = !st.night;
            dusk_core::gamma::set_night(&Config::load().night, st.night);
        }
        Item::Saver => {
            use dusk_core::gamma;
            // turning off an automatic saver must stick until the charger goes in
            let next = match (st.saver, gamma::saver_state().as_str()) {
                (true, "auto") => "off",
                (true, _) => "",
                (false, _) => "on",
            };
            gamma::set_saver(next);
            st.saver = !st.saver;
            sys::poke_bar(); // the bar applies it (compositor, power profile, brightness)
        }
        Item::Vol | Item::Light => {
            toggle_mute(st, it);
        }
        Item::Prev | Item::Play | Item::Next => {
            let cmd = match it {
                Item::Prev => "previous",
                Item::Next => "next",
                _ => "play-pause",
            };
            sys::run_ok("playerctl", &["-p", &sys::player(), cmd]);
            std::thread::sleep(Duration::from_millis(150));
            st.media = media(st.media.as_ref());
        }
        Item::Shot => return Press::Run("dusk-pick screenshot --mode area".into()),
        Item::Settings => return Press::Run("dusk".into()),
        Item::Lock => return Press::Run("loginctl lock-session".into()),
        Item::Power => return Press::Run("dusk-pick power".into()),
    }
    Press::Stay
}

fn toggle_mute(st: &mut State, it: Item) -> bool {
    match it {
        Item::Vol => {
            dusk_core::volume::toggle_mute(false);
            st.vol = dusk_core::volume::get();
            true
        }
        Item::Mic => {
            dusk_core::volume::toggle_mute(true);
            st.mic = sys::mic();
            true
        }
        _ => false,
    }
}

fn nudge(st: &mut State, it: Item, by: i32) -> bool {
    let cur = match it {
        Item::Vol => st.vol.map(|v| v.0),
        Item::Light => st.light,
        _ => None,
    };
    if it == Item::Vol {
        // up to 200 %, stopping once at 100 % (the hint below the slider says why)
        let Some(r) = dusk_core::volume::step(by > 0, by.unsigned_abs() as u8) else { return false };
        let (dusk_core::volume::Step::Level(v, m) | dusk_core::volume::Step::Held(v, m)) = r;
        st.vol = Some((v, m));
        return true;
    }
    match cur {
        Some(c) => set_level(st, it, (c as i32 + by).clamp(0, 100) as f64, false),
        None => false,
    }
}

/// The mouse is at `x` on a slider: pressed there, or dragging (`held`).
fn set_from_x(st: &mut State, it: Item, r: x::Rect, x: f64, held: bool) -> bool {
    let (t0, t1) = track(r);
    set_level(st, it, ((x - t0) / (t1 - t0) * 100.0).clamp(0.0, 100.0), held)
}

fn set_level(st: &mut State, it: Item, v: f64, held: bool) -> bool {
    use dusk_core::{light, volume};
    // never fully black: a 0 backlight looks like a dead screen
    let v = if it == Item::Light { v.max(1.0) } else { v };
    let at = match it {
        Item::Vol if st.vol.is_some() => &mut st.vol_at,
        Item::Light if st.light.is_some() => &mut st.light_at,
        _ => return false,
    };
    if at.to() == v {
        return false;
    }
    if held {
        at.hold(v);
    } else {
        at.go(v);
    }
    match it {
        Item::Vol => {
            volume::set(v);
            st.vol = st.vol.map(|(_, muted)| (v.round() as u8, muted));
        }
        // (the bar hears of it from the kernel)
        _ => {
            if held {
                light::set(v);
            } else {
                light::fade(v);
            }
            st.light = Some(v.round() as u8);
        }
    }
    if held {
        volume::drag(v);
    } else {
        volume::click(v);
    }
    true
}

/// Slider track x range inside its row: after the icon cell, before the percent.
fn track(r: x::Rect) -> (f64, f64) {
    (r.x as f64 + 48.0, r.x as f64 + r.w as f64 - 58.0)
}

// ---------------------------------------------------------------- details pages

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Wifi,
    Bt,
    Hotspot,
    Gpu,
    Fans,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Wifi => "Wi-Fi",
            Page::Bt => "Bluetooth",
            Page::Hotspot => "Hotspot",
            Page::Gpu => "NVIDIA card",
            Page::Fans => "Fans and power",
        }
    }

    /// Its icon, its colour, what it's doing, and its switch (None: no switch).
    fn head(self, st: &State, p: &Palette) -> (&'static str, Rgb, String, Option<bool>) {
        match self {
            Page::Wifi => {
                let sub = match (&st.wifi.ssid, st.wifi.enabled) {
                    (_, false) => "Off".to_string(),
                    (Some(s), _) => format!("Connected to {s}"),
                    (None, _) if st.wifi.wired => "Not connected · a cable is".into(),
                    (None, _) => "Not connected".into(),
                };
                (if st.wifi.enabled { G_WIFI } else { G_WIFI_OFF }, p.accent, sub, Some(st.wifi.enabled))
            }
            Page::Bt => match &st.bt {
                None => (G_BT_OFF, p.overlay2, "No adapter".into(), None),
                Some((on, dev)) => {
                    let sub = match (on, dev, st.bt_bat) {
                        (false, ..) => "Off".to_string(),
                        (true, Some(d), Some(b)) => format!("{d} · battery {b} %"),
                        (true, Some(d), None) => format!("Connected to {d}"),
                        (true, None, _) => "On, nothing connected".into(),
                    };
                    (if *on { G_BT } else { G_BT_OFF }, p.blue, sub, Some(*on))
                }
            },
            Page::Hotspot => {
                let sub = match (st.hs_busy, st.hs_on, &st.wifi.ssid) {
                    (true, true, _) => "Stopping…".to_string(),
                    (true, false, _) => "Starting…".into(),
                    (_, true, _) if st.hsp.live.reached => "Data limit reached".into(),
                    (_, true, Some(s)) => format!("Sharing {s}{}", if st.hsp.live.locked { " · locked" } else { "" }),
                    (_, true, None) => "On".into(),
                    _ => "Off".into(),
                };
                (G_HOTSPOT, p.teal, sub, Some(st.hs_on))
            }
            Page::Gpu => {
                let off = st.gpu.is_off();
                let sub = match (st.gpu_busy, off) {
                    (true, true) => "Turning on…".to_string(),
                    (true, false) => "Turning off, about half a minute".into(),
                    _ => ui::capital(st.gpu.label()),
                };
                (G_GPU, p.green, sub, Some(!off))
            }
            Page::Fans => {
                let part = |n: &str, t: Option<u32>, f: Option<u32>| t.map(|t| format!("{n} {t}°{}", f.map(|f| format!(" fan {f} %")).unwrap_or_default()));
                let sub = match &st.msi {
                    Some(m) => {
                        let gpu = part("GPU", m.gpu_temp.map(|t| t as u32), m.gpu_fan.map(|f| f as u32)).unwrap_or_else(|| "GPU asleep".into());
                        format!("{} · {gpu}", part("CPU", m.cpu_temp.map(|t| t as u32), m.cpu_fan.map(|f| f as u32)).unwrap_or_else(|| "CPU".into()))
                    }
                    None => part("CPU", st.cpu_temp, None).unwrap_or_default(),
                };
                let c = match st.cpu_temp {
                    Some(t) if t >= 85 => p.red,
                    Some(t) if t >= 70 => p.peach,
                    _ => p.sky,
                };
                (G_FAN, c, sub, None)
            }
        }
    }
}

enum Input {
    NetPassword(sources::Item),
    HsName,
    HsPassword,
    HsLimit,
    /// The user's own password for sudo, the first time (installs the page's root helper).
    Sudo,
}

/// A network shown as a QR code.
struct Share {
    title: &'static str,
    ssid: String,
    password: Option<String>,
}

struct Detail {
    page: Page,
    sel: usize,
    scroll: usize,
    status: String,
    status_err: bool,
    busy: bool,
    input: Option<(Input, String)>,
    share: Option<Share>,
    /// First `d` of `dd` (forget).
    pending_d: bool,
    /// Dragging the data limit.
    drag: bool,
    /// Opened straight from the bar (`dusk-pick wifi`): Esc closes the panel instead of going
    /// back to the main page (h still goes back).
    direct: bool,
}

enum Flow {
    Stay,
    Back,
    Close,
}

#[derive(Clone)]
enum Act {
    None,
    Toggle,
    /// Fans page: a performance mode, a fan mode, Cooler Boost, a charge limit, the
    /// "Eco on battery" switch, installing the driver.
    Mode(String),
    Fan(String),
    Boost,
    Limit(u32),
    EcoAuto,
    InstallDriver,
    Share,
    Net(sources::Item),
    Dev(sources::Item),
    HsName,
    HsPass,
    HsShare,
    /// Pause this device, or let it go on.
    HsDev(hotspot::Device),
    HsLock,
    HsLimit,
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Item,
    /// Section caption, not selectable.
    Header,
    /// Information line, not selectable.
    Note,
}

struct Row {
    icon: &'static str,
    color: Rgb,
    label: String,
    detail: String,
    active: bool,
    style: Style,
    act: Act,
}

impl Row {
    fn item(icon: &'static str, color: Rgb, label: impl Into<String>, detail: impl Into<String>, act: Act) -> Row {
        Row { icon, color, label: label.into(), detail: detail.into(), active: false, style: Style::Item, act }
    }
    fn header(label: impl Into<String>, right: impl Into<String>, p: &Palette) -> Row {
        Row { style: Style::Header, ..Row::item("", p.overlay2, label, right, Act::None) }
    }
    fn note(icon: &'static str, color: Rgb, label: impl Into<String>) -> Row {
        Row { style: Style::Note, ..Row::item(icon, color, label, "", Act::None) }
    }
    fn selectable(&self) -> bool {
        self.style == Style::Item
    }
    /// Stable identity, to keep the cursor in place when lists refresh.
    fn key(&self) -> String {
        match &self.act {
            Act::Net(i) | Act::Dev(i) => format!("i:{}", i.id),
            Act::None => format!("n:{}", self.label),
            Act::Toggle => "toggle".into(),
            Act::Share => "share".into(),
            Act::HsName => "name".into(),
            Act::HsPass => "pass".into(),
            Act::HsShare => "hsshare".into(),
            Act::HsDev(d) => format!("hsdev:{}", d.mac),
            Act::HsLock => "hslock".into(),
            Act::HsLimit => "hslimit".into(),
            Act::Mode(m) => format!("mode:{m}"),
            Act::Fan(f) => format!("fan:{f}"),
            Act::Boost => "boost".into(),
            Act::Limit(n) => format!("limit:{n}"),
            Act::EcoAuto => "ecoauto".into(),
            Act::InstallDriver => "driver".into(),
        }
    }
}

fn open_page(page: Page, st: &mut State, tx: &Sender<Msg>, p: &Palette) -> Detail {
    match page {
        Page::Wifi if st.wifi.enabled => scan_wifi(st, tx, p, false),
        Page::Bt if st.bt.as_ref().map(|b| b.0).unwrap_or(false) => scan_bt(st, tx, p),
        Page::Hotspot => {
            bg(tx, |tx| {
                let _ = tx.send(Msg::Hs(hotspot::read()));
            });
            st.hsp.watch.store(true, Ordering::Relaxed);
            if !std::mem::replace(&mut st.hsp.watching, true) {
                let watch = st.hsp.watch.clone();
                bg(tx, move |tx| loop {
                    if watch.load(Ordering::Relaxed) && tx.send(Msg::HsLive(hotspot::live())).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(3));
                });
            }
        }
        // live temperatures and fan speeds while the panel is open
        Page::Fans => bg(tx, |tx| loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if tx.send(Msg::Msi(msi::state())).is_err() {
                break;
            }
        }),
        _ => {}
    }
    Detail { page, sel: 0, scroll: 0, status: String::new(), status_err: false, busy: false, input: None, share: None, pending_d: false, drag: false, direct: false }
}

fn scan_wifi(st: &mut State, tx: &Sender<Msg>, p: &Palette, wait: bool) {
    if st.scanning {
        return;
    }
    st.scanning = true;
    let p = p.clone();
    bg(tx, move |tx| {
        if wait {
            // the radio needs a moment after switching on
            std::thread::sleep(Duration::from_millis(1500));
        }
        let _ = tx.send(Msg::Nets(sources::wifi(&p), false));
        let _ = tx.send(Msg::Nets(sources::refresh(Kind::Wifi, &p).unwrap_or_default(), true));
    });
}

fn scan_bt(st: &mut State, tx: &Sender<Msg>, p: &Palette) {
    if st.bt_scanning {
        return;
    }
    st.bt_scanning = true;
    let p = p.clone();
    bg(tx, move |tx| {
        let _ = tx.send(Msg::Devs(sources::bluetooth(&p), false));
        let _ = tx.send(Msg::Devs(sources::refresh(Kind::Bluetooth, &p).unwrap_or_default(), true));
    });
}

fn detail_rows(d: &Detail, st: &State, p: &Palette) -> Vec<Row> {
    let mut v = vec![];
    match d.page {
        Page::Wifi if st.wifi.enabled => {
            v.push(Row::header("Networks", if st.scanning { "looking…".to_string() } else { format!("{} found", st.nets.len()) }, p));
            for n in &st.nets {
                v.push(Row { active: n.active, ..Row::item(n.icon, n.icon_color, n.label.clone(), n.detail.clone(), Act::Net(n.clone())) });
                // sharing goes right under the network it shares
                if n.active && st.wifi.ssid.as_deref() == Some(n.id.as_str()) {
                    v.push(Row::item(G_QR, p.mauve, format!("Share {}", n.label), "QR code", Act::Share));
                }
            }
            if st.nets.is_empty() && !st.scanning {
                v.push(Row::note("", p.overlay2, "None in reach. Press r to look again."));
            }
            // connected but not in the list (yet): Share at the end, as before
            if let Some(ssid) = st.wifi.ssid.as_ref().filter(|_| !v.iter().any(|r| matches!(r.act, Act::Share))) {
                v.push(Row::header("", "", p));
                v.push(Row::item(G_QR, p.mauve, format!("Share {ssid}"), "QR code", Act::Share));
            }
        }
        Page::Bt if st.bt.as_ref().is_some_and(|b| b.0) => {
            v.push(Row::header("Devices", if st.bt_scanning { "looking…".to_string() } else { format!("{} found", st.devs.len()) }, p));
            for n in &st.devs {
                v.push(Row { active: n.active, ..Row::item(n.icon, n.icon_color, n.label.clone(), n.detail.clone(), Act::Dev(n.clone())) });
            }
            if st.devs.is_empty() && !st.bt_scanning {
                v.push(Row::note("", p.overlay2, "None in reach. Put it in pairing mode,"));
                v.push(Row::note("", p.overlay2, "then press r to look again."));
            }
        }
        // off (or no adapter): the page says so itself
        Page::Wifi | Page::Bt => {}
        Page::Hotspot => {
            match &st.hs {
                Some(hs) => {
                    v.push(Row::item(G_PENCIL, p.lavender, "Name", hs.ssid.clone(), Act::HsName));
                    v.push(Row::item(G_KEY, p.yellow, "Password", hs.password.clone(), Act::HsPass));
                    v.push(Row::item(G_QR, p.mauve, "Show QR code", "for phones to join", Act::HsShare));
                }
                None => v.push(Row::note("", p.overlay2, "Loading…")),
            }
            let live = &st.hsp.live;
            let on = st.hs_on && !st.hs_busy;
            if on {
                let what = if live.locked { "nobody new can join" } else { "new devices can join" };
                v.push(Row { active: live.locked, ..Row::item(if live.locked { G_LOCK } else { G_UNLOCK }, p.peach, "Lock", what, Act::HsLock) });
            }
            v.push(Row::item(G_LIMIT, p.teal, "Data limit", hotspot::limit_label(st.hsp.limit), Act::HsLimit));
            if let Some(used) = live.used.filter(|_| on) {
                let used = dusk_core::storage::human(used);
                v.push(match st.hsp.limit {
                    _ if live.reached => Row::note(G_WARN, p.peach, format!("All {used} used, so nobody has internet")),
                    0 => Row::note("", p.overlay2, format!("{used} used since you turned it on")),
                    mb => Row::note("", p.overlay2, format!("{used} of {} used", hotspot::limit_label(mb))),
                });
            }
            if on {
                v.push(Row::header("Devices", if live.devices.is_empty() { String::new() } else { format!("{} connected", live.devices.len()) }, p));
                for d in &live.devices {
                    let n = d.name.to_lowercase();
                    let icon = if ["laptop", "desktop", "book", "pc"].iter().any(|w| n.contains(w)) { G_LAPTOP } else { G_PHONE };
                    let how = if d.paused { "paused".to_string() } else { dusk_core::storage::human(d.bytes) };
                    v.push(Row::item(icon, if d.paused { p.overlay2 } else { p.blue }, d.name.clone(), how, Act::HsDev(d.clone())));
                }
                if live.devices.is_empty() {
                    v.push(Row::note("", p.overlay2, if live.locked { "None, and it's locked: unlock it to join" } else { "None yet. Show the QR code to join." }));
                }
            }
            if !hotspot::have_hostapd() {
                v.push(Row::note(G_WARN, p.red, "Needs hostapd: sudo pacman -S hostapd"));
            } else if !hotspot::have_dnsmasq() {
                v.push(Row::note(G_WARN, p.red, "Needs dnsmasq: sudo pacman -S dnsmasq"));
            } else if let Some(b) = st.hs.as_ref().and_then(|h| h.blocked.as_ref()).filter(|_| !on) {
                v.push(Row::note(G_WARN, p.peach, format!("No hotspot on your Wi-Fi's channel ({})", b.channel)));
                v.push(Row::note("", p.overlay2, if b.instead.is_some() { "Join a 2.4 GHz network, or set the" } else { "Join a 2.4 GHz network instead." }));
                if let Some(c) = b.instead {
                    v.push(Row::note("", p.overlay2, format!("router's 5 GHz Wi-Fi to channel {c}.")));
                }
            } else if st.wifi.ssid.is_none() && !st.wifi.wired {
                v.push(Row::note(G_WARN, p.peach, "You're offline, so it shares no internet"));
            } else if !on {
                v.push(Row::note(G_INFO, p.overlay2, "Your own Wi-Fi stays connected"));
            }
        }
        Page::Gpu => {
            v.push(Row::note(G_INFO, p.overlay2, "Intel always draws the screen"));
            match st.gpu {
                gpu::State::On { .. } => {
                    v.push(Row::note("", p.overlay2, "Apps use the card only with prime-run."));
                    v.push(Row::note("", p.overlay2, "Off: nothing can wake it until you turn"));
                    v.push(Row::note("", p.overlay2, "it on again. That saves battery."));
                }
                gpu::State::OffPending => {
                    v.push(Row::note(G_WARN, p.peach, "Log out to finish turning it off"));
                }
                _ => {
                    v.push(Row::note("", p.overlay2, "It stays off, even after a restart."));
                    v.push(Row::note("", p.overlay2, "To use it: turn it on, log out and in,"));
                    v.push(Row::note("", p.overlay2, "then start apps with prime-run."));
                }
            }
        }
        Page::Fans => fans_rows(&mut v, st, p),
    }
    v
}

/// The Fans & power page: readings, then performance mode, fans, battery.
fn fans_rows(v: &mut Vec<Row>, st: &State, p: &Palette) {
    let Some(m) = &st.msi else {
        v.push(Row::note(G_INFO, p.overlay2, "Changing the fans and modes needs"));
        v.push(Row::note("", p.overlay2, "the newer msi-ec driver (AUR)."));
        v.push(Row::item(G_FAN, p.sky, "Install it", "in a terminal", Act::InstallDriver));
        return;
    };
    v.push(Row::header("Performance", "", p));
    if !m.modes.contains(&m.mode) {
        // after a restart, until a mode is picked (Dusk sets yours again at login)
        v.push(Row::note(G_INFO, p.overlay2, "Now: as MSI sets it"));
    }
    let icons = [("eco", G_SAVER, p.green), ("comfort", G_SPEED, p.sky), ("sport", G_SPEED, p.peach), ("turbo", G_ROCKET, p.red)];
    for mode in &m.modes {
        let (g, c) = icons.iter().find(|(n, _, _)| n == mode).map(|(_, g, c)| (*g, *c)).unwrap_or((G_SPEED, p.sky));
        v.push(Row { active: &m.mode == mode, ..Row::item(g, c, msi::title(mode), msi::describe_mode(mode), Act::Mode(mode.clone())) });
    }
    let auto = Config::load().power.eco_on_battery;
    v.push(Row { active: auto, ..Row::item(G_BATT, p.green, "Eco on battery", if auto { "On" } else { "Off" }, Act::EcoAuto) });
    v.push(Row::header("Fans", "", p));
    for f in &m.fans {
        v.push(Row { active: &m.fan == f && !m.boost, ..Row::item(G_FAN, p.sky, msi::title(f), msi::describe_fan(f), Act::Fan(f.clone())) });
    }
    v.push(Row { active: m.boost, ..Row::item(G_FAN, p.peach, "Cooler Boost", if m.boost { "On (loud)" } else { "Full speed" }, Act::Boost) });
    if let Some(limit) = m.limit {
        v.push(Row::header("Battery", "", p));
        for (n, what) in [(100u32, "Charge to 100 %"), (80, "Kinder to it"), (60, "Always plugged in")] {
            let label = if n == 100 { "Full".to_string() } else { format!("{n} %") };
            v.push(Row { active: limit == n || (n == 100 && limit > 95), ..Row::item(G_BATT, p.yellow, label, what, Act::Limit(n)) });
        }
    }
}

/// Change an MSI setting (through the root helper; the first time it asks for the password).
fn msi_set(st: &mut State, tx: &Sender<Msg>, what: &str, value: &str, password: Option<String>) {
    st.msi_pending = Some((what.into(), value.into()));
    let (w, v) = (what.to_string(), value.to_string());
    bg(tx, move |tx| {
        let r = match msi::set(&w, &v, password.as_deref()) {
            Ok(m) => {
                // set again at login if the laptop forgets it (it does after a restart)
                msi::remember(&w, &v);
                Ok(m)
            }
            Err(dusk_core::root::Err::NeedPassword) => {
                let _ = tx.send(Msg::NeedSudo(Page::Fans));
                return;
            }
            Err(dusk_core::root::Err::Msg(m)) => Err(m),
        };
        let _ = tx.send(Msg::Msi(msi::state()));
        let _ = tx.send(Msg::Done(r));
    });
}

/// Install the msi-ec driver in a terminal (yay asks for the password there), then load it.
fn install_driver() -> Result<String, String> {
    let has = |b: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(b).is_file()));
    if !has("yay") {
        return Err("yay isn't installed (dusk install sets it up)".into());
    }
    let script = sys::cache_dir().join("install-msi-ec.sh");
    let body = format!(
        "#!/bin/sh\necho 'Installing the msi-ec driver (fan and performance control) from the AUR.'\necho\nyay -S --needed {pkg} && sudo modprobe -r msi_ec; sudo modprobe msi_ec && [ -d /sys/devices/platform/msi-ec ] && echo && echo 'Done: open Fans & power in quick settings.' || echo 'It did not load: see the messages above.'\necho\nprintf 'Press Enter to close '\nread x\n",
        pkg = msi::DRIVER_PKG
    );
    std::fs::create_dir_all(sys::cache_dir()).map_err(|e| e.to_string())?;
    std::fs::write(&script, body).map_err(|e| e.to_string())?;
    let term = Config::load().terminal;
    std::process::Command::new(&term).arg("-e").arg("sh").arg(&script).spawn().map_err(|e| format!("{term}: {e}"))?;
    Ok("Installing in a terminal…".into())
}

/// Selectable rows that fit between the header and the bottom band.
fn visible_rows(d: &Detail, h: f64) -> usize {
    let bottom = h - FOOT - 4.0 - if d.input.is_some() { INPUT_H } else { 0.0 };
    ((bottom - TOP) / ROW_H).floor().max(1.0) as usize
}

/// Keep the cursor on a selectable row (searching in `dir` first) and in view.
fn fix_sel(d: &mut Detail, rows: &[Row], dir: i32) {
    if rows.is_empty() {
        d.sel = 0;
        return;
    }
    d.sel = d.sel.min(rows.len() - 1);
    if !rows[d.sel].selectable() {
        let fwd = (d.sel..rows.len()).find(|&i| rows[i].selectable());
        let back = (0..d.sel).rev().find(|&i| rows[i].selectable());
        d.sel = if dir >= 0 { fwd.or(back) } else { back.or(fwd) }.unwrap_or(0);
    }
}

fn clamp_scroll(d: &mut Detail, n_rows: usize, vis: usize) {
    if d.sel < d.scroll {
        d.scroll = d.sel;
    } else if d.sel >= d.scroll + vis {
        d.scroll = d.sel + 1 - vis;
    }
    // show the header above the first item when scrolled to it
    d.scroll = d.scroll.min(n_rows.saturating_sub(vis));
}

fn move_sel(d: &mut Detail, rows: &[Row], by: i32) {
    if rows.is_empty() {
        return;
    }
    let last = rows.len() as i32 - 1;
    let mut i = (d.sel as i32 + by).clamp(0, last);
    // skip captions and notes; stop at the ends
    while !rows[i as usize].selectable() {
        let n = i + by.signum();
        if n < 0 || n > last {
            break;
        }
        i = n;
    }
    if rows[i as usize].selectable() {
        d.sel = i as usize;
    }
}

#[allow(clippy::too_many_arguments)]
fn detail_key(d: &mut Detail, st: &mut State, k: Key, ctrl: bool, tx: &Sender<Msg>, p: &Palette, h: f64) -> Flow {
    if ctrl && matches!(k, Key::Char('c')) {
        return Flow::Close;
    }
    // typing into a field
    if let Some((_, buf)) = d.input.as_mut() {
        match k {
            Key::Escape => {
                d.input = None;
                d.status.clear();
            }
            Key::Char('[') if ctrl => d.input = None,
            Key::Backspace => {
                buf.pop();
            }
            Key::Char('u') if ctrl => buf.clear(),
            Key::Char('w') if ctrl => {
                let t = buf.trim_end().len();
                let cut = buf[..t].rfind(' ').map(|i| i + 1).unwrap_or(0);
                buf.truncate(cut);
            }
            Key::Char(c) if !ctrl => buf.push(c),
            Key::Enter => submit_input(d, st, tx, p),
            _ => {}
        }
        return Flow::Stay;
    }
    // looking at a QR code
    if let Some(s) = &d.share {
        match k {
            Key::Char('q') => return Flow::Close,
            Key::Escape | Key::Char('h') | Key::Left | Key::Backspace | Key::Enter => d.share = None,
            Key::Char('y') => match &s.password {
                Some(pw) => {
                    sources::copy_text(pw);
                    (d.status, d.status_err) = ("Password copied".into(), false);
                }
                None => (d.status, d.status_err) = ("It has no password".into(), false),
            },
            _ => {}
        }
        return Flow::Stay;
    }

    let rows = detail_rows(d, st, p);
    let vis = visible_rows(d, h);
    let dd = std::mem::take(&mut d.pending_d);
    let on_limit = matches!(rows.get(d.sel).map(|r| &r.act), Some(Act::HsLimit));
    match k {
        Key::Char(c @ ('h' | 'l' | 'H' | 'L')) if on_limit && !ctrl => {
            d.status.clear();
            let mb = hotspot::limit_step(st.hsp.limit, c.eq_ignore_ascii_case(&'l'), c.is_ascii_uppercase());
            set_hs_limit(st, mb, tx);
        }
        Key::Left | Key::Right if on_limit => {
            d.status.clear();
            let mb = hotspot::limit_step(st.hsp.limit, k == Key::Right, false);
            set_hs_limit(st, mb, tx);
        }
        Key::Char('q') => return Flow::Close,
        Key::Escape if d.direct => return Flow::Close,
        Key::Char('[') if ctrl && d.direct => return Flow::Close,
        Key::Escape | Key::Char('h') | Key::Left | Key::Backspace => return Flow::Back,
        Key::Char('[') if ctrl => return Flow::Back,
        Key::Down | Key::Char('j') | Key::Tab => move_sel(d, &rows, 1),
        Key::Char('n') if ctrl => move_sel(d, &rows, 1),
        Key::Up | Key::Char('k') => move_sel(d, &rows, -1),
        Key::Char('p') if ctrl => move_sel(d, &rows, -1),
        Key::Char('d') if ctrl => move_sel(d, &rows, (vis / 2).max(1) as i32),
        Key::Char('u') if ctrl => move_sel(d, &rows, -((vis / 2).max(1) as i32)),
        Key::PageDown => move_sel(d, &rows, vis as i32),
        Key::PageUp => move_sel(d, &rows, -(vis as i32)),
        Key::Char('g') | Key::Home => {
            d.sel = 0;
            fix_sel(d, &rows, 1);
        }
        Key::Char('G') | Key::End => {
            d.sel = rows.len().saturating_sub(1);
            fix_sel(d, &rows, -1);
        }
        Key::Enter | Key::Char(' ') | Key::Char('l') | Key::Right | Key::Char('e') => {
            match rows.get(d.sel).filter(|r| r.selectable()) {
                Some(r) => press_row(d, st, r.act.clone(), tx, p),
                // nothing to choose: it's the switch
                None if !matches!(k, Key::Char('l') | Key::Right) => press_row(d, st, Act::Toggle, tx, p),
                None => {}
            }
        }
        Key::Char('t') => press_row(d, st, Act::Toggle, tx, p),
        Key::Char('s') => match d.page {
            Page::Wifi => press_row(d, st, Act::Share, tx, p),
            Page::Hotspot => press_row(d, st, Act::HsShare, tx, p),
            Page::Bt | Page::Gpu | Page::Fans => {}
        },
        Key::Char('r') => match d.page {
            Page::Wifi if st.wifi.enabled => scan_wifi(st, tx, p, false),
            Page::Bt if st.bt.as_ref().map(|b| b.0).unwrap_or(false) => scan_bt(st, tx, p),
            _ => {}
        },
        Key::Char('d') if !dd => {
            if matches!(rows.get(d.sel).map(|r| &r.act), Some(Act::Net(_) | Act::Dev(_))) {
                d.pending_d = true;
                (d.status, d.status_err) = ("Press d again to forget it".into(), false);
            }
        }
        Key::Char('d') => {
            if let Some(r) = rows.get(d.sel) {
                forget(d, st, r.act.clone(), tx, p);
            }
        }
        _ => {}
    }
    if dd && !d.busy && d.status.starts_with("Press d again") {
        d.status.clear();
    }
    let rows = detail_rows(d, st, p);
    fix_sel(d, &rows, 1);
    clamp_scroll(d, rows.len(), visible_rows(d, h));
    Flow::Stay
}

/// Turn a connect attempt's result into messages.
fn report(tx: &Sender<Msg>, it: sources::Item, out: Outcome, ok: String, kind: Kind, p: &Palette) {
    let joined = ok.starts_with("Connected") && matches!(out, Outcome::Close | Outcome::Reload);
    match out {
        Outcome::NeedPassword => {
            let _ = tx.send(Msg::NeedNetPassword(it));
            return;
        }
        Outcome::Status(s) => {
            let _ = tx.send(Msg::Done(Err(s)));
        }
        Outcome::Close | Outcome::Reload => {
            let _ = tx.send(Msg::Done(Ok(ok)));
        }
    }
    sys::poke_bar();
    match kind {
        Kind::Wifi => {
            // NetworkManager marks the network in use a moment after nmcli returns: wait for it
            // (up to 3 s), or Share only shows up once the popup is opened again
            let mut w = sys::wifi_status();
            for _ in 0..10 {
                if !joined || w.ssid.as_deref() == Some(it.id.as_str()) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
                w = sys::wifi_status();
            }
            let _ = tx.send(Msg::Wifi(w));
            let _ = tx.send(Msg::Nets(sources::wifi(p), true));
        }
        _ => {
            let _ = tx.send(Msg::Bt(sys::bluetooth()));
            let _ = tx.send(Msg::Devs(sources::bluetooth(p), true));
        }
    }
}

fn press_row(d: &mut Detail, st: &mut State, act: Act, tx: &Sender<Msg>, p: &Palette) {
    if d.busy && !matches!(act, Act::Share | Act::HsShare) {
        return;
    }
    d.status.clear();
    match act {
        Act::None => {}
        Act::Toggle => match d.page {
            Page::Wifi => {
                let on = !st.wifi.enabled;
                set_wifi(st, on);
                if on {
                    scan_wifi(st, tx, p, true);
                }
            }
            Page::Bt => {
                let on = st.bt.as_ref().map(|b| !b.0).unwrap_or(false);
                set_bt(st, on, tx, Some(p));
            }
            Page::Hotspot => toggle_hotspot(st, tx, None),
            Page::Gpu => toggle_gpu(st, tx, None),
            Page::Fans => {}
        },
        Act::Mode(m) => {
            (d.status, d.status_err) = (format!("Switching to {}…", msi::title(&m)), false);
            d.busy = true;
            msi_set(st, tx, "mode", &m, None);
        }
        Act::Fan(f) => {
            d.busy = true;
            msi_set(st, tx, "fan", &f, None);
            if st.msi.as_ref().is_some_and(|m| m.boost) {
                // a fan mode means "not full speed": Cooler Boost goes off too
                msi_set(st, tx, "boost", "off", None);
            }
        }
        Act::Boost => {
            let on = !st.msi.as_ref().is_some_and(|m| m.boost);
            d.busy = true;
            msi_set(st, tx, "boost", if on { "on" } else { "off" }, None);
        }
        Act::Limit(n) => {
            d.busy = true;
            msi_set(st, tx, "limit", &n.to_string(), None);
        }
        Act::EcoAuto => {
            let mut cfg = Config::load();
            cfg.power.eco_on_battery = !cfg.power.eco_on_battery;
            (d.status, d.status_err) = match cfg.save() {
                Ok(_) => (if cfg.power.eco_on_battery { "Eco on battery: on".into() } else { "Eco on battery: off".into() }, false),
                Err(e) => (e.to_string(), true),
            };
        }
        Act::InstallDriver => (d.status, d.status_err) = match install_driver() {
            Ok(m) => (m, false),
            Err(e) => (e, true),
        },
        Act::Share => match hotspot::current_network() {
            Ok((ssid, password)) => d.share = Some(Share { title: "Share Wi-Fi", ssid, password }),
            Err(e) => (d.status, d.status_err) = (e, true),
        },
        Act::HsShare => {
            if let Some(hs) = &st.hs {
                d.share = Some(Share { title: "Join the hotspot", ssid: hs.ssid.clone(), password: Some(hs.password.clone()) });
            }
        }
        Act::HsDev(dev) => {
            let on = !dev.paused;
            d.busy = true;
            (d.status, d.status_err) = (if on { "Pausing…" } else { "Resuming…" }.into(), false);
            let ok = if on { format!("{} has no internet now", dev.name) } else { format!("{} has internet again", dev.name) };
            hs_do(st, tx, ok, move || hotspot::pause(&dev.mac, on));
        }
        Act::HsLock => {
            let on = !st.hsp.live.locked;
            d.busy = true;
            (d.status, d.status_err) = (if on { "Locking…" } else { "Unlocking…" }.into(), false);
            hs_do(st, tx, if on { "Locked: nobody new can join" } else { "Unlocked: anyone can join" }.into(), move || hotspot::lock(on));
        }
        Act::HsLimit => d.input = Some((Input::HsLimit, if st.hsp.limit == 0 { String::new() } else { hotspot::limit_label(st.hsp.limit) })),
        Act::HsName => d.input = st.hs.as_ref().map(|h| (Input::HsName, h.ssid.clone())),
        Act::HsPass => d.input = st.hs.as_ref().map(|h| (Input::HsPassword, h.password.clone())),
        Act::Net(it) | Act::Dev(it) => {
            let kind = if d.page == Page::Wifi { Kind::Wifi } else { Kind::Bluetooth };
            d.busy = true;
            d.status_err = false;
            d.status = if it.active { format!("Disconnecting {}…", it.label) } else { format!("Connecting to {}…", it.label) };
            let ok = if it.active { format!("Disconnected {}", it.label) } else { format!("Connected to {}", it.label) };
            let p = p.clone();
            bg(tx, move |tx| {
                let out = sources::activate(kind, &it, "");
                report(tx, it, out, ok, kind, &p);
            });
        }
    }
}

fn forget(d: &mut Detail, st: &mut State, act: Act, tx: &Sender<Msg>, p: &Palette) {
    let (kind, it) = match act {
        Act::Net(it) => (Kind::Wifi, it),
        Act::Dev(it) => (Kind::Bluetooth, it),
        _ => return,
    };
    let _ = st;
    d.busy = true;
    (d.status, d.status_err) = (format!("Forgetting {}…", it.label), false);
    let p = p.clone();
    bg(tx, move |tx| {
        let ok = match kind {
            Kind::Wifi => sys::run_ok("nmcli", &["connection", "delete", "id", &it.id]),
            _ => sys::run_ok("bluetoothctl", &["remove", &it.id]),
        };
        let out = if ok { Outcome::Close } else { Outcome::Status(format!("{} isn't saved", it.label)) };
        let msg = format!("Forgot {}", it.label);
        report(tx, it, out, msg, kind, &p);
    });
}

fn submit_input(d: &mut Detail, st: &mut State, tx: &Sender<Msg>, p: &Palette) {
    let Some((input, buf)) = d.input.take() else { return };
    match input {
        Input::NetPassword(it) => {
            if buf.is_empty() {
                d.input = Some((Input::NetPassword(it), buf));
                return;
            }
            d.busy = true;
            (d.status, d.status_err) = (format!("Connecting to {}…", it.label), false);
            let ok = format!("Connected to {}", it.label);
            let p = p.clone();
            bg(tx, move |tx| {
                let out = sources::activate_with_secret(Kind::Wifi, &it, &buf);
                report(tx, it, out, ok, Kind::Wifi, &p);
            });
        }
        Input::Sudo => {
            if buf.is_empty() {
                return;
            }
            if d.page == Page::Fans {
                if let Some((w, v)) = st.msi_pending.clone() {
                    msi_set(st, tx, &w, &v, Some(buf));
                }
                (d.status, d.status_err) = ("Setting it up…".into(), false);
            } else if d.page == Page::Gpu {
                toggle_gpu(st, tx, Some(buf));
                (d.status, d.status_err) = ("Working… (about half a minute)".into(), false);
            } else if st.hs_restart() {
                (d.status, d.status_err) = ("Restarting the hotspot…".into(), false);
                st.hs_busy = true;
                bg(tx, move |tx| {
                    let r = hotspot::restart(Some(&buf)).map(|_| "Restarted. Now try that again".to_string()).map_err(|e| e.msg("Couldn't set it up"));
                    let _ = tx.send(Msg::Hs(hotspot::read()));
                    let _ = tx.send(Msg::HsLive(hotspot::live()));
                    let _ = tx.send(Msg::Done(r));
                });
            } else {
                (d.status, d.status_err) = (if st.hs_on { "Stopping the hotspot…" } else { "Starting the hotspot…" }.into(), false);
                toggle_hotspot(st, tx, Some(buf));
            }
            d.busy = true;
        }
        Input::HsLimit => match hotspot::parse_limit(&buf) {
            Some(mb) => {
                st.hsp.limit = mb;
                d.busy = true;
                (d.status, d.status_err) = ("Saving…".into(), false);
                commit_hs_limit(st, tx);
            }
            None => {
                (d.status, d.status_err) = ("Type it like 5 GB or 500 MB".into(), true);
                d.input = Some((input, buf));
            }
        },
        Input::HsName | Input::HsPassword => {
            let name = matches!(input, Input::HsName);
            let check = if name { (1..=32).contains(&buf.trim().len()) } else { (8..=63).contains(&buf.len()) };
            if !check {
                (d.status, d.status_err) = (if name { "Use 1 to 32 characters".into() } else { "Use 8 to 63 characters".into() }, true);
                d.input = Some((input, buf));
                return;
            }
            d.busy = true;
            (d.status, d.status_err) = ("Saving…".into(), false);
            let restart = st.hs_on;
            if restart {
                st.hs_busy = true;
            }
            bg(tx, move |tx| {
                let r = if name { hotspot::set_ssid(&buf) } else { hotspot::set_password(&buf) };
                // a running hotspot picks the change up on restart (the helper needs no password by now)
                let r = r.and_then(|_| {
                    if restart {
                        hotspot::restart(None).map_err(|e| match e {
                            StartErr::NeedPassword => "Saved; turn the hotspot on again".to_string(),
                            StartErr::Msg(m) => m,
                        })?;
                    }
                    Ok(if restart { "Saved, and the hotspot restarted".to_string() } else { "Saved".to_string() })
                });
                let _ = tx.send(Msg::Hs(hotspot::read()));
                let _ = tx.send(Msg::Done(r));
            });
        }
    }
}

/// Where the rows start, and which row is under (x, y).
fn detail_row_at(d: &Detail, n_rows: usize, x: f64, y: f64, h: f64) -> Option<usize> {
    if !(INSET..W - INSET).contains(&x) || y < TOP {
        return None;
    }
    let r = ((y - TOP) / ROW_H) as usize;
    if r >= visible_rows(d, h) {
        return None;
    }
    let i = d.scroll + r;
    (i < n_rows).then_some(i)
}

fn detail_hover(d: &mut Detail, st: &State, p: &Palette, x: f64, y: f64, h: f64) -> bool {
    if d.share.is_some() || d.input.is_some() {
        return false;
    }
    let rows = detail_rows(d, st, p);
    match detail_row_at(d, rows.len(), x, y, h) {
        Some(i) if i != d.sel && rows[i].selectable() => {
            d.sel = i;
            true
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn detail_click(d: &mut Detail, st: &mut State, x: f64, y: f64, button: u8, tx: &Sender<Msg>, p: &Palette, h: f64) -> Flow {
    // the switch in the header, or the button that turns it on
    if button == 1 && d.share.is_none() && d.input.is_none() {
        let on = d.page.head(st, p).3;
        let b = Kit::empty_btn(W, (TOP + h - FOOT) / 2.0);
        let off_btn = on == Some(false) && detail_rows(d, st, p).is_empty() && x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3;
        if off_btn || (on.is_some() && x >= W - EDGE - 44.0 && y < TOP) {
            press_row(d, st, Act::Toggle, tx, p);
            return Flow::Stay;
        }
    }
    // the icon in the header goes back
    if button == 1 && y < TOP && x < 64.0 {
        if d.share.take().is_some() || d.input.take().is_some() {
            return Flow::Stay;
        }
        return Flow::Back;
    }
    if d.share.is_some() {
        if button == 3 {
            d.share = None;
        }
        return Flow::Stay;
    }
    let rows = detail_rows(d, st, p);
    let vis = visible_rows(d, h);
    let at = detail_row_at(d, rows.len(), x, y, h).filter(|_| d.input.is_none());
    if at.is_some_and(|i| matches!(rows[i].act, Act::HsLimit)) {
        let to = match button {
            1 if (LIMIT_X - 8.0..=LIMIT_X + LIMIT_W + 8.0).contains(&x) => {
                d.drag = true;
                Some(hotspot::limit_at((x - LIMIT_X) / LIMIT_W))
            }
            4 | 5 => Some(hotspot::limit_step(st.hsp.limit, button == 4, false)),
            _ => None,
        };
        if let Some(mb) = to {
            d.sel = at.unwrap_or(d.sel);
            d.status.clear();
            set_hs_limit(st, mb, tx);
            return Flow::Stay;
        }
    }
    match button {
        3 => return Flow::Back,
        4 => d.scroll = d.scroll.saturating_sub(1),
        5 => d.scroll = (d.scroll + 1).min(rows.len().saturating_sub(vis)),
        1 if d.input.is_none() => {
            if let Some(i) = detail_row_at(d, rows.len(), x, y, h).filter(|&i| rows[i].selectable()) {
                d.sel = i;
                press_row(d, st, rows[i].act.clone(), tx, p);
            }
        }
        _ => {}
    }
    Flow::Stay
}

// ---------------------------------------------------------------- drawing

#[allow(clippy::too_many_arguments)]
fn draw(xc: &Xc, win: Window, gc: Gcontext, k: &Kit, st: &State, rows: &[Vec<(Item, x::Rect)>], h: u16, focus: (usize, usize)) -> Res<()> {
    let surf = render(k, st, rows, h, focus)?;
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn render(k: &Kit, st: &State, rows: &[Vec<(Item, x::Rect)>], h: u16, focus: (usize, usize)) -> Res<cairo::ImageSurface> {
    let p = &k.p;
    let surf = x::new_surface(W as u16, h);
    let cr = cairo::Context::new(&surf)?;
    let fh = h as f64;
    k.frame(&cr, W, fh);
    k.head(&cr, W, G_QUICK, p.accent, "Quick settings", &chrono::Local::now().format("%a %-d %B · %H:%M").to_string(), "");

    // the media card sits behind its three buttons
    if let Some(m) = &st.media {
        if let Some((_, b)) = rows.iter().flatten().find(|(i, _)| *i == Item::Prev) {
            draw_media(&cr, k, m, b.y as f64 - 15.0, st.saver);
        }
    }
    let mut foot = (String::new(), p.subtext0, vec![]);
    for (ri, r) in rows.iter().enumerate() {
        for (ci, (it, rr)) in r.iter().enumerate() {
            let rc = (rr.x as f64, rr.y as f64, rr.w as f64, rr.h as f64);
            let (cx, cy) = (rc.0 + rc.2 / 2.0, rc.1 + rc.3 / 2.0);
            match it {
                Item::Vol | Item::Light => draw_slider(&cr, k, st, *it, rc),
                Item::Prev | Item::Play | Item::Next => {
                    let g = match it {
                        Item::Prev => G_PREV,
                        Item::Next => G_NEXT,
                        _ if st.media.as_ref().is_some_and(|m| m.playing) => G_PAUSE,
                        _ => G_PLAY,
                    };
                    let main = *it == Item::Play;
                    fill_rounded(&cr, rc.0, rc.1, rc.2, rc.3, rc.3 / 2.0, if main { p.accent } else { p.surface1 });
                    k.i.draw_centered(&cr, g, cx, cy, if main { p.crust } else { p.text });
                }
                Item::Shot | Item::Settings | Item::Lock | Item::Power => {
                    // icon over a small label
                    let (g, label, c) = last(*it, p);
                    fill_rounded(&cr, rc.0, rc.1, rc.2, rc.3, RAD, k.card);
                    k.i.draw_centered(&cr, g, cx, rc.1 + 18.0, c);
                    k.centred(&cr, &k.s, label, cx, rc.1 + 38.0, p.subtext1);
                }
                _ => draw_tile(&cr, k, st, *it, rc)?,
            }
            if (ri, ci) == focus {
                k.ring(&cr, rc.0, rc.1, rc.2, rc.3, if matches!(it, Item::Prev | Item::Play | Item::Next) { rc.3 / 2.0 } else { RAD });
                foot = main_foot(*it, st, p);
            }
        }
    }
    k.foot(&cr, W, fh, &foot.0, foot.1, &foot.2);
    drop(cr);
    Ok(surf)
}

/// The four at the bottom: icon, name, colour.
fn last(it: Item, p: &Palette) -> (&'static str, &'static str, Rgb) {
    match it {
        Item::Shot => (G_SHOT, "Capture", p.sapphire),
        Item::Settings => (G_COG, "Settings", p.accent),
        Item::Lock => (G_LOCK, "Lock", p.lavender),
        _ => (G_POWER, "Power", p.red),
    }
}

/// The key line of the main page: what has focus, how it is, and what the keys do to it.
fn main_foot(it: Item, st: &State, p: &Palette) -> (String, Rgb, Vec<(&'static str, &'static str)>) {
    use dusk_core::volume;
    let all = ("?", "keys");
    match it {
        Item::Vol => match st.vol {
            Some((v, _)) if v > volume::SAFE => ("Over 100 % can distort".into(), p.peach, vec![("h", "quieter"), all]),
            Some((v, _)) if v == volume::SAFE && volume::armed() => ("Louder than 100 %?".into(), p.peach, vec![("l", "again"), all]),
            Some((_, true)) => ("Muted".into(), p.subtext0, vec![("m", "unmute"), ("o", "devices"), all]),
            _ => ("Volume".into(), p.subtext0, vec![("h/l", "change"), ("m", "mute"), all]),
        },
        Item::Light => ("Brightness".into(), p.subtext0, vec![("h/l", "change"), all]),
        Item::Prev | Item::Next => (if it == Item::Prev { "Previous" } else { "Next" }.into(), p.subtext0, vec![("⏎", "skip"), ("H/L", "seek"), all]),
        Item::Play => {
            let on = st.media.as_ref().is_some_and(|m| m.playing);
            (if on { "Playing" } else { "Paused" }.into(), p.subtext0, vec![("⏎", if on { "pause" } else { "play" }), ("H/L", "seek"), all])
        }
        Item::Shot | Item::Settings | Item::Lock | Item::Power => (last(it, p).1.into(), p.subtext0, vec![("⏎", if it == Item::Lock { "lock" } else { "open" }), all]),
        _ => {
            let (on, _, name, sub) = tile_of(st, it);
            let enter = match it {
                Item::Gpu | Item::Vault => "open",
                Item::Mic => if on { "mute" } else { "unmute" },
                Item::Fans if st.msi.is_none() => "open",
                Item::Fans => if on { "Comfort" } else { "Eco" },
                _ => if on { "turn off" } else { "turn on" },
            };
            let mut keys = vec![("⏎", enter)];
            if page_for(it).is_some() && it != Item::Gpu {
                keys.push(("o", "details"));
            } else if it == Item::Send {
                keys.push(("o", "send"));
            }
            keys.push(all);
            (format!("{name}: {}", sub), p.subtext0, keys)
        }
    }
}

/// A tile: is it on, its icon, its name, how it is.
fn tile_of(st: &State, it: Item) -> (bool, &'static str, &'static str, String) {
    match it {
        Item::Wifi => {
            let sub = if !st.wifi.enabled {
                "Off".into()
            } else {
                st.wifi.ssid.clone().unwrap_or_else(|| if st.wifi.wired { "Wired".into() } else { "Not connected".into() })
            };
            (st.wifi.enabled, if st.wifi.enabled { G_WIFI } else { G_WIFI_OFF }, "Wi-Fi", sub)
        }
        Item::Bt => match &st.bt {
            None => (false, G_BT_OFF, "Bluetooth", "Unavailable".into()),
            Some((on, dev)) => (
                *on,
                if *on { G_BT } else { G_BT_OFF },
                "Bluetooth",
                match (on, dev, st.bt_bat) {
                    (false, _, _) => "Off".into(),
                    (true, Some(d), Some(b)) => format!("{d} · {b} %"),
                    (true, Some(d), None) => d.clone(),
                    (true, None, _) => "On".into(),
                },
            ),
        },
        Item::Hotspot => {
            let sub = match (st.hs_busy, st.hs_on) {
                (false, true) if st.hsp.live.reached => "Limit reached",
                (false, true) if !st.hsp.live.devices.is_empty() => {
                    let n = st.hsp.live.devices.len();
                    return (true, G_HOTSPOT, "Hotspot", format!("{n} device{}", if n == 1 { "" } else { "s" }));
                }
                (true, true) => "Stopping…",
                (true, false) => "Starting…",
                (false, true) => "On",
                (false, false) => "Off",
            };
            (st.hs_on, G_HOTSPOT, "Hotspot", sub.into())
        }
        Item::Dnd => (st.dnd, if st.dnd { G_DND } else { G_DND_OFF }, "Do not disturb", if st.dnd { "Only critical".into() } else { "Off".into() }),
        Item::Awake => (st.awake, if st.awake { G_AWAKE } else { G_AWAKE_OFF }, "Keep awake", if st.awake { "Screen stays on".into() } else { "Off".into() }),
        Item::Night => (st.night, if st.night { G_NIGHT } else { G_NIGHT_OFF }, "Night light", if st.night { "Warm".into() } else { "Off".into() }),
        Item::Saver => (st.saver, G_SAVER, "Power saver", if st.saver { "On".into() } else { "Off".into() }),
        Item::Send => (st.send_on, G_SEND, "LocalSend", if st.send_on { "Receiving".into() } else { "Off".into() }),
        Item::Fans => {
            let t = st.cpu_temp.map(|t| format!(" · {t}°")).unwrap_or_default();
            match &st.msi {
                Some(m) => (m.boost, G_FAN, "Fans", format!("{}{t}", if m.boost { "Boost".to_string() } else { msi::mode_label(&m.mode) })),
                None => (false, G_FAN, "Fans", st.cpu_temp.map(|t| format!("Set up · {t}°")).unwrap_or_else(|| "Set up".into())),
            }
        }
        Item::Vault => (st.vault == Some(true), G_VAULT, "Passwords", match st.vault {
            Some(true) => "Unlocked".into(),
            Some(false) => "Locked".into(),
            None => "Set up".into(),
        }),
        Item::Gpu => {
            let sub = match (st.gpu_busy, st.gpu.is_off()) {
                (true, true) => "Turning on…".into(),
                (true, false) => "Turning off…".into(),
                _ if st.gpu == gpu::State::Off => "Off".into(),
                _ => st.gpu.short().into(),
            };
            (!st.gpu.is_off(), G_GPU, "NVIDIA card", sub)
        }
        Item::Mic => match st.mic {
            None => (false, G_MIC_OFF, "Microphone", "None".into()),
            Some((_, muted)) => (!muted, if muted { G_MIC_OFF } else { G_MIC }, "Microphone", if muted { "Muted".into() } else { "On".into() }),
        },
        _ => (false, G_SHOT, "", String::new()),
    }
}

fn draw_tile(cr: &cairo::Context, k: &Kit, st: &State, it: Item, (x, y, w, h): (f64, f64, f64, f64)) -> Res<()> {
    let p = &k.p;
    let (on, glyph, name, sub) = tile_of(st, it);
    // on is a soft tint with a solid circle, so six can be on and it stays calm
    fill_rounded(cr, x, y, w, h, RAD, if on { p.accent.mix(p.base, 0.74) } else { k.card });
    let cy = y + h / 2.0;
    x::set(cr, if on { p.accent } else { p.surface1 });
    cr.arc(x + 26.0, cy, 15.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    k.i.draw_centered(cr, glyph, x + 26.0, cy, if on { p.crust } else { p.subtext0 });
    let more = has_more(it);
    let tw = w - 50.0 - if more { MORE_W - 6.0 } else { 3.0 };
    k.b.draw_clipped(cr, name, x + 50.0, cy - 9.0, tw, p.text);
    let c = if on { p.subtext0 } else { k.quiet };
    k.s.draw_clipped(cr, &sub, x + 50.0, cy + 9.0, tw, c);
    if more {
        k.f.draw_centered(cr, ui::G_MORE, x + w - 13.0, cy, c);
    }
    Ok(())
}

fn draw_slider(cr: &cairo::Context, k: &Kit, st: &State, it: Item, (x, y, w, h): (f64, f64, f64, f64)) {
    let p = &k.p;
    let (val, at, muted, colour) = match it {
        Item::Vol => {
            let (v, m) = st.vol.unwrap_or((0, true));
            (v, st.vol_at, m, if v > dusk_core::volume::SAFE { p.peach } else { p.accent })
        }
        _ => (st.light.unwrap_or(0), st.light_at, false, p.yellow),
    };
    let cy = y + h / 2.0;
    fill_rounded(cr, x, y, w, h, RAD, k.card);
    let c = if muted { k.quiet } else { colour };
    if it == Item::Vol {
        ui::speaker(cr, (x + 22.0, cy, 8.0), at.now(), st.mute_at.now(), c, k.card);
    } else {
        ui::sun(cr, (x + 22.0, cy, 9.0), at.now(), c);
    }
    let (t0, t1) = track(x::Rect { x: x as i16, y: y as i16, w: w as u16, h: h as u16 });
    k.level(cr, t0, cy, t1 - t0, at.now() / 100.0, if muted { p.overlay0 } else { colour }, true);
    k.right(cr, &if muted { "muted".to_string() } else { format!("{val} %") }, x + w - 12.0, cy, if muted { k.quiet } else { p.text });
}

fn draw_media(cr: &cairo::Context, k: &Kit, m: &Media, y: f64, still: bool) {
    let p = &k.p;
    fill_rounded(cr, EDGE, y, W - EDGE * 2.0, MEDIA_H, RAD, k.card);
    let spotify = m.player.to_lowercase().contains("spotify");
    let c = if spotify { p.green } else { p.lavender };
    if let Some(pic) = &m.pic {
        // the cover, clipped to the same rounded square the icon sits in
        let _ = cr.save();
        x::rounded(cr, EDGE + 8.0, y + 8.0, 48.0, 48.0, 8.0);
        cr.clip();
        let _ = cr.set_source_surface(pic, EDGE + 8.0, y + 8.0);
        let _ = cr.paint();
        let _ = cr.restore();
    } else {
        fill_rounded(cr, EDGE + 8.0, y + 8.0, 48.0, 48.0, 8.0, c.mix(p.base, 0.7));
        k.ih.draw_centered(cr, if spotify { "\u{f04c7}" } else { G_MUSIC }, EDGE + 32.0, y + 32.0, c);
    }
    let (tx, tw) = (EDGE + 68.0, 181.0 - 68.0 - 8.0);
    k.b.draw_clipped(cr, if m.title.is_empty() { "Unknown title" } else { &m.title }, tx, y + 24.0, tw, p.text);
    let by = if m.artist.is_empty() { m.player.split('.').next().unwrap_or("") } else { &m.artist };
    k.s.draw_clipped(cr, by, tx, y + 42.0, tw, k.quiet);

    // how far in: the played part waves while it plays (flat when paused or saving power)
    let (x0, x1, cy) = strip(y);
    let now = m.now();
    let at = if m.len > 0.0 { x0 + (x1 - x0) * (now / m.len).clamp(0.0, 1.0) } else { x1 };
    k.s.draw(cr, &clock(now), EDGE + 12.0, cy, k.quiet);
    let end = if m.len > 0.0 { clock(m.len) } else { "live".into() };
    k.s.draw(cr, &end, W - EDGE - 12.0 - k.s.measure(cr, &end).0, cy, k.quiet);
    cr.set_line_width(3.0);
    cr.set_line_cap(cairo::LineCap::Round);
    if at < x1 {
        let (r, g, b) = p.surface1.f();
        cr.set_source_rgb(r, g, b);
        cr.move_to(at, cy);
        cr.line_to(x1, cy);
        let _ = cr.stroke();
    }
    let wave = m.playing && !still;
    let phase = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) * std::f64::consts::TAU * 0.7;
    let (r, g, b) = c.f();
    cr.set_source_rgb(r, g, b);
    cr.move_to(x0, cy);
    let mut x = x0;
    while x < at {
        x = (x + 1.0).min(at);
        // the wave flattens out into the knob, so the knob sits on the line
        let fade = ((at - x) / 8.0).min(1.0);
        cr.line_to(x, cy + if wave { 2.5 * fade * ((x - x0) / 14.0 * std::f64::consts::TAU - phase).sin() } else { 0.0 });
    }
    let _ = cr.stroke();
    if m.len > 0.0 {
        cr.arc(at, cy, 7.0 / 2.0 + 1.5, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
    if m.playing {
        next_frame(if wave { 50 } else { 1000 });
    }
}

/// A details page: its switch in the header, rows (or a QR code), a text field when typing,
/// and the key line.
fn draw_detail(xc: &Xc, win: Window, gc: Gcontext, k: &Kit, st: &State, d: &Detail, h: u16) -> Res<()> {
    let surf = render_detail(k, st, d, h)?;
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn render_detail(k: &Kit, st: &State, d: &Detail, h: u16) -> Res<cairo::ImageSurface> {
    let p = &k.p;
    let surf = x::new_surface(W as u16, h);
    let cr = cairo::Context::new(&surf)?;
    let fh = h as f64;
    k.frame(&cr, W, fh);
    let rows = detail_rows(d, st, p);
    let (icon, c, sub, on) = d.page.head(st, p);
    if let Some(s) = &d.share {
        k.head(&cr, W, G_QR, p.mauve, s.title, "Scan it with a phone's camera", "");
        draw_share(&cr, k, s, fh)?;
    } else {
        // room for the switch at the right
        k.head(&cr, if on.is_some() { W - 48.0 } else { W }, icon, c, d.page.name(), &sub, "");
        if let Some(on) = on {
            k.switch(&cr, W - EDGE - 36.0, 28.0, on);
        }
        let mid = (TOP + fh - FOOT) / 2.0;
        if rows.is_empty() && on.is_none() {
            k.empty(&cr, W, mid, icon, "No Bluetooth adapter", "Plug one in, then open this again.");
        } else if rows.is_empty() {
            let why = if d.page == Page::Wifi { "Turn it on to see the networks around you." } else { "Turn it on to see the devices around you." };
            k.empty(&cr, W, mid, icon, &format!("{} is off", d.page.name()), why);
            k.btn(&cr, Kit::empty_btn(W, mid), "Turn on", BtnKind::Main, false, false);
        }
        let vis = visible_rows(d, fh);
        for (r, row) in rows.iter().enumerate().skip(d.scroll).take(vis) {
            let ry = TOP + (r - d.scroll) as f64 * ROW_H;
            let cy = ry + ROW_H / 2.0;
            match row.style {
                Style::Header => {
                    k.caption_right(&cr, W, cy, &row.label, &row.detail);
                    continue;
                }
                Style::Note => {
                    // lines of one text sit closer than rows
                    let before = rows[..r].iter().rev().take_while(|r| r.style == Style::Note).count();
                    let cy = cy - 17.0 * before as f64;
                    if !row.icon.is_empty() {
                        k.i.draw_centered(&cr, row.icon, EDGE + 8.0, cy, row.color);
                    }
                    let warn = row.icon == G_WARN;
                    k.s.draw_clipped(&cr, &row.label, 48.0, cy, W - EDGE - 48.0, if warn { row.color } else { p.subtext0 });
                    continue;
                }
                Style::Item => {}
            }
            let s = RowState::of(r == d.sel && d.input.is_none(), false);
            let bg = k.row(&cr, INSET, ry, W - INSET * 2.0, ROW_H, s);
            if let Act::Net(n) = &row.act {
                ui::wifi(&cr, &k.i, (EDGE + 1.0, cy), n.signal.0, n.signal.1, row.color, bg);
            } else {
                k.i.draw_centered(&cr, row.icon, EDGE + 8.0, cy, row.color);
            }
            let mut right = W - EDGE;
            let link = matches!(row.act, Act::Net(_) | Act::Dev(_));
            if row.active && !link {
                k.i.draw_centered(&cr, ui::G_CHECK, right - 7.0, cy, p.green);
                right -= 22.0;
            }
            if matches!(row.act, Act::HsLimit) {
                k.level(&cr, LIMIT_X, cy, LIMIT_W, hotspot::limit_pos(st.hsp.limit), p.accent, true);
            }
            if !row.detail.is_empty() {
                let dw = k.s.measure(&cr, &row.detail).0.min(right - 48.0 - 60.0);
                k.s.draw_clipped(&cr, &row.detail, right - dw, cy, dw + 1.0, if row.active && link { p.green } else if matches!(&row.act, Act::HsDev(d) if d.paused) { p.peach } else { k.quiet_on(s) });
                right -= dw + 10.0;
            }
            k.one(&cr, 48.0, cy, right - 48.0, &row.label, s);
        }
        k.scroll(&cr, W, TOP, vis as f64 * ROW_H, d.scroll, vis, rows.len());
    }

    // text field
    if let Some((input, buf)) = &d.input {
        let y0 = fh - FOOT - INPUT_H;
        let (label, secret) = match input {
            Input::NetPassword(it) => (format!("Password for {}", it.label), true),
            Input::HsName => ("The hotspot's name".to_string(), false),
            Input::HsPassword => ("The hotspot's password, 8 to 63 characters".to_string(), false),
            Input::HsLimit => ("Like 5 GB or 500 MB; empty for no limit".to_string(), false),
            Input::Sudo if d.page == Page::Hotspot && st.hs_restart() => ("Dusk is newer: it restarts. Your password".to_string(), true),
            Input::Sudo => ("Your password, asked for only this once".to_string(), true),
        };
        k.s.draw_clipped(&cr, &label, EDGE, y0 + 10.0, W - EDGE * 2.0, p.subtext0);
        let s = if d.status_err && !d.status.is_empty() { FieldState::Wrong } else { FieldState::Typing };
        if secret {
            k.field_box(&cr, EDGE, y0 + 24.0, W - EDGE * 2.0, G_KEY, s);
            let cy = y0 + 24.0 + ui::FIELD / 2.0;
            let end = k.dots(&cr, EDGE + 38.0, cy, buf.chars().count(), W - EDGE * 2.0 - 38.0 - 24.0);
            k.caret(&cr, end + 1.0, cy);
        } else {
            k.field(&cr, EDGE, y0 + 24.0, W - EDGE * 2.0, G_PENCIL, buf, "", s);
        }
    }

    // ---- the key line
    let lit = rows.get(d.sel).filter(|r| r.selectable());
    let mut keys: Vec<(&str, &str)> = vec![];
    if d.input.is_some() {
        let enter = match d.input {
            Some((Input::NetPassword(_), _)) => "join",
            Some((Input::Sudo, _)) => "go on",
            _ => "save",
        };
        keys.extend([("⏎", enter), ("Esc", "cancel")]);
    } else if let Some(s) = &d.share {
        if s.password.is_some() {
            keys.push(("y", "copy password"));
        }
        keys.push(("h", "back"));
    } else if d.pending_d {
        keys.push(("d", "forget it"));
    } else if !d.status.is_empty() {
        keys.push(("?", "keys"));
    } else {
        match lit.map(|r| (&r.act, r.active)) {
            Some((Act::Net(_), on)) => keys.extend([("⏎", if on { "leave" } else { "join" }), ("r", "scan")]),
            Some((Act::Dev(_), on)) => keys.extend([("⏎", if on { "disconnect" } else { "connect" }), ("r", "scan")]),
            Some((Act::Share | Act::HsShare, _)) => keys.push(("⏎", "show")),
            Some((Act::HsName | Act::HsPass, _)) => keys.extend([("⏎", "edit"), ("t", if st.hs_on { "turn off" } else { "turn on" })]),
            Some((Act::HsDev(d), _)) => keys.push(("⏎", if d.paused { "resume" } else { "pause" })),
            Some((Act::HsLock, on)) => keys.push(("⏎", if on { "unlock" } else { "lock" })),
            Some((Act::HsLimit, _)) => keys.extend([("h/l", "change"), ("⏎", "type it")]),
            Some((Act::InstallDriver, _)) => keys.push(("⏎", "install")),
            Some((Act::EcoAuto | Act::Boost, on)) => keys.push(("⏎", if on { "turn off" } else { "turn on" })),
            Some(_) => keys.push(("⏎", "choose")),
            None if on.is_some() => keys.push(("⏎", if on == Some(true) { "turn off" } else { "turn on" })),
            None => {}
        }
        // (h changes the data limit)
        let back = if matches!(lit.map(|r| &r.act), Some(Act::HsLimit)) { "Esc" } else { "h" };
        keys.extend([(back, "back"), ("?", "keys")]);
    }
    let (left, c) = if d.status.is_empty() {
        (lit.map(|r| r.label.as_str()).unwrap_or_default(), p.subtext0)
    } else {
        let c = if d.busy || d.pending_d { p.peach } else if d.status_err { p.red } else { p.green };
        (d.status.as_str(), c)
    };
    k.foot(&cr, W, fh, if (d.share.is_some() || d.input.is_some()) && d.status.is_empty() { "" } else { left }, c, &keys);
    drop(cr);
    Ok(surf)
}

fn draw_share(cr: &cairo::Context, k: &Kit, s: &Share, fh: f64) -> Res<()> {
    let size = (fh - TOP - FOOT - 72.0).clamp(120.0, W - EDGE * 2.0 - 40.0);
    qr::draw(cr, &qr::wifi_payload(&s.ssid, s.password.as_deref()), (W - size) / 2.0, TOP, size)?;
    let y = TOP + size + 24.0;
    for (i, (t, v)) in [("Network", s.ssid.as_str()), ("Password", s.password.as_deref().unwrap_or("none, it's open"))].into_iter().enumerate() {
        let y = y + i as f64 * 22.0;
        k.s.draw(cr, t, EDGE, y, k.quiet);
        k.b.draw_clipped(cr, v, EDGE + 76.0, y, W - EDGE * 2.0 - 76.0, k.p.text);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(light: bool, media: bool) -> State {
        State {
            wifi: sys::WifiStatus { enabled: true, ssid: None, signal: 0, wired: false },
            bt: None,
            bt_bat: None,
            dnd: false,
            awake: false,
            night: false,
            saver: false,
            mic: None,
            vol: Some((40, false)),
            light: light.then_some(50),
            vol_at: Glide::at(40.0),
            light_at: Glide::at(50.0),
            mute_at: Glide::at(0.0),
            media: media.then(|| Media { player: "spotify".into(), playing: true, title: "t".into(), artist: "a".into(), pos: 74.0, len: 230.0, at: Instant::now(), art: String::new(), pic: None }),
            nets: vec![],
            scanning: false,
            devs: vec![],
            bt_scanning: false,
            hs_on: false,
            hs_busy: false,
            hs: None,
            hsp: HsPage::default(),
            gpu: gpu::State::None,
            gpu_busy: false,
            send_on: false,
            vault: None,
            msi_laptop: false,
            msi: None,
            cpu_temp: None,
            msi_pending: None,
        }
    }

    #[test]
    fn a_drag_takes_only_the_newest_move() {
        let (tx, rx) = channel::<Result<i32, &str>>();
        let mut last = Instant::now();
        for m in [Ok(2), Ok(3), Ok(4), Err("let go"), Ok(9)] {
            tx.send(m).unwrap();
        }
        // everything up to the release is one move, and the release isn't lost
        assert_eq!(newest(&rx, &mut last, 1, |m| m.map_err(Err)), (4, Some(Err("let go"))));
        assert!(last.elapsed() < FRAME);
        assert_eq!(newest(&rx, &mut last, 5, |m| m.map_err(Err)), (9, None));
        assert_eq!(newest(&rx, &mut last, 6, |m| m.map_err(Err)), (6, None));
    }

    #[test]
    fn sliders_go_where_the_level_went() {
        let mut s = st(true, false);
        s.follow();
        assert!(!s.gliding(), "nothing changed");
        s.vol = Some((45, false));
        s.follow();
        assert_eq!(s.vol_at.to(), 45.0);
        // under the mouse it's exact, not pulled back to the whole percent
        s.vol_at.hold(45.4);
        s.follow();
        assert_eq!(s.vol_at.to(), 45.4);
    }

    fn detail(page: Page) -> Detail {
        Detail { page, sel: 0, scroll: 0, status: String::new(), status_err: false, busy: false, input: None, share: None, pending_d: false, drag: false, direct: false }
    }

    fn net(name: &str) -> sources::Item {
        let mut i = sources::Item::new("", Rgb(0, 0, 0), name);
        i.id = name.into();
        i
    }

    #[test]
    fn rows_follow_what_exists() {
        assert_eq!(layout(&st(false, false)).0.len(), 7); // 4 tile rows, LocalSend, volume, footer
        assert_eq!(layout(&st(true, true)).0.len(), 9);
    }

    #[test]
    fn everything_fits_inside_the_panel() {
        let (rows, h) = layout(&st(true, true));
        for (_, r) in rows.iter().flatten() {
            assert!(r.x as f64 + r.w as f64 <= W - EDGE + 0.5);
            assert!(r.y as f64 + r.h as f64 <= h);
        }
    }

    #[test]
    fn row_moves_keep_column_roughly() {
        let (rows, _) = layout(&st(true, true));
        let (mut row, mut col) = (0, 1);
        move_row(&rows, &mut row, &mut col, 4); // tiles → LocalSend | Passwords: same column
        assert_eq!((row, col), (4, 1));
        let (mut row, mut col) = (7, 2); // media next → footer power
        move_row(&rows, &mut row, &mut col, 8);
        assert_eq!((row, col), (8, 3));
    }

    #[test]
    fn cursor_skips_captions() {
        let p = Palette::theme("", 0.0);
        let mut s = st(false, false);
        s.wifi.ssid = Some("home".into());
        s.nets = vec![net("home"), net("cafe")];
        s.nets[0].active = true;
        let mut d = detail(Page::Wifi);
        let rows = detail_rows(&d, &s, &p);
        // "Networks" caption, home, share (right under the network it shares), cafe
        assert_eq!(rows.len(), 4);
        assert!(matches!(rows[2].act, Act::Share));
        fix_sel(&mut d, &rows, 1);
        move_sel(&mut d, &rows, 1);
        assert_eq!(d.sel, 2);
        move_sel(&mut d, &rows, 10);
        assert_eq!(d.sel, 3, "stops at the end");
        move_sel(&mut d, &rows, -1);
        assert_eq!(d.sel, 2);
    }

    #[test]
    fn cursor_stays_on_its_network_when_the_list_changes() {
        let p = Palette::theme("", 0.0);
        let mut s = st(false, false);
        s.nets = vec![net("a"), net("b")];
        let mut d = detail(Page::Wifi);
        d.sel = 2; // caption, a, b
        apply(Msg::Nets(vec![net("c"), net("a"), net("b")], true), &mut s, Some(&mut d), &p);
        assert!(matches!(&detail_rows(&d, &s, &p)[d.sel].act, Act::Net(i) if i.id == "b"));
    }

    /// DUSK_QUICK_PNG=dir cargo test -p dusk-pick quick::tests::pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_QUICK_PNG") else { return };
        let out = std::path::PathBuf::from(out);
        let k = Kit::new(&Config::load());
        let p = k.p.clone();
        let save = |s: cairo::ImageSurface, n: &str| s.write_to_png(&mut std::fs::File::create(out.join(n)).unwrap()).unwrap();
        let mut s = st(true, true);
        s.wifi.ssid = Some("Home".into());
        s.bt = Some((true, Some("Buds".into())));
        s.bt_bat = Some(80);
        s.mic = Some((60, false));
        s.night = true;
        s.send_on = true;
        s.vault = Some(false);
        s.gpu = gpu::State::Off;
        s.msi_laptop = true;
        s.cpu_temp = Some(52);
        if let Some(m) = &mut s.media {
            (m.player, m.title, m.artist) = ("mpv".into(), "Weightless".into(), "Marconi Union".into());
        }
        let (rows, h) = layout(&s);
        save(render(&k, &s, &rows, h as u16, (0, 0)).unwrap(), "1-main.png");
        s.vol = Some((120, false));
        s.vol_at = Glide::at(120.0);
        save(render(&k, &s, &rows, h as u16, (6, 0)).unwrap(), "2-loud.png");
        s.nets = vec![net("Home"), net("Home 5G"), net("Library"), net("Cafe Corner")];
        s.nets.push(net("Hotel lobby"));
        for (n, (signal, d, a)) in s.nets.iter_mut().zip([(73, "connected", true), (47, "saved", false), (35, "password", false), (47, "open", false), (35, "open", false)]) {
            (n.signal, n.icon_color, n.detail, n.active) = ((signal, d != "open"), if a { p.green } else { p.sapphire }, d.into(), a);
        }
        let mut d = detail(Page::Wifi);
        d.sel = 4;
        save(render_detail(&k, &s, &d, 388).unwrap(), "3-wifi.png");
        d.input = Some((Input::NetPassword(net("Library")), "secret12".into()));
        save(render_detail(&k, &s, &d, 388).unwrap(), "4-password.png");
        d.input = None;
        d.share = Some(Share { title: "Share Wi-Fi", ssid: "Home".into(), password: Some("example-only".into()) });
        save(render_detail(&k, &s, &d, 388).unwrap(), "5-share.png");
        s.wifi.enabled = false;
        save(render_detail(&k, &s, &detail(Page::Wifi), 388).unwrap(), "6-off.png");
        s.hs = Some(hotspot::Hotspot { ssid: "archy".into(), password: "example-only".into(), on: false, ..hotspot::read() });
        save(render_detail(&k, &s, &detail(Page::Hotspot), 388).unwrap(), "7-hotspot.png");
        s.hs_on = true;
        s.wifi.ssid = Some("Home".into());
        let dev = |name: &str, bytes, paused| hotspot::Device { mac: name.into(), name: name.into(), bytes, paused };
        s.hsp.live = hotspot::Live { devices: vec![dev("Pixel-8", 340_000_000, false), dev("Redmi-Note-12", 1_200_000_000, true), dev("Sams-MacBook", 56_000_000, false)], locked: true, used: Some(1_620_000_000), reached: false };
        s.hsp.limit = 5000;
        let mut d = detail(Page::Hotspot);
        for (sel, n) in [(4, "10-hs-limit.png"), (8, "11-hs-device.png"), (3, "12-hs-lock.png")] {
            d.sel = sel;
            save(render_detail(&k, &s, &d, 500).unwrap(), n);
        }
        d.input = Some((Input::HsLimit, "5 GB".into()));
        save(render_detail(&k, &s, &d, 572).unwrap(), "13-hs-type.png");
        s.hsp.live = hotspot::Live { used: Some(5_000_000_000), reached: true, ..Default::default() };
        save(render_detail(&k, &s, &detail(Page::Hotspot), 420).unwrap(), "14-hs-reached.png");
        s.hs_on = false;
        s.hsp.limit = 0;
        save(render_detail(&k, &s, &detail(Page::Hotspot), 388).unwrap(), "15-hs-off.png");
        s.hs.as_mut().unwrap().blocked = Some(hotspot::Blocked { channel: 36, instead: Some(149) });
        save(render_detail(&k, &s, &detail(Page::Hotspot), 388).unwrap(), "16-hs-blocked.png");
        save(render_detail(&k, &s, &detail(Page::Gpu), 388).unwrap(), "8-gpu.png");
        save(render_detail(&k, &s, &detail(Page::Fans), 388).unwrap(), "9-fans.png");
    }

    #[test]
    fn hotspot_devices_and_limit() {
        let p = Palette::theme("", 0.0);
        let mut s = st(false, false);
        let (tx, _rx) = channel();
        let mut d = detail(Page::Hotspot);
        s.hs = Some(hotspot::Hotspot::default());
        let has = |s: &State, f: fn(&Act) -> bool| detail_rows(&detail(Page::Hotspot), s, &p).iter().position(|r| f(&r.act));
        assert!(has(&s, |a| matches!(a, Act::HsLock)).is_none(), "nothing to lock while it's off");
        // h and l move the limit, they don't leave the page
        d.sel = has(&s, |a| matches!(a, Act::HsLimit)).unwrap();
        assert!(matches!(detail_key(&mut d, &mut s, Key::Char('h'), false, &tx, &p, 500.0), Flow::Stay));
        assert_eq!((s.hsp.limit, s.hsp.dirty), (100_000, true));
        detail_key(&mut d, &mut s, Key::Char('l'), false, &tx, &p, 500.0);
        assert_eq!(s.hsp.limit, 0);
        // what can't be read stays in the field
        d.input = Some((Input::HsLimit, "lots".into()));
        detail_key(&mut d, &mut s, Key::Enter, false, &tx, &p, 500.0);
        assert!(d.input.is_some() && d.status_err);
        d.input = None;
        // the cursor stays on its device when another joins
        s.hs_on = true;
        let dev = |n: &str| hotspot::Device { mac: n.into(), name: n.into(), ..Default::default() };
        s.hsp.live.devices = vec![dev("b")];
        d.sel = has(&s, |a| matches!(a, Act::HsDev(_))).unwrap();
        apply(Msg::HsLive(hotspot::Live { devices: vec![dev("a"), dev("b")], ..Default::default() }), &mut s, Some(&mut d), &p);
        assert!(matches!(&detail_rows(&d, &s, &p)[d.sel].act, Act::HsDev(d) if d.mac == "b"));
    }

    #[test]
    fn every_page_fits() {
        let p = Palette::theme("", 0.0);
        let (_, h) = layout(&st(false, false));
        let mut d = detail(Page::Hotspot);
        assert!(visible_rows(&d, h) >= 8);
        d.input = Some((Input::HsName, String::new()));
        assert!(visible_rows(&d, h) >= 6);
        let s = st(false, false);
        assert!(detail_rows(&d, &s, &p).len() <= visible_rows(&d, h));
    }
}
