//! dusk-bar — a compact top bar for i3, drawn as rounded "islands".
//!
//!   [ logo ] [ 1 2 3 ]        [ window icons ]        [ vol ] [ wifi ] [ bt ] [ bat ] [ clock ] [ ⏻ ]
//!
//! Power notes: nothing polls faster than once every few seconds. The clock wakes once a
//! minute (unless your format has seconds), workspaces/windows and volume are pushed by i3 /
//! PipeWire events, and the bar is only repainted when a value actually changes.

mod icons;

use chrono::Local;
use dusk_core::i3::{self, WinInfo, Workspace, I3};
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
    Workspaces(Vec<Workspace>, Vec<WinInfo>),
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
    Window(i64),
    Picker(&'static str),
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
    wins: Vec<WinInfo>,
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
    spawn_i3(tx.clone(), cfg.bar.window_icons);
    spawn_clock(tx.clone(), cfg.bar.clock_format.clone());
    if cfg.bar.right.iter().any(|m| m == "cpu" || m == "mem") {
        spawn_sys(tx.clone(), cfg.bar.sys_interval.max(1));
    }
    spawn_slow(tx.clone(), poke_rx, cfg.bar.slow_interval.max(2));
    spawn_volume(tx.clone(), cfg.bar.slow_interval.max(2));

    let mut st = State::default();
    let mut bar = Bar {
        xc: xc.clone(),
        win,
        gc,
        w: mon.w,
        h,
        bold: Font::new(&cfg.font).bold(),
        icon: Font::new(&format!("{} {}", cfg.font_parts().0, cfg.font_parts().1 + 1.5)),
        font: Font::new(&cfg.font),
        pal,
        cfg,
        hits: vec![],
        mon_x: mon.x,
        bar_y: y,
    };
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
            bar.click(e.event_x as f64, e.detail, poke);
            false
        }
        Msg::X(_) => false,
        Msg::XGone => std::process::exit(0),
        Msg::Workspaces(w, wins) => replace(&mut st.ws, w) | replace(&mut st.wins, wins),
        Msg::Mode(m) => replace(&mut st.mode, m),
        Msg::Clock(c) => replace(&mut st.clock, c),
        Msg::Sys(c, m) => {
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

fn snapshot(q: &mut I3, with_windows: bool) -> Option<Msg> {
    let ws = q.workspaces().ok()?;
    let wins = if with_windows {
        let focused = ws.iter().find(|w| w.focused).map(|w| w.name.clone()).unwrap_or_default();
        q.tree().map(|t| i3::windows_on_workspace(&t, &focused)).unwrap_or_default()
    } else {
        vec![]
    };
    Some(Msg::Workspaces(ws, wins))
}

fn spawn_i3(tx: Sender<Msg>, with_windows: bool) {
    std::thread::spawn(move || loop {
        // Reconnect forever: i3 restarts (Mod+Shift+R) drop the socket.
        if let (Ok(mut q), Ok(mut ev)) = (I3::connect(), I3::connect()) {
            if let Some(m) = snapshot(&mut q, with_windows) {
                let _ = tx.send(m);
            }
            let mut events = vec!["workspace", "mode", "output"];
            if with_windows {
                events.push("window");
            }
            if ev.subscribe(&events).unwrap_or(false) {
                while let Ok((kind, v)) = ev.recv() {
                    if kind & 0x8000_0000 == 0 {
                        continue;
                    }
                    let change = v.get("change").and_then(|c| c.as_str()).unwrap_or("");
                    match kind & 0x7f {
                        2 => {
                            let _ = tx.send(Msg::Mode(if change == "default" { String::new() } else { change.to_string() }));
                            continue;
                        }
                        // window: ignore title / mark noise
                        3 if !matches!(change, "new" | "close" | "focus" | "move" | "floating" | "urgent") => continue,
                        _ => {}
                    }
                    if let Some(m) = snapshot(&mut q, with_windows) {
                        if tx.send(m).is_err() {
                            return;
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });
}

fn spawn_clock(tx: Sender<Msg>, fmt: String) {
    let has_secs = fmt.contains("%S") || fmt.contains("%T") || fmt.contains("%s") || fmt.contains("%r");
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
                    if (line.contains("sink") || line.contains("server")) && tx.send(Msg::Volume(sys::volume())).is_err() {
                        return;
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
    bold: Font,
    icon: Font,
    cfg: Config,
    hits: Vec<Hit>,
    mon_x: i16,
    bar_y: i16,
}

/// One item inside a pill: (icon, icon colour, text).
type Seg = (String, Rgb, String);

impl Bar {
    fn pill_geom(&self) -> (f64, f64, f64) {
        let h = self.h as f64;
        let pad = (h * 0.16).round().max(3.0);
        (pad, h - pad * 2.0, ((h - pad * 2.0) * 0.32).round())
    }

    /// Width of a pill holding `segs`.
    fn pill_width(&self, cr: &cairo::Context, segs: &[Seg]) -> f64 {
        let mut w = 0.0;
        for (i, (ic, _, t)) in segs.iter().enumerate() {
            if i > 0 {
                w += 10.0;
            }
            if !ic.is_empty() {
                w += self.icon.measure(cr, ic).0;
            }
            if !ic.is_empty() && !t.is_empty() {
                w += 6.0;
            }
            if !t.is_empty() {
                w += self.font.measure(cr, t).0;
            }
        }
        w + 20.0
    }

    fn draw_pill(&self, cr: &cairo::Context, x: f64, segs: &[Seg], bg: Rgb) -> f64 {
        let (pad, ph, r) = self.pill_geom();
        let w = self.pill_width(cr, segs);
        fill_rounded(cr, x, pad, w, ph, r, bg);
        let cy = self.h as f64 / 2.0;
        let mut cx = x + 10.0;
        for (i, (ic, c, t)) in segs.iter().enumerate() {
            if i > 0 {
                cx += 10.0;
            }
            if !ic.is_empty() {
                cx += self.icon.draw(cr, ic, cx, cy, *c);
            }
            if !ic.is_empty() && !t.is_empty() {
                cx += 6.0;
            }
            if !t.is_empty() {
                cx += self.font.draw(cr, t, cx, cy, self.pal.text);
            }
        }
        w
    }

    fn draw(&mut self, st: &State) -> Res<()> {
        let surf = x::new_surface(self.w, self.h);
        let p = self.pal.clone();
        let pill_bg = p.base.mix(p.surface0, 0.55);
        let (w, h) = (self.w as f64, self.h as f64);
        let cy = h / 2.0;
        let (pad, ph, r) = self.pill_geom();
        let gap = 6.0;
        let mut hits = Vec::new();
        {
            let cr = cairo::Context::new(&surf)?;
            x::set(&cr, p.mantle);
            cr.paint()?;

            // ---- left: logo, workspaces, mode
            let mut x = gap;
            let logo: Vec<Seg> = vec![(self.cfg.bar.logo.clone(), p.accent, String::new())];
            let lw = self.draw_pill(&cr, x, &logo, pill_bg);
            hits.push(Hit { x0: x, x1: x + lw, action: Action::Picker("dashboard") });
            x += lw + gap;

            if !st.ws.is_empty() {
                // one pill, a small square per workspace
                let cell_h = ph - 6.0;
                let widths: Vec<f64> = st.ws.iter().map(|ws| (self.bold.measure(&cr, &ws.name).0 + 12.0).max(cell_h + 2.0)).collect();
                let total: f64 = widths.iter().sum::<f64>() + 3.0 * (widths.len() as f64 - 1.0) + 8.0;
                fill_rounded(&cr, x, pad, total, ph, r, pill_bg);
                let mut cx = x + 4.0;
                for (ws, cw) in st.ws.iter().zip(&widths) {
                    let (bg, fg, f) = if ws.urgent {
                        (Some(p.red), p.crust, &self.bold)
                    } else if ws.focused {
                        (Some(p.accent), p.crust, &self.bold)
                    } else if ws.visible {
                        (Some(p.surface1), p.text, &self.font)
                    } else {
                        (None, p.overlay2, &self.font)
                    };
                    if let Some(bg) = bg {
                        fill_rounded(&cr, cx, pad + 3.0, *cw, cell_h, (r - 2.0).max(2.0), bg);
                    }
                    let tw = f.measure(&cr, &ws.name).0;
                    f.draw(&cr, &ws.name, cx + (cw - tw) / 2.0, cy, fg);
                    hits.push(Hit { x0: cx, x1: cx + cw, action: Action::Workspace(ws.name.clone()) });
                    cx += cw + 3.0;
                }
                x += total + gap;
            }
            if !st.mode.is_empty() {
                let seg: Vec<Seg> = vec![("\u{f0a4a}".into(), p.crust, String::new())];
                let mw = self.pill_width(&cr, &seg) + self.bold.measure(&cr, &st.mode).0;
                fill_rounded(&cr, x, pad, mw, ph, r, p.peach);
                self.bold.draw(&cr, &st.mode, x + 10.0, cy, p.crust);
            }

            // ---- centre: window icons on this workspace
            if self.cfg.bar.window_icons && !st.wins.is_empty() {
                let cell = ph - 4.0;
                let n = st.wins.len().min(16);
                let total = n as f64 * (cell + 4.0) + 8.0;
                let mut cx = ((w - total) / 2.0).round();
                fill_rounded(&cr, cx, pad, total, ph, r, pill_bg);
                cx += 4.0;
                for wi in st.wins.iter().take(n) {
                    let (glyph, color) = icons::app(&wi.class, &p);
                    if wi.focused {
                        fill_rounded(&cr, cx, pad + 2.0, cell + 4.0, cell, (r - 2.0).max(2.0), p.accent);
                    } else if wi.urgent {
                        fill_rounded(&cr, cx, pad + 2.0, cell + 4.0, cell, (r - 2.0).max(2.0), p.red);
                    }
                    let gw = self.icon.measure(&cr, glyph).0;
                    let gc = if wi.focused || wi.urgent { p.crust } else { color };
                    self.icon.draw(&cr, glyph, cx + (cell + 4.0 - gw) / 2.0, cy, gc);
                    hits.push(Hit { x0: cx, x1: cx + cell + 4.0, action: Action::Window(wi.id) });
                    cx += cell + 4.0;
                }
            }

            // ---- right: one pill per module, right-to-left
            let mut rx = w - gap;
            for name in self.cfg.bar.right.iter().rev() {
                let Some((segs, action)) = module(name, st, &p) else { continue };
                let pw = self.pill_width(&cr, &segs);
                let x0 = rx - pw;
                self.draw_pill(&cr, x0, &segs, pill_bg);
                if let Some(a) = action {
                    hits.push(Hit { x0, x1: rx, action: a });
                }
                rx = x0 - gap;
            }
        }
        self.hits = hits;
        self.xc.put_surface(self.win, self.gc, &surf, 0, 0)?;
        self.xc.conn.flush()?;
        Ok(())
    }

    fn click(&self, x: f64, button: u8, poke: &Sender<()>) {
        let Some(hit) = self.hits.iter().find(|h| x >= h.x0 && x <= h.x1) else {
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
            (Action::Window(id), 1) => i3_cmd(&format!("[con_id={id}] focus")),
            (Action::Window(id), 2) => i3_cmd(&format!("[con_id={id}] kill")),
            (Action::Volume, 1) => self.picker("audio", hit),
            (Action::Volume, 3) => sys::spawn("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle"),
            (Action::Volume, 4) => sys::spawn("wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+"),
            (Action::Volume, 5) => sys::spawn("wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-"),
            (Action::Picker(p), 1) => {
                self.picker(p, hit);
                let _ = poke.send(());
            }
            _ => {}
        }
    }

    fn picker(&self, name: &str, hit: &Hit) {
        let anchor = self.mon_x as f64 + (hit.x0 + hit.x1) / 2.0;
        let gap = 6;
        let y = if self.cfg.bar.position == "bottom" { self.bar_y as i32 - gap } else { self.bar_y as i32 + self.h as i32 + gap };
        let up = if self.cfg.bar.position == "bottom" { " --up" } else { "" };
        sys::spawn(&format!("dusk-pick {name} --x {} --y {y}{up}", anchor.round() as i32));
    }
}

fn i3_cmd(c: &str) {
    if let Ok(mut i) = I3::connect() {
        let _ = i.command(c);
    }
}

fn seg(icon: &str, c: Rgb, text: impl Into<String>) -> Vec<Seg> {
    vec![(icon.to_string(), c, text.into())]
}

/// Pill contents and click action for a right-side module.
fn module(name: &str, st: &State, p: &Palette) -> Option<(Vec<Seg>, Option<Action>)> {
    Some(match name {
        "cpu" => (seg(icons::CPU, if st.cpu >= 85 { p.red } else { p.blue }, format!("{}%", st.cpu)), None),
        "mem" => (seg(icons::MEM, if st.mem >= 85 { p.red } else { p.green }, format!("{}%", st.mem)), None),
        "wifi" => {
            let w = st.wifi.as_ref()?;
            let act = Some(Action::Picker("wifi"));
            let s = if w.wired && w.ssid.is_none() {
                seg(icons::ETHERNET, p.teal, "wired")
            } else if !w.enabled {
                seg(icons::WIFI_OFF, p.overlay1, "off")
            } else if let Some(s) = &w.ssid {
                seg(icons::wifi(w.signal), p.pink, truncate(s, 14))
            } else {
                seg(icons::WIFI_OFF, p.overlay1, "—")
            };
            (s, act)
        }
        "volume" => {
            let (v, muted) = st.vol?;
            let s = if muted { seg(icons::VOL_MUTE, p.overlay1, "mute") } else { seg(icons::volume(v), p.peach, format!("{v}%")) };
            (s, Some(Action::Volume))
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
            (seg(icons::battery(b.percent, b.charging), c, format!("{}%", b.percent)), None)
        }
        "bluetooth" => {
            let (on, dev) = st.bt.as_ref()?;
            let s = match (on, dev) {
                (false, _) => seg(icons::BT_OFF, p.overlay1, "off"),
                (true, Some(d)) if !d.is_empty() => seg(icons::BT_CONNECTED, p.blue, truncate(d, 12)),
                _ => seg(icons::BT, p.blue, "on"),
            };
            (s, Some(Action::Picker("bluetooth")))
        }
        "clock" => (seg(icons::CALENDAR, p.accent, st.clock.clone()), Some(Action::Picker("clock"))),
        "power" => (seg(icons::POWER, p.red, ""), Some(Action::Picker("power"))),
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
