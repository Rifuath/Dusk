//! dusk-bar — a compact top bar for i3.
//!
//! Power notes: nothing polls faster than once every few seconds. The clock wakes once a
//! minute, workspaces and volume are pushed by i3 / PipeWire events, and the bar is only
//! repainted when a value actually changes.

mod icons;

use chrono::Local;
use dusk_core::i3::{Workspace, I3};
use dusk_core::sys::{self, Battery, WifiStatus};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::x11rb::wrapper::ConnectionExt as _;
use dusk_core::x::{self, fill_rounded, Font, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::io::{BufRead, BufReader};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

enum Msg {
    X(Event),
    Workspaces(Vec<Workspace>),
    Mode(String),
    Clock(String),
    Sys(u8, u8),
    Slow(Option<WifiStatus>, Option<Battery>, Option<(bool, Option<String>)>),
    Volume(Option<(u8, bool)>),
    XGone,
}

#[derive(Clone)]
enum Action {
    Workspace(String),
    Spawn(String),
    Volume,
}

struct Hit {
    x0: f64,
    x1: f64,
    action: Action,
}

#[derive(Default)]
struct State {
    ws: Vec<Workspace>,
    mode: String,
    clock: String,
    cpu: u8,
    mem: u8,
    wifi: Option<WifiStatus>,
    bat: Option<Battery>,
    bt: Option<(bool, Option<String>)>,
    vol: Option<(u8, bool)>,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dusk-bar: {e}");
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    sys::replace_previous_instance("dusk-bar");
    let cfg = Config::load();
    let pal = cfg.palette();
    let xc = Arc::new(Xc::connect()?);
    let mon = xc.primary_monitor();
    let h = cfg.bar.height;
    let bottom = cfg.bar.position == "bottom";
    let y = if bottom { mon.y + mon.h as i16 - h as i16 } else { mon.y };

    // ---- dock window
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(
        xc.depth,
        win,
        xc.root,
        mon.x,
        y,
        mon.w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        xc.visual,
        &CreateWindowAux::new()
            .background_pixel(0)
            .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::STRUCTURE_NOTIFY),
    )?;
    xc.set_title(win, "dusk-bar", "dusk-bar")?;
    let a = &xc.atoms;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[a._NET_WM_WINDOW_TYPE_DOCK])?;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_STATE, AtomEnum::ATOM, &[a._NET_WM_STATE_STICKY, a._NET_WM_STATE_ABOVE])?;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_DESKTOP, AtomEnum::CARDINAL, &[0xFFFF_FFFF])?;
    let (x0, x1) = (mon.x as u32, (mon.x as u32 + mon.w as u32).saturating_sub(1));
    let strut: [u32; 12] = if bottom {
        let b = xc.screen_h as u32 - (mon.y as u32 + mon.h as u32) + h as u32;
        [0, 0, 0, b, 0, 0, 0, 0, 0, 0, x0, x1]
    } else {
        [0, 0, mon.y as u32 + h as u32, 0, 0, 0, 0, 0, x0, x1, 0, 0]
    };
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_STRUT_PARTIAL, AtomEnum::CARDINAL, &strut)?;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_STRUT, AtomEnum::CARDINAL, &strut[..4])?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    xc.conn.map_window(win)?;
    xc.conn.flush()?;

    let (tx, rx) = channel::<Msg>();
    let (poke_tx, poke_rx) = channel::<()>();
    spawn_x(xc.clone(), tx.clone());
    spawn_i3(tx.clone());
    spawn_clock(tx.clone(), cfg.bar.clock_format.clone());
    spawn_sys(tx.clone(), cfg.bar.sys_interval.max(1));
    spawn_slow(tx.clone(), poke_rx, cfg.bar.slow_interval.max(2));
    spawn_volume(tx.clone(), cfg.bar.slow_interval.max(2));

    let mut st = State::default();
    let mut bar = Bar { xc: xc.clone(), win, gc, w: mon.w, h, pal, font: Font::new(&cfg.font), cfg, hits: vec![], mon_x: mon.x, bar_y: y };
    bar.draw(&st)?;
    loop {
        let Ok(msg) = rx.recv() else { break };
        let mut dirty = apply(&mut st, msg, &mut bar, &poke_tx)?;
        // Coalesce bursts (e.g. many workspace events) into one repaint.
        while let Ok(m) = rx.try_recv() {
            dirty |= apply(&mut st, m, &mut bar, &poke_tx)?;
        }
        if dirty {
            bar.draw(&st)?;
        }
    }
    Ok(())
}

fn apply(st: &mut State, msg: Msg, bar: &mut Bar, poke: &Sender<()>) -> Res<bool> {
    Ok(match msg {
        Msg::X(Event::Expose(e)) => e.count == 0,
        Msg::X(Event::ConfigureNotify(e)) if e.window == bar.win => {
            if e.width != bar.w || e.height != bar.h {
                bar.w = e.width;
                bar.h = e.height;
                true
            } else {
                false
            }
        }
        Msg::X(Event::ButtonPress(e)) => {
            bar.click(e.event_x as f64, e.detail, st, poke);
            false
        }
        Msg::X(_) => false,
        Msg::XGone => std::process::exit(0),
        Msg::Workspaces(w) => replace(&mut st.ws, w),
        Msg::Mode(m) => replace(&mut st.mode, m),
        Msg::Clock(c) => replace(&mut st.clock, c),
        Msg::Sys(c, m) => {
            // Only repaint when the rounded value moves a little — saves wakeups of the X server.
            let changed = st.cpu.abs_diff(c) >= 2 || st.mem != m || (c == 0) != (st.cpu == 0);
            if changed {
                st.cpu = c;
                st.mem = m;
            }
            changed
        }
        Msg::Slow(w, b, bt) => replace(&mut st.wifi, w) | replace(&mut st.bat, b) | replace(&mut st.bt, bt),
        Msg::Volume(v) => replace(&mut st.vol, v),
    })
}

fn replace<T: PartialEq>(slot: &mut T, v: T) -> bool {
    if *slot != v {
        *slot = v;
        true
    } else {
        false
    }
}

// ---------------------------------------------------------------- producers

fn spawn_x(xc: Arc<Xc>, tx: Sender<Msg>) {
    std::thread::spawn(move || loop {
        match xc.conn.wait_for_event() {
            Ok(e) => {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
            Err(_) => {
                let _ = tx.send(Msg::XGone);
                break;
            }
        }
    });
}

fn spawn_i3(tx: Sender<Msg>) {
    std::thread::spawn(move || loop {
        // Reconnect forever: i3 restarts (Mod+Shift+R) drop the socket.
        if let (Ok(mut q), Ok(mut ev)) = (I3::connect(), I3::connect()) {
            if let Ok(w) = q.workspaces() {
                let _ = tx.send(Msg::Workspaces(w));
            }
            if ev.subscribe(&["workspace", "mode", "output"]).unwrap_or(false) {
                while let Ok((kind, v)) = ev.recv() {
                    if kind & 0x8000_0000 == 0 {
                        continue;
                    }
                    if kind & 0x7f == 2 {
                        // mode event
                        let m = v.get("change").and_then(|c| c.as_str()).unwrap_or("default");
                        let _ = tx.send(Msg::Mode(if m == "default" { String::new() } else { m.to_string() }));
                    } else if let Ok(w) = q.workspaces() {
                        let _ = tx.send(Msg::Workspaces(w));
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });
}

fn spawn_clock(tx: Sender<Msg>, fmt: String) {
    let has_secs = fmt.contains("%S") || fmt.contains("%T") || fmt.contains("%s");
    std::thread::spawn(move || loop {
        let now = Local::now();
        if tx.send(Msg::Clock(now.format(&fmt).to_string())).is_err() {
            break;
        }
        let ms = now.timestamp_subsec_millis() as u64;
        let sleep = if has_secs {
            1000 - ms
        } else {
            let secs = now.format("%S").to_string().parse::<u64>().unwrap_or(0);
            (60 - secs) * 1000 - ms
        };
        std::thread::sleep(Duration::from_millis(sleep.max(50) + 20));
    });
}

fn spawn_sys(tx: Sender<Msg>, every: u64) {
    std::thread::spawn(move || {
        let mut prev = sys::cpu_sample();
        let _ = tx.send(Msg::Sys(0, sys::mem_percent()));
        loop {
            std::thread::sleep(Duration::from_secs(every));
            let cur = sys::cpu_sample();
            let (di, dt) = (cur.0.saturating_sub(prev.0), cur.1.saturating_sub(prev.1));
            prev = cur;
            let cpu = if dt == 0 { 0 } else { (100 - di * 100 / dt) as u8 };
            if tx.send(Msg::Sys(cpu, sys::mem_percent())).is_err() {
                break;
            }
        }
    });
}

fn spawn_slow(tx: Sender<Msg>, poke: Receiver<()>, every: u64) {
    std::thread::spawn(move || {
        let has_nm = !sys::output("sh", &["-c", "command -v nmcli"]).is_empty();
        let mut fast_left = 0u32;
        loop {
            let wifi = if has_nm { Some(sys::wifi_status()) } else { None };
            if tx.send(Msg::Slow(wifi, sys::battery(), sys::bluetooth())).is_err() {
                break;
            }
            // After a picker opens, re-check a few times quickly so the bar follows along.
            let wait = if fast_left > 0 {
                fast_left -= 1;
                Duration::from_secs(3)
            } else {
                Duration::from_secs(every)
            };
            match poke.recv_timeout(wait) {
                Ok(()) => fast_left = 6,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

fn spawn_volume(tx: Sender<Msg>, fallback_every: u64) {
    std::thread::spawn(move || {
        let _ = tx.send(Msg::Volume(sys::volume()));
        // Event-driven via `pactl subscribe` (pipewire-pulse). Falls back to slow polling.
        let child = std::process::Command::new("pactl")
            .arg("subscribe")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Ok(mut c) = child {
            if let Some(out) = c.stdout.take() {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if line.contains("sink") || line.contains("server") {
                        if tx.send(Msg::Volume(sys::volume())).is_err() {
                            return;
                        }
                    }
                }
            }
        }
        loop {
            std::thread::sleep(Duration::from_secs(fallback_every));
            if tx.send(Msg::Volume(sys::volume())).is_err() {
                return;
            }
        }
    });
}

// ---------------------------------------------------------------- drawing

struct Bar {
    xc: Arc<Xc>,
    win: Window,
    gc: Gcontext,
    w: u16,
    h: u16,
    pal: Palette,
    font: Font,
    cfg: Config,
    hits: Vec<Hit>,
    mon_x: i16,
    bar_y: i16,
}

impl Bar {
    fn draw(&mut self, st: &State) -> Res<()> {
        let surf = x::new_surface(self.w, self.h);
        let p = self.pal.clone();
        let (w, h) = (self.w as f64, self.h as f64);
        let cy = h / 2.0;
        let mut hits = Vec::new();
        {
            let cr = cairo::Context::new(&surf)?;
            x::set(&cr, p.mantle);
            cr.paint()?;
            // thin bottom/top hairline
            x::set(&cr, p.crust);
            let ly = if self.cfg.bar.position == "bottom" { 0.0 } else { h - 1.0 };
            cr.rectangle(0.0, ly, w, 1.0);
            cr.fill()?;

            // ---- left: workspaces
            let mut x = 4.0;
            let pill_h = h - 6.0;
            for ws in &st.ws {
                let label = ws.name.as_str();
                let (tw, _) = self.font.measure(&cr, label);
                let pw = (tw + 12.0).max(pill_h + 4.0);
                let (bg, fg) = if ws.urgent {
                    (Some(p.red), p.crust)
                } else if ws.focused {
                    (Some(p.accent), p.crust)
                } else if ws.visible {
                    (Some(p.surface1), p.text)
                } else {
                    (None, p.overlay1)
                };
                if let Some(bg) = bg {
                    fill_rounded(&cr, x, 3.0, pw, pill_h, 4.0, bg);
                }
                self.font.draw(&cr, label, x + (pw - tw) / 2.0, cy, fg);
                hits.push(Hit { x0: x, x1: x + pw, action: Action::Workspace(ws.name.clone()) });
                x += pw + 3.0;
            }
            if !st.mode.is_empty() {
                let (tw, _) = self.font.measure(&cr, &st.mode);
                fill_rounded(&cr, x + 4.0, 3.0, tw + 12.0, pill_h, 4.0, p.peach);
                self.font.draw(&cr, &st.mode, x + 10.0, cy, p.crust);
            }

            // ---- centre: clock
            let clock = format!("{}  {}", icons::CLOCK, st.clock);
            let (cw, _) = self.font.measure(&cr, &clock);
            let cx = (w - cw) / 2.0;
            self.font.draw(&cr, &clock, cx, cy, p.text);
            hits.push(Hit { x0: cx - 6.0, x1: cx + cw + 6.0, action: Action::Spawn("calendar".into()) });

            // ---- right: modules, laid out right-to-left
            let mut rx = w - 8.0;
            for name in self.cfg.bar.right.iter().rev() {
                let Some((icon, color, text, action)) = module(name, st, &p) else { continue };
                let full = if text.is_empty() { icon.to_string() } else { format!("{icon} {text}") };
                let (tw, _) = self.font.measure(&cr, &full);
                let x0 = rx - tw;
                let iw = self.font.draw(&cr, icon, x0, cy, color);
                if !text.is_empty() {
                    let (sw, _) = self.font.measure(&cr, &format!("{icon} "));
                    let _ = iw;
                    self.font.draw(&cr, &text, x0 + sw, cy, p.subtext1);
                }
                if let Some(a) = action {
                    hits.push(Hit { x0: x0 - 5.0, x1: rx + 5.0, action: a });
                }
                rx = x0 - 12.0;
            }
        }
        self.hits = hits;
        self.xc.put_surface(self.win, self.gc, &surf, 0, 0)?;
        self.xc.conn.flush()?;
        Ok(())
    }

    fn click(&self, x: f64, button: u8, st: &State, poke: &Sender<()>) {
        let Some(hit) = self.hits.iter().find(|h| x >= h.x0 && x <= h.x1) else {
            // Scroll anywhere empty → cycle workspaces.
            match button {
                4 => i3_cmd("workspace prev_on_output"),
                5 => i3_cmd("workspace next_on_output"),
                _ => {}
            }
            return;
        };
        match (&hit.action, button) {
            (Action::Workspace(n), 1) => i3_cmd(&format!("workspace \"{}\"", n.replace('"', "\\\""))),
            (Action::Workspace(_), 4) => i3_cmd("workspace prev_on_output"),
            (Action::Workspace(_), 5) => i3_cmd("workspace next_on_output"),
            (Action::Volume, 1) => self.picker("audio", hit),
            (Action::Volume, 3) => sys::spawn("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle"),
            (Action::Volume, 4) => sys::spawn("wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+"),
            (Action::Volume, 5) => sys::spawn("wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-"),
            (Action::Spawn(p), 1) => {
                self.picker(p, hit);
                let _ = poke.send(());
            }
            _ => {}
        }
        let _ = st;
    }

    fn picker(&self, name: &str, hit: &Hit) {
        let anchor = self.mon_x as f64 + (hit.x0 + hit.x1) / 2.0;
        let y = if self.cfg.bar.position == "bottom" { self.bar_y as i32 - 4 } else { self.bar_y as i32 + self.h as i32 + 4 };
        let up = if self.cfg.bar.position == "bottom" { " --up" } else { "" };
        sys::spawn(&format!("dusk-pick {name} --x {} --y {y}{up}", anchor.round() as i32));
    }
}

fn i3_cmd(c: &str) {
    if let Ok(mut i) = I3::connect() {
        let _ = i.command(c);
    }
}

/// (icon, icon colour, text, click action)
fn module(name: &str, st: &State, p: &Palette) -> Option<(&'static str, Rgb, String, Option<Action>)> {
    Some(match name {
        "cpu" => {
            let c = if st.cpu >= 85 { p.red } else { p.blue };
            (icons::CPU, c, format!("{}%", st.cpu), None)
        }
        "mem" => {
            let c = if st.mem >= 85 { p.red } else { p.green };
            (icons::MEM, c, format!("{}%", st.mem), None)
        }
        "wifi" => {
            let w = st.wifi.as_ref()?;
            let act = Some(Action::Spawn("wifi".into()));
            if w.wired && w.ssid.is_none() {
                (icons::ETHERNET, p.teal, String::new(), act)
            } else if !w.enabled {
                (icons::WIFI_OFF, p.overlay0, String::new(), act)
            } else if let Some(s) = &w.ssid {
                (icons::wifi(w.signal), p.sapphire, truncate(s, 14), act)
            } else {
                (icons::WIFI_OFF, p.overlay1, String::new(), act)
            }
        }
        "volume" => {
            let (v, muted) = st.vol?;
            if muted {
                (icons::VOL_MUTE, p.overlay0, "mute".into(), Some(Action::Volume))
            } else {
                (icons::volume(v), p.peach, format!("{v}%"), Some(Action::Volume))
            }
        }
        "battery" => {
            let b = st.bat.as_ref()?;
            let c = if b.charging {
                p.green
            } else if b.percent <= 15 {
                p.red
            } else if b.percent <= 30 {
                p.yellow
            } else {
                p.green
            };
            (icons::battery(b.percent, b.charging), c, format!("{}%", b.percent), None)
        }
        "bluetooth" => {
            let (on, dev) = st.bt.as_ref()?;
            let act = Some(Action::Spawn("bluetooth".into()));
            match (on, dev) {
                (false, _) => (icons::BT_OFF, p.overlay0, String::new(), act),
                (true, Some(d)) if !d.is_empty() => (icons::BT_CONNECTED, p.blue, truncate(d, 12), act),
                _ => (icons::BT, p.blue, String::new(), act),
            }
        }
        "power" => (icons::POWER, p.red, String::new(), Some(Action::Spawn("power".into()))),
        _ => return None,
    })
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}
