//! Quick settings: a panel on the right edge with toggle tiles (Wi-Fi, Bluetooth, Hotspot, Do
//! not disturb, keep awake, night light, power saver, microphone, and the NVIDIA card on hybrid
//! laptops), volume and brightness
//! sliders, what's playing with ⏮ ⏯ ⏭, and Screenshot / Settings / Lock / Power.
//!
//! Wi-Fi, Bluetooth, Hotspot and GPU also have a details page inside the panel (the › on the
//! tile): networks or devices to connect to, the connected network as a QR code to share,
//! the hotspot's name, password and QR code.
//!
//! Keys are vim-style:
//!   h j k l (or arrows)  move; on a slider h / l change it by 5 (H / L by 1)
//!   Enter / Space        toggle or press (on a slider: mute)
//!   o                    open the details page (Wi-Fi, Bluetooth, Hotspot) or the audio picker
//!   m                    mute / unmute (volume or mic)
//!   g / G                first / last row
//!   q / Esc              close
//! On a details page:
//!   j k / g G / Ctrl-d Ctrl-u   move           Enter / l   connect, edit, switch
//!   h / Esc / Backspace         back           t           on / off
//!   s                           share as QR    r           scan again
//!   dd                          forget         y           copy the password (QR view)
//!   q                           close the panel
//! Mouse works too: click, drag or scroll the sliders, click a tile's › or right-click it for
//! its details.

use crate::hotspot::{self, StartErr};
use crate::sources::{self, Kind, Outcome};
use crate::{qr, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{msi, gpu, sys, Config, Palette, Rgb};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 340.0;
const PAD: f64 = 14.0;
const HEAD: f64 = 34.0;
const GAP: f64 = 10.0;
const TILE_H: f64 = 58.0;
const SLIDER_H: f64 = 40.0;
const MEDIA_H: f64 = 96.0;
const FOOT_H: f64 = 48.0;
/// Width of the › area on tiles that have a details page.
const MORE_W: f64 = 28.0;
/// Details page: row height, hint line, text entry block.
const ROW_H: f64 = 34.0;
const HINT_H: f64 = 20.0;
const INPUT_H: f64 = 58.0;
/// Corner radius of every tile, slider and button; things inset in them use RAD − inset, and
/// the focus ring (FOCUS_GAP outside) RAD + FOCUS_GAP, so all the corners run parallel.
const RAD: f64 = 12.0;
const FOCUS_GAP: f64 = 3.0;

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
const G_SUN: &str = "\u{f00e0}";
const G_MUSIC: &str = "\u{f075a}";
const G_PREV: &str = "\u{f04ae}";
const G_PLAY: &str = "\u{f040a}";
const G_PAUSE: &str = "\u{f03e4}";
const G_NEXT: &str = "\u{f04ad}";
const G_COG: &str = "\u{f0493}";
const G_LOCK: &str = "\u{f033e}";
const G_POWER: &str = "\u{f0425}";
const G_MORE: &str = "\u{f0142}";
const G_BACK: &str = "\u{f0141}";
const G_QR: &str = "\u{f0432}";
const G_PENCIL: &str = "\u{f03eb}";
const G_KEY: &str = "\u{f0306}";
const G_WARN: &str = "\u{f0026}";
const G_GPU: &str = "\u{f08ae}";
const G_SEND: &str = "\u{f048a}";
const G_VAULT: &str = "\u{f0306}";
const G_INFO: &str = "\u{f02fc}";
const G_FAN: &str = "\u{f0210}";
const G_TEMP: &str = "\u{f050f}";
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
    /// MSI laptops: performance mode, fans, temperatures (Enter: Eco on / off; › the page).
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

impl State {
    fn read() -> State {
        State {
            wifi: sys::wifi_status(),
            bt: sys::bluetooth(),
            bt_bat: sys::bt_connected_battery(),
            dnd: sys::dnd_file().exists(),
            awake: sys::caffeine_file().exists(),
            night: dusk_core::gamma::night_wanted(&Config::load().night),
            saver: dusk_core::gamma::saver_on(),
            mic: sys::mic(),
            vol: dusk_core::volume::get(),
            light: sys::brightness(),
            media: media(),
            nets: vec![],
            scanning: false,
            devs: vec![],
            bt_scanning: false,
            hs_on: hotspot::is_on(),
            hs_busy: false,
            hs: None,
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

fn media() -> Option<Media> {
    let s = sys::output("playerctl", &["metadata", "--format", "{{playerName}}\t{{status}}\t{{artist}}\t{{title}}"]);
    let f: Vec<&str> = s.trim_end_matches('\n').split('\t').collect();
    let get = |i: usize| f.get(i).map(|s| s.trim().to_string()).unwrap_or_default();
    let (player, status, artist, title) = (get(0), get(1), get(2), get(3));
    if player.is_empty() || status == "Stopped" || (title.is_empty() && artist.is_empty()) {
        return None;
    }
    Some(Media { player, playing: status == "Playing", title, artist })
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
    /// An action finished: Ok(message) or Err(message) for the status line.
    Done(Result<String, String>),
    NeedNetPassword(sources::Item),
    /// sudo wants the user's password (the first time) for what this page does.
    NeedSudo(Page),
    /// The NVIDIA card's state after turning it on or off.
    Gpu(gpu::State),
    /// msi-ec's state (every couple of seconds while the Fans page is open).
    Msi(Option<msi::State>),
}

/// Focusable things, row by row (rows drive j / k; columns drive h / l).
fn layout(st: &State) -> (Vec<Vec<(Item, x::Rect)>>, f64) {
    let r = |x: f64, y: f64, w: f64, h: f64| x::Rect { x: x as i16, y: y as i16, w: w as u16, h: h as u16 };
    let inner = W - PAD * 2.0;
    let half = (inner - GAP) / 2.0;
    let mut rows = vec![];
    let mut y = PAD + HEAD + GAP;
    for pair in [[Item::Wifi, Item::Bt], [Item::Hotspot, Item::Mic], [Item::Dnd, Item::Awake], [Item::Night, Item::Saver]] {
        rows.push(vec![(pair[0], r(PAD, y, half, TILE_H)), (pair[1], r(PAD + half + GAP, y, half, TILE_H))]);
        y += TILE_H + GAP;
    }
    rows.push(vec![(Item::Send, r(PAD, y, half, TILE_H)), (Item::Vault, r(PAD + half + GAP, y, half, TILE_H))]);
    y += TILE_H + GAP;
    // the NVIDIA card and the MSI fans share a row (whichever this laptop has)
    let extra: Vec<Item> = [(st.gpu != gpu::State::None, Item::Gpu), (st.msi_laptop, Item::Fans)].iter().filter(|(on, _)| *on).map(|(_, it)| *it).collect();
    match extra.as_slice() {
        [a, b] => rows.push(vec![(*a, r(PAD, y, half, TILE_H)), (*b, r(PAD + half + GAP, y, half, TILE_H))]),
        [a] => rows.push(vec![(*a, r(PAD, y, inner, TILE_H))]),
        _ => {}
    }
    if !extra.is_empty() {
        y += TILE_H + GAP;
    }
    y += 2.0;
    rows.push(vec![(Item::Vol, r(PAD, y, inner, SLIDER_H))]);
    y += SLIDER_H + 6.0;
    if st.light.is_some() {
        rows.push(vec![(Item::Light, r(PAD, y, inner, SLIDER_H))]);
        y += SLIDER_H + 6.0;
    }
    y += GAP - 6.0;
    if st.media.is_some() {
        // the three buttons sit at the bottom of the card
        let (bw, bh) = (52.0, 30.0);
        let by = y + MEDIA_H - bh - 12.0;
        let bx = PAD + (inner - (bw * 3.0 + 16.0)) / 2.0;
        rows.push(vec![(Item::Prev, r(bx, by, bw, bh)), (Item::Play, r(bx + bw + 8.0, by, bw, bh)), (Item::Next, r(bx + 2.0 * (bw + 8.0), by, bw, bh))]);
        y += MEDIA_H + GAP;
    }
    let quarter = (inner - 3.0 * 8.0) / 4.0;
    rows.push([Item::Shot, Item::Settings, Item::Lock, Item::Power].iter().enumerate().map(|(i, it)| (*it, r(PAD + i as f64 * (quarter + 8.0), y, quarter, FOOT_H))).collect());
    y += FOOT_H + HINT_H + PAD; // a line of key hints under the footer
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

struct Ui {
    p: Palette,
    font: Font,
    bold: Font,
    small: Font,
    icon: Font,
}

/// `page`: open straight on that details page ("wifi", "bluetooth", "hotspot", "gpu");
/// back (h / Esc) still goes to the main panel.
pub fn run(xc: Xc, cfg: &Config, _args: &Args, page: Option<&str>) -> Res<()> {
    let ui = Ui {
        p: cfg.palette(),
        font: Font::new(&cfg.font),
        bold: Font::new(&cfg.font).bold(),
        small: Font::new(&cfg.font).sized(0.9),
        icon: Font::new(&cfg.font).sized(1.35),
    };
    let mut st = State::read();
    let (mut rows, h) = layout(&st);
    // the panel keeps its size while open (media can't appear mid-way and shift things)
    let rect = place_right(&xc, cfg, h as u16);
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
    let (mut row, mut col) = (0usize, 0usize);
    let mut dragging: Option<Item> = None;
    let page = match page {
        Some("wifi") => Some(Page::Wifi),
        Some("bluetooth") if st.bt.is_some() => Some(Page::Bt),
        Some("hotspot") => Some(Page::Hotspot),
        Some("gpu") if st.gpu != gpu::State::None => Some(Page::Gpu),
        _ => None,
    };
    let mut detail: Option<Detail> = page.map(|pg| Detail { direct: true, ..open_page(pg, &mut st, &tx, &ui.p) });
    let mut after: Option<String> = None;
    let paint = |st: &State, rows: &[Vec<(Item, x::Rect)>], d: Option<&Detail>, focus: (usize, usize)| match d {
        Some(d) => draw_detail(&xc, win, gc, &ui, st, d, rect.h),
        None => draw(&xc, win, gc, &ui, st, rows, rect.h, focus),
    };
    paint(&st, &rows, None, (row, col))?;

    while let Ok(m) = rx.recv() {
        let before = (row, col);
        let mut redraw = false;
        let focused = rows[row][col].0;
        match m {
            Msg::X(Event::Expose(_)) => redraw = true,
            Msg::X(Event::KeyPress(e)) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if let Some(d) = detail.as_mut() {
                    redraw = true;
                    match detail_key(d, &mut st, k, ctrl, &tx, &ui.p, rect.h as f64) {
                        Flow::Stay => {}
                        Flow::Back => detail = None,
                        Flow::Close => break,
                    }
                } else {
                    let slider = matches!(focused, Item::Vol | Item::Light);
                    match k {
                        Key::Escape | Key::Char('q') => break,
                        Key::Char('c') | Key::Char('[') if ctrl => break,
                        Key::Left | Key::Char('h') if slider => redraw = nudge(&mut st, focused, -5),
                        Key::Right | Key::Char('l') if slider => redraw = nudge(&mut st, focused, 5),
                        Key::Char('H') if slider => redraw = nudge(&mut st, focused, -1),
                        Key::Char('L') if slider => redraw = nudge(&mut st, focused, 1),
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
                                detail = Some(open_page(pg, &mut st, &tx, &ui.p));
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
                                detail = Some(open_page(pg, &mut st, &tx, &ui.p));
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
                    match detail_click(d, &mut st, x, y, e.detail, &tx, &ui.p, rect.h as f64) {
                        Flow::Stay => {}
                        Flow::Back => detail = None,
                        Flow::Close => break,
                    }
                    redraw = true;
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
                            redraw = set_from_x(&mut st, it, rr, x);
                        }
                        1 if on_more => {
                            if let Some(pg) = page_for(it) {
                                detail = Some(open_page(pg, &mut st, &tx, &ui.p));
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
                                detail = Some(open_page(pg, &mut st, &tx, &ui.p));
                                redraw = true;
                            }
                            Press::Stay => redraw = true,
                        },
                        3 => {
                            if let Some(pg) = page_for(it) {
                                detail = Some(open_page(pg, &mut st, &tx, &ui.p));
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
                if let Some(d) = detail.as_mut() {
                    redraw = detail_hover(d, &st, &ui.p, x, y, rect.h as f64);
                } else {
                    let held = e.state.contains(KeyButMask::BUTTON1);
                    match dragging {
                        Some(it) if held => {
                            if let Some(rr) = rows.iter().flatten().find(|(i, _)| *i == it).map(|(_, r)| *r) {
                                redraw = set_from_x(&mut st, it, rr, x);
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
            Msg::NeedSudo(pg) => {
                st.hs_busy = false;
                st.gpu_busy = false;
                let d = detail.get_or_insert_with(|| open_page(pg, &mut st, &tx, &ui.p));
                if d.page != pg {
                    *d = open_page(pg, &mut st, &tx, &ui.p);
                }
                d.busy = false;
                d.status.clear();
                d.input = Some((Input::Sudo, String::new()));
                redraw = true;
            }
            other => {
                apply(other, &mut st, detail.as_mut(), &ui.p);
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
        if redraw || (row, col) != before {
            paint(&st, &rows, detail.as_ref(), (row, col))?;
        }
    }

    xc.conn.ungrab_keyboard(0u32)?;
    xc.conn.ungrab_pointer(0u32)?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    if let Some(cmd) = after {
        std::thread::sleep(Duration::from_millis(120));
        sys::spawn(&cmd);
    }
    Ok(())
}

/// Apply a background result to the state (and the open details page).
fn apply(m: Msg, st: &mut State, d: Option<&mut Detail>, p: &Palette) {
    let keep = d.as_ref().and_then(|d| detail_rows(d, st, p).get(d.sel).map(|r| r.key()));
    match m {
        Msg::Nets(mut n, done) => {
            // our own hotspot may show up in the scan
            if let Some(hs) = &st.hs {
                n.retain(|i| i.id != hs.ssid);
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
                let _ = sys::run_ok("notify-send", &["-t", "4000", "Quick settings", &e]);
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
        Msg::X(_) | Msg::NeedSudo(_) => return,
    }
    // keep the cursor on the same network / device when the list changes under it
    if let (Some(d), Some(k)) = (d, keep) {
        let rows = detail_rows(d, st, p);
        if let Some(i) = rows.iter().position(|r| r.key() == k) {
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
            std::thread::spawn(|| hotspot::stop());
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
    st.hs_busy = true;
    let on = st.hs_on;
    bg(tx, move |tx| {
        let r = if on {
            hotspot::stop().map(|_| "Hotspot off".to_string())
        } else {
            match hotspot::start(password.as_deref()) {
                Ok(()) => Ok("Hotspot on".to_string()),
                Err(StartErr::NeedPassword) => {
                    let _ = tx.send(Msg::NeedSudo(Page::Hotspot));
                    return;
                }
                Err(StartErr::Msg(m)) => Err(m),
            }
        };
        let _ = tx.send(Msg::Hs(hotspot::read()));
        let _ = tx.send(Msg::Done(r));
    });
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
        // Eco on / off (back to Comfort); without the driver, the page says how to get it
        Item::Fans => match &st.msi {
            Some(m) => {
                let to = if m.mode == "eco" { "comfort" } else { "eco" };
                msi_set(st, tx, "mode", to, None);
            }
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
            sys::run_ok("playerctl", &[cmd]);
            std::thread::sleep(Duration::from_millis(150));
            st.media = media();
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
            sys::run_ok("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
            st.vol = dusk_core::volume::get();
            true
        }
        Item::Mic => {
            sys::run_ok("wpctl", &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"]);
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
        Some(c) => set_level(st, it, (c as i32 + by).clamp(0, 100) as u8),
        None => false,
    }
}

fn set_from_x(st: &mut State, it: Item, r: x::Rect, x: f64) -> bool {
    let (t0, t1) = track(r);
    let v = ((x - t0) / (t1 - t0) * 100.0).round().clamp(0.0, 100.0) as u8;
    set_level(st, it, v)
}

fn set_level(st: &mut State, it: Item, v: u8) -> bool {
    match it {
        Item::Vol => {
            if st.vol.map(|c| c.0) == Some(v) {
                return false;
            }
            dusk_core::volume::set(v);
            if let Some(c) = &mut st.vol {
                c.0 = v;
            }
            true
        }
        Item::Light => {
            // never fully black: a 0 backlight looks like a dead screen
            let v = v.max(1);
            if st.light == Some(v) {
                return false;
            }
            sys::run_ok("brightnessctl", &["-q", "set", &format!("{v}%")]);
            dusk_core::volume::click();
            st.light = Some(v);
            sys::poke_bar();
            true
        }
        _ => false,
    }
}

/// Slider track x range inside its row: after the icon cell, before the percent.
fn track(r: x::Rect) -> (f64, f64) {
    (r.x as f64 + 52.0, r.x as f64 + r.w as f64 - 54.0)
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

enum Input {
    NetPassword(sources::Item),
    HsName,
    HsPassword,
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
    fn header(label: impl Into<String>, p: &Palette) -> Row {
        Row { style: Style::Header, ..Row::item("", p.overlay1, label, "", Act::None) }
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
        Page::Hotspot => bg(tx, |tx| {
            let _ = tx.send(Msg::Hs(hotspot::read()));
        }),
        // live temperatures and fan speeds while the panel is open
        Page::Fans => bg(tx, |tx| loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if tx.send(Msg::Msi(msi::state())).is_err() {
                break;
            }
        }),
        _ => {}
    }
    Detail { page, sel: 0, scroll: 0, status: String::new(), status_err: false, busy: false, input: None, share: None, pending_d: false, direct: false }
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
        Page::Wifi => {
            let sub = match (&st.wifi.ssid, st.wifi.enabled) {
                (_, false) => "Off".to_string(),
                (Some(s), _) => format!("Connected to {s}"),
                (None, _) => "Not connected".into(),
            };
            v.push(Row { active: st.wifi.enabled, ..Row::item(G_WIFI, p.accent, "Wi-Fi", sub, Act::Toggle) });
            if let Some(s) = &st.wifi.ssid {
                v.push(Row::item(G_QR, p.mauve, format!("Share {s}"), "QR code", Act::Share));
            }
            if st.wifi.enabled {
                v.push(Row::header(if st.scanning { "Networks · scanning…" } else { "Networks" }, p));
                for n in &st.nets {
                    v.push(Row { active: n.active, ..Row::item(n.icon, n.icon_color, n.label.clone(), n.detail.clone(), Act::Net(n.clone())) });
                }
                if st.nets.is_empty() && !st.scanning {
                    v.push(Row::note("", p.overlay1, "No networks found — r scans again"));
                }
            }
        }
        Page::Bt => {
            let Some((on, dev)) = &st.bt else {
                v.push(Row::note(G_WARN, p.overlay1, "No Bluetooth adapter"));
                return v;
            };
            let sub = match (on, dev) {
                (false, _) => "Off".to_string(),
                (true, Some(d)) => match st.bt_bat {
                    Some(b) => format!("{d} · battery {b}%"),
                    None => format!("Connected to {d}"),
                },
                (true, None) => "On".into(),
            };
            v.push(Row { active: *on, ..Row::item(G_BT, p.blue, "Bluetooth", sub, Act::Toggle) });
            if *on {
                v.push(Row::header(if st.bt_scanning { "Devices · searching…" } else { "Devices" }, p));
                for n in &st.devs {
                    v.push(Row { active: n.active, ..Row::item(n.icon, n.icon_color, n.label.clone(), n.detail.clone(), Act::Dev(n.clone())) });
                }
                if st.devs.is_empty() && !st.bt_scanning {
                    v.push(Row::note("", p.overlay1, "Nothing found — put the device in pairing mode, then r"));
                }
            }
        }
        Page::Hotspot => {
            let sub = if st.hs_busy {
                if st.hs_on { "Stopping…".to_string() } else { "Starting…".into() }
            } else if st.hs_on {
                match &st.wifi.ssid {
                    Some(s) => format!("Sharing {s}"),
                    None => "On".into(),
                }
            } else {
                "Off".into()
            };
            v.push(Row { active: st.hs_on, ..Row::item(G_HOTSPOT, p.teal, "Hotspot", sub, Act::Toggle) });
            match &st.hs {
                Some(hs) => {
                    v.push(Row::item(G_PENCIL, p.lavender, "Name", hs.ssid.clone(), Act::HsName));
                    v.push(Row::item(G_KEY, p.yellow, "Password", hs.password.clone(), Act::HsPass));
                    v.push(Row::item(G_QR, p.mauve, "Show QR code", "for phones to join", Act::HsShare));
                }
                None => v.push(Row::note("", p.overlay1, "Loading…")),
            }
            if !hotspot::have_hostapd() {
                v.push(Row::note(G_WARN, p.red, "Needs hostapd: sudo pacman -S hostapd"));
            } else if !hotspot::have_dnsmasq() {
                v.push(Row::note(G_WARN, p.red, "Needs dnsmasq: sudo pacman -S dnsmasq"));
            } else if st.wifi.ssid.is_none() && !st.wifi.wired {
                v.push(Row::note(G_WARN, p.peach, "Not online — devices will get no internet"));
            } else {
                v.push(Row::note("", p.overlay1, "Stays on your Wi-Fi and shares it, on the same channel"));
            }
        }
        Page::Gpu => {
            let off = st.gpu.is_off();
            let sub = if st.gpu_busy {
                if off { "Turning on…".to_string() } else { "Turning off… (about half a minute)".into() }
            } else {
                st.gpu.label().to_string()
            };
            v.push(Row { active: !off, ..Row::item(G_GPU, p.green, "NVIDIA card", sub, Act::Toggle) });
            v.push(Row::note(G_INFO, p.overlay1, "Intel always drives the screen"));
            match st.gpu {
                gpu::State::On { .. } => {
                    v.push(Row::note("", p.overlay1, "Apps use the card only with prime-run"));
                    v.push(Row::note("", p.overlay1, "Off: removed until you turn it on again,"));
                    v.push(Row::note("", p.overlay1, "  so nothing can wake it — saves battery"));
                }
                gpu::State::OffPending => {
                    v.push(Row::note(G_WARN, p.peach, "Log out to finish turning it off"));
                }
                _ => {
                    v.push(Row::note("", p.overlay1, "Off for good, even after a reboot"));
                    v.push(Row::note("", p.overlay1, "On: log out and in, then use prime-run"));
                }
            }
        }
        Page::Fans => fans_rows(&mut v, st, p),
    }
    v
}

/// The Fans & power page: readings, then performance mode, fans, battery.
fn fans_rows(v: &mut Vec<Row>, st: &State, p: &Palette) {
    let temp_colour = |t: Option<u32>| match t {
        Some(t) if t >= 85 => p.red,
        Some(t) if t >= 70 => p.peach,
        _ => p.green,
    };
    let Some(m) = &st.msi else {
        if let Some(t) = st.cpu_temp {
            v.push(Row::note(G_TEMP, temp_colour(Some(t)), format!("CPU {t} °C")));
        }
        v.push(Row::note(G_INFO, p.overlay1, "Fan and mode control needs"));
        v.push(Row::note("", p.overlay1, "the newer msi-ec driver (AUR)"));
        v.push(Row::item(G_FAN, p.sky, "Install it", "in a terminal", Act::InstallDriver));
        return;
    };
    let cpu = match (m.cpu_temp, m.cpu_fan) {
        (Some(t), Some(f)) => format!("CPU {t} °C · fan {f} %"),
        (Some(t), None) => format!("CPU {t} °C"),
        _ => "CPU".into(),
    };
    let gpu = match (m.gpu_temp, m.gpu_fan) {
        (Some(t), Some(f)) => format!("GPU {t} °C · fan {f} %"),
        (Some(t), None) => format!("GPU {t} °C"),
        _ => "GPU asleep".into(),
    };
    v.push(Row::note(G_TEMP, temp_colour(m.cpu_temp), format!("{cpu}   {gpu}")));
    v.push(Row::header("Performance", p));
    if !m.modes.contains(&m.mode) {
        // after a restart, until a mode is picked (Dusk sets yours again at login)
        v.push(Row::note(G_INFO, p.overlay1, "Now: MSI default (not set)"));
    }
    let icons = [("eco", G_SAVER, p.green), ("comfort", G_SPEED, p.sky), ("sport", G_SPEED, p.peach), ("turbo", G_ROCKET, p.red)];
    for mode in &m.modes {
        let (g, c) = icons.iter().find(|(n, _, _)| n == mode).map(|(_, g, c)| (*g, *c)).unwrap_or((G_SPEED, p.sky));
        v.push(Row { active: &m.mode == mode, ..Row::item(g, c, msi::title(mode), msi::describe_mode(mode), Act::Mode(mode.clone())) });
    }
    let auto = Config::load().power.eco_on_battery;
    v.push(Row { active: auto, ..Row::item(G_BATT, p.green, "Eco on battery", if auto { "On" } else { "Off" }, Act::EcoAuto) });
    v.push(Row::header("Fans", p));
    for f in &m.fans {
        v.push(Row { active: &m.fan == f && !m.boost, ..Row::item(G_FAN, p.sky, msi::title(f), msi::describe_fan(f), Act::Fan(f.clone())) });
    }
    v.push(Row { active: m.boost, ..Row::item(G_FAN, p.peach, "Cooler Boost", if m.boost { "On (loud)" } else { "Full speed" }, Act::Boost) });
    if let Some(limit) = m.limit {
        v.push(Row::header("Battery", p));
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
    let top = PAD + HEAD + GAP;
    let bottom = h - PAD - HINT_H - if d.input.is_some() { INPUT_H } else { 0.0 };
    ((bottom - top) / ROW_H).floor().max(1.0) as usize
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
                None => (d.status, d.status_err) = ("Open network — no password".into(), false),
            },
            _ => {}
        }
        return Flow::Stay;
    }

    let rows = detail_rows(d, st, p);
    let vis = visible_rows(d, h);
    let dd = std::mem::take(&mut d.pending_d);
    match k {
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
            if let Some(r) = rows.get(d.sel) {
                press_row(d, st, r.act.clone(), tx, p);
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
                (d.status, d.status_err) = ("d — press d again to forget".into(), false);
            }
        }
        Key::Char('d') => {
            if let Some(r) = rows.get(d.sel) {
                forget(d, st, r.act.clone(), tx, p);
            }
        }
        _ => {}
    }
    if dd && !d.busy && d.status.starts_with("d — ") {
        d.status.clear();
    }
    let rows = detail_rows(d, st, p);
    fix_sel(d, &rows, 1);
    clamp_scroll(d, rows.len(), visible_rows(d, h));
    Flow::Stay
}

/// Turn a connect attempt's result into messages.
fn report(tx: &Sender<Msg>, it: sources::Item, out: Outcome, ok: String, kind: Kind, p: &Palette) {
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
            let _ = tx.send(Msg::Wifi(sys::wifi_status()));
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
            } else {
                st.hs_on = false;
                toggle_hotspot(st, tx, Some(buf));
                (d.status, d.status_err) = ("Starting the hotspot…".into(), false);
            }
            d.busy = true;
        }
        Input::HsName | Input::HsPassword => {
            let name = matches!(input, Input::HsName);
            let check = if name { (1..=32).contains(&buf.trim().len()) } else { (8..=63).contains(&buf.len()) };
            if !check {
                (d.status, d.status_err) = (if name { "1–32 characters".into() } else { "8–63 characters".into() }, true);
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
                        hotspot::stop()?;
                        hotspot::start(None).map_err(|e| match e {
                            StartErr::NeedPassword => "Saved; turn the hotspot on again".to_string(),
                            StartErr::Msg(m) => m,
                        })?;
                    }
                    Ok(if restart { "Saved — hotspot restarted".to_string() } else { "Saved".to_string() })
                });
                let _ = tx.send(Msg::Hs(hotspot::read()));
                let _ = tx.send(Msg::Done(r));
            });
        }
    }
}

/// Where the rows start, and which row is under (x, y).
fn detail_row_at(d: &Detail, n_rows: usize, x: f64, y: f64, h: f64) -> Option<usize> {
    let top = PAD + HEAD + GAP;
    if x < PAD || x > W - PAD || y < top {
        return None;
    }
    let r = ((y - top) / ROW_H) as usize;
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
    // the back button in the header
    if button == 1 && y < PAD + HEAD && x < PAD + HEAD + 4.0 {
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
fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &Ui, st: &State, rows: &[Vec<(Item, x::Rect)>], h: u16, focus: (usize, usize)) -> Res<()> {
    let p = &ui.p;
    let surf = x::new_surface(W as u16, h);
    {
        let cr = cairo::Context::new(&surf)?;
        let (fw, fh) = (W, h as f64);
        frame(&cr, p, fw, fh)?;

        // header: icon cell + title, time on the right
        fill_rounded(&cr, PAD, PAD, HEAD, HEAD, 9.0, p.accent);
        ui.font.draw_centered(&cr, G_QUICK, PAD + HEAD / 2.0, PAD + HEAD / 2.0, p.crust);
        ui.bold.draw(&cr, "Quick settings", PAD + HEAD + 12.0, PAD + HEAD / 2.0, p.text);
        let now = chrono::Local::now().format("%a %-d · %H:%M").to_string();
        let (tw, _) = ui.small.measure(&cr, &now);
        let cw = tw + 20.0;
        fill_rounded(&cr, fw - PAD - cw, PAD, cw, HEAD, 9.0, p.surface0);
        ui.small.draw(&cr, &now, fw - PAD - cw + 10.0, PAD + HEAD / 2.0, p.subtext1);

        // the media card sits behind its three buttons
        if let Some(m) = &st.media {
            if let Some((_, b)) = rows.iter().flatten().find(|(i, _)| *i == Item::Prev) {
                let cy0 = b.y as f64 + b.h as f64 + 12.0 - MEDIA_H;
                draw_media(&cr, ui, m, cy0)?;
            }
        }

        for (ri, r) in rows.iter().enumerate() {
            for (ci, (it, rr)) in r.iter().enumerate() {
                let rc = (rr.x as f64, rr.y as f64, rr.w as f64, rr.h as f64);
                match it {
                    Item::Vol | Item::Light => draw_slider(&cr, ui, st, *it, rc)?,
                    Item::Prev | Item::Play | Item::Next => {
                        let g = match it {
                            Item::Prev => G_PREV,
                            Item::Next => G_NEXT,
                            _ if st.media.as_ref().map(|m| m.playing).unwrap_or(false) => G_PAUSE,
                            _ => G_PLAY,
                        };
                        let main = *it == Item::Play;
                        fill_rounded(&cr, rc.0, rc.1, rc.2, rc.3, rc.3 / 2.0, if main { p.accent } else { p.surface1 });
                        ui.icon.draw_centered(&cr, g, rc.0 + rc.2 / 2.0, rc.1 + rc.3 / 2.0, if main { p.crust } else { p.text });
                    }
                    Item::Shot | Item::Settings | Item::Lock | Item::Power => {
                        // icon over a small label
                        let (g, label, c) = match it {
                            Item::Shot => (G_SHOT, "Screenshot", p.sapphire),
                            Item::Settings => (G_COG, "Settings", p.accent),
                            Item::Lock => (G_LOCK, "Lock", p.lavender),
                            _ => (G_POWER, "Power", p.red),
                        };
                        fill_rounded(&cr, rc.0, rc.1, rc.2, rc.3, RAD, p.surface0);
                        let cx = rc.0 + rc.2 / 2.0;
                        ui.font.draw_centered(&cr, g, cx, rc.1 + 16.0, c);
                        let (lw, _) = ui.small.measure(&cr, label);
                        let lw = lw.min(rc.2 - 6.0);
                        ui.small.draw_clipped(&cr, label, cx - lw / 2.0, rc.1 + rc.3 - 13.0, rc.2 - 6.0, p.subtext1);
                    }
                    _ => draw_tile(&cr, ui, st, *it, rc)?,
                }
                if (ri, ci) == focus {
                    // a ring a little outside, its corners parallel to the item's
                    let rad = if matches!(it, Item::Prev | Item::Play | Item::Next) { rc.3 / 2.0 } else { RAD };
                    let g = FOCUS_GAP;
                    x::set(&cr, p.lavender);
                    cr.set_line_width(1.5);
                    x::rounded(&cr, rc.0 - g, rc.1 - g, rc.2 + 2.0 * g, rc.3 + 2.0 * g, rad + g);
                    cr.stroke()?;
                }
            }
        }

        // the keys for whatever has focus
        if let Some((it, _)) = rows.get(focus.0).and_then(|r| r.get(focus.1)) {
            let sy = fh - PAD - HINT_H / 2.0 + 2.0;
            let (hint, c) = match (*it, st.vol) {
                (Item::Vol, Some((v, _))) if v > dusk_core::volume::SAFE => ("Above 100% may distort your speakers · h quieter", p.peach),
                (Item::Vol, Some((v, _))) if v == dusk_core::volume::SAFE && dusk_core::volume::armed() => ("l again to go above 100% (may distort)", p.peach),
                _ => (main_hint(*it), p.overlay0),
            };
            ui.small.draw_clipped(&cr, hint, PAD + 2.0, sy, fw - PAD * 2.0, c);
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// Key hints for the main page, by the focused item.
fn main_hint(it: Item) -> &'static str {
    match it {
        Item::Vol => "h/l volume · H/L fine · m mute · o devices",
        Item::Light => "h/l brightness · H/L fine · jk move · q close",
        Item::Mic => "hjkl move · ⏎ mute · o devices · q close",
        Item::Gpu => "hjkl move · ⏎ on/off page · q close",
        Item::Send => "hjkl move · ⏎ receive on/off · o send files · q close",
        Item::Vault => "hjkl move · ⏎ open passwords · q close",
        Item::Fans => "hjkl move · ⏎ Eco on/off · o fans & power · q close",
        _ if page_for(it).is_some() => "hjkl move · ⏎ on/off · o details · q close",
        _ => "hjkl move · ⏎ select · q close",
    }
}

/// Panel background and outline.
fn frame(cr: &cairo::Context, p: &Palette, w: f64, h: f64) -> Res<()> {
    x::panel_bg(cr, w, h, p.base, p.surface1);
    x::set(cr, p.lavender.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, 0.75, 0.75, w - 1.5, h - 1.5, 12.0);
    cr.stroke()?;
    Ok(())
}

fn draw_tile(cr: &cairo::Context, ui: &Ui, st: &State, it: Item, (x, y, w, h): (f64, f64, f64, f64)) -> Res<()> {
    let p = &ui.p;
    let (on, glyph, name, sub): (bool, &str, &str, String) = match it {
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
                    (true, Some(d), Some(b)) => format!("{d} · {b}%"),
                    (true, Some(d), None) => d.clone(),
                    (true, None, _) => "On".into(),
                },
            ),
        },
        Item::Hotspot => {
            let sub = match (st.hs_busy, st.hs_on) {
                (true, true) => "Stopping…",
                (true, false) => "Starting…",
                (false, true) => "On",
                (false, false) => "Off",
            };
            (st.hs_on, G_HOTSPOT, "Hotspot", sub.into())
        }
        Item::Dnd => (st.dnd, if st.dnd { G_DND } else { G_DND_OFF }, "Do not disturb", if st.dnd { "Only critical".into() } else { "Off".into() }),
        Item::Awake => (st.awake, if st.awake { G_AWAKE } else { G_AWAKE_OFF }, "Keep awake", if st.awake { "Screen stays on".into() } else { "Off".into() }),
        Item::Night => (st.night, if st.night { G_NIGHT } else { G_NIGHT_OFF }, "Night light", if st.night { "Warm colours".into() } else { "Off".into() }),
        Item::Saver => (st.saver, G_SAVER, "Power saver", if st.saver { "On".into() } else { "Off".into() }),
        Item::Send => (st.send_on, G_SEND, "LocalSend", if st.send_on { "Receiving".into() } else { "Off".into() }),
        Item::Fans => {
            let t = st.cpu_temp.map(|t| format!(" · {t}°")).unwrap_or_default();
            match &st.msi {
                Some(m) => (m.mode == "eco", G_FAN, "Fans", format!("{}{t}", if m.boost { "Boost".to_string() } else { msi::mode_label(&m.mode) })),
                None => (false, G_FAN, "Fans", st.cpu_temp.map(|t| format!("{t} °C · set up")).unwrap_or_else(|| "Set up".into())),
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
                _ => st.gpu.short().into(),
            };
            (!st.gpu.is_off(), G_GPU, "NVIDIA card", sub)
        }
        Item::Mic => match st.mic {
            None => (false, G_MIC_OFF, "Microphone", "None found".into()),
            Some((_, muted)) => (!muted, if muted { G_MIC_OFF } else { G_MIC }, "Microphone", if muted { "Muted".into() } else { "On".into() }),
        },
        _ => (false, G_SHOT, "", String::new()),
    };
    let (bg, fg, dim): (Rgb, Rgb, Rgb) = if on { (p.accent, p.crust, p.crust.mix(p.accent, 0.3)) } else { (p.surface0, p.text, p.overlay1) };
    fill_rounded(cr, x, y, w, h, RAD, bg);
    // icon in a soft circle
    let (icx, icy) = (x + 25.0, y + h / 2.0);
    x::set(cr, if on { p.crust.mix(p.accent, 0.82) } else { p.surface1 });
    cr.arc(icx, icy, 15.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.icon.draw_centered(cr, glyph, icx, icy, if on { p.crust } else { p.subtext1 });
    let more = has_more(it);
    let tx = x + 48.0;
    let tw = w - 48.0 - if more { MORE_W } else { 10.0 };
    ui.bold.draw_clipped(cr, name, tx, y + h / 2.0 - 9.0, tw, fg);
    ui.small.draw_clipped(cr, &sub, tx, y + h / 2.0 + 10.0, tw, dim);
    if more {
        // a thin divider, then › for the details page
        let dx = x + w - MORE_W;
        x::set(cr, if on { p.crust.mix(p.accent, 0.75) } else { p.surface1 });
        cr.rectangle(dx, y + 12.0, 1.0, h - 24.0);
        cr.fill()?;
        ui.font.draw_centered(cr, G_MORE, dx + MORE_W / 2.0, y + h / 2.0, if on { p.crust } else { p.overlay2 });
    }
    Ok(())
}

fn draw_slider(cr: &cairo::Context, ui: &Ui, st: &State, it: Item, (x, y, w, h): (f64, f64, f64, f64)) -> Res<()> {
    let p = &ui.p;
    let (glyph, val, muted, colour) = match it {
        Item::Vol => {
            let (v, m) = st.vol.unwrap_or((0, true));
            let g = match v {
                _ if m || v == 0 => "\u{f0581}",
                0..=33 => "\u{f057f}",
                34..=66 => "\u{f0580}",
                _ => "\u{f057e}",
            };
            (g, v, m, if v > dusk_core::volume::SAFE { p.peach } else { p.accent })
        }
        _ => (G_SUN, st.light.unwrap_or(0), false, p.yellow),
    };
    fill_rounded(cr, x, y, w, h, RAD, p.surface0);
    // icon cell (click = mute), inset 4: corners RAD − 4
    fill_rounded(cr, x + 4.0, y + 4.0, h - 8.0, h - 8.0, RAD - 4.0, p.surface1);
    ui.icon.draw_centered(cr, glyph, x + h / 2.0, y + h / 2.0, if muted { p.overlay1 } else { colour });
    let (t0, t1) = track(x::Rect { x: x as i16, y: y as i16, w: w as u16, h: h as u16 });
    let cy = y + h / 2.0;
    fill_rounded(cr, t0, cy - 3.0, t1 - t0, 6.0, 3.0, p.surface1);
    let fx = t0 + (t1 - t0) * val.min(100) as f64 / 100.0;
    let c = if muted { p.overlay0 } else { colour };
    if fx > t0 + 1.0 {
        fill_rounded(cr, t0, cy - 3.0, fx - t0, 6.0, 3.0, c);
    }
    x::set(cr, c);
    cr.arc(fx, cy, 7.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    let label = if muted { "mute".to_string() } else { format!("{val}%") };
    let (lw, _) = ui.small.measure(cr, &label);
    ui.small.draw(cr, &label, x + w - 12.0 - lw, cy, if muted { p.overlay1 } else { p.text });
    Ok(())
}

fn draw_media(cr: &cairo::Context, ui: &Ui, m: &Media, y: f64) -> Res<()> {
    let p = &ui.p;
    let (x, w) = (PAD, W - PAD * 2.0);
    fill_rounded(cr, x, y, w, MEDIA_H, RAD, p.surface0);
    let cell = 36.0;
    let spotify = m.player.to_lowercase().contains("spotify");
    fill_rounded(cr, x + 10.0, y + 10.0, cell, cell, 8.0, p.surface1);
    ui.icon.draw_centered(cr, if spotify { "\u{f04c7}" } else { G_MUSIC }, x + 10.0 + cell / 2.0, y + 10.0 + cell / 2.0, if spotify { p.green } else { p.lavender });
    let tx = x + 10.0 + cell + 12.0;
    let tw = x + w - tx - 10.0;
    ui.bold.draw_clipped(cr, if m.title.is_empty() { "Unknown title" } else { &m.title }, tx, y + 20.0, tw, p.text);
    let by = if m.artist.is_empty() { m.player.split('.').next().unwrap_or("") } else { &m.artist };
    ui.small.draw_clipped(cr, by, tx, y + 38.0, tw, p.subtext0);
    Ok(())
}

/// A details page: back button and title, rows (or a QR code), a text field when typing,
/// and a status / key hint line at the bottom.
fn draw_detail(xc: &Xc, win: Window, gc: Gcontext, ui: &Ui, st: &State, d: &Detail, h: u16) -> Res<()> {
    let p = &ui.p;
    let surf = x::new_surface(W as u16, h);
    let (fw, fh) = (W, h as f64);
    {
        let cr = cairo::Context::new(&surf)?;
        frame(&cr, p, fw, fh)?;
        let title = match (&d.share, d.page) {
            (Some(s), _) => s.title,
            (None, Page::Wifi) => "Wi-Fi",
            (None, Page::Bt) => "Bluetooth",
            (None, Page::Hotspot) => "Hotspot",
            (None, Page::Gpu) => "Graphics",
            (None, Page::Fans) => "Fans & power",
        };
        fill_rounded(&cr, PAD, PAD, HEAD, HEAD, 6.0, p.surface0);
        ui.icon.draw_centered(&cr, G_BACK, PAD + HEAD / 2.0, PAD + HEAD / 2.0, p.text);
        ui.bold.draw(&cr, title, PAD + HEAD + 12.0, PAD + HEAD / 2.0, p.text);
        let top = PAD + HEAD + GAP;

        if let Some(s) = &d.share {
            draw_share(&cr, ui, s, top, fh)?;
        } else {
            let rows = detail_rows(d, st, p);
            let vis = visible_rows(d, fh);
            let inner = fw - PAD * 2.0;
            for (r, row) in rows.iter().enumerate().skip(d.scroll).take(vis) {
                let ry = top + (r - d.scroll) as f64 * ROW_H;
                let cy = ry + ROW_H / 2.0;
                match row.style {
                    Style::Header => {
                        ui.small.draw(&cr, &row.label, PAD + 6.0, cy + 4.0, p.overlay1);
                        continue;
                    }
                    Style::Note => {
                        let mut tx = PAD + 6.0;
                        if !row.icon.is_empty() {
                            ui.font.draw(&cr, row.icon, tx, cy, row.color);
                            tx += 22.0;
                        }
                        ui.small.draw_clipped(&cr, &row.label, tx, cy, fw - PAD - tx - 4.0, if row.icon.is_empty() { p.overlay1 } else { row.color });
                        continue;
                    }
                    Style::Item => {}
                }
                if r == d.sel && d.input.is_none() {
                    fill_rounded(&cr, PAD, ry + 2.0, inner, ROW_H - 4.0, 9.0, p.surface0);
                    x::set(&cr, p.accent);
                    cr.rectangle(PAD, ry + 9.0, 2.0, ROW_H - 18.0);
                    cr.fill()?;
                }
                ui.font.draw_centered(&cr, row.icon, PAD + 18.0, cy, row.color);
                let tx = PAD + 38.0;
                let mut right = fw - PAD - 10.0;
                if matches!(row.act, Act::Toggle) {
                    // a switch on the right
                    let (sw, sh) = (34.0, 18.0);
                    let sx = right - sw;
                    fill_rounded(&cr, sx, cy - sh / 2.0, sw, sh, sh / 2.0, if row.active { p.accent } else { p.surface2 });
                    let knob = if row.active { sx + sw - sh + 2.0 } else { sx + 2.0 };
                    fill_rounded(&cr, knob, cy - sh / 2.0 + 2.0, sh - 4.0, sh - 4.0, (sh - 4.0) / 2.0, if row.active { p.crust } else { p.overlay1 });
                    right = sx - 10.0;
                    // the state under the name
                    ui.bold.draw_clipped(&cr, &row.label, tx, cy - 7.0, right - tx, p.text);
                    ui.small.draw_clipped(&cr, &row.detail, tx, cy + 8.0, right - tx, p.subtext0);
                    continue;
                }
                if row.active {
                    ui.font.draw_centered(&cr, sources::ic::CHECK, right - 6.0, cy, p.green);
                    right -= 20.0;
                }
                let max_d = (inner * 0.45).min(right - tx - 60.0);
                if !row.detail.is_empty() {
                    let (dw, _) = ui.small.measure(&cr, &row.detail);
                    let dw = dw.min(max_d);
                    ui.small.draw_clipped(&cr, &row.detail, right - dw, cy, max_d, p.overlay2);
                    right -= dw + 10.0;
                }
                let lc = if row.active || r == d.sel { p.text } else { p.subtext1 };
                ui.font.draw_clipped(&cr, &row.label, tx, cy, right - tx, lc);
            }
            // scroll bar
            if rows.len() > vis {
                let track_h = ROW_H * vis as f64;
                let th = (track_h * vis as f64 / rows.len() as f64).max(14.0);
                let ty = top + (track_h - th) * d.scroll as f64 / (rows.len() - vis) as f64;
                fill_rounded(&cr, fw - 6.0, ty, 2.0, th, 1.0, p.surface2);
            }
        }

        // text field
        if let Some((input, buf)) = &d.input {
            let y0 = fh - PAD - HINT_H - INPUT_H + 4.0;
            let (label, secret) = match input {
                Input::NetPassword(it) => (format!("Password for {}", it.label), true),
                Input::HsName => ("Hotspot name".to_string(), false),
                Input::HsPassword => ("Hotspot password (8–63 characters)".to_string(), false),
                Input::Sudo => (
                    match d.page {
                        Page::Gpu => "Your password (asked only once) — sudo switches the card",
                        Page::Fans => "Your password (asked only once) — sudo sets the fans and modes",
                        _ => "Your password (asked only once) — sudo sets up the hotspot",
                    }
                    .to_string(),
                    true,
                ),
            };
            ui.small.draw_clipped(&cr, &label, PAD + 2.0, y0 + 7.0, fw - PAD * 2.0, p.subtext0);
            let (bx, by, bw, bh) = (PAD, y0 + 18.0, fw - PAD * 2.0, 32.0);
            fill_rounded(&cr, bx, by, bw, bh, 7.0, p.surface0);
            x::set(&cr, p.accent);
            cr.set_line_width(1.5);
            x::rounded(&cr, bx + 0.75, by + 0.75, bw - 1.5, bh - 1.5, 7.0);
            cr.stroke()?;
            let shown = if secret { "•".repeat(buf.chars().count()) } else { buf.clone() };
            // keep the end (where the caret is) in view
            let max = bw - 24.0;
            let mut s = shown.as_str();
            while ui.font.measure(&cr, s).0 > max && !s.is_empty() {
                let mut c = s.chars();
                c.next();
                s = c.as_str();
            }
            let tw = ui.font.draw(&cr, s, bx + 10.0, by + bh / 2.0, p.text);
            x::set(&cr, p.rosewater);
            cr.rectangle(bx + 11.0 + tw, by + 8.0, 1.5, bh - 16.0);
            cr.fill()?;
        }

        // status, else the keys
        let sy = fh - PAD - HINT_H / 2.0 + 2.0;
        if !d.status.is_empty() {
            let c = if d.busy { p.yellow } else if d.status_err { p.red } else { p.green };
            ui.small.draw_clipped(&cr, &d.status, PAD + 2.0, sy, fw - PAD * 2.0, c);
        } else {
            let hint = if d.input.is_some() {
                "⏎ save · Esc cancel · Ctrl-u clear"
            } else if d.share.is_some() {
                "Scan with a phone camera · y copy password · h back"
            } else {
                match d.page {
                    Page::Wifi => "⏎ connect · s share · r scan · dd forget · h back",
                    Page::Bt => "⏎ connect · t on/off · r scan · dd forget · h back",
                    Page::Hotspot => "⏎ edit / switch · s QR code · h back",
                    Page::Gpu => "⏎ turn on / off · h back",
                    Page::Fans => "⏎ choose · j/k move · h back",
                }
            };
            ui.small.draw_clipped(&cr, hint, PAD + 2.0, sy, fw - PAD * 2.0, p.overlay0);
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn draw_share(cr: &cairo::Context, ui: &Ui, s: &Share, top: f64, fh: f64) -> Res<()> {
    let p = &ui.p;
    let avail = fh - top - PAD - HINT_H - 64.0;
    let size = avail.clamp(120.0, W - PAD * 2.0 - 40.0);
    let qx = (W - size) / 2.0;
    qr::draw(cr, &qr::wifi_payload(&s.ssid, s.password.as_deref()), qx, top + 4.0, size)?;
    let mut y = top + size + 24.0;
    let lines = [("Network", s.ssid.as_str()), ("Password", s.password.as_deref().unwrap_or("none (open network)"))];
    for (k, v) in lines {
        ui.small.draw(cr, k, PAD + 6.0, y, p.overlay1);
        ui.bold.draw_clipped(cr, v, PAD + 80.0, y, W - PAD * 2.0 - 86.0, p.text);
        y += 22.0;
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
            media: media.then(|| Media { player: "spotify".into(), playing: true, title: "t".into(), artist: "a".into() }),
            nets: vec![],
            scanning: false,
            devs: vec![],
            bt_scanning: false,
            hs_on: false,
            hs_busy: false,
            hs: None,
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

    fn detail(page: Page) -> Detail {
        Detail { page, sel: 0, scroll: 0, status: String::new(), status_err: false, busy: false, input: None, share: None, pending_d: false, direct: false }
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
            assert!(r.x as f64 + r.w as f64 <= W - PAD + 0.5);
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
        let mut d = detail(Page::Wifi);
        let rows = detail_rows(&d, &s, &p);
        // toggle, share, "Networks" caption, home, cafe
        assert_eq!(rows.len(), 5);
        move_sel(&mut d, &rows, 1);
        move_sel(&mut d, &rows, 1);
        assert_eq!(d.sel, 3, "j jumps over the caption");
        move_sel(&mut d, &rows, -1);
        assert_eq!(d.sel, 1);
        move_sel(&mut d, &rows, 10);
        assert_eq!(d.sel, 4, "stops at the end");
    }

    #[test]
    fn cursor_stays_on_its_network_when_the_list_changes() {
        let p = Palette::theme("", 0.0);
        let mut s = st(false, false);
        s.nets = vec![net("a"), net("b")];
        let mut d = detail(Page::Wifi);
        d.sel = 3; // toggle, caption, a, b
        apply(Msg::Nets(vec![net("c"), net("a"), net("b")], true), &mut s, Some(&mut d), &p);
        assert!(matches!(&detail_rows(&d, &s, &p)[d.sel].act, Act::Net(i) if i.id == "b"));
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
