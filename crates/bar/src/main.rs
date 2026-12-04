//! dusk-bar — the top bar.
//!
//!   ▌logo▐ >_ ◉ ▢ ▤ [👁] [⏮ ⏯ ⏭] Artist - Title      [1 2 3] [▤ 2%] [◔ 2.9G] [▣ 9.2G]      [🎨] [🔊 70%] [☾ 20%] … [⏻]
//!
//! Modules are two-tone pills: a darker cell for the coloured icon, a lighter one for the
//! value. Which modules show, and where, is `[bar] left/center/right` in config.toml
//! (or the Top bar page in Dusk Settings).
//!
//! Power: event-driven. i3 (workspaces), PipeWire (volume) and MPRIS (media) push changes;
//! the clock wakes once a minute; cpu/mem/disk every `sys_interval` s, the rest every
//! `slow_interval` s. Nothing is redrawn unless a value changed.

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
    Sys(u8, String, String),
    Slow(Option<WifiStatus>, Option<Battery>, Option<(bool, Option<String>)>, Option<u8>),
    Volume(Option<(u8, bool)>),
    Media(Option<Media>),
    /// The compositor started or stopped (only watched when the bar is see-through).
    Compositor(bool),
    XGone,
}

#[derive(Clone, Debug, PartialEq)]
struct Media {
    playing: bool,
    label: String,
}

#[derive(Clone)]
enum Action {
    Workspace(String),
    Window(i64),
    Picker(&'static str),
    Run(String),
    Volume,
    Brightness,
    Caffeine,
    Media(&'static str),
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
    mem: String,
    disk: String,
    wifi: Option<WifiStatus>,
    bat: Option<Battery>,
    bt: Option<(bool, Option<String>)>,
    light: Option<u8>,
    vol: Option<(u8, bool)>,
    media: Option<Media>,
    caffeine: bool,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dusk-bar: {e}");
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    // `dusk-bar` runs the bar on the primary monitor and starts one `dusk-bar --monitor NAME`
    // per other monitor; those stop when the main one does.
    let args: Vec<String> = std::env::args().collect();
    let child_of = args.iter().position(|a| a == "--monitor").and_then(|i| args.get(i + 1)).cloned();
    if child_of.is_some() {
        // SAFETY: ask the kernel to SIGTERM us when the parent bar exits.
        unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) };
    } else {
        sys::replace_previous_instance("dusk-bar");
    }
    // SIGUSR1 = "something changed, refresh now" (sent by the quick settings panel). Block it
    // before any thread starts so only the waiting thread below receives it.
    let usr1 = block_usr1();
    let cfg = Config::load();
    let pal = cfg.palette();
    let xc = Arc::new(Xc::connect()?);
    let mons = xc.monitors_named();
    let multi = cfg.bar.all_monitors && mons.len() > 1;
    let (output, mon) = match &child_of {
        Some(name) => mons.iter().find(|m| &m.0 == name).map(|m| (m.0.clone(), m.1)).ok_or("no such monitor")?,
        None => mons.iter().find(|m| m.2).or(mons.first()).map(|m| (m.0.clone(), m.1)).unwrap_or((String::new(), xc.primary_monitor())),
    };
    if multi && child_of.is_none() {
        if let Ok(me) = std::env::current_exe() {
            for (name, _, _) in mons.iter().filter(|m| m.0 != output && !m.0.is_empty()) {
                let _ = std::process::Command::new(&me).args(["--monitor", name]).spawn();
            }
        }
    }
    let h = cfg.bar.height;
    let bottom = cfg.bar.position == "bottom";
    let y = if bottom { mon.y + mon.h as i16 - h as i16 } else { mon.y };

    // ---- dock window: 32-bit (with alpha) when it's meant to be see-through
    let opacity = cfg.bar.opacity.clamp(0.3, 1.0);
    let argb = if opacity < 1.0 { xc.argb_visual() } else { None };
    let depth = if argb.is_some() { 32 } else { xc.depth };
    let mut aux = CreateWindowAux::new().background_pixel(0).event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::STRUCTURE_NOTIFY);
    if let Some(v) = argb {
        // a window of another depth than its parent needs its own colormap and border pixel
        let cmap = xc.conn.generate_id()?;
        xc.conn.create_colormap(ColormapAlloc::NONE, cmap, xc.root, v)?;
        aux = aux.colormap(cmap).border_pixel(0);
    }
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(depth, win, xc.root, mon.x, y, mon.w, h, 0, WindowClass::INPUT_OUTPUT, argb.unwrap_or(xc.visual), &aux)?;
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

    let all: Vec<&String> = cfg.bar.left.iter().chain(&cfg.bar.center).chain(&cfg.bar.right).collect();
    let uses = |m: &str| all.iter().any(|x| x.as_str() == m);

    let (tx, rx) = channel::<Msg>();
    let (poke_tx, poke_rx) = channel::<()>();
    spawn_x(xc.clone(), tx.clone());
    spawn_i3(tx.clone(), uses("windows"));
    if uses("clock") {
        spawn_clock(tx.clone(), cfg.bar.clock_format.clone());
    }
    if uses("cpu") || uses("mem") || uses("disk") {
        spawn_sys(tx.clone(), cfg.bar.sys_interval.max(1));
    }
    let (power_tx, power_rx) = channel::<()>();
    {
        let poke = poke_tx.clone();
        std::thread::spawn(move || loop {
            let mut sig = 0;
            // SAFETY: waits on the signal set blocked in block_usr1().
            if unsafe { libc::sigwait(&usr1, &mut sig) } != 0 || poke.send(()).is_err() {
                break;
            }
            let _ = power_tx.send(());
        });
    }
    if child_of.is_none() {
        spawn_power(cfg.clone(), power_rx);
    }
    spawn_slow(tx.clone(), poke_rx, cfg.bar.slow_interval.max(2));
    if uses("volume") {
        spawn_volume(tx.clone(), cfg.bar.slow_interval.max(2));
    }
    if uses("media") {
        spawn_media(tx.clone());
    }
    if argb.is_some() {
        spawn_compositor_watch(xc.clone(), tx.clone());
    }

    let (fam, size) = cfg.font_parts();
    let mut st = State { caffeine: sys::caffeine_file().exists(), ..Default::default() };
    let mut bar = Bar {
        xc: xc.clone(),
        win,
        gc,
        w: mon.w,
        h,
        bold: Font::new(&format!("{fam} Bold {size}")),
        icon: Font::new(&format!("{fam} {}", size + 2.0)),
        logo: Font::new(&format!("{fam} {}", size + 6.0)),
        font: Font::new(&cfg.font),
        pal,
        cfg,
        hits: vec![],
        mon_x: mon.x,
        bar_y: y,
        output: multi.then_some(output),
        depth,
        opacity,
        composited: argb.is_some() && xc.compositor_running(),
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
        Msg::X(Event::ButtonPress(e)) => bar.click(e.event_x as f64, e.detail, st, poke),
        Msg::X(_) => false,
        Msg::XGone => std::process::exit(0),
        Msg::Workspaces(mut w, wins) => {
            if let Some(o) = &bar.output {
                w.retain(|ws| &ws.output == o);
            }
            replace(&mut st.ws, w) | replace(&mut st.wins, wins)
        }
        Msg::Mode(m) => replace(&mut st.mode, m),
        Msg::Clock(c) => replace(&mut st.clock, c),
        Msg::Sys(c, m, d) => {
            let changed = st.cpu.abs_diff(c) >= 2 || st.mem != m || st.disk != d || (c == 0) != (st.cpu == 0);
            if changed {
                st.cpu = c;
                st.mem = m;
                st.disk = d;
            }
            changed
        }
        Msg::Slow(w, b, bt, l) => {
            // keep-awake can be switched from the quick settings panel too
            let cafe = sys::caffeine_file().exists();
            replace(&mut st.wifi, w) | replace(&mut st.bat, b) | replace(&mut st.bt, bt) | replace(&mut st.light, l) | replace(&mut st.caffeine, cafe)
        }
        Msg::Volume(v) => replace(&mut st.vol, v),
        Msg::Media(m) => replace(&mut st.media, m),
        Msg::Compositor(on) => replace(&mut bar.composited, on),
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

/// Watch for the compositor coming and going (power saver stops it, for one): without it the
/// see-through background would show as a dark smear, so the bar goes solid meanwhile.
fn spawn_compositor_watch(xc: Arc<Xc>, tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let mut was = xc.compositor_running();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let now = xc.compositor_running();
            if now != was {
                was = now;
                if tx.send(Msg::Compositor(now)).is_err() {
                    break;
                }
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

/// Night light schedule, battery warnings and power saver. Wakes once a minute (and when
/// the quick settings panel pokes the bar), does nothing unless something changed.
fn spawn_power(cfg: Config, wake: Receiver<()>) {
    use dusk_core::gamma;
    std::thread::spawn(move || {
        let mut temp: Option<u32> = None;
        let mut saver: Option<bool> = None;
        let mut warned = 101u8;
        loop {
            let t = gamma::current_temp(&cfg.night);
            if temp != Some(t) {
                let _ = gamma::set(t, 1.0);
                temp = Some(t);
            }
            if let Some(b) = sys::battery() {
                if b.charging {
                    warned = 101;
                    if matches!(gamma::saver_state().as_str(), "auto" | "off") {
                        gamma::set_saver("");
                    }
                } else {
                    if cfg.power.battery_alerts {
                        if let Some(&lvl) = [5u8, 10, 20].iter().find(|&&l| b.percent <= l && warned > l) {
                            warned = lvl;
                            let (urg, body) = match lvl {
                                5 => ("critical", "Plug in now — the laptop will shut down soon."),
                                10 => ("critical", "Plug in soon."),
                                _ => ("normal", "Consider plugging in."),
                            };
                            sys::spawn(&format!("notify-send -u {urg} -i battery-caution 'Battery at {}%' '{body}'", b.percent));
                        }
                    }
                    if cfg.power.saver_auto && b.percent <= cfg.power.saver_at && gamma::saver_state().is_empty() {
                        gamma::set_saver("auto");
                    }
                }
            }
            let on = gamma::saver_on();
            if saver != Some(on) {
                // at start-up only act if it's on (don't restart picom for nothing)
                if saver.is_some() || on {
                    apply_saver(on, &cfg);
                }
                saver = Some(on);
            }
            let now = Local::now();
            let secs = now.format("%S").to_string().parse::<u64>().unwrap_or(0);
            let _ = wake.recv_timeout(Duration::from_secs(60 - secs.min(59)) + Duration::from_millis(50));
            while wake.try_recv().is_ok() {}
        }
    });
}

/// Power saver: no compositor, the system's power-saver profile, a dimmer screen.
fn apply_saver(on: bool, cfg: &Config) {
    let ppd = !sys::output("sh", &["-c", "command -v powerprofilesctl"]).is_empty();
    if on {
        sys::spawn("pkill -x picom");
        if ppd {
            sys::spawn("powerprofilesctl set power-saver");
        }
        if sys::brightness().map(|b| b > 40).unwrap_or(false) {
            sys::spawn("brightnessctl -q set 40%");
        }
        sys::spawn("notify-send -t 3000 -i battery 'Power saver on' 'Compositor off, screen dimmer, slower CPU'");
    } else {
        if cfg.i3.compositor {
            sys::spawn("picom --config ~/.config/picom/picom.conf");
        }
        if ppd {
            sys::spawn("powerprofilesctl set balanced");
        }
        sys::spawn("notify-send -t 3000 -i battery 'Power saver off' ''");
    }
}

fn spawn_sys(tx: Sender<Msg>, every: u64) {
    std::thread::spawn(move || {
        let sample = |cpu: u8| {
            let (used, _) = sys::mem_gib();
            let disk = sys::disk_space("/").map(|(free, _)| sys::human(free as f64)).unwrap_or_default();
            Msg::Sys(cpu, format!("{used:.1}G"), disk)
        };
        let mut prev = sys::cpu_sample();
        let _ = tx.send(sample(0));
        loop {
            std::thread::sleep(Duration::from_secs(every));
            let cur = sys::cpu_sample();
            let (di, dt) = (cur.0.saturating_sub(prev.0), cur.1.saturating_sub(prev.1));
            prev = cur;
            let cpu = if dt == 0 { 0 } else { (100 - di * 100 / dt) as u8 };
            if tx.send(sample(cpu)).is_err() {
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
            if tx.send(Msg::Slow(wifi, sys::battery(), sys::bluetooth(), sys::brightness())).is_err() {
                break;
            }
            // After a picker opens / brightness scroll, re-check quickly a few times.
            let wait = if fast_left > 0 {
                fast_left -= 1;
                Duration::from_millis(600)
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

/// MPRIS (browsers, Spotify, mpv …) through `playerctl --follow`: one line per change.
fn spawn_media(tx: Sender<Msg>) {
    std::thread::spawn(move || loop {
        let child = std::process::Command::new("playerctl")
            .args(["metadata", "--follow", "--format", "{{status}}\t{{artist}}\t{{title}}"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut c) = child else { return }; // playerctl not installed: module stays hidden
        if let Some(out) = c.stdout.take() {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let mut f = line.split('\t');
                let (status, artist, title) = (f.next().unwrap_or(""), f.next().unwrap_or("").trim(), f.next().unwrap_or("").trim());
                let m = if status.is_empty() || status == "Stopped" || (artist.is_empty() && title.is_empty()) {
                    None
                } else {
                    let label = if artist.is_empty() { title.to_string() } else if title.is_empty() { artist.to_string() } else { format!("{artist} - {title}") };
                    Some(Media { playing: status == "Playing", label })
                };
                if tx.send(Msg::Media(m)).is_err() {
                    return;
                }
            }
        }
        let _ = c.wait();
        std::thread::sleep(Duration::from_secs(2));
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
    logo: Font,
    cfg: Config,
    hits: Vec<Hit>,
    mon_x: i16,
    bar_y: i16,
    /// With a bar per monitor: this bar's i3 output (only its workspaces are shown).
    output: Option<String>,
    /// Window depth: 32 when see-through (ARGB), else the screen's.
    depth: u8,
    /// Background opacity from the config (1 = solid).
    opacity: f64,
    /// A compositor is running, so the alpha actually shows.
    composited: bool,
}

/// What a module looks like.
enum Look {
    /// Two-tone pill: coloured icon cell + value cell.
    Pill { icon: String, color: Rgb, text: String },
    /// Square button: glyph `fg` on `bg`.
    Button { icon: String, bg: Rgb, fg: Rgb },
    /// Glyphs straight on the bar.
    Plain(Vec<(String, Rgb, Action)>),
    /// Full-height block at the bar's edge.
    Logo,
    Workspaces,
    Windows,
    Media,
}

const GAP: f64 = 8.0;

impl Bar {
    fn geom(&self) -> (f64, f64, f64) {
        let h = self.h as f64;
        let pad = ((h - (h * 0.7).round()) / 2.0).floor();
        let ph = h - pad * 2.0;
        (pad, ph, (ph * 0.28).round())
    }

    /// CPU/RAM click: btop in the terminal (htop if btop isn't installed).
    fn monitor_cmd(&self) -> String {
        let on_path = |b: &str| std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join(b).is_file())).unwrap_or(false);
        let tool = if on_path("btop") || !on_path("htop") { "btop" } else { "htop" };
        format!("{} -e {tool}", self.cfg.terminal)
    }

    fn look(&self, name: &str, st: &State) -> Option<(Look, Option<Action>)> {
        let p = &self.pal;
        let pill = |icon: &str, color: Rgb, text: String| Look::Pill { icon: icon.to_string(), color, text };
        Some(match name {
            "logo" => (Look::Logo, Some(Action::Picker("apps"))),
            "launchers" => {
                let items = self
                    .cfg
                    .bar
                    .launchers
                    .iter()
                    .enumerate()
                    .map(|(i, [ic, cmd])| (ic.clone(), if i == 0 { p.pink } else { p.text }, Action::Run(cmd.clone())))
                    .collect::<Vec<_>>();
                if items.is_empty() {
                    return None;
                }
                (Look::Plain(items), None)
            }
            "caffeine" => {
                // off is the normal state: keep it quiet; on is a clear green cup
                let (ic, bg, fg) = if st.caffeine { (icons::COFFEE, p.green, p.base) } else { (icons::COFFEE_OFF, p.surface0, p.overlay2) };
                (Look::Button { icon: ic.into(), bg, fg }, Some(Action::Caffeine))
            }
            "media" => {
                st.media.as_ref()?;
                (Look::Media, None)
            }
            "workspaces" => {
                if st.ws.is_empty() {
                    return None;
                }
                (Look::Workspaces, None)
            }
            "windows" => {
                if st.wins.is_empty() {
                    return None;
                }
                (Look::Windows, None)
            }
            "mode" => {
                if st.mode.is_empty() {
                    return None;
                }
                (pill(icons::RESIZE, p.peach, st.mode.clone()), None)
            }
            "cpu" => (pill(icons::CPU, p.pink, format!("{}%", st.cpu)), Some(Action::Run(self.monitor_cmd()))),
            "mem" => (pill(icons::MEM, p.green, st.mem.clone()), Some(Action::Run(self.monitor_cmd()))),
            "disk" => (pill(icons::DISK, p.peach, st.disk.clone()), Some(Action::Run("thunar".into()))),
            "theme" => (Look::Button { icon: icons::PALETTE.into(), bg: p.mauve, fg: p.base }, Some(Action::Run("dusk".into()))),
            "volume" => {
                let (v, muted) = st.vol?;
                let l = if muted { pill(icons::VOL_MUTE, p.overlay1, "mute".into()) } else { pill(icons::volume(v), if v > dusk_core::volume::SAFE { p.peach } else { p.sky }, format!("{v}%")) };
                (l, Some(Action::Volume))
            }
            "brightness" => (pill(icons::MOON, p.mauve, format!("{}%", st.light?)), Some(Action::Brightness)),
            "battery" => {
                let b = st.bat.as_ref()?;
                let c = if b.charging {
                    p.green
                } else if b.percent <= 15 {
                    p.red
                } else if b.percent <= 30 {
                    p.yellow
                } else {
                    p.teal
                };
                (pill(icons::battery(b.percent, b.charging), c, format!("{}%", b.percent)), None)
            }
            "bluetooth" => {
                let (on, dev) = st.bt.as_ref()?;
                let l = match (on, dev) {
                    (false, _) => pill(icons::BT_OFF, p.overlay1, "off".into()),
                    (true, Some(d)) if !d.is_empty() => pill(icons::BT_CONNECTED, p.green, truncate(d, 12)),
                    _ => pill(icons::BT, p.green, "on".into()),
                };
                (l, Some(Action::Picker("bluetooth")))
            }
            "wifi" => {
                let w = st.wifi.as_ref()?;
                let l = if w.wired && w.ssid.is_none() {
                    pill(icons::ETHERNET, p.peach, "wired".into())
                } else if !w.enabled {
                    pill(icons::WIFI_OFF, p.overlay1, "off".into())
                } else if let Some(s) = &w.ssid {
                    pill(icons::wifi(w.signal), p.peach, truncate(s, 14))
                } else {
                    pill(icons::WIFI_OFF, p.overlay1, "offline".into())
                };
                (l, Some(Action::Picker("wifi")))
            }
            "clock" => (pill(icons::CLOCK, p.sky, st.clock.clone()), Some(Action::Picker("clock"))),
            "screenshot" => (Look::Button { icon: icons::SCREENSHOT.into(), bg: p.sky, fg: p.base }, Some(Action::Picker("screenshot"))),
            "eyedropper" => (Look::Button { icon: icons::EYEDROPPER.into(), bg: p.pink, fg: p.base }, Some(Action::Picker("color"))),
            "quick" => (Look::Button { icon: icons::QUICK.into(), bg: p.lavender, fg: p.base }, Some(Action::Picker("quick"))),
            "power" => (Look::Button { icon: icons::POWER.into(), bg: p.pink, fg: p.base }, Some(Action::Picker("power"))),
            _ => return None,
        })
    }

    /// Width of a module (no drawing).
    fn width(&self, cr: &cairo::Context, l: &Look, st: &State) -> f64 {
        let (_, ph, _) = self.geom();
        match l {
            Look::Pill { icon: _, text, .. } => ph + 4.0 + 10.0 + self.font.measure(cr, text).0 + 10.0,
            Look::Button { .. } => ph + 4.0,
            Look::Plain(items) => items.iter().map(|(ic, _, _)| self.icon.measure(cr, ic).0).sum::<f64>() + 18.0 * (items.len() as f64 - 1.0) + 8.0,
            Look::Logo => self.h as f64 + 8.0,
            Look::Workspaces => {
                let cells: f64 = st.ws.iter().map(|w| self.ws_cell(cr, &w.name)).sum();
                cells + 4.0 * (st.ws.len() as f64 - 1.0) + 8.0
            }
            Look::Windows => st.wins.len().min(16) as f64 * (ph + 2.0) + 6.0,
            Look::Media => {
                let m = st.media.as_ref().unwrap();
                3.0 * (ph - 2.0) + 16.0 + 10.0 + self.bold.measure(cr, &truncate(&m.label, 42)).0
            }
        }
    }

    fn ws_cell(&self, cr: &cairo::Context, name: &str) -> f64 {
        let (_, ph, _) = self.geom();
        (self.bold.measure(cr, name).0 + 14.0).max(ph - 2.0)
    }

    /// Draw module at x, returns hits.
    fn paint(&self, cr: &cairo::Context, x: f64, l: &Look, action: Option<Action>, st: &State, hits: &mut Vec<Hit>) {
        let p = &self.pal;
        let (pad, ph, r) = self.geom();
        let cy = self.h as f64 / 2.0;
        let w = self.width(cr, l, st);
        match l {
            Look::Pill { icon, color, text } => {
                let icw = ph + 4.0;
                fill_rounded(cr, x, pad, w, ph, r, p.surface0);
                fill_rounded(cr, x, pad, icw, ph, r, p.surface1);
                x::set(cr, p.surface1);
                cr.rectangle(x + icw - r, pad, r, ph);
                let _ = cr.fill();
                self.icon.draw_centered(cr, icon, x + icw / 2.0, pad + ph / 2.0, *color);
                self.font.draw(cr, text, x + icw + 10.0, cy, p.text);
            }
            Look::Button { icon, bg, fg } => {
                fill_rounded(cr, x, pad, w, ph, r, *bg);
                self.icon.draw_centered(cr, icon, x + w / 2.0, pad + ph / 2.0, *fg);
            }
            Look::Plain(items) => {
                let mut cx = x + 4.0;
                for (ic, c, a) in items {
                    let gw = self.icon.measure(cr, ic).0;
                    self.icon.draw(cr, ic, cx, cy, *c);
                    hits.push(Hit { x0: cx - 8.0, x1: cx + gw + 8.0, action: a.clone() });
                    cx += gw + 18.0;
                }
                return;
            }
            Look::Logo => {
                x::set(cr, p.surface0);
                cr.rectangle(x, 0.0, w, self.h as f64);
                let _ = cr.fill();
                let gw = self.logo.measure(cr, &self.cfg.bar.logo).0;
                self.logo.draw(cr, &self.cfg.bar.logo, x + (w - gw) / 2.0, cy, p.mauve);
            }
            Look::Workspaces => {
                fill_rounded(cr, x, pad, w, ph, r, p.surface0);
                let mut cx = x + 4.0;
                for ws in &st.ws {
                    let cw = self.ws_cell(cr, &ws.name);
                    let (bg, fg) = if ws.urgent {
                        (Some(p.red), p.base)
                    } else if ws.focused {
                        (Some(p.accent), p.base)
                    } else if ws.visible {
                        (Some(p.surface1), p.text)
                    } else {
                        (None, p.overlay2)
                    };
                    if let Some(bg) = bg {
                        fill_rounded(cr, cx, pad + 3.0, cw, ph - 6.0, (r - 2.0).max(2.0), bg);
                    }
                    let f = if ws.focused { &self.bold } else { &self.font };
                    let tw = f.measure(cr, &ws.name).0;
                    f.draw(cr, &ws.name, cx + (cw - tw) / 2.0, cy, fg);
                    hits.push(Hit { x0: cx, x1: cx + cw, action: Action::Workspace(ws.name.clone()) });
                    cx += cw + 4.0;
                }
                return;
            }
            Look::Windows => {
                fill_rounded(cr, x, pad, w, ph, r, p.surface0);
                let mut cx = x + 3.0;
                for wi in st.wins.iter().take(16) {
                    let (g, c) = icons::app(&wi.class, p);
                    if wi.focused || wi.urgent {
                        fill_rounded(cr, cx, pad + 3.0, ph, ph - 6.0, (r - 2.0).max(2.0), if wi.urgent { p.red } else { p.accent });
                    }
                    let gw = self.icon.measure(cr, g).0;
                    self.icon.draw(cr, g, cx + (ph - gw) / 2.0, cy, if wi.focused || wi.urgent { p.base } else { c });
                    hits.push(Hit { x0: cx, x1: cx + ph + 2.0, action: Action::Window(wi.id) });
                    cx += ph + 2.0;
                }
                return;
            }
            Look::Media => {
                let m = st.media.as_ref().unwrap();
                let bw = ph - 2.0;
                let box_w = 3.0 * bw + 16.0;
                fill_rounded(cr, x, pad, box_w, ph, r, p.surface0);
                let btns = [(icons::PREV, "previous"), (if m.playing { icons::PAUSE } else { icons::PLAY }, "play-pause"), (icons::NEXT, "next")];
                for (i, (g, cmd)) in btns.iter().enumerate() {
                    let bx = x + 8.0 + i as f64 * bw;
                    let gw = self.icon.measure(cr, g).0;
                    self.icon.draw(cr, g, bx + (bw - gw) / 2.0, cy, p.text);
                    hits.push(Hit { x0: bx, x1: bx + bw, action: Action::Media(cmd) });
                }
                self.bold.draw(cr, &truncate(&m.label, 42), x + box_w + 10.0, cy, p.text);
                return;
            }
        }
        if let Some(a) = action {
            hits.push(Hit { x0: x, x1: x + w, action: a });
        }
    }

    fn draw(&mut self, st: &State) -> Res<()> {
        let see_through = self.depth == 32;
        let surf = if see_through {
            cairo::ImageSurface::create(cairo::Format::ARgb32, self.w.max(1) as i32, self.h.max(1) as i32)?
        } else {
            x::new_surface(self.w, self.h)
        };
        let mut hits = Vec::new();
        {
            let cr = cairo::Context::new(&surf)?;
            let (r, g, b) = self.pal.base.f();
            let alpha = if see_through && self.composited { self.opacity } else { 1.0 };
            cr.set_operator(cairo::Operator::Source);
            cr.set_source_rgba(r, g, b, alpha);
            cr.paint()?;
            cr.set_operator(cairo::Operator::Over);
            let w = self.w as f64;
            let collect = |names: &Vec<String>| -> Vec<(Look, Option<Action>)> { names.iter().filter_map(|n| self.look(n, st)).collect() };

            // left: flush to the edge if it starts with the logo block
            let left = collect(&self.cfg.bar.left);
            let mut x = if matches!(left.first(), Some((Look::Logo, _))) { 0.0 } else { GAP };
            for (l, a) in &left {
                let mw = self.width(&cr, l, st);
                self.paint(&cr, x, l, a.clone(), st, &mut hits);
                x += mw + GAP;
            }
            let left_end = x;

            // right: flush if it ends with nothing special
            let right = collect(&self.cfg.bar.right);
            let widths: Vec<f64> = right.iter().map(|(l, _)| self.width(&cr, l, st)).collect();
            let mut rx = w - GAP - widths.iter().sum::<f64>() - GAP * (widths.len() as f64 - 1.0).max(0.0);
            let right_start = rx;
            for ((l, a), mw) in right.iter().zip(&widths) {
                self.paint(&cr, rx, l, a.clone(), st, &mut hits);
                rx += mw + GAP;
            }

            // centre: centred, but never over the sides
            let center = collect(&self.cfg.bar.center);
            let cw: Vec<f64> = center.iter().map(|(l, _)| self.width(&cr, l, st)).collect();
            let total = cw.iter().sum::<f64>() + GAP * (cw.len() as f64 - 1.0).max(0.0);
            let mut cx = ((w - total) / 2.0).max(left_end).min((right_start - GAP - total).max(left_end));
            for ((l, a), mw) in center.iter().zip(&cw) {
                self.paint(&cr, cx, l, a.clone(), st, &mut hits);
                cx += mw + GAP;
            }
        }
        self.hits = hits;
        self.xc.put_surface_depth(self.win, self.gc, &surf, 0, 0, self.depth)?;
        self.xc.conn.flush()?;
        Ok(())
    }

    /// Returns true if the bar needs a repaint right away.
    fn click(&self, x: f64, button: u8, st: &mut State, poke: &Sender<()>) -> bool {
        let Some(hit) = self.hits.iter().find(|h| x >= h.x0 && x <= h.x1) else {
            match button {
                4 => i3_cmd("workspace prev_on_output"),
                5 => i3_cmd("workspace next_on_output"),
                _ => {}
            }
            return false;
        };
        match (&hit.action, button) {
            (Action::Workspace(n), 1) => i3_cmd(&format!("workspace \"{}\"", n.replace('"', "\\\""))),
            (Action::Workspace(_), 4) => i3_cmd("workspace prev_on_output"),
            (Action::Workspace(_), 5) => i3_cmd("workspace next_on_output"),
            (Action::Window(id), 1) => i3_cmd(&format!("[con_id={id}] focus")),
            (Action::Window(id), 2) => i3_cmd(&format!("[con_id={id}] kill")),
            (Action::Run(c), 1) => sys::spawn(c),
            (Action::Media(c), 1) => sys::spawn(&format!("playerctl {c}")),
            (Action::Volume, 1) => self.picker("audio", hit),
            (Action::Volume, 3) => sys::spawn("wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle"),
            // through dusk-osd: the same stop at 100 %, beep and popup as the keys
            (Action::Volume, 4) => sys::spawn("dusk-osd volume up"),
            (Action::Volume, 5) => sys::spawn("dusk-osd volume down"),
            (Action::Brightness, 4) | (Action::Brightness, 1) => {
                sys::spawn("brightnessctl -q set 5%+");
                let _ = poke.send(());
            }
            (Action::Brightness, 5) | (Action::Brightness, 3) => {
                sys::spawn("brightnessctl -q set 5%-");
                let _ = poke.send(());
            }
            (Action::Caffeine, 1) => {
                st.caffeine = !st.caffeine;
                sys::set_caffeine(st.caffeine, &self.cfg);
                return true;
            }
            (Action::Picker(p), 1) => {
                self.picker(p, hit);
                let _ = poke.send(());
            }
            _ => {}
        }
        false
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

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

/// Block SIGUSR1 for this thread and every thread started after it; returns the set to sigwait on.
fn block_usr1() -> libc::sigset_t {
    // SAFETY: plain signal-mask setup on a zeroed sigset_t, before other threads exist.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}
