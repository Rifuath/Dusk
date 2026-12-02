//! The two big popups:
//!   dashboard — profile + power, app buttons, quick toggles, folders, system meters
//!   clock     — big clock, month calendar, weather
//! Both only tick while open (1 s for the clock, 2 s for meters) and exit when closed.

use crate::calendar::{add_months, grid_start};
use crate::{place, Args};
use chrono::{Datelike, Duration as CDuration, Local, NaiveDate, Timelike};
use dusk_core::sys::{self, output, run_ok};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

const PAD: f64 = 10.0;
const GAP: f64 = 8.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Which {
    Dashboard,
    Clock,
}

#[derive(Clone, Copy, Debug, Default)]
struct R {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
impl R {
    fn has(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

enum Msg {
    X(Event),
    Toggles(Toggles),
    Meters(Meters),
    Weather(Option<Weather>),
}

#[derive(Default, Clone, Copy)]
struct Toggles {
    wifi: Option<bool>,
    bt: Option<bool>,
    notify: bool,
    speaker: Option<bool>,
    mic: Option<bool>,
}

#[derive(Default, Clone)]
struct Meters {
    cpu: f64,
    mem: (f64, f64),
    disk: (f64, f64),
}

#[derive(Clone, Debug)]
struct Weather {
    temp: String,
    desc: String,
    code: u32,
    wind: String,
    humidity: String,
    hourly: Vec<(String, u32, String)>,
}

enum Act {
    Power(&'static str, &'static str),
    Run(String),
    Toggle(usize),
    Open(PathBuf),
    Month(i32),
    Today,
    Day(NaiveDate),
}

struct St {
    which: Which,
    pal: Palette,
    cfg: Config,
    f: Fonts,
    toggles: Toggles,
    meters: Meters,
    weather: Option<Option<Weather>>,
    cal: NaiveDate,
    confirm: Option<&'static str>,
    hover: Option<usize>,
    hits: Vec<(R, Act)>,
    avatar: Option<cairo::ImageSurface>,
    w: u16,
    h: u16,
}

struct Fonts {
    body: Font,
    small: Font,
    bold: Font,
    icon: Font,
    big_icon: Font,
    clock: Font,
    clock_small: Font,
    name: Font,
}

pub fn run(xc: Xc, cfg: &Config, args: &Args, which: Which) -> Res<()> {
    let pal = cfg.palette();
    let (fam, _) = cfg.font_parts();
    let f = Fonts {
        body: Font::new(&format!("{fam} 10")),
        small: Font::new(&format!("{fam} 8.5")),
        bold: Font::new(&format!("{fam} Bold 10")),
        icon: Font::new(&format!("{fam} 13")),
        big_icon: Font::new(&format!("{fam} 34")),
        clock: Font::new(&format!("{fam} Bold 38")),
        clock_small: Font::new(&format!("{fam} Bold 15")),
        name: Font::new(&format!("{fam} Bold 12")),
    };
    let (w, h) = match which {
        Which::Dashboard => (330u16, 588u16),
        Which::Clock => (300u16, 520u16),
    };
    let rect = place(&xc, args, w, h);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, if which == Which::Dashboard { "dusk dashboard" } else { "dusk clock" })?;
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
    let mut st = St {
        which,
        pal,
        cfg: cfg.clone(),
        f,
        toggles: Toggles { notify: !dnd_path().exists(), ..Default::default() },
        meters: Meters::default(),
        weather: None,
        cal: Local::now().date_naive(),
        confirm: None,
        hover: None,
        hits: vec![],
        avatar: if which == Which::Dashboard { avatar(64) } else { None },
        w,
        h,
    };
    match which {
        Which::Dashboard => {
            refresh_toggles(&tx);
            spawn_meters(&tx);
        }
        Which::Clock => {
            let (tx, loc, units) = (tx.clone(), cfg.panels.weather_location.clone(), cfg.panels.units.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Weather(weather(&loc, &units)));
            });
        }
    }

    draw(&xc, win, gc, &mut st)?;
    loop {
        // the clock card ticks every second while the panel is open
        let timeout = if which == Which::Clock {
            Duration::from_millis(1000 - Local::now().timestamp_subsec_millis() as u64 + 5)
        } else {
            Duration::from_secs(3600)
        };
        let msg = match rx.recv_timeout(timeout) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(_) => break,
        };
        match msg {
            None => {}
            Some(Msg::X(Event::KeyPress(e))) => match keymap.lookup(e.detail, e.state).0 {
                Key::Escape | Key::Char('q') => break,
                Key::Left if which == Which::Clock => st.cal = add_months(st.cal, -1),
                Key::Right if which == Which::Clock => st.cal = add_months(st.cal, 1),
                Key::Home if which == Which::Clock => st.cal = Local::now().date_naive(),
                _ => continue,
            },
            Some(Msg::X(Event::ButtonPress(e))) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > w as f64 || y > h as f64 {
                    break;
                }
                match e.detail {
                    4 if which == Which::Clock => st.cal = add_months(st.cal, -1),
                    5 if which == Which::Clock => st.cal = add_months(st.cal, 1),
                    1 => {
                        let idx = st.hits.iter().position(|(r, _)| r.has(x, y));
                        if let Some(i) = idx {
                            if act(&mut st, i, &tx) {
                                break;
                            }
                        }
                    }
                    _ => continue,
                }
            }
            Some(Msg::X(Event::MotionNotify(e))) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                let hv = st.hits.iter().position(|(r, _)| r.has(x, y));
                if hv == st.hover {
                    continue;
                }
                st.hover = hv;
            }
            Some(Msg::X(Event::Expose(_))) => {}
            Some(Msg::X(_)) => continue,
            Some(Msg::Toggles(t)) => st.toggles = t,
            Some(Msg::Meters(m)) => st.meters = m,
            Some(Msg::Weather(w)) => st.weather = Some(w),
        }
        draw(&xc, win, gc, &mut st)?;
    }
    Ok(())
}

/// Returns true to close the panel.
fn act(st: &mut St, i: usize, tx: &Sender<Msg>) -> bool {
    match &st.hits[i].1 {
        Act::Power(cmd, name) => {
            if st.confirm == Some(*name) || *name == "lock" {
                sys::spawn(cmd);
                return true;
            }
            st.confirm = Some(*name);
        }
        Act::Run(c) => {
            sys::spawn(c);
            return true;
        }
        Act::Open(p) => {
            let _ = std::fs::create_dir_all(p);
            sys::spawn(&format!("xdg-open '{}'", p.display()));
            return true;
        }
        Act::Toggle(n) => {
            let n = *n;
            let t = st.toggles;
            let tx = tx.clone();
            // optimistic flip, then re-read the real state
            match n {
                0 => st.toggles.wifi = t.wifi.map(|v| !v),
                1 => st.toggles.bt = t.bt.map(|v| !v),
                2 => st.toggles.notify = !t.notify,
                3 => st.toggles.speaker = t.speaker.map(|v| !v),
                _ => st.toggles.mic = t.mic.map(|v| !v),
            }
            std::thread::spawn(move || {
                match n {
                    0 => {
                        run_ok("nmcli", &["radio", "wifi", if t.wifi == Some(true) { "off" } else { "on" }]);
                    }
                    1 => {
                        if t.bt != Some(true) {
                            run_ok("rfkill", &["unblock", "bluetooth"]);
                        }
                        run_ok("bluetoothctl", &["power", if t.bt == Some(true) { "off" } else { "on" }]);
                    }
                    2 => {
                        let p = dnd_path();
                        if t.notify {
                            let _ = std::fs::create_dir_all(p.parent().unwrap());
                            let _ = std::fs::write(&p, "");
                        } else {
                            let _ = std::fs::remove_file(&p);
                        }
                    }
                    3 => {
                        run_ok("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
                    }
                    _ => {
                        run_ok("wpctl", &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"]);
                    }
                }
                std::thread::sleep(Duration::from_millis(300));
                refresh_toggles(&tx);
            });
        }
        Act::Month(d) => st.cal = add_months(st.cal, *d),
        Act::Today => st.cal = Local::now().date_naive(),
        Act::Day(d) => {
            let s = d.format("%Y-%m-%d").to_string();
            sys::spawn(&format!("sh -c 'printf %s {s} | xclip -selection clipboard'"));
            st.cal = *d;
        }
    }
    false
}

pub fn dnd_path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".cache"));
    base.join("dusk/dnd")
}

fn refresh_toggles(tx: &Sender<Msg>) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let has = |c: &str| !output("sh", &["-c", &format!("command -v {c}")]).is_empty();
        let wifi = has("nmcli").then(|| output("nmcli", &["radio", "wifi"]).trim() == "enabled");
        let bt = has("bluetoothctl").then(|| output("bluetoothctl", &["show"]).lines().any(|l| l.trim() == "Powered: yes"));
        let unmuted = |dev: &str| {
            let s = output("wpctl", &["get-volume", dev]);
            (!s.is_empty()).then(|| !s.contains("MUTED"))
        };
        let _ = tx.send(Msg::Toggles(Toggles {
            wifi,
            bt,
            notify: !dnd_path().exists(),
            speaker: unmuted("@DEFAULT_AUDIO_SINK@"),
            mic: unmuted("@DEFAULT_AUDIO_SOURCE@"),
        }));
    });
}

fn spawn_meters(tx: &Sender<Msg>) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let mut prev = sys::cpu_sample();
        let mut first = true;
        loop {
            if !first {
                std::thread::sleep(Duration::from_secs(2));
            }
            let cur = sys::cpu_sample();
            let (di, dt) = (cur.0.saturating_sub(prev.0), cur.1.saturating_sub(prev.1));
            prev = cur;
            let cpu = if dt == 0 || first { 0.0 } else { 100.0 - di as f64 * 100.0 / dt as f64 };
            first = false;
            let m = Meters { cpu, mem: mem_gb(), disk: disk_gb() };
            if tx.send(Msg::Meters(m)).is_err() {
                break;
            }
        }
    });
}

fn mem_gb() -> (f64, f64) {
    let s = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| -> f64 { s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(0.0) };
    let total = get("MemTotal:") / 1048576.0;
    (total - get("MemAvailable:") / 1048576.0, total)
}

fn disk_gb() -> (f64, f64) {
    // df -k /  →  second line: fs size used avail …
    let out = output("df", &["-k", "/"]);
    let v: Vec<f64> = out.lines().nth(1).unwrap_or("").split_whitespace().skip(1).take(2).filter_map(|x| x.parse().ok()).collect();
    if v.len() == 2 {
        (v[1] / 1048576.0, v[0] / 1048576.0)
    } else {
        (0.0, 0.0)
    }
}

/// ~/.face as PNG (cairo reads PNG natively; other formats fall back to the initial).
fn avatar(_size: u32) -> Option<cairo::ImageSurface> {
    let home = dusk_core::config::home();
    let p = [".face", ".face.png", ".face.icon"].iter().map(|f| home.join(f)).find(|p| p.exists())?;
    let mut file = std::fs::File::open(p).ok()?;
    cairo::ImageSurface::create_from_png(&mut file).ok()
}

// ---------------------------------------------------------------- weather

fn weather(location: &str, units: &str) -> Option<Weather> {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".cache")).join("dusk/weather.json");
    let fresh = std::fs::metadata(&cache)
        .and_then(|m| m.modified())
        .map(|t| t.elapsed().map(|e| e.as_secs() < 1800).unwrap_or(false))
        .unwrap_or(false);
    let key_file = cache.with_extension("loc");
    let same_loc = std::fs::read_to_string(&key_file).map(|s| s == location).unwrap_or(false);
    let body = if fresh && same_loc {
        std::fs::read_to_string(&cache).ok()?
    } else {
        let loc = location.trim().replace(' ', "+");
        let url = format!("https://wttr.in/{loc}?format=j1");
        let b = output("curl", &["-sf", "--max-time", "8", &url]);
        if b.is_empty() {
            return std::fs::read_to_string(&cache).ok().and_then(|b| parse_weather(&b, units));
        }
        let _ = std::fs::create_dir_all(cache.parent()?);
        let _ = std::fs::write(&cache, &b);
        let _ = std::fs::write(&key_file, location);
        b
    };
    parse_weather(&body, units)
}

fn parse_weather(body: &str, units: &str) -> Option<Weather> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let f = units == "f";
    let cur = v.get("current_condition")?.get(0)?;
    let s = |o: &serde_json::Value, k: &str| o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let deg = if f { "°F" } else { "°C" };
    let temp = format!("{}{deg}", s(cur, if f { "temp_F" } else { "temp_C" }));
    let desc = cur.get("weatherDesc").and_then(|d| d.get(0)).map(|d| s(d, "value")).unwrap_or_default();
    let code = s(cur, "weatherCode").parse().unwrap_or(113);
    let wind = if f { format!("{} mph", s(cur, "windspeedMiles")) } else { format!("{} km/h", s(cur, "windspeedKmph")) };
    let humidity = format!("{}%", s(cur, "humidity"));
    // next four 3-hour slots
    let now_h = Local::now().hour();
    let mut hourly = vec![];
    for (day, d) in v.get("weather")?.as_array()?.iter().enumerate().take(2) {
        for hr in d.get("hourly").and_then(|x| x.as_array()).into_iter().flatten() {
            let t: u32 = s(hr, "time").parse().unwrap_or(0) / 100;
            if day == 0 && t <= now_h {
                continue;
            }
            let label = format!("{:02}:00", t);
            let code = s(hr, "weatherCode").parse().unwrap_or(113);
            let tmp = format!("{}°", s(hr, if f { "tempF" } else { "tempC" }));
            hourly.push((label, code + if !(6..18).contains(&t) { 10000 } else { 0 }, tmp));
            if hourly.len() == 4 {
                break;
            }
        }
        if hourly.len() == 4 {
            break;
        }
    }
    let night = !(6..18).contains(&now_h);
    Some(Weather { temp, desc, code: code + if night { 10000 } else { 0 }, wind, humidity, hourly })
}

/// WWO weather code (+10000 = night) → (Nerd Font glyph, colour).
fn weather_icon(code: u32, p: &Palette) -> (&'static str, Rgb) {
    let night = code >= 10000;
    match code % 10000 {
        113 if night => ("\u{f0594}", p.lavender),
        113 => ("\u{f0599}", p.yellow),
        116 if night => ("\u{f0f31}", p.lavender),
        116 => ("\u{f0595}", p.yellow),
        119 | 122 => ("\u{f0590}", p.overlay2),
        143 | 248 | 260 => ("\u{f0591}", p.overlay2),
        200 | 386..=395 => ("\u{f0593}", p.yellow),
        179..=230 | 323..=338 | 368..=377 => ("\u{f0598}", p.sky),
        299..=314 | 356 | 359 => ("\u{f0596}", p.blue),
        _ => ("\u{f0597}", p.sapphire),
    }
}

// ---------------------------------------------------------------- drawing

fn card(cr: &cairo::Context, p: &Palette, r: R) {
    fill_rounded(cr, r.x, r.y, r.w, r.h, 10.0, p.base.mix(p.surface0, 0.45));
}

fn centered(cr: &cairo::Context, f: &Font, t: &str, cx: f64, cy: f64, c: Rgb) -> f64 {
    let (w, _) = f.measure(cr, t);
    f.draw(cr, t, cx - w / 2.0, cy, c);
    w
}

fn draw(xc: &Xc, win: x::x11rb::protocol::xproto::Window, gc: x::x11rb::protocol::xproto::Gcontext, st: &mut St) -> Res<()> {
    let surf = x::new_surface(st.w, st.h);
    st.hits.clear();
    {
        let cr = cairo::Context::new(&surf)?;
        let p = st.pal.clone();
        x::panel_bg(&cr, st.w as f64, st.h as f64, p.mantle, p.surface0);
        match st.which {
            Which::Dashboard => draw_dashboard(&cr, st, &p),
            Which::Clock => draw_clock(&cr, st, &p),
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// Square-ish button with an icon. Registers a hit.
fn icon_button(cr: &cairo::Context, st: &mut St, r: R, icon: &str, bg: Rgb, fg: Rgb, a: Act) {
    let hovered = st.hover == Some(st.hits.len());
    let bg = if hovered { bg.mix(st.pal.text, 0.18) } else { bg };
    fill_rounded(cr, r.x, r.y, r.w, r.h, 7.0, bg);
    centered(cr, &st.f.icon, icon, r.x + r.w / 2.0, r.y + r.h / 2.0, fg);
    st.hits.push((r, a));
}

fn draw_dashboard(cr: &cairo::Context, st: &mut St, p: &Palette) {
    let w = st.w as f64;
    let inner = w - PAD * 2.0;
    let mut y = PAD;

    // ---- profile + power
    let prof = R { x: PAD, y, w: inner - 60.0 - GAP, h: 150.0 };
    card(cr, p, prof);
    let pw = R { x: PAD + prof.w + GAP, y, w: 60.0, h: 150.0 };
    card(cr, p, pw);
    let (cx, cy) = (prof.x + prof.w / 2.0, y + 58.0);
    cr.arc(cx, cy, 36.0, 0.0, std::f64::consts::TAU);
    x::set(cr, p.accent);
    let _ = cr.fill();
    cr.arc(cx, cy, 33.5, 0.0, std::f64::consts::TAU);
    if let Some(a) = st.avatar.clone() {
        let _ = cr.save();
        cr.clip();
        let s = 67.0 / a.width().max(a.height()) as f64;
        cr.translate(cx - a.width() as f64 * s / 2.0, cy - a.height() as f64 * s / 2.0);
        cr.scale(s, s);
        let _ = cr.set_source_surface(&a, 0.0, 0.0);
        let _ = cr.paint();
        let _ = cr.restore();
    } else {
        x::set(cr, p.surface0);
        let _ = cr.fill();
        let user = user_name();
        let ini = user.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        centered(cr, &st.f.big_icon, &ini, cx, cy, p.accent);
    }
    centered(cr, &st.f.name, &user_name(), cx, y + 112.0, p.pink);
    let up = uptime();
    centered(cr, &st.f.small, &up, cx, y + 132.0, p.overlay1);

    let btns: [(&str, Rgb, &str, &'static str); 4] = [
        ("\u{f0425}", p.red, "systemctl poweroff", "shut down"),
        ("\u{f0709}", p.yellow, "systemctl reboot", "reboot"),
        ("\u{f0343}", p.peach, "i3-msg exit", "log out"),
        ("\u{f033e}", p.green, "loginctl lock-session", "lock"),
    ];
    for (i, (ic, c, cmd, name)) in btns.iter().enumerate() {
        let r = R { x: pw.x + 12.0, y: pw.y + 10.0 + i as f64 * 34.0, w: 36.0, h: 28.0 };
        let armed = st.confirm == Some(*name);
        icon_button(cr, st, r, ic, if armed { p.text } else { *c }, p.crust, Act::Power(cmd, name));
    }
    if let Some(n) = st.confirm {
        let msg = format!("click again to {n}");
        centered(cr, &st.f.small, &msg, prof.x + prof.w / 2.0, y + 146.0 - 4.0, p.red);
    }
    y += 150.0 + GAP;

    // ---- apps (two groups of 2×2, like the reference)
    let apps = st.cfg.panels.apps.clone();
    let ah = 96.0;
    let half = (inner - GAP) / 2.0;
    for g in 0..2 {
        let cr_r = R { x: PAD + g as f64 * (half + GAP), y, w: half, h: ah };
        card(cr, p, cr_r);
        for k in 0..4 {
            let idx = g * 4 + k;
            let Some([icon, cmd]) = apps.get(idx) else { continue };
            let bw = (half - 12.0 * 3.0) / 2.0;
            let r = R { x: cr_r.x + 12.0 + (k % 2) as f64 * (bw + 12.0), y: y + 12.0 + (k / 2) as f64 * 40.0, w: bw, h: 32.0 };
            let bg = if g == 0 { p.green } else { p.yellow };
            icon_button(cr, st, r, icon, bg, p.crust, Act::Run(cmd.clone()));
        }
    }
    y += ah + GAP;

    // ---- quick toggles
    let tr = R { x: PAD, y, w: inner, h: 52.0 };
    card(cr, p, tr);
    let t = st.toggles;
    let items: [(&str, &str, Option<bool>, Rgb); 5] = [
        ("\u{f05a9}", "\u{f05aa}", t.wifi, p.green),
        ("\u{f00af}", "\u{f00b2}", t.bt, p.teal),
        ("\u{f009a}", "\u{f009b}", Some(t.notify), p.yellow),
        ("\u{f057e}", "\u{f0581}", t.speaker, p.peach),
        ("\u{f036c}", "\u{f036d}", t.mic, p.pink),
    ];
    let bw = (inner - 12.0 * 6.0) / 5.0;
    for (i, (on_ic, off_ic, state, c)) in items.iter().enumerate() {
        let r = R { x: tr.x + 12.0 + i as f64 * (bw + 12.0), y: y + 11.0, w: bw, h: 30.0 };
        let (ic, bg, fg) = match state {
            Some(true) => (*on_ic, *c, p.crust),
            Some(false) => (*off_ic, p.surface1, p.overlay2),
            None => (*off_ic, p.surface0, p.surface2),
        };
        icon_button(cr, st, r, ic, bg, fg, Act::Toggle(i));
    }
    y += 52.0 + GAP;

    // ---- folders
    let folders = st.cfg.panels.folders.clone();
    let rows = folders.len().div_ceil(2) as f64;
    let fr = R { x: PAD, y, w: inner, h: 16.0 + rows * 26.0 };
    card(cr, p, fr);
    let home = dusk_core::config::home();
    for (i, name) in folders.iter().enumerate() {
        let path = if name.is_empty() { home.clone() } else { home.join(name) };
        let label = if name.is_empty() { "Home".to_string() } else { name.clone() };
        let colw = (inner - 24.0) / 2.0;
        let r = R { x: fr.x + 12.0 + (i % 2) as f64 * colw, y: y + 8.0 + (i / 2) as f64 * 26.0, w: colw - 6.0, h: 26.0 };
        let hovered = st.hover == Some(st.hits.len());
        if hovered {
            fill_rounded(cr, r.x - 4.0, r.y + 1.0, r.w, r.h - 2.0, 6.0, p.surface0);
        }
        let c = if i % 2 == 0 { p.pink } else { p.green };
        let exists = path.exists();
        st.f.body.draw(cr, "\u{f024b}", r.x + 2.0, r.y + 13.0, if exists { c } else { p.overlay0 });
        st.f.bold.draw(cr, &label, r.x + 24.0, r.y + 13.0, if exists { c } else { p.overlay0 });
        st.hits.push((r, Act::Open(path)));
    }
    y += fr.h + GAP;

    // ---- meters
    let mr = R { x: PAD, y, w: inner, h: st.h as f64 - y - PAD };
    card(cr, p, mr);
    let m = st.meters.clone();
    let rows: [(&str, Rgb, f64, String); 3] = [
        ("\u{f0ee0}", p.red, m.cpu / 100.0, format!("{:.0}%", m.cpu)),
        ("\u{f035b}", p.yellow, if m.mem.1 > 0.0 { m.mem.0 / m.mem.1 } else { 0.0 }, format!("{:.1}/{:.1} GB", m.mem.0, m.mem.1)),
        ("\u{f02ca}", p.pink, if m.disk.1 > 0.0 { m.disk.0 / m.disk.1 } else { 0.0 }, format!("{:.0}/{:.0} GB", m.disk.0, m.disk.1)),
    ];
    let row_h = (mr.h - 12.0) / 3.0;
    for (i, (ic, c, frac, label)) in rows.iter().enumerate() {
        let ry = y + 8.0 + i as f64 * row_h;
        st.f.body.draw(cr, ic, mr.x + 14.0, ry + 10.0, *c);
        let bx = mr.x + 38.0;
        let bw = mr.w - 52.0;
        fill_rounded(cr, bx, ry + 6.0, bw, 8.0, 4.0, p.surface1);
        fill_rounded(cr, bx, ry + 6.0, (bw * frac.clamp(0.0, 1.0)).max(8.0), 8.0, 4.0, *c);
        let (lw, _) = st.f.small.measure(cr, label);
        st.f.small.draw(cr, label, bx + bw - lw, ry + 24.0, p.subtext0);
    }
}

fn draw_clock(cr: &cairo::Context, st: &mut St, p: &Palette) {
    let w = st.w as f64;
    let inner = w - PAD * 2.0;
    let mut y = PAD;
    let now = Local::now();

    // ---- big clock
    let cr_r = R { x: PAD, y, w: inner, h: 96.0 };
    card(cr, p, cr_r);
    let twelve = st.cfg.bar.clock_format.contains("%I") || st.cfg.bar.clock_format.contains("%p") || st.cfg.bar.clock_format.contains("%r");
    let hm = if twelve { now.format("%I:%M").to_string() } else { now.format("%H:%M").to_string() };
    let secs = now.format(":%S").to_string();
    let ampm = if twelve { now.format(" %p").to_string() } else { String::new() };
    let (w1, _) = st.f.clock.measure(cr, &hm);
    let (w2, _) = st.f.clock_small.measure(cr, &format!("{secs}{ampm}"));
    let x0 = cr_r.x + (cr_r.w - w1 - w2) / 2.0;
    st.f.clock.draw(cr, &hm, x0, y + 42.0, p.accent);
    st.f.clock_small.draw(cr, &format!("{secs}{ampm}"), x0 + w1 + 2.0, y + 50.0, p.green);
    centered(cr, &st.f.body, &now.format("%A, %-d %B %Y").to_string(), w / 2.0, y + 78.0, p.subtext0);
    y += 96.0 + GAP;

    // ---- calendar
    let cal_h = 232.0;
    let cal = R { x: PAD, y, w: inner, h: cal_h };
    card(cr, p, cal);
    let sel = st.cal;
    let today = now.date_naive();
    let hy = y + 20.0;
    // ‹ Month ›           ‹ Year ›
    let left = R { x: cal.x + 8.0, y: y + 6.0, w: 22.0, h: 28.0 };
    let right = R { x: cal.x + cal.w - 30.0, y: y + 6.0, w: 22.0, h: 28.0 };
    let mid = R { x: cal.x + 34.0, y: y + 6.0, w: cal.w - 68.0, h: 28.0 };
    st.f.body.draw(cr, "\u{f0141}", left.x + 4.0, hy, p.accent);
    st.f.body.draw(cr, "\u{f0142}", right.x + 4.0, hy, p.accent);
    centered(cr, &st.f.bold, &sel.format("%B %Y").to_string(), w / 2.0, hy, p.green);
    st.hits.push((left, Act::Month(-1)));
    st.hits.push((right, Act::Month(1)));
    st.hits.push((mid, Act::Today));
    let cw = (cal.w - 16.0) / 7.0;
    let ch = 26.0;
    let dy = y + 46.0;
    for (i, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        centered(cr, &st.f.bold, d, cal.x + 8.0 + cw * (i as f64 + 0.5), dy, p.text);
    }
    let start = grid_start(sel);
    for r in 0..6 {
        for c in 0..7 {
            let d = start + CDuration::days(r * 7 + c);
            let cell = R { x: cal.x + 8.0 + cw * c as f64, y: dy + 12.0 + ch * r as f64, w: cw, h: ch };
            let in_month = d.month() == sel.month();
            let hovered = st.hover == Some(st.hits.len());
            let mut fg = if in_month { p.text } else { p.surface2 };
            if d == today {
                fill_rounded(cr, cell.x + 3.0, cell.y + 2.0, cell.w - 6.0, cell.h - 4.0, 6.0, p.accent);
                fg = p.crust;
            } else if hovered {
                fill_rounded(cr, cell.x + 3.0, cell.y + 2.0, cell.w - 6.0, cell.h - 4.0, 6.0, p.surface0);
            }
            if d == sel && d != today {
                fill_rounded(cr, cell.x + 8.0, cell.y + cell.h - 4.0, cell.w - 16.0, 2.0, 1.0, p.accent);
            }
            let f = if in_month { &st.f.bold } else { &st.f.body };
            centered(cr, f, &d.day().to_string(), cell.x + cell.w / 2.0, cell.y + cell.h / 2.0, fg);
            st.hits.push((cell, Act::Day(d)));
        }
    }
    y += cal_h + GAP;

    // ---- weather
    let wr = R { x: PAD, y, w: inner, h: st.h as f64 - y - PAD };
    card(cr, p, wr);
    match &st.weather {
        None => {
            centered(cr, &st.f.body, "loading weather…", w / 2.0, wr.y + wr.h / 2.0, p.overlay1);
        }
        Some(None) => {
            centered(cr, &st.f.body, "\u{f0599}  weather unavailable (offline?)", w / 2.0, wr.y + wr.h / 2.0, p.overlay1);
        }
        Some(Some(wx)) => {
            let (ic, c) = weather_icon(wx.code, p);
            st.f.big_icon.draw(cr, ic, wr.x + 18.0, y + 40.0, c);
            st.f.clock_small.draw(cr, &wx.temp, wr.x + 86.0, y + 24.0, p.text);
            st.f.bold.draw_clipped(cr, &wx.desc, wr.x + 86.0, y + 45.0, wr.w - 98.0, p.green);
            let extra = format!("\u{f059d} {}    \u{f058e} {}", wx.wind, wx.humidity);
            st.f.small.draw(cr, &extra, wr.x + 86.0, y + 64.0, p.subtext0);
            let n = wx.hourly.len().max(1) as f64;
            let sw = (wr.w - 20.0) / n;
            for (i, (t, code, tmp)) in wx.hourly.iter().enumerate() {
                let cx = wr.x + 10.0 + sw * (i as f64 + 0.5);
                let (ic, c) = weather_icon(*code, p);
                centered(cr, &st.f.small, t, cx, y + 84.0, p.subtext0);
                centered(cr, &st.f.icon, ic, cx, y + 106.0, c);
                centered(cr, &st.f.small, tmp, cx, y + 128.0, p.text);
            }
        }
    }
}

fn user_name() -> String {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| output("id", &["-un"]));
    // full name from the passwd GECOS field, if set
    let line = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    line.lines()
        .find(|l| l.split(':').next() == Some(user.as_str()))
        .and_then(|l| l.split(':').nth(4))
        .map(|g| g.split(',').next().unwrap_or("").trim().to_string())
        .filter(|g| !g.is_empty())
        .unwrap_or(user)
}

fn uptime() -> String {
    let s = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let secs: f64 = s.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    let (h, m) = ((secs / 3600.0) as u64, ((secs % 3600.0) / 60.0) as u64);
    if h > 0 {
        format!("up {h}h {m}m")
    } else {
        format!("up {m}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weather_parse() {
        let j = r#"{"current_condition":[{"temp_C":"29","temp_F":"84","weatherDesc":[{"value":"Partly cloudy"}],"weatherCode":"116","windspeedKmph":"14","windspeedMiles":"9","humidity":"74"}],
          "weather":[{"hourly":[{"time":"0","tempC":"27","tempF":"81","weatherCode":"113"},{"time":"2100","tempC":"28","tempF":"82","weatherCode":"176"}]},
                     {"hourly":[{"time":"0","tempC":"27","tempF":"81","weatherCode":"113"},{"time":"300","tempC":"26","tempF":"79","weatherCode":"113"},{"time":"600","tempC":"27","tempF":"81","weatherCode":"116"},{"time":"900","tempC":"29","tempF":"84","weatherCode":"119"}]}]}"#;
        let w = parse_weather(j, "c").unwrap();
        assert_eq!(w.temp, "29°C");
        assert_eq!(w.desc, "Partly cloudy");
        assert!(!w.hourly.is_empty() && w.hourly.len() <= 4);
        assert_eq!(parse_weather(j, "f").unwrap().temp, "84°F");
    }
}
