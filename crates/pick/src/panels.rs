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

const PAD: f64 = 10.0;
const GAP: f64 = 8.0;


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
        big_icon: Font::new(&format!("{fam} 34")),
        clock: Font::new(&format!("{fam} Bold 38")),
        clock_small: Font::new(&format!("{fam} Bold 15")),
    };
    let (w, h) = (300u16, 520u16);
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
                Key::Left => st.cal = add_months(st.cal, -1),
                Key::Right => st.cal = add_months(st.cal, 1),
                Key::Home => st.cal = Local::now().date_naive(),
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
        draw_clock(&cr, st, &p);
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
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
