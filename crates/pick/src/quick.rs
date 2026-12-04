//! Quick settings: a panel on the right edge with toggle tiles (Wi-Fi, Bluetooth, Do not
//! disturb, keep awake, night light, power saver, microphone, screenshot), volume and
//! brightness sliders, what's
//! playing with ⏮ ⏯ ⏭, and Settings / Lock / Power.
//!
//! Keys are vim-style:
//!   h j k l (or arrows)  move; on a slider h / l change it by 5 (H / L by 1)
//!   Enter / Space        toggle or press (on a slider: mute)
//!   o                    open the full picker (Wi-Fi, Bluetooth, audio)
//!   m                    mute / unmute (volume or mic)
//!   g / G                first / last row
//!   q / Esc              close
//! Mouse works too: click, drag or scroll the sliders, right-click a tile for its picker.

use crate::Args;
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::time::Duration;

const W: f64 = 340.0;
const PAD: f64 = 14.0;
const HEAD: f64 = 34.0;
const GAP: f64 = 10.0;
const TILE_H: f64 = 58.0;
const SLIDER_H: f64 = 40.0;
const MEDIA_H: f64 = 96.0;
const FOOT_H: f64 = 38.0;

const G_QUICK: &str = "\u{f062e}";
const G_WIFI: &str = "\u{f05a9}";
const G_WIFI_OFF: &str = "\u{f05aa}";
const G_BT: &str = "\u{f00af}";
const G_BT_OFF: &str = "\u{f00b2}";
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Wifi,
    Bt,
    Dnd,
    Awake,
    Mic,
    Shot,
    Night,
    Saver,
    Vol,
    Light,
    Prev,
    Play,
    Next,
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
    dnd: bool,
    awake: bool,
    night: bool,
    saver: bool,
    mic: Option<(u8, bool)>,
    vol: Option<(u8, bool)>,
    light: Option<u8>,
    media: Option<Media>,
}

impl State {
    fn read() -> State {
        State {
            wifi: sys::wifi_status(),
            bt: sys::bluetooth(),
            dnd: sys::dnd_file().exists(),
            awake: sys::caffeine_file().exists(),
            night: dusk_core::gamma::night_wanted(&Config::load().night),
            saver: dusk_core::gamma::saver_on(),
            mic: sys::mic(),
            vol: sys::volume().map(|(v, m)| (v.min(100), m)),
            light: sys::brightness(),
            media: media(),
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

/// What to run once the panel is gone (things that open their own window or grab the screen).
enum After {
    Nothing,
    Run(String),
}

/// Focusable things, row by row (rows drive j / k; columns drive h / l).
fn layout(st: &State) -> (Vec<Vec<(Item, x::Rect)>>, f64) {
    let r = |x: f64, y: f64, w: f64, h: f64| x::Rect { x: x as i16, y: y as i16, w: w as u16, h: h as u16 };
    let inner = W - PAD * 2.0;
    let half = (inner - GAP) / 2.0;
    let mut rows = vec![];
    let mut y = PAD + HEAD + GAP;
    for pair in [[Item::Wifi, Item::Bt], [Item::Dnd, Item::Awake], [Item::Night, Item::Saver], [Item::Mic, Item::Shot]] {
        rows.push(vec![(pair[0], r(PAD, y, half, TILE_H)), (pair[1], r(PAD + half + GAP, y, half, TILE_H))]);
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
    let third = (inner - 2.0 * 8.0) / 3.0;
    rows.push(vec![
        (Item::Settings, r(PAD, y, third, FOOT_H)),
        (Item::Lock, r(PAD + third + 8.0, y, third, FOOT_H)),
        (Item::Power, r(PAD + 2.0 * (third + 8.0), y, third, FOOT_H)),
    ]);
    y += FOOT_H + PAD;
    (rows, y)
}

/// Right edge of the primary monitor, just under (or above) the bar, lined up with the window gaps.
fn place_right(xc: &Xc, cfg: &Config, h: u16) -> Rect {
    let mon = xc.primary_monitor();
    let gap = (cfg.i3.gaps as i32).max(6);
    let bar = cfg.bar.height as i32;
    let x = mon.x as i32 + mon.w as i32 - gap - W as i32;
    let y = if cfg.bar.position == "bottom" { mon.y as i32 + mon.h as i32 - bar - gap - h as i32 } else { mon.y as i32 + bar + gap };
    Rect { x: x as i16, y: y as i16, w: W as u16, h }
}

struct Ui {
    p: Palette,
    font: Font,
    bold: Font,
    small: Font,
    icon: Font,
}

pub fn run(xc: Xc, cfg: &Config, _args: &Args) -> Res<()> {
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
    let (win, gc) = xc.popup(rect, "dusk quick settings")?;
    let keymap = Keymap::load(&xc)?;
    let (mut row, mut col) = (0usize, 0usize);
    let mut dragging: Option<Item> = None;
    let mut after = After::Nothing;
    draw(&xc, win, gc, &ui, &st, &rows, rect.h, (row, col))?;

    loop {
        let before = (row, col);
        let mut redraw = false;
        let focused = rows[row][col].0;
        match xc.conn.wait_for_event()? {
            Event::Expose(_) => redraw = true,
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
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
                    },
                    Key::Up | Key::Char('k') => {
                        let t = row.saturating_sub(1);
                        move_row(&rows, &mut row, &mut col, t)
                    },
                    Key::Tab => {
                        let t = (row + 1) % rows.len();
                        move_row(&rows, &mut row, &mut col, t)
                    },
                    Key::Char('g') | Key::Home => move_row(&rows, &mut row, &mut col, 0),
                    Key::Char('G') | Key::End => move_row(&rows, &mut row, &mut col, rows.len() - 1),
                    Key::Char('m') => {
                        let it = if focused == Item::Mic { Item::Mic } else { Item::Vol };
                        redraw = toggle_mute(&mut st, it);
                    }
                    Key::Char('o') => {
                        if let Some(cmd) = picker_for(focused) {
                            after = After::Run(cmd.into());
                            break;
                        }
                    }
                    Key::Enter | Key::Char(' ') => match activate(&mut st, focused) {
                        Some(a) => {
                            after = a;
                            break;
                        }
                        None => redraw = true,
                    },
                    _ => {}
                }
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > rect.h as f64 {
                    break; // click outside closes
                }
                let Some((r, c)) = hit(&rows, x, y) else { continue };
                (row, col) = (r, c);
                let (it, rr) = rows[r][c];
                let slider = matches!(it, Item::Vol | Item::Light);
                match e.detail {
                    1 if slider && x < rr.x as f64 + 44.0 => redraw = toggle_mute(&mut st, it),
                    1 if slider => {
                        dragging = Some(it);
                        redraw = set_from_x(&mut st, it, rr, x);
                    }
                    1 => match activate(&mut st, it) {
                        Some(a) => {
                            after = a;
                            break;
                        }
                        None => redraw = true,
                    },
                    3 => {
                        if let Some(cmd) = picker_for(it) {
                            after = After::Run(cmd.into());
                            break;
                        }
                    }
                    4 if slider => redraw = nudge(&mut st, it, 5),
                    5 if slider => redraw = nudge(&mut st, it, -5),
                    _ => {}
                }
            }
            Event::MotionNotify(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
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
            _ => {}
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
            draw(&xc, win, gc, &ui, &st, &rows, rect.h, (row, col))?;
        }
    }

    xc.conn.ungrab_keyboard(0u32)?;
    xc.conn.ungrab_pointer(0u32)?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    if let After::Run(cmd) = after {
        std::thread::sleep(Duration::from_millis(120));
        sys::spawn(&cmd);
    }
    Ok(())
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

fn picker_for(it: Item) -> Option<&'static str> {
    match it {
        Item::Wifi => Some("dusk-pick wifi"),
        Item::Bt => Some("dusk-pick bluetooth"),
        Item::Vol | Item::Mic => Some("dusk-pick audio"),
        _ => None,
    }
}

/// Press / toggle. Returns Some when the panel should close and run something.
fn activate(st: &mut State, it: Item) -> Option<After> {
    match it {
        Item::Wifi => {
            let on = !st.wifi.enabled;
            sys::run_ok("nmcli", &["radio", "wifi", if on { "on" } else { "off" }]);
            st.wifi.enabled = on;
            if !on {
                st.wifi.ssid = None;
            }
            sys::poke_bar();
        }
        Item::Bt => {
            if let Some((on, dev)) = &mut st.bt {
                *on = !*on;
                if !*on {
                    *dev = None;
                }
                // powering the adapter takes a moment: do it in the background, then tell the bar
                sys::spawn(&format!("sh -c 'bluetoothctl power {}; pkill -USR1 -x dusk-bar'", if *on { "on" } else { "off" }));
            }
        }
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
        Item::Shot => return Some(After::Run("dusk-pick screenshot --mode area".into())),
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
        Item::Settings => return Some(After::Run("dusk".into())),
        Item::Lock => return Some(After::Run("loginctl lock-session".into())),
        Item::Power => return Some(After::Run("dusk-pick power".into())),
    }
    None
}

fn toggle_mute(st: &mut State, it: Item) -> bool {
    match it {
        Item::Vol => {
            sys::run_ok("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
            st.vol = sys::volume().map(|(v, m)| (v.min(100), m));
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
            sys::run_ok("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{v}%")]);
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

// ---------------------------------------------------------------- drawing

#[allow(clippy::too_many_arguments)]
fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &Ui, st: &State, rows: &[Vec<(Item, x::Rect)>], h: u16, focus: (usize, usize)) -> Res<()> {
    let p = &ui.p;
    let surf = x::new_surface(W as u16, h);
    {
        let cr = cairo::Context::new(&surf)?;
        let (fw, fh) = (W, h as f64);
        x::panel_bg(&cr, fw, fh, p.base, p.surface1);
        x::set(&cr, p.lavender.mix(p.base, 0.35));
        cr.set_line_width(1.5);
        x::rounded(&cr, 0.75, 0.75, fw - 1.5, fh - 1.5, 12.0);
        cr.stroke()?;

        // header: icon cell + title, time on the right
        fill_rounded(&cr, PAD, PAD, HEAD, HEAD, 6.0, p.accent);
        ui.font.draw_centered(&cr, G_QUICK, PAD + HEAD / 2.0, PAD + HEAD / 2.0, p.crust);
        ui.bold.draw(&cr, "Quick settings", PAD + HEAD + 12.0, PAD + HEAD / 2.0, p.text);
        let now = chrono::Local::now().format("%a %-d · %H:%M").to_string();
        let (tw, _) = ui.small.measure(&cr, &now);
        let cw = tw + 20.0;
        fill_rounded(&cr, fw - PAD - cw, PAD, cw, HEAD, 6.0, p.surface0);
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
                        fill_rounded(&cr, rc.0, rc.1, rc.2, rc.3, 8.0, if main { p.accent } else { p.surface1 });
                        ui.icon.draw_centered(&cr, g, rc.0 + rc.2 / 2.0, rc.1 + rc.3 / 2.0, if main { p.crust } else { p.text });
                    }
                    Item::Settings | Item::Lock | Item::Power => {
                        let (g, label, c) = match it {
                            Item::Settings => (G_COG, "Settings", p.accent),
                            Item::Lock => (G_LOCK, "Lock", p.lavender),
                            _ => (G_POWER, "Power", p.red),
                        };
                        fill_rounded(&cr, rc.0, rc.1, rc.2, rc.3, 8.0, p.surface0);
                        let (lw, _) = ui.small.measure(&cr, label);
                        let gw = 18.0;
                        let x0 = rc.0 + (rc.2 - gw - 6.0 - lw) / 2.0;
                        ui.font.draw_centered(&cr, g, x0 + gw / 2.0, rc.1 + rc.3 / 2.0, c);
                        ui.small.draw(&cr, label, x0 + gw + 6.0, rc.1 + rc.3 / 2.0, p.text);
                    }
                    _ => draw_tile(&cr, ui, st, *it, rc)?,
                }
                if (ri, ci) == focus {
                    x::set(&cr, p.lavender);
                    cr.set_line_width(2.0);
                    let rad = if matches!(it, Item::Vol | Item::Light) { 10.0 } else { 9.0 };
                    x::rounded(&cr, rc.0 - 2.0, rc.1 - 2.0, rc.2 + 4.0, rc.3 + 4.0, rad);
                    cr.stroke()?;
                }
            }
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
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
            Some((on, dev)) => (*on, if *on { G_BT } else { G_BT_OFF }, "Bluetooth", if *on { dev.clone().unwrap_or_else(|| "On".into()) } else { "Off".into() }),
        },
        Item::Dnd => (st.dnd, if st.dnd { G_DND } else { G_DND_OFF }, "Do not disturb", if st.dnd { "Only critical".into() } else { "Off".into() }),
        Item::Awake => (st.awake, if st.awake { G_AWAKE } else { G_AWAKE_OFF }, "Keep awake", if st.awake { "Screen stays on".into() } else { "Off".into() }),
        Item::Night => (st.night, if st.night { G_NIGHT } else { G_NIGHT_OFF }, "Night light", if st.night { "Warm colours".into() } else { "Off".into() }),
        Item::Saver => (st.saver, G_SAVER, "Power saver", if st.saver { "On".into() } else { "Off".into() }),
        Item::Mic => match st.mic {
            None => (false, G_MIC_OFF, "Microphone", "None found".into()),
            Some((_, muted)) => (!muted, if muted { G_MIC_OFF } else { G_MIC }, "Microphone", if muted { "Muted".into() } else { "On".into() }),
        },
        _ => (false, G_SHOT, "Screenshot", "Select an area".into()),
    };
    let (bg, fg, dim): (Rgb, Rgb, Rgb) = if on { (p.accent, p.crust, p.crust.mix(p.accent, 0.3)) } else { (p.surface0, p.text, p.overlay1) };
    fill_rounded(cr, x, y, w, h, 10.0, bg);
    // icon in a soft circle
    let (icx, icy) = (x + 25.0, y + h / 2.0);
    x::set(cr, if on { p.crust.mix(p.accent, 0.82) } else { p.surface1 });
    cr.arc(icx, icy, 15.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.icon.draw_centered(cr, glyph, icx, icy, if on { p.crust } else { p.subtext1 });
    let tx = x + 48.0;
    let tw = w - 48.0 - 10.0;
    ui.bold.draw_clipped(cr, name, tx, y + h / 2.0 - 9.0, tw, fg);
    ui.small.draw_clipped(cr, &sub, tx, y + h / 2.0 + 10.0, tw, dim);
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
            (g, v, m, p.accent)
        }
        _ => (G_SUN, st.light.unwrap_or(0), false, p.yellow),
    };
    fill_rounded(cr, x, y, w, h, 8.0, p.surface0);
    // icon cell (click = mute)
    fill_rounded(cr, x + 4.0, y + 4.0, h - 8.0, h - 8.0, 6.0, p.surface1);
    ui.icon.draw_centered(cr, glyph, x + h / 2.0, y + h / 2.0, if muted { p.overlay1 } else { colour });
    let (t0, t1) = track(x::Rect { x: x as i16, y: y as i16, w: w as u16, h: h as u16 });
    let cy = y + h / 2.0;
    fill_rounded(cr, t0, cy - 3.0, t1 - t0, 6.0, 3.0, p.surface1);
    let fx = t0 + (t1 - t0) * val as f64 / 100.0;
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
    fill_rounded(cr, x, y, w, MEDIA_H, 10.0, p.surface0);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn st(light: bool, media: bool) -> State {
        State {
            wifi: sys::WifiStatus { enabled: true, ssid: None, signal: 0, wired: false },
            bt: None,
            dnd: false,
            awake: false,
            night: false,
            saver: false,
            mic: None,
            vol: Some((40, false)),
            light: light.then_some(50),
            media: media.then(|| Media { player: "spotify".into(), playing: true, title: "t".into(), artist: "a".into() }),
        }
    }

    #[test]
    fn rows_follow_what_exists() {
        assert_eq!(layout(&st(false, false)).0.len(), 6); // 4 tile rows, volume, footer
        assert_eq!(layout(&st(true, true)).0.len(), 8);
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
        move_row(&rows, &mut row, &mut col, 4); // tiles → volume slider
        assert_eq!((row, col), (4, 0));
        let (mut row, mut col) = (6, 2); // media next → footer power
        move_row(&rows, &mut row, &mut col, 7);
        assert_eq!((row, col), (7, 2));
    }
}
