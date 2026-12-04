//! The clock panel: big clock, month calendar, weather.
//! Ticks once a second only while open, and exits when closed.

use crate::calendar::{add_months, grid_start};
use crate::{place, Args};
use chrono::{Datelike, Duration as CDuration, Local, NaiveDate, Timelike};
use dusk_core::sys::{self, output};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const PAD: f64 = 14.0;
const GAP: f64 = 10.0;
const W: f64 = 320.0;
const HEAD_H: f64 = 64.0;
const CAL_H: f64 = 262.0;
const WX_H: f64 = 156.0;
const RAD: f64 = 12.0;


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
    Weather(Option<Weather>),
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
    Month(i32),
    Today,
    Day(NaiveDate),
}

struct St {
    pal: Palette,
    cfg: Config,
    f: Fonts,
    weather: Option<Option<Weather>>,
    cal: NaiveDate,
    hover: Option<usize>,
    hits: Vec<(R, Act)>,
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
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let pal = cfg.palette();
    let (fam, _) = cfg.font_parts();
    let f = Fonts {
        body: Font::new(&format!("{fam} 10")),
        small: Font::new(&format!("{fam} 8.5")),
        bold: Font::new(&format!("{fam} Bold 10")),
        icon: Font::new(&format!("{fam} 13")),
        big_icon: Font::new(&format!("{fam} 28")),
        clock: Font::new(&format!("{fam} Bold 26")),
        clock_small: Font::new(&format!("{fam} 12")),
    };
    let (w, h) = (W as u16, (PAD + HEAD_H + GAP + CAL_H + GAP + WX_H + PAD) as u16);
    let rect = place(&xc, args, w, h);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk clock")?;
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
    let mut st = St { pal, cfg: cfg.clone(), f, weather: None, cal: Local::now().date_naive(), hover: None, hits: vec![], w, h };
    {
        let (tx, loc, units) = (tx.clone(), cfg.panels.weather_location.clone(), cfg.panels.units.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Weather(weather(&loc, &units)));
        });
    }

    draw(&xc, win, gc, &mut st)?;
    loop {
        // the clock card ticks every second while the panel is open
        let timeout = Duration::from_millis(1000 - Local::now().timestamp_subsec_millis() as u64 + 5);
        let msg = match rx.recv_timeout(timeout) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(_) => break,
        };
        match msg {
            None => {}
            Some(Msg::X(Event::KeyPress(e))) => match keymap.lookup(e.detail, e.state).0 {
                Key::Escape | Key::Char('q') => break,
                Key::Left | Key::Char('h') | Key::PageUp => st.cal = add_months(st.cal, -1),
                Key::Right | Key::Char('l') | Key::PageDown => st.cal = add_months(st.cal, 1),
                Key::Home | Key::Char('t') => st.cal = Local::now().date_naive(),
                _ => continue,
            },
            Some(Msg::X(Event::ButtonPress(e))) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > w as f64 || y > h as f64 {
                    break;
                }
                match e.detail {
                    4 => st.cal = add_months(st.cal, -1),
                    5 => st.cal = add_months(st.cal, 1),
                    1 => {
                        let idx = st.hits.iter().position(|(r, _)| r.has(x, y));
                        if let Some(i) = idx {
                            act(&mut st, i);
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
            Some(Msg::Weather(w)) => st.weather = Some(w),
        }
        draw(&xc, win, gc, &mut st)?;
    }
    Ok(())
}

fn act(st: &mut St, i: usize) {
    match &st.hits[i].1 {
        Act::Month(d) => st.cal = add_months(st.cal, *d),
        Act::Today => st.cal = Local::now().date_naive(),
        Act::Day(d) => {
            let s = d.format("%Y-%m-%d").to_string();
            sys::spawn(&format!("sh -c 'printf %s {s} | xclip -selection clipboard'"));
            st.cal = *d;
        }
    }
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
    fill_rounded(cr, r.x, r.y, r.w, r.h, RAD, p.mantle);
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
        x::panel_bg(&cr, st.w as f64, st.h as f64, p.base, p.surface1);
        draw_clock(&cr, st, &p);
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn draw_clock(cr: &cairo::Context, st: &mut St, p: &Palette) {
    let w = st.w as f64;
    let inner = w - PAD * 2.0;
    let now = Local::now();
    let today = now.date_naive();

    // ---- header: the time big, the date under it; the week number on the right
    let twelve = st.cfg.bar.clock_format.contains("%I") || st.cfg.bar.clock_format.contains("%p") || st.cfg.bar.clock_format.contains("%r");
    let hm = if twelve { now.format("%-I:%M").to_string() } else { now.format("%H:%M").to_string() };
    let tail = if twelve { now.format(":%S %p").to_string() } else { now.format(":%S").to_string() };
    let ty = PAD + 20.0;
    let tw = st.f.clock.draw(cr, &hm, PAD + 2.0, ty, p.text);
    st.f.clock_small.draw(cr, &tail, PAD + 2.0 + tw + 4.0, ty + 4.0, p.overlay1);
    st.f.body.draw(cr, &now.format("%A, %-d %B %Y").to_string(), PAD + 2.0, PAD + 50.0, p.subtext0);
    let wk = format!("Week {}", now.iso_week().week());
    let (ww, _) = st.f.small.measure(cr, &wk);
    let chip = R { x: w - PAD - ww - 18.0, y: PAD + 8.0, w: ww + 18.0, h: 22.0 };
    fill_rounded(cr, chip.x, chip.y, chip.w, chip.h, 11.0, p.surface0);
    st.f.small.draw(cr, &wk, chip.x + 9.0, chip.y + chip.h / 2.0, p.subtext1);
    let mut y = PAD + HEAD_H + GAP;

    // ---- calendar
    let cal = R { x: PAD, y, w: inner, h: CAL_H };
    card(cr, p, cal);
    let sel = st.cal;
    let hy = y + 22.0;
    // month name (click = back to today) between two round arrow buttons
    let left = R { x: cal.x + 10.0, y: hy - 13.0, w: 26.0, h: 26.0 };
    let right = R { x: cal.x + cal.w - 36.0, y: hy - 13.0, w: 26.0, h: 26.0 };
    let mid = R { x: cal.x + 40.0, y: hy - 13.0, w: cal.w - 80.0, h: 26.0 };
    for (r, g, act) in [(left, "\u{f0141}", Act::Month(-1)), (right, "\u{f0142}", Act::Month(1))] {
        let hot = st.hover == Some(st.hits.len());
        fill_rounded(cr, r.x, r.y, r.w, r.h, 13.0, if hot { p.surface1 } else { p.surface0 });
        centered(cr, &st.f.body, g, r.x + r.w / 2.0, r.y + r.h / 2.0, if hot { p.text } else { p.subtext0 });
        st.hits.push((r, act));
    }
    let month_hot = st.hover == Some(st.hits.len());
    centered(cr, &st.f.bold, &sel.format("%B %Y").to_string(), w / 2.0, hy, if month_hot { p.accent } else { p.text });
    st.hits.push((mid, Act::Today));
    let cw = (cal.w - 16.0) / 7.0;
    let ch = 30.0;
    let dy = y + 52.0;
    for (i, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        centered(cr, &st.f.small, d, cal.x + 8.0 + cw * (i as f64 + 0.5), dy, if i >= 5 { p.overlay0 } else { p.overlay1 });
    }
    let start = grid_start(sel);
    for r in 0..6 {
        for c in 0..7 {
            let d = start + CDuration::days(r * 7 + c);
            let cell = R { x: cal.x + 8.0 + cw * c as f64, y: dy + 12.0 + ch * r as f64, w: cw, h: ch };
            let in_month = d.month() == sel.month();
            let hovered = st.hover == Some(st.hits.len());
            let (cx, cy) = (cell.x + cell.w / 2.0, cell.y + cell.h / 2.0);
            let mut fg = if !in_month { p.surface2 } else if c >= 5 { p.subtext0 } else { p.text };
            if d == today {
                x::set(cr, p.accent);
                cr.arc(cx, cy, 13.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                fg = p.crust;
            } else if hovered {
                x::set(cr, p.surface1);
                cr.arc(cx, cy, 13.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            }
            let f = if d == today { &st.f.bold } else { &st.f.body };
            centered(cr, f, &d.day().to_string(), cx, cy, fg);
            st.hits.push((cell, Act::Day(d)));
        }
    }
    y += CAL_H + GAP;

    // ---- weather
    let wr = R { x: PAD, y, w: inner, h: WX_H };
    card(cr, p, wr);
    match &st.weather {
        None => {
            centered(cr, &st.f.body, "Loading the weather…", w / 2.0, wr.y + wr.h / 2.0, p.overlay1);
        }
        Some(None) => {
            centered(cr, &st.f.body, "Weather unavailable (offline?)", w / 2.0, wr.y + wr.h / 2.0, p.overlay1);
        }
        Some(Some(wx)) => {
            // now: icon in a soft circle, temperature, what it's like, wind and humidity
            let (ic, c) = weather_icon(wx.code, p);
            let (icx, icy) = (wr.x + 38.0, y + 40.0);
            x::set(cr, c.mix(p.mantle, 0.82));
            cr.arc(icx, icy, 24.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            centered(cr, &st.f.big_icon, ic, icx, icy, c);
            let tx = wr.x + 74.0;
            let tw = st.f.clock.draw(cr, &wx.temp, tx, y + 30.0, p.text);
            let _ = tw;
            st.f.body.draw_clipped(cr, &wx.desc, tx, y + 54.0, wr.w - 84.0, p.subtext0);
            let extra = format!("\u{f059d} {}   \u{f058e} {}", wx.wind, wx.humidity);
            let (ew, _) = st.f.small.measure(cr, &extra);
            st.f.small.draw(cr, &extra, wr.x + wr.w - 12.0 - ew, y + 22.0, p.overlay1);
            // the next hours, each in its own little cell
            let n = wx.hourly.len().max(1) as f64;
            let (hx, hy, hgap) = (wr.x + 10.0, y + 76.0, 6.0);
            let hw = (wr.w - 20.0 - hgap * (n - 1.0)) / n;
            for (i, (t, code, tmp)) in wx.hourly.iter().enumerate() {
                let cx0 = hx + (hw + hgap) * i as f64;
                fill_rounded(cr, cx0, hy, hw, 68.0, RAD - 4.0, p.base);
                let cx = cx0 + hw / 2.0;
                let (ic, c) = weather_icon(*code, p);
                centered(cr, &st.f.small, t, cx, hy + 14.0, p.overlay1);
                centered(cr, &st.f.icon, ic, cx, hy + 35.0, c);
                centered(cr, &st.f.bold, tmp, cx, hy + 55.0, p.text);
            }
        }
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
