//! The clock panel: the time, and three tabs. Calendar: a month you can walk with vim keys (each day
//! with its Hijri day and its nakaiy) and the weather (now, the next hours, three days), with icons
//! drawn here rather than font glyphs. Hijri: the Hijri month, and the moon that makes it. Nakaiy:
//! its days and what to expect, and the monsoon wind over the Earth.
//! Ticks once a second only while open, and exits when closed.
//!
//! Opened from the bar: under the clock. Opened by a key (Mod+C): top right, where quick
//! settings opens.

use crate::calendar::{add_months, grid_start};
use crate::sky::{self, Globe, Monsoon};
use crate::{place, Args};
use chrono::{DateTime, Datelike, Duration as CDuration, Local, NaiveDate, NaiveTime, Timelike};
use dusk_core::calendars::{add_hijri_months, hijri, hijri_month, nakaiy, next_nakaiy, Span, Wind, HIJRI_ARABIC, HIJRI_MONTHS, NAKAIY};
use dusk_core::sys::{self, output};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::KeyButMask;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, Kit, EDGE, FOOT, INSET, TABS};
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::f64::consts::{PI, TAU};
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const GAP: f64 = 10.0;
const W: f64 = 384.0;
const HEAD_H: f64 = 88.0;
const CAL_H: f64 = 367.0;
const WX_H: f64 = 330.0;
const RAD: f64 = 12.0;
const CELL_H: f64 = 40.0;
/// The Hijri tab's month, and a row in it.
const DAYS_H: f64 = 312.0;
const ROW_H: f64 = 32.0;
/// The square of the Nakaiy tab's globe: all that's redrawn while the wind drifts.
const GLOBE: R = R { x: 48.0, y: HEAD_H + TABS + INSET + DAYS_H + GAP + 36.0, w: 288.0, h: 288.0 };
/// Between two pictures of the drifting wind.
const FRAME: Duration = Duration::from_millis(66);

const KEYS: &[ui::Keys] = &[
    ("Days", &[("h/l", "day before, after"), ("j/k", "week after, before"), ("g/G", "first, last of month"), ("t", "today"), ("⏎", "copy the date"), ("Tab", "next calendar")]),
    ("Further", &[("[", "month before"), ("]", "month after"), ("K/J", "year before, after"), ("r", "new weather")]),
    ("Anywhere", &[("?", "this list"), ("Esc", "close"), ("q", "close")]),
];

/// The Hijri months under a first day; Shaban and Shawwal need a fourth letter.
const HIJRI_SHORT: [&str; 12] = ["Muh", "Saf", "Rab", "Rab", "Jum", "Jum", "Raj", "Shab", "Ram", "Shaw", "DhuQ", "DhuH"];

/// (Notifications, the other one in its group, is as high.)
pub const fn panel_h() -> f64 {
    HEAD_H + TABS + INSET + CAL_H + GAP + WX_H + 4.0 + FOOT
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
    Weather(Option<Weather>),
}

// ---------------------------------------------------------------- weather data

/// What the sky is doing, for the drawn icons.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sky {
    Clear,
    Partly,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Heavy,
    Sleet,
    Snow,
    Thunder,
}

impl Sky {
    /// From a WWO weather code (what wttr.in gives).
    fn from_code(code: u32) -> Sky {
        match code {
            113 => Sky::Clear,
            116 => Sky::Partly,
            119 | 122 => Sky::Cloudy,
            143 | 248 | 260 => Sky::Fog,
            200 | 386 | 389 | 392 | 395 => Sky::Thunder,
            176 | 263 | 266 | 293 | 296 | 353 => Sky::Drizzle,
            299 | 302 | 356 => Sky::Rain,
            305 | 308 | 359 => Sky::Heavy,
            179 | 182 | 185 | 281 | 284 | 311 | 314 | 317 | 320 | 350 | 362 | 365 | 374 | 377 => Sky::Sleet,
            227 | 230 | 323..=338 | 368 | 371 => Sky::Snow,
            _ => Sky::Cloudy,
        }
    }
}

#[derive(Clone, Debug)]
struct Hour {
    label: String,
    sky: Sky,
    night: bool,
    temp: i32,
    rain: u32,
}

#[derive(Clone, Debug)]
struct Day {
    date: NaiveDate,
    sky: Sky,
    hi: i32,
    lo: i32,
    rain: u32,
}

#[derive(Clone, Debug)]
struct Weather {
    place: String,
    temp: i32,
    feels: i32,
    deg: &'static str,
    desc: String,
    sky: Sky,
    night: bool,
    wind: String,
    humidity: String,
    sunrise: Option<NaiveTime>,
    sunset: Option<NaiveTime>,
    hours: Vec<Hour>,
    days: Vec<Day>,
    /// minutes since wttr.in was asked
    age: u64,
    /// couldn't reach it: this is the last one we had
    stale: bool,
}

// ---------------------------------------------------------------- state

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Calendar,
    Hijri,
    Nakaiy,
}
const ALL_TABS: [(Tab, &str); 3] = [(Tab::Calendar, "Calendar"), (Tab::Hijri, "Hijri"), (Tab::Nakaiy, "Nakaiy")];

impl Tab {
    /// `n` tabs on, round the end.
    fn step(self, n: usize) -> (Tab, &'static str) {
        let i = ALL_TABS.iter().position(|t| t.0 == self).unwrap_or(0);
        ALL_TABS[(i + n) % ALL_TABS.len()]
    }
    /// "nakaiy" (`dusk-pick clock nakaiy`); anything else is the calendar.
    fn named(name: Option<&str>) -> Tab {
        ALL_TABS.iter().find(|t| name.is_some_and(|n| n.eq_ignore_ascii_case(t.1))).map_or(Tab::Calendar, |t| t.0)
    }
}

#[derive(Clone)]
enum Act {
    Tab(Tab),
    Month(i32),
    Today,
    Day(NaiveDate),
    Refresh,
}

struct St {
    cfg: Config,
    f: Fonts,
    /// cards, behind the calendar and the weather
    card: Rgb,
    weather: Option<Option<Weather>>,
    loading: bool,
    tab: Tab,
    globe: Option<GlobeCard>,
    /// The wind drifts: that tab is open, and power saver is off.
    drift: bool,
    since: Instant,
    /// the day the keyboard is on (its month is the one shown)
    cal: NaiveDate,
    hover: Option<usize>,
    hits: Vec<(R, Act)>,
    note: Option<String>,
    w: u16,
    h: u16,
}

impl St {
    fn shift(&self) -> i64 {
        self.cfg.panels.hijri_shift()
    }
    /// The same day `n` months on; on their tabs that's Hijri months, or a nakaiy (12 is a year there too).
    fn step(&mut self, n: i32) {
        self.cal = match self.tab {
            Tab::Hijri => add_hijri_months(self.cal, n, self.shift()),
            Tab::Nakaiy if n.abs() == 1 => Some(next_nakaiy(self.cal, n < 0)),
            _ => None,
        }
        .unwrap_or_else(|| add_months(self.cal, n));
    }
    /// The first and last day of the month (or nakaiy) shown.
    fn ends(&self) -> (NaiveDate, NaiveDate) {
        let span = nakaiy(self.cal);
        let own = match self.tab {
            Tab::Hijri => hijri_month(self.cal, self.shift()),
            Tab::Nakaiy => Some((span.first, span.len)),
            Tab::Calendar => None,
        };
        let (first, next) = own.map(|(f, len)| (f, f + CDuration::days(len))).unwrap_or_else(|| {
            let first = self.cal.with_day(1).unwrap_or(self.cal);
            (first, add_months(first, 1))
        });
        (first, next - CDuration::days(1))
    }
}

struct Fonts {
    body: Font,
    small: Font,
    small_bold: Font,
    bold: Font,
    title: Font,
    /// Arabic and Dhivehi names
    own: Font,
    icon: Font,
    clock: Font,
    clock_small: Font,
    temp: Font,
}

fn fonts(cfg: &Config) -> Fonts {
    let (fam, _) = cfg.font_parts();
    Fonts {
        body: Font::new(&format!("{fam} 9")),
        small: Font::new(&format!("{fam} 8.1")),
        small_bold: Font::new(&format!("{fam} Bold 8.1")),
        bold: Font::new(&format!("{fam} Bold 9")),
        title: Font::new(&format!("{fam} Bold 10")),
        own: Font::new("Noto Sans Arabic, Faruma, Noto Sans Thaana 10.5"),
        icon: Font::new(&format!("{fam} 10.5")),
        clock: Font::new(&format!("{fam} Bold 26")),
        clock_small: Font::new(&format!("{fam} 12")),
        temp: Font::new(&format!("{fam} Bold 24")),
    }
}

fn fetch(tx: &Sender<Msg>, cfg: &Config, force: bool) {
    let (tx, loc, units) = (tx.clone(), cfg.panels.weather_location.clone(), cfg.panels.units.clone());
    std::thread::spawn(move || {
        let _ = tx.send(Msg::Weather(weather(&loc, &units, force)));
    });
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let (w, h) = (W as u16, panel_h() as u16);
    let rect = place(&xc, cfg, args, w, h);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk clock")?;
    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel::<Msg>();
    {
        let (xc, tx) = (xc.clone(), tx.clone());
        std::thread::spawn(move || {
            while let Ok(e) = xc.wait() {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
        });
    }
    let k = Kit::new(cfg);
    let mut st = St { card: k.card, cfg: cfg.clone(), f: fonts(cfg), weather: None, loading: true, tab: Tab::named(args.files.first().map(String::as_str)), globe: None, drift: false, since: Instant::now(), cal: Local::now().date_naive(), hover: None, hits: vec![], note: None, w, h };
    fetch(&tx, cfg, false);

    draw(&xc, win, gc, &mut st, &k)?;
    loop {
        // the clock ticks every second while the panel is open
        let second = Duration::from_millis(1000 - Local::now().timestamp_subsec_millis() as u64 + 5);
        let timeout = if st.drift { second.min(FRAME) } else { second };
        let msg = match rx.recv_timeout(timeout) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) if timeout < second => {
                // (its corner isn't on a whole pixel at another size)
                if x::scale() == 1.0 { draw_drift(&xc, win, gc, &st, &k)? } else { draw(&xc, win, gc, &mut st, &k)? }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(_) => break,
        };
        let msg = match msg {
            Some(Msg::X(e)) => match k.event(&xc, &keymap, e) {
                Some(e) => Some(Msg::X(e)),
                None => continue,
            },
            m => m,
        };
        match msg {
            None => {}
            Some(Msg::X(Event::KeyPress(e))) => {
                let (c, ctrl) = keymap.lookup(e.detail, e.state);
                st.note = None;
                match c {
                    Key::Char('?') => {
                        k.open_help(&xc, win, "the clock", KEYS)?;
                        continue;
                    }
                    Key::Escape | Key::Char('q') => break,
                    Key::Char('[') | Key::Char('c') if ctrl => break,
                    Key::Left | Key::Char('h') => st.cal -= CDuration::days(1),
                    Key::Right | Key::Char('l') => st.cal += CDuration::days(1),
                    Key::Up | Key::Char('k') => st.cal -= CDuration::days(7),
                    Key::Down | Key::Char('j') => st.cal += CDuration::days(7),
                    Key::PageUp | Key::Char('H') | Key::Char('[') | Key::Char('u') => st.step(-1),
                    Key::PageDown | Key::Char('L') | Key::Char(']') | Key::Char('d') => st.step(1),
                    Key::Char('K') => st.step(-12),
                    Key::Char('J') => st.step(12),
                    Key::Char('g') => st.cal = st.ends().0,
                    Key::Char('G') => st.cal = st.ends().1,
                    Key::Tab => {
                        let back = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
                        (st.tab, st.hover) = (st.tab.step(if back { ALL_TABS.len() - 1 } else { 1 }).0, None);
                    }
                    Key::Home | Key::Char('t') | Key::Char('0') => st.cal = Local::now().date_naive(),
                    Key::Enter | Key::Char(' ') | Key::Char('y') => {
                        let d = st.cal;
                        copy(&mut st, d)
                    }
                    Key::Char('r') => {
                        st.loading = true;
                        fetch(&tx, cfg, true);
                    }
                    _ => continue,
                }
            }
            Some(Msg::X(Event::ButtonPress(e))) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > w as f64 || y > h as f64 {
                    break;
                }
                st.note = None;
                match e.detail {
                    4 => st.step(-1),
                    5 => st.step(1),
                    1 => match st.hits.iter().position(|(r, _)| r.has(x, y)).map(|i| st.hits[i].1.clone()) {
                        Some(Act::Tab(t)) => (st.tab, st.hover) = (t, None),
                        Some(Act::Month(d)) => st.step(d),
                        Some(Act::Today) => st.cal = Local::now().date_naive(),
                        Some(Act::Day(d)) => copy(&mut st, d),
                        Some(Act::Refresh) => {
                            st.loading = true;
                            fetch(&tx, cfg, true);
                        }
                        None => continue,
                    },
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
            Some(Msg::Weather(w)) => {
                st.loading = false;
                // a failed refresh keeps what's shown
                if w.is_some() || !matches!(st.weather, Some(Some(_))) {
                    st.weather = Some(w);
                } else {
                    st.note = Some("No answer from the weather".into());
                }
            }
        }
        draw(&xc, win, gc, &mut st, &k)?;
    }
    xc.close(win);
    Ok(())
}

fn copy(st: &mut St, d: NaiveDate) {
    let s = d.format("%Y-%m-%d").to_string();
    sys::spawn(&format!("sh -c 'printf %s {s} | xclip -selection clipboard'"));
    st.cal = d;
    st.note = Some(format!("Copied {s}"));
}

// ---------------------------------------------------------------- fetching

fn weather(location: &str, units: &str, force: bool) -> Option<Weather> {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".cache")).join("dusk/weather.json");
    let age = || std::fs::metadata(&cache).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|e| e.as_secs() / 60);
    let key_file = cache.with_extension("loc");
    let same_loc = std::fs::read_to_string(&key_file).map(|s| s == location).unwrap_or(false);
    let fresh = age().is_some_and(|m| m < 30);
    if fresh && same_loc && !force {
        let body = std::fs::read_to_string(&cache).ok()?;
        return parse_weather(&body, units).map(|w| Weather { age: age().unwrap_or(0), ..w });
    }
    let loc = location.trim().replace(' ', "+");
    let url = format!("https://wttr.in/{loc}?format=j1");
    let b = output("curl", &["-sf", "--max-time", "8", &url]);
    if b.is_empty() || parse_weather(&b, units).is_none() {
        // offline: the last one we had, marked as old
        if force {
            return None;
        }
        let body = std::fs::read_to_string(&cache).ok()?;
        return parse_weather(&body, units).map(|w| Weather { age: age().unwrap_or(0), stale: true, ..w });
    }
    let _ = std::fs::create_dir_all(cache.parent()?);
    let _ = std::fs::write(&cache, &b);
    let _ = std::fs::write(&key_file, location);
    parse_weather(&b, units)
}

fn sun_time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%I:%M %p").ok()
}

fn is_night(t: NaiveTime, rise: Option<NaiveTime>, set: Option<NaiveTime>) -> bool {
    let rise = rise.unwrap_or(NaiveTime::from_hms_opt(6, 0, 0).unwrap());
    let set = set.unwrap_or(NaiveTime::from_hms_opt(18, 0, 0).unwrap());
    t < rise || t >= set
}

fn parse_weather(body: &str, units: &str) -> Option<Weather> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let f = units == "f";
    let cur = v.get("current_condition")?.get(0)?;
    let s = |o: &serde_json::Value, k: &str| o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let n = |o: &serde_json::Value, k: &str| s(o, k).trim().parse::<i32>().unwrap_or(0);
    let deg = if f { "°F" } else { "°C" };
    let temp = n(cur, if f { "temp_F" } else { "temp_C" });
    let feels = cur.get(if f { "FeelsLikeF" } else { "FeelsLikeC" }).map(|_| n(cur, if f { "FeelsLikeF" } else { "FeelsLikeC" })).unwrap_or(temp);
    let desc = cur.get("weatherDesc").and_then(|d| d.get(0)).map(|d| s(d, "value")).unwrap_or_default();
    let desc = desc.trim().to_string();
    let code: u32 = s(cur, "weatherCode").parse().unwrap_or(113);
    let wind = if f { format!("{} mph", s(cur, "windspeedMiles")) } else { format!("{} km/h", s(cur, "windspeedKmph")) };
    let humidity = format!("{} %", s(cur, "humidity"));
    let place = v.get("nearest_area").and_then(|a| a.get(0)).and_then(|a| a.get("areaName")).and_then(|a| a.get(0)).map(|a| s(a, "value")).unwrap_or_default();

    let days_v = v.get("weather")?.as_array()?;
    let astro = |d: &serde_json::Value, k: &str| d.get("astronomy").and_then(|a| a.get(0)).and_then(|a| sun_time(&s(a, k)));
    let (sunrise, sunset) = days_v.first().map(|d| (astro(d, "sunrise"), astro(d, "sunset"))).unwrap_or((None, None));

    // the next five 3-hour slots, from now on
    let now = Local::now();
    let now_h = now.hour();
    let mut hours = vec![];
    'outer: for (i, d) in days_v.iter().enumerate().take(2) {
        let (rise, set) = (astro(d, "sunrise"), astro(d, "sunset"));
        for hr in d.get("hourly").and_then(|x| x.as_array()).into_iter().flatten() {
            let t: u32 = s(hr, "time").parse().unwrap_or(0) / 100;
            if i == 0 && t <= now_h {
                continue;
            }
            let at = NaiveTime::from_hms_opt(t.min(23), 0, 0).unwrap();
            hours.push(Hour {
                label: format!("{t:02}:00"),
                sky: Sky::from_code(s(hr, "weatherCode").parse().unwrap_or(113)),
                night: is_night(at, rise, set),
                temp: n(hr, if f { "tempF" } else { "tempC" }),
                rain: s(hr, "chanceofrain").parse().unwrap_or(0),
            });
            if hours.len() == 5 {
                break 'outer;
            }
        }
    }

    // the days: midday's sky, the range, the most likely rain
    let mut days = vec![];
    for d in days_v.iter().take(3) {
        let Ok(date) = NaiveDate::parse_from_str(&s(d, "date"), "%Y-%m-%d") else { continue };
        let hourly: Vec<&serde_json::Value> = d.get("hourly").and_then(|x| x.as_array()).map(|a| a.iter().collect()).unwrap_or_default();
        let mid = hourly.iter().find(|h| s(h, "time") == "1200").or(hourly.get(hourly.len() / 2)).copied();
        days.push(Day {
            date,
            sky: Sky::from_code(mid.map(|h| s(h, "weatherCode").parse().unwrap_or(113)).unwrap_or(113)),
            hi: n(d, if f { "maxtempF" } else { "maxtempC" }),
            lo: n(d, if f { "mintempF" } else { "mintempC" }),
            rain: hourly.iter().map(|h| s(h, "chanceofrain").parse::<u32>().unwrap_or(0)).max().unwrap_or(0),
        });
    }

    let night = is_night(now.time(), sunrise, sunset);
    Some(Weather { place, temp, feels, deg, desc, sky: Sky::from_code(code), night, wind, humidity, sunrise, sunset, hours, days, age: 0, stale: false })
}

// ---------------------------------------------------------------- weather icons (drawn)

/// A cloud whose bottom edge sits on `by`, `w` wide, centred on `cx`.
fn cloud_path(cr: &cairo::Context, cx: f64, by: f64, w: f64) {
    let r1 = w * 0.22; // left bump
    let r2 = w * 0.30; // the big middle one
    let r3 = w * 0.19; // right bump
    let left = cx - w / 2.0;
    let right = cx + w / 2.0;
    cr.new_sub_path();
    cr.arc(left + r1, by - r1, r1, PI / 2.0, PI * 1.5);
    cr.arc(cx - w * 0.06, by - r1 - r2 * 0.55, r2, PI, TAU);
    cr.arc(right - r3, by - r3, r3, PI * 1.5, PI / 2.0);
    cr.close_path();
}

fn sun(cr: &cairo::Context, cx: f64, cy: f64, r: f64, c: Rgb) {
    x::set(cr, c);
    cr.arc(cx, cy, r, 0.0, TAU);
    let _ = cr.fill();
    cr.set_line_width((r * 0.28).max(1.2));
    cr.set_line_cap(cairo::LineCap::Round);
    for i in 0..8 {
        let a = i as f64 * TAU / 8.0;
        cr.move_to(cx + a.cos() * r * 1.45, cy + a.sin() * r * 1.45);
        cr.line_to(cx + a.cos() * r * 1.85, cy + a.sin() * r * 1.85);
    }
    let _ = cr.stroke();
}

fn moon(cr: &cairo::Context, cx: f64, cy: f64, r: f64, c: Rgb, bg: Rgb) {
    x::set(cr, c);
    cr.arc(cx, cy, r, 0.0, TAU);
    let _ = cr.fill();
    x::set(cr, bg);
    cr.arc(cx + r * 0.55, cy - r * 0.35, r * 0.85, 0.0, TAU);
    let _ = cr.fill();
}

/// The picture for a kind of sky, about `s` pixels square, centred on (cx, cy); `bg` is what
/// it's drawn on (cut-outs and the gap around the cloud).
fn sky_icon(cr: &cairo::Context, p: &Palette, sky: Sky, night: bool, cx: f64, cy: f64, s: f64, bg: Rgb) {
    let cloud_c = match sky {
        Sky::Rain | Sky::Heavy | Sky::Thunder => p.overlay2,
        Sky::Cloudy | Sky::Fog => p.subtext0,
        _ => p.subtext1,
    };
    let celestial = |cr: &cairo::Context, x0: f64, y0: f64, r: f64| {
        if night {
            moon(cr, x0, y0, r, p.lavender, bg);
        } else {
            sun(cr, x0, y0, r, p.yellow);
        }
    };
    let drops = |cr: &cairo::Context, n: usize, len: f64, c: Rgb| {
        x::set(cr, c);
        cr.set_line_width((s * 0.07).max(1.4));
        cr.set_line_cap(cairo::LineCap::Round);
        let top = cy + s * 0.20;
        for i in 0..n {
            let x0 = cx - s * 0.20 + i as f64 * (s * 0.40 / (n.max(2) - 1) as f64);
            cr.move_to(x0, top);
            cr.line_to(x0 - len * 0.35, top + len);
        }
        let _ = cr.stroke();
    };
    let flakes = |cr: &cairo::Context, n: usize| {
        x::set(cr, p.sky.mix(p.text, 0.4));
        let top = cy + s * 0.27;
        for i in 0..n {
            let x0 = cx - s * 0.20 + i as f64 * (s * 0.40 / (n.max(2) - 1) as f64);
            let y0 = top + if i % 2 == 1 { s * 0.12 } else { 0.0 };
            cr.arc(x0, y0, (s * 0.055).max(1.3), 0.0, TAU);
            let _ = cr.fill();
        }
    };
    // where the cloud sits when there's something under it
    let low = |cr: &cairo::Context| {
        cloud_path(cr, cx, cy + s * 0.16, s * 0.86);
        x::set(cr, cloud_c);
        let _ = cr.fill();
    };
    match sky {
        Sky::Clear => celestial(cr, cx, cy, s * 0.24),
        Sky::Partly => {
            celestial(cr, cx - s * 0.14, cy - s * 0.14, s * 0.19);
            // a gap around the cloud so the two read apart
            cloud_path(cr, cx + s * 0.08, cy + s * 0.30, s * 0.74);
            x::set(cr, bg);
            cr.set_line_width(s * 0.08);
            let _ = cr.stroke_preserve();
            x::set(cr, cloud_c);
            let _ = cr.fill();
        }
        Sky::Cloudy => {
            cloud_path(cr, cx - s * 0.10, cy + s * 0.10, s * 0.62);
            x::set(cr, cloud_c.mix(bg, 0.45));
            let _ = cr.fill();
            cloud_path(cr, cx + s * 0.06, cy + s * 0.30, s * 0.80);
            x::set(cr, bg);
            cr.set_line_width(s * 0.07);
            let _ = cr.stroke_preserve();
            x::set(cr, cloud_c);
            let _ = cr.fill();
        }
        Sky::Fog => {
            cloud_path(cr, cx, cy + s * 0.08, s * 0.80);
            x::set(cr, cloud_c.mix(bg, 0.25));
            let _ = cr.fill();
            x::set(cr, cloud_c);
            cr.set_line_width((s * 0.07).max(1.4));
            cr.set_line_cap(cairo::LineCap::Round);
            for (i, k) in [(0.0, 0.40), (1.0, 0.30)] {
                let y0 = cy + s * (0.22 + i * 0.14);
                cr.move_to(cx - s * k, y0);
                cr.line_to(cx + s * k, y0);
            }
            let _ = cr.stroke();
        }
        Sky::Drizzle => {
            celestial(cr, cx - s * 0.20, cy - s * 0.22, s * 0.15);
            cloud_path(cr, cx + s * 0.04, cy + s * 0.16, s * 0.80);
            x::set(cr, bg);
            cr.set_line_width(s * 0.07);
            let _ = cr.stroke_preserve();
            x::set(cr, cloud_c);
            let _ = cr.fill();
            drops(cr, 2, s * 0.16, p.sky);
        }
        Sky::Rain => {
            low(cr);
            drops(cr, 3, s * 0.22, p.blue);
        }
        Sky::Heavy => {
            low(cr);
            drops(cr, 4, s * 0.28, p.blue);
        }
        Sky::Sleet => {
            low(cr);
            drops(cr, 2, s * 0.18, p.blue);
            flakes(cr, 3);
        }
        Sky::Snow => {
            low(cr);
            flakes(cr, 4);
        }
        Sky::Thunder => {
            low(cr);
            // the bolt from inside the cloud down below it, with a gap around it
            let (bx, by) = (cx + s * 0.02, cy - s * 0.02);
            cr.move_to(bx + s * 0.10, by);
            cr.line_to(bx - s * 0.14, by + s * 0.30);
            cr.line_to(bx + s * 0.00, by + s * 0.30);
            cr.line_to(bx - s * 0.08, by + s * 0.52);
            cr.line_to(bx + s * 0.18, by + s * 0.20);
            cr.line_to(bx + s * 0.04, by + s * 0.20);
            cr.line_to(bx + s * 0.12, by);
            cr.close_path();
            x::set(cr, bg);
            cr.set_line_width(s * 0.06);
            let _ = cr.stroke_preserve();
            x::set(cr, p.yellow);
            let _ = cr.fill();
        }
    }
}

// ---------------------------------------------------------------- drawing

fn centered(cr: &cairo::Context, f: &Font, t: &str, cx: f64, cy: f64, c: Rgb) -> f64 {
    let (w, _) = f.measure(cr, t);
    f.draw(cr, t, cx - w / 2.0, cy, c);
    w
}

fn right(cr: &cairo::Context, f: &Font, t: &str, rx: f64, cy: f64, c: Rgb) -> f64 {
    let (w, _) = f.measure(cr, t);
    f.draw(cr, t, rx - w, cy, c);
    w
}

fn draw(xc: &Xc, win: x::x11rb::protocol::xproto::Window, gc: x::x11rb::protocol::xproto::Gcontext, st: &mut St, k: &Kit) -> Res<()> {
    let surf = x::new_surface(st.w, st.h);
    st.hits.clear();
    st.drift = st.tab == Tab::Nakaiy && !x::still() && !dusk_core::gamma::saver_on();
    {
        let cr = cairo::Context::new(&surf)?;
        draw_panel(&cr, st, k);
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn twelve_hour(cfg: &Config) -> bool {
    let f = &cfg.bar.clock_format;
    f.contains("%I") || f.contains("%p") || f.contains("%r") || f.contains("%l")
}

fn hm(t: NaiveTime, twelve: bool) -> String {
    if twelve {
        t.format("%-I:%M %p").to_string()
    } else {
        t.format("%H:%M").to_string()
    }
}

/// "today", "tomorrow", "in 3 days", "2 weeks ago"…
fn relative(d: NaiveDate, today: NaiveDate) -> String {
    let n = (d - today).num_days();
    let (a, past) = (n.unsigned_abs(), n < 0);
    let span = match a {
        0 => return "today".into(),
        1 => return if past { "yesterday".into() } else { "tomorrow".into() },
        2..=13 => format!("{a} days"),
        14..=59 => format!("{} weeks", a / 7),
        60..=729 => format!("{} months", a / 30),
        _ => format!("{} years", a / 365),
    };
    if past {
        format!("{span} ago")
    } else {
        format!("in {span}")
    }
}

/// The next picture of the drifting wind; the rest of the panel stays.
fn draw_drift(xc: &Xc, win: x::x11rb::protocol::xproto::Window, gc: x::x11rb::protocol::xproto::Gcontext, st: &St, k: &Kit) -> Res<()> {
    let surf = x::new_surface(GLOBE.w as u16, GLOBE.h as u16);
    let cr = cairo::Context::new(&surf)?;
    cr.translate(-GLOBE.x, -GLOBE.y);
    draw_globe(&cr, st, &k.p);
    drop(cr);
    xc.put_surface(win, gc, &surf, GLOBE.x as i16, GLOBE.y as i16)?;
    xc.conn.flush()?;
    Ok(())
}

fn draw_panel(cr: &cairo::Context, st: &mut St, k: &Kit) {
    let p = &k.p;
    let w = st.w as f64;
    k.frame(cr, w, st.h as f64);
    let now = Local::now();
    let today = now.date_naive();
    let twelve = twelve_hour(&st.cfg);

    // ---- header: the time big, the date under it; the week on the right
    let hm_s = if twelve { now.format("%-I:%M").to_string() } else { now.format("%H:%M").to_string() };
    let tail = if twelve { now.format(":%S %p").to_string() } else { now.format(":%S").to_string() };
    let ty = 34.0;
    let tw = st.f.clock.draw(cr, &hm_s, EDGE, ty, p.text);
    st.f.clock_small.draw(cr, &tail, EDGE + tw + 4.0, ty + 4.0, p.overlay2);
    let left_of_year = {
        let end = NaiveDate::from_ymd_opt(today.year(), 12, 31).unwrap();
        (end - today).num_days()
    };
    st.f.body.draw(cr, &now.format("%A, %-d %B %Y").to_string(), EDGE, 62.0, p.subtext0);
    let wk = format!("Week {}", now.iso_week().week());
    let (ww, _) = st.f.small.measure(cr, &wk);
    let chip = R { x: w - EDGE - ww - 18.0, y: 22.0, w: ww + 18.0, h: 22.0 };
    fill_rounded(cr, chip.x, chip.y, chip.w, chip.h, 11.0, p.surface0);
    st.f.small.draw(cr, &wk, chip.x + 9.0, chip.y + chip.h / 2.0, p.subtext1);
    let days_left = match left_of_year {
        0 => "Last day of the year".to_string(),
        1 => "1 day left this year".to_string(),
        n => format!("{n} days left this year"),
    };
    right(cr, &st.f.small, &days_left, w - EDGE, 62.0, p.overlay2);
    // ---- the tabs, and what's under them
    let ty = HEAD_H;
    let tw = (w - EDGE * 2.0 - 4.0) / ALL_TABS.len() as f64;
    k.tabs(cr, EDGE, ty, w - EDGE * 2.0, &ALL_TABS.map(|t| (t.1, String::new())), ALL_TABS.iter().position(|t| t.0 == st.tab).unwrap_or(0), st.hover);
    for (i, (t, _)) in ALL_TABS.iter().enumerate() {
        st.hits.push((R { x: EDGE + 2.0 + tw * i as f64, y: ty, w: tw, h: TABS }, Act::Tab(*t)));
    }
    let y = ty + TABS + INSET;
    match st.tab {
        Tab::Calendar => {
            draw_month(cr, st, p, y, today);
            draw_weather(cr, st, p, y + CAL_H + GAP, now);
        }
        Tab::Hijri => {
            draw_hijri(cr, st, p, y, today);
            draw_moon(cr, st, k, y + DAYS_H + GAP, now);
        }
        Tab::Nakaiy => {
            draw_nakaiy(cr, st, k, y, today);
            draw_wind(cr, st, k, y + DAYS_H + GAP, now);
        }
    }
    draw_footer(cr, st, k);
}

/// The top of a calendar's card: its name between two round arrows, its own script beside it. A
/// click on the name goes back to today; a dot (`away`) says it isn't shown.
#[allow(clippy::too_many_arguments)]
fn month_head(cr: &cairo::Context, st: &mut St, p: &Palette, hy: f64, ty: f64, title: &str, own: Option<&str>, away: bool) {
    let w = st.w as f64;
    let (cx0, cw) = (INSET, w - INSET * 2.0);
    let left = R { x: cx0 + 10.0, y: hy - 13.0, w: 26.0, h: 26.0 };
    let rgt = R { x: cx0 + cw - 36.0, y: hy - 13.0, w: 26.0, h: 26.0 };
    let mid = R { x: cx0 + 40.0, y: hy - 18.0, w: cw - 80.0, h: 36.0 };
    for (r, g, act) in [(left, "\u{f0141}", Act::Month(-1)), (rgt, "\u{f0142}", Act::Month(1))] {
        let hot = st.hover == Some(st.hits.len());
        fill_rounded(cr, r.x, r.y, r.w, r.h, 13.0, if hot { p.surface1 } else { p.surface0 });
        centered(cr, &st.f.body, g, r.x + r.w / 2.0, r.y + r.h / 2.0, if hot { p.text } else { p.subtext0 });
        st.hits.push((r, act));
    }
    let hot = st.hover == Some(st.hits.len());
    let own_w = own.map_or(0.0, |o| 10.0 + st.f.own.measure(cr, o).0);
    let x0 = (w - st.f.bold.measure(cr, title).0 - own_w) / 2.0;
    let tw = st.f.bold.draw(cr, title, x0, ty, if hot { p.accent } else { p.text });
    if let Some(o) = own {
        // Faruma's letters sit high in their line
        let low = if st.tab == Tab::Nakaiy { 1.75 } else { 0.0 };
        st.f.own.draw(cr, o, x0 + tw + 10.0, ty + low, p.overlay2);
    }
    if away {
        // a dot: today isn't here, click to come back
        x::set(cr, p.accent);
        cr.new_sub_path();
        cr.arc(x0 + tw + own_w + 8.0, ty, 2.5, 0.0, TAU);
        let _ = cr.fill();
    }
    st.hits.push((mid, Act::Today));
}

/// Mo … Su from `gx`, `cw` each, and what the column before them holds.
fn day_names(cr: &cairo::Context, st: &St, p: &Palette, (gx, cw, cy): (f64, f64, f64), before: &str) {
    centered(cr, &st.f.small, before, (INSET + 8.0 + gx) / 2.0, cy, p.overlay2);
    for (i, d) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        centered(cr, &st.f.small, d, gx + cw * (i as f64 + 0.5), cy, p.overlay2);
    }
}

/// The month in all three calendars: under each day its Hijri day, then a line for its nakaiy.
fn draw_month(cr: &cairo::Context, st: &mut St, p: &Palette, y: f64, today: NaiveDate) {
    let w = st.w as f64;
    let cal = R { x: INSET, y, w: w - INSET * 2.0, h: CAL_H };
    fill_rounded(cr, cal.x, cal.y, cal.w, cal.h, RAD, st.card);
    let sel = st.cal;
    let shift = st.shift();
    let hy = y + 26.0;
    let away = (sel.year(), sel.month()) != (today.year(), today.month());
    month_head(cr, st, p, hy, y + 18.0, &sel.format("%B %Y").to_string(), None, away);
    centered(cr, &st.f.small, &hijri_months(sel, shift), w / 2.0, y + 36.0, p.overlay2);

    // week numbers on the left, then Mo … Su
    let wkw = 26.0;
    let gx = cal.x + 8.0 + wkw;
    let cw = (cal.w - 16.0 - wkw) / 7.0;
    let dy = y + 58.0;
    day_names(cr, st, p, (gx, cw, dy), "wk");
    let start = grid_start(sel);
    let lit_span = nakaiy(sel);
    let cur_hover = st.hover;
    for r in 0..6 {
        let row_y = y + 70.0 + CELL_H * r as f64;
        let first = start + CDuration::days(r * 7);
        let in_this_week = (0..7).any(|c| first + CDuration::days(c) == today);
        centered(cr, &st.f.small, &first.iso_week().week().to_string(), cal.x + 8.0 + wkw / 2.0, row_y + 17.0, if in_this_week { p.accent.mix(p.overlay2, 0.4) } else { p.overlay2 });
        for c in 0..7 {
            let d = first + CDuration::days(c);
            let cell = R { x: gx + cw * c as f64, y: row_y, w: cw, h: CELL_H };
            let in_month = d.month() == sel.month();
            let hovered = cur_hover == Some(st.hits.len());
            let cx = cell.x + cell.w / 2.0;
            // the day, and its Hijri day under it
            let (mut fg, mut under) = (if !in_month { p.overlay0 } else if c >= 5 { p.subtext0 } else { p.text }, if in_month { p.overlay2 } else { p.overlay0 });
            let hd = hijri(d, shift);
            let new_month = hd.is_some_and(|h| h.day == 1);
            if new_month && in_month {
                under = p.mauve;
            }
            let (bx, bw, bh) = (cx - 19.0, 38.0, 33.0);
            if d == today {
                fill_rounded(cr, bx, row_y, bw, bh, 8.0, p.accent);
                (fg, under) = (p.crust, p.crust);
            } else if d == sel {
                fill_rounded(cr, bx, row_y, bw, bh, 8.0, p.surface0);
                (fg, under) = (p.text, if new_month { p.mauve } else { p.subtext0 });
                // the keyboard's day
                x::set(cr, p.accent.mix(p.base, 0.35));
                cr.set_line_width(1.5);
                x::rounded(cr, bx + 0.75, row_y + 0.75, bw - 1.5, bh - 1.5, 7.25);
                let _ = cr.stroke();
            } else if hovered {
                fill_rounded(cr, bx, row_y, bw, bh, 8.0, p.surface0.mix(st.card, 0.4));
            }
            let f = if d == today || d == sel { &st.f.bold } else { &st.f.body };
            centered(cr, f, &d.day().to_string(), cx, row_y + 10.0, fg);
            if let Some(h) = hd {
                let (f, t) = if new_month { (&st.f.small_bold, format!("1 {}", HIJRI_SHORT[h.month])) } else { (&st.f.small, h.day.to_string()) };
                centered(cr, f, &t, cx, row_y + 24.0, under);
            }
            // its nakaiy: a line in the colour of the monsoon, bright for the one the lit day is in
            let span = nakaiy(d);
            let own = season(p, span);
            let (x0, x1) = (cell.x.round() + if d == span.first { 2.0 } else { 0.0 }, (cell.x + cw).round());
            x::set(cr, if span == lit_span { own } else { own.mix(st.card, 0.6) });
            cr.rectangle(x0, row_y + 35.0, x1 - x0, 2.0);
            let _ = cr.fill();
            st.hits.push((cell, Act::Day(d)));
        }
    }
    draw_lit_day(cr, st, p, y + 314.0, today);
}

fn draw_weather(cr: &cairo::Context, st: &mut St, p: &Palette, y: f64, now: DateTime<Local>) {
    let (w, today, twelve) = (st.w as f64, now.date_naive(), twelve_hour(&st.cfg));
    let wr = R { x: INSET, y, w: w - INSET * 2.0, h: WX_H };
    fill_rounded(cr, wr.x, wr.y, wr.w, wr.h, RAD, st.card);
    let wx = match &st.weather {
        Some(Some(wx)) => wx.clone(),
        other => {
            let (cx, cy) = (w / 2.0, wr.y + wr.h / 2.0);
            sky_icon(cr, p, Sky::Partly, false, cx, cy - 34.0, 52.0, st.card);
            let (a, b) = if other.is_none() || st.loading { ("Getting the weather…", "") } else { ("No weather right now", "Are you online? Press r to try again.") };
            centered(cr, &st.f.bold, a, cx, cy + 14.0, p.subtext1);
            if !b.is_empty() {
                centered(cr, &st.f.small, b, cx, cy + 34.0, p.overlay2);
            }
            return;
        }
    };
    // where, and how old
    let top = y + 18.0;
    let place = if wx.place.is_empty() { "Weather".to_string() } else { wx.place.clone() };
    st.f.small.draw(cr, &format!("\u{f034e} {place}"), wr.x + 14.0, top, p.overlay2);
    let age = if st.loading {
        "updating…".to_string()
    } else if wx.age == 0 {
        "just now".to_string()
    } else if wx.age < 60 {
        format!("{} min ago", wx.age)
    } else {
        format!("{} h ago", wx.age / 60)
    };
    let age = if wx.stale { format!("offline · {age}") } else { age };
    let age_t = format!("{age}  \u{f0450}");
    let (aw, _) = st.f.small.measure(cr, &age_t);
    let ar = R { x: wr.x + wr.w - 14.0 - aw - 8.0, y: top - 10.0, w: aw + 12.0, h: 20.0 };
    let age_hot = st.hover == Some(st.hits.len());
    if age_hot {
        fill_rounded(cr, ar.x, ar.y, ar.w, ar.h, 10.0, p.surface0);
    }
    right(cr, &st.f.small, &age_t, wr.x + wr.w - 16.0, top, if wx.stale { p.peach } else if age_hot { p.text } else { p.overlay2 });
    st.hits.push((ar, Act::Refresh));

    // now: the picture in a soft circle, the temperature, what it's like
    let (icx, icy, icr) = (wr.x + 46.0, y + 66.0, 32.0);
    let tint = match wx.sky {
        Sky::Clear | Sky::Partly if !wx.night => p.yellow,
        Sky::Clear | Sky::Partly => p.lavender,
        Sky::Rain | Sky::Heavy | Sky::Drizzle => p.blue,
        Sky::Thunder => p.yellow,
        Sky::Snow | Sky::Sleet => p.sky,
        _ => p.overlay2,
    };
    let circle = tint.mix(st.card, 0.86);
    x::set(cr, circle);
    cr.arc(icx, icy, icr, 0.0, TAU);
    let _ = cr.fill();
    sky_icon(cr, p, wx.sky, wx.night, icx, icy, 40.0, circle);
    let tx = wr.x + 92.0;
    let tw = st.f.temp.draw(cr, &format!("{}°", wx.temp), tx, y + 52.0, p.text);
    st.f.small.draw(cr, &wx.deg[wx.deg.len() - 1..], tx + tw + 2.0, y + 46.0, p.overlay2);
    st.f.body.draw_clipped(cr, &wx.desc, tx, y + 76.0, wr.w - 104.0, p.subtext0);
    let mut extra = format!("Feels like {}°", wx.feels);
    if let Some(d) = wx.days.first() {
        extra.push_str(&format!(" · \u{f005d}{}° \u{f0045}{}°", d.hi, d.lo));
    }
    st.f.small.draw_clipped(cr, &extra, tx, y + 95.0, wr.w - 104.0, p.overlay2);

    // the little facts, as chips: wind, humidity, rain, sun
    let rain_now = wx.hours.first().map(|h| h.rain).unwrap_or(0);
    let mut facts: Vec<(String, Rgb)> = vec![(format!("\u{f059d} {}", wx.wind), p.teal), (format!("\u{f058e} {}", wx.humidity), p.sky), (format!("\u{f054b} {rain_now} %"), p.blue)];
    let sun_fact = match (wx.sunrise, wx.sunset) {
        (Some(r), Some(s)) => {
            let t = now.time();
            // the next one: sunrise (arrow up) before it, sunset after it
            if t < r || t >= s {
                Some(format!("\u{f059b} {}", hm(r, twelve)))
            } else {
                Some(format!("\u{f059c} {}", hm(s, twelve)))
            }
        }
        _ => None,
    };
    if let Some(s) = sun_fact {
        facts.push((s, p.peach));
    }
    let fy = y + 122.0;
    let mut fx = wr.x + 12.0;
    let fw: Vec<f64> = facts.iter().map(|(t, _)| st.f.small.measure(cr, t).0 + 16.0).collect();
    let spare = (wr.w - 24.0 - fw.iter().sum::<f64>()) / (facts.len().max(2) - 1) as f64;
    for ((t, c), cw) in facts.iter().zip(&fw) {
        fill_rounded(cr, fx, fy - 11.0, *cw, 22.0, 11.0, p.base);
        let (glyph, rest) = t.split_at(t.char_indices().nth(1).map(|(i, _)| i).unwrap_or(t.len()));
        let gw = st.f.icon.draw(cr, glyph, fx + 8.0, fy, *c);
        st.f.small.draw(cr, rest, fx + 8.0 + gw, fy, p.subtext1);
        fx += cw + spare.max(6.0);
    }

    // the next hours: a cell each
    let hy0 = y + 144.0;
    let n = wx.hours.len().max(1) as f64;
    let hgap = 6.0;
    let hw = (wr.w - 24.0 - hgap * (n - 1.0)) / n;
    for (i, h) in wx.hours.iter().enumerate() {
        let x0 = wr.x + 12.0 + (hw + hgap) * i as f64;
        fill_rounded(cr, x0, hy0, hw, 82.0, RAD - 4.0, p.base);
        let cx = x0 + hw / 2.0;
        let label = if twelve { NaiveTime::parse_from_str(&h.label, "%H:%M").map(|t| t.format("%-I %p").to_string()).unwrap_or(h.label.clone()) } else { h.label.clone() };
        centered(cr, &st.f.small, &label, cx, hy0 + 12.0, p.overlay2);
        sky_icon(cr, p, h.sky, h.night, cx, hy0 + 35.0, 24.0, p.base);
        centered(cr, &st.f.bold, &format!("{}°", h.temp), cx, hy0 + 58.0, p.text);
        let rc = if h.rain >= 50 { p.blue } else if h.rain >= 20 { p.sky.mix(p.overlay2, 0.4) } else { p.overlay2 };
        centered(cr, &st.f.small, &format!("\u{f058c} {} %", h.rain), cx, hy0 + 73.0, rc);
    }

    // the days: name, picture, rain, and the range as a bar on a shared scale
    let dy0 = hy0 + 82.0 + 14.0;
    let lo = wx.days.iter().map(|d| d.lo).min().unwrap_or(0);
    let hi = wx.days.iter().map(|d| d.hi).max().unwrap_or(1).max(lo + 1);
    for (i, d) in wx.days.iter().enumerate() {
        let ry = dy0 + 26.0 * i as f64 + 10.0;
        let name = match (d.date - today).num_days() {
            0 => "Today".to_string(),
            1 => "Tomorrow".to_string(),
            _ => d.date.format("%A").to_string(),
        };
        st.f.body.draw(cr, &name, wr.x + 16.0, ry, if i == 0 { p.text } else { p.subtext1 });
        sky_icon(cr, p, d.sky, false, wr.x + 112.0, ry, 22.0, st.card);
        let rc = if d.rain >= 50 { p.blue } else { p.overlay2 };
        st.f.small.draw(cr, &format!("\u{f058c}{} %", d.rain), wr.x + 132.0, ry, rc);
        // the range
        let (bx0, bx1) = (wr.x + 220.0, wr.x + wr.w - 50.0);
        right(cr, &st.f.small, &format!("{}°", d.lo), bx0 - 6.0, ry, p.overlay2);
        st.f.small.draw(cr, &format!("{}°", d.hi), bx1 + 6.0, ry, p.text);
        fill_rounded(cr, bx0, ry - 2.5, bx1 - bx0, 5.0, 2.5, p.surface0);
        let k = |t: i32| bx0 + (bx1 - bx0) * (t - lo) as f64 / (hi - lo) as f64;
        let (a, b) = (k(d.lo), k(d.hi).max(k(d.lo) + 6.0));
        let g = cairo::LinearGradient::new(bx0, 0.0, bx1, 0.0);
        let stop = |o: f64, c: Rgb| g.add_color_stop_rgb(o, c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0);
        stop(0.0, p.sky);
        stop(0.5, p.yellow);
        stop(1.0, p.peach);
        x::rounded(cr, a, ry - 2.5, b - a, 5.0, 2.5);
        let _ = cr.set_source(&g);
        let _ = cr.fill();
        if i == 0 {
            // a dot for now
            let nx = k(wx.temp.clamp(d.lo, d.hi));
            x::set(cr, p.text);
            cr.arc(nx, ry, 3.5, 0.0, TAU);
            let _ = cr.fill();
            x::set(cr, st.card);
            cr.set_line_width(1.5);
            cr.arc(nx, ry, 3.5, 0.0, TAU);
            let _ = cr.stroke();
        }
    }
}

/// "Jumada al-Thani – Rajab 1448": the Hijri months in this month ("" outside the table).
fn hijri_months(d: NaiveDate, shift: i64) -> String {
    let first = d.with_day(1).unwrap_or(d);
    let (Some(a), Some(b)) = (hijri(first, shift), hijri(add_months(first, 1) - CDuration::days(1), shift)) else { return String::new() };
    let (am, bm) = (HIJRI_MONTHS[a.month], HIJRI_MONTHS[b.month]);
    if a.year == b.year {
        format!("{am} – {bm} {}", b.year)
    } else {
        format!("{am} {} – {bm} {}", a.year, b.year)
    }
}

/// What the lit day is, in all three calendars, under a line at `y`.
fn draw_lit_day(cr: &cairo::Context, st: &St, p: &Palette, y: f64, today: NaiveDate) {
    let (sel, rx) = (st.cal, st.w as f64 - EDGE);
    x::set(cr, p.surface0);
    cr.rectangle(EDGE, y, rx - EDGE, 1.0);
    let _ = cr.fill();
    let (a, b) = (y + 16.0, y + 35.0);
    let ww = st.f.small.draw(cr, &sel.format("%A %-d %B").to_string(), EDGE, a, p.subtext1);
    st.f.small.draw(cr, &format!(" · {}", relative(sel, today)), EDGE + ww, a, if sel == today { p.accent } else { p.overlay2 });
    right(cr, &st.f.small, &format!("day {} of {}", sel.ordinal(), if sel.leap_year() { 366 } else { 365 }), rx, a, p.overlay2);
    if let Some(h) = hijri(sel, st.shift()) {
        st.f.small.draw(cr, &format!("{} {} {}", h.day, HIJRI_MONTHS[h.month], h.year), EDGE, b, p.subtext1);
    }
    let span = nakaiy(sel);
    let dw = right(cr, &st.f.small, &format!(" · day {} of {}", span.day(sel), span.len), rx, b, p.overlay2);
    right(cr, &st.f.small, NAKAIY[span.i].name, rx - dw, b, p.subtext1);
}

/// The days of a Hijri month or a nakaiy, a week a row from `y`; before each, the date it starts on
/// or the week's number.
fn draw_days(cr: &cairo::Context, st: &mut St, p: &Palette, y: f64, (first, len): (NaiveDate, i64), today: NaiveDate) {
    let band = (st.tab == Tab::Nakaiy).then(|| season(p, nakaiy(first)).mix(st.card, 0.86));
    let (gutter, rows, before) = if band.is_some() { (26.0, 3, "wk") } else { (44.0, 6, "from") };
    let gx = INSET + 8.0 + gutter;
    let cw = (st.w as f64 - gx - INSET - 8.0) / 7.0;
    day_names(cr, st, p, (gx, cw, y - 14.0), before);
    let monday = first - CDuration::days(first.weekday().num_days_from_monday() as i64);
    let (sel, shift, cur_hover) = (st.cal, st.shift(), st.hover);
    for r in 0..rows {
        let cy = y + ROW_H * (r as f64 + 0.5);
        let week = monday + CDuration::days(r * 7);
        let this_week = (week..week + CDuration::days(7)).contains(&today);
        let label = if band.is_some() { week.iso_week().week().to_string() } else { week.format("%-d %b").to_string() };
        if let Some(c) = band {
            let from = (first - week).num_days().clamp(0, 7);
            let to = (first - week).num_days() + len;
            if to > from {
                fill_rounded(cr, gx + cw * from as f64 + 4.0, cy - 13.5, cw * (to.min(7) - from) as f64 - 8.0, 27.0, 13.5, c);
            }
        }
        centered(cr, &st.f.small, &label, gx - gutter / 2.0, cy, if this_week { p.accent.mix(p.overlay2, 0.4) } else { p.overlay2 });
        for c in 0..7 {
            let d = week + CDuration::days(c);
            let cx = gx + cw * (c as f64 + 0.5);
            let inside = (0..len).contains(&(d - first).num_days());
            let mut fg = if !inside { p.overlay0 } else if c >= 5 { p.subtext0 } else { p.text };
            let circle = |c: Rgb| {
                x::set(cr, c);
                cr.new_sub_path();
                cr.arc(cx, cy, 13.5, 0.0, TAU);
                let _ = cr.fill();
            };
            if d == today {
                circle(p.accent);
                fg = p.crust;
            } else if d == sel {
                circle(p.surface0);
                fg = p.text;
            } else if cur_hover == Some(st.hits.len()) {
                circle(p.surface0.mix(st.card, 0.4));
            }
            if d == sel {
                // the keyboard's day: a ring, outside the filled circle when it's today
                x::set(cr, p.accent.mix(p.base, if d == today { 0.0 } else { 0.35 }));
                cr.set_line_width(1.5);
                cr.new_sub_path();
                cr.arc(cx, cy, if d == today { 16.5 } else { 13.5 }, 0.0, TAU);
                let _ = cr.stroke();
            }
            let day = if band.is_some() { Some(d.day() as i64) } else { hijri(d, shift).map(|h| h.day) };
            if let Some(n) = day {
                centered(cr, if d == today || d == sel { &st.f.bold } else { &st.f.body }, &n.to_string(), cx, cy, fg);
            }
            st.hits.push((R { x: cx - cw / 2.0, y: cy - ROW_H / 2.0, w: cw, h: ROW_H }, Act::Day(d)));
        }
    }
}

fn draw_hijri(cr: &cairo::Context, st: &mut St, p: &Palette, y: f64, today: NaiveDate) {
    let w = st.w as f64;
    fill_rounded(cr, INSET, y, w - INSET * 2.0, DAYS_H, RAD, st.card);
    let hy = y + 22.0;
    let Some((h, month)) = hijri(st.cal, st.shift()).zip(hijri_month(st.cal, st.shift())) else {
        month_head(cr, st, p, hy, hy, &st.cal.format("%B %Y").to_string(), None, true);
        centered(cr, &st.f.bold, "No Hijri dates here", w / 2.0, y + 140.0, p.subtext1);
        centered(cr, &st.f.small, "Dusk knows them from 1979 to 2077. t goes back.", w / 2.0, y + 160.0, p.overlay2);
        return draw_lit_day(cr, st, p, y + 259.0, today);
    };
    let away = !(0..month.1).contains(&(today - month.0).num_days());
    month_head(cr, st, p, hy, hy, &format!("{} {}", HIJRI_MONTHS[h.month], h.year), Some(HIJRI_ARABIC[h.month]), away);
    draw_days(cr, st, p, y + 66.0, month, today);
    draw_lit_day(cr, st, p, y + 259.0, today);
}

fn season(p: &Palette, s: Span) -> Rgb {
    if s.iruvai() { p.yellow } else { p.teal }
}

/// The nakaiy: its days, what to expect, and its place among all 27.
fn draw_nakaiy(cr: &cairo::Context, st: &mut St, k: &Kit, y: f64, today: NaiveDate) {
    let (p, w, span) = (&k.p, st.w as f64, nakaiy(st.cal));
    let n = &NAKAIY[span.i];
    fill_rounded(cr, INSET, y, w - INSET * 2.0, DAYS_H, RAD, st.card);
    let hy = y + 22.0;
    month_head(cr, st, p, hy, hy, n.name, Some(n.dhivehi), nakaiy(today) != span);
    draw_days(cr, st, p, y + 66.0, (span.first, span.len), today);
    k.caption(cr, EDGE, y + 175.0, "What to expect");
    for (i, t) in n.expect.iter().enumerate() {
        st.f.body.draw(cr, t, EDGE, y + 191.0 + 16.0 * i as f64, p.subtext1);
    }

    // the year of nakaiy from Mula on, this one bright, and where today is
    let mut year = vec![span];
    while year[0].i > 0 {
        year.insert(0, nakaiy(year[0].first - CDuration::days(1)));
    }
    while year.len() < 27 {
        let last = year[year.len() - 1];
        year.push(nakaiy(last.first + CDuration::days(last.len)));
    }
    let start = year[0].first;
    let px = (w - EDGE * 2.0) / year.iter().map(|s| s.len).sum::<i64>() as f64;
    let at = |d: NaiveDate| EDGE + (d - start).num_days() as f64 * px;
    for s in &year {
        let c = season(p, *s);
        fill_rounded(cr, at(s.first), y + 222.0, s.len as f64 * px - 1.5, 8.0, 2.0, if *s == span { c } else { c.mix(st.card, 0.6) });
    }
    if (start..year[26].first + CDuration::days(year[26].len)).contains(&today) {
        fill_rounded(cr, at(today), y + 218.0, 2.0, 16.0, 1.0, p.text);
    }
    for (iruvai, t, x) in [(true, "Iruvai, north-east", EDGE), (false, "Hulhangu, south-west monsoon", at(year[9].first) + 4.0)] {
        let this = iruvai == span.iruvai();
        let f = if this { &st.f.small_bold } else { &st.f.small };
        f.draw(cr, t, x, y + 244.0, if this { season(p, span) } else { p.overlay2 });
    }
    draw_lit_day(cr, st, p, y + 259.0, today);
}

/// The Earth over the Indian Ocean with its night, kept for the minute it shows, and the wind on it.
struct GlobeCard {
    of: (NaiveDate, u32),
    earth: cairo::ImageSurface,
    wind: Monsoon,
    colour: Rgb,
    maldives: (f64, f64),
}

fn draw_wind(cr: &cairo::Context, st: &mut St, k: &Kit, y: f64, now: DateTime<Local>) {
    let (p, w, span) = (&k.p, st.w as f64, nakaiy(st.cal));
    let n = &NAKAIY[span.i];
    // the last one before Iruvai has its wind already
    let north_east = span.iruvai() || span.i == 26;
    fill_rounded(cr, INSET, y, w - INSET * 2.0, st.h as f64 - FOOT - 4.0 - y, RAD, st.card);
    k.caption(cr, EDGE, y + 20.0, "The wind");
    right(cr, &st.f.small_bold, if north_east { "from the north-east" } else { "from the west" }, w - EDGE, y + 20.0, season(p, span));

    let of = (st.cal, now.hour() * 60 + now.minute());
    if st.globe.as_ref().is_none_or(|g| g.of != of) {
        let earth = x::new_surface(GLOBE.w as u16, GLOBE.h as u16);
        let globe = Globe::over_maldives((GLOBE.x + GLOBE.w / 2.0, GLOBE.y + GLOBE.h / 2.0, 142.0));
        if let Ok(cr) = cairo::Context::new(&earth) {
            cr.translate(-GLOBE.x, -GLOBE.y);
            x::set(&cr, st.card);
            let _ = cr.paint();
            globe.draw(&cr, p, st.card, moment(st.cal, now));
            globe.equator(&cr, p.text);
        }
        st.globe = Some(GlobeCard { of, earth, wind: Monsoon::new(&globe, north_east, n.wind), colour: season(p, span), maldives: globe.place(4.2, 73.5) });
    }
    draw_globe(cr, st, p);

    let force = match n.wind {
        Wind::Light => "light",
        Wind::Moderate => "moderate",
        Wind::Strong => "strong",
    };
    let words = if north_east { format!("Dry, {force} wind down from Asia.") } else { format!("Wet, {force} wind off the open ocean.") };
    st.f.body.draw(cr, &words, EDGE, y + 343.0, p.subtext1);
    st.f.small.draw(cr, &format!("What {} usually brings, not a forecast.", n.name), EDGE, y + 363.0, p.overlay2);
}

fn draw_globe(cr: &cairo::Context, st: &St, p: &Palette) {
    let Some(g) = &st.globe else { return };
    let _ = cr.set_source_surface(&g.earth, GLOBE.x, GLOBE.y);
    let _ = cr.paint();
    g.wind.draw(cr, g.colour, st.drift.then(|| st.since.elapsed().as_secs_f64()));
    let (x, y) = g.maldives;
    for (r, c) in [(7.0, p.base), (3.5, p.text)] {
        x::set(cr, c);
        cr.new_sub_path();
        cr.arc(x, y, r, 0.0, TAU);
        let _ = cr.fill();
    }
    fill_rounded(cr, x + 11.0, y - 9.0, 60.0, 18.0, 5.0, p.base);
    centered(cr, &st.f.small, "Maldives", x + 41.0, y, p.text);
}

/// The time of day it is now, on another day: for the sun and the moon.
fn moment(d: NaiveDate, now: DateTime<Local>) -> f64 {
    let t = d.and_time(now.time());
    sky::days(t.and_local_timezone(Local).earliest().map_or(t.and_utc().timestamp(), |t| t.timestamp()))
}

/// The moon on the lit day, and the whole month round the Earth.
fn draw_moon(cr: &cairo::Context, st: &St, k: &Kit, y: f64, now: DateTime<Local>) {
    let (p, w, d, today) = (&k.p, st.w as f64, st.cal, now.date_naive());
    fill_rounded(cr, INSET, y, w - INSET * 2.0, st.h as f64 - FOOT - 4.0 - y, RAD, st.card);
    let t = moment(d, now);
    let e = sky::elongation(t);
    // outside the Hijri table: the 29 days from this one
    let month = hijri_month(d, st.shift());
    let (first, len) = month.unwrap_or((d, 29));
    let day = month.map(|_| format!("day {} of {len}", (d - first).num_days() + 1)).unwrap_or_default();
    k.caption_right(cr, w, y + 20.0, "The moon", &day);

    sky::moon(cr, 56.0, y + 76.0, 36.0, e);
    let tx = 110.0;
    let nw = st.f.title.draw(cr, sky::phase_name(e), tx, y + 56.0, p.text);
    st.f.small.draw(cr, &format!("{} % lit", (sky::lit(e) * 100.0 + 0.05) as i64), tx + nw + 10.0, y + 57.0, p.overlay2);
    let on = |t: f64| DateTime::from_timestamp(sky::unix(t), 0).map_or(d, |t| t.with_timezone(&Local).date_naive());
    let word = |d: NaiveDate| match (d - today).num_days() {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        _ => d.format("%-d %B").to_string(),
    };
    let (full, new) = (on(sky::next(t, 180.0)), on(sky::next(t, 0.0)));
    let line = if full <= new { format!("Full moon {} · new {}", word(full), word(new)) } else { format!("New moon {} · full {}", word(new), word(full)) };
    st.f.small.draw(cr, &line, tx, y + 77.0, p.subtext1);
    let next = first + CDuration::days(len);
    if let Some(h) = month.and_then(|_| hijri(next, st.shift())) {
        st.f.small.draw(cr, &format!("{} starts about {}", HIJRI_MONTHS[h.month], next.format("%-d %B")), tx, y + 95.0, p.overlay2);
    }

    // the month from above the north pole, sunlight from the left
    let (cx, cy, r) = (196.0, y + 248.0, 112.0);
    x::set(cr, p.surface1);
    cr.set_line_width(1.0);
    cr.new_sub_path();
    cr.arc(cx, cy, r, 0.0, TAU);
    let _ = cr.stroke();
    x::set(cr, p.yellow);
    cr.new_sub_path();
    cr.arc(38.0, cy, 13.0, 0.0, TAU);
    let _ = cr.fill();
    x::set(cr, p.yellow.mix(st.card, 0.6));
    for dy in [-9.0, 0.0, 9.0] {
        cr.rectangle(57.0, cy + dy - 0.5, 12.0, 1.0);
    }
    let _ = cr.fill();
    let around = |e: f64| {
        let a = (180.0 + e).to_radians();
        (cx + r * a.cos(), cy - r * a.sin())
    };
    for i in 0..len {
        let other = first + CDuration::days(i);
        if other != d {
            let e = sky::elongation(moment(other, now));
            let (mx, my) = around(e);
            sky::moon(cr, mx, my, 6.5, e);
        }
    }
    let (mx, my) = around(e);
    x::set(cr, st.card);
    cr.new_sub_path();
    cr.arc(mx, my, 15.0, 0.0, TAU);
    let _ = cr.fill();
    sky::moon(cr, mx, my, 10.0, e);
    x::set(cr, p.accent);
    cr.set_line_width(1.5);
    cr.new_sub_path();
    cr.arc(mx, my, 13.5, 0.0, TAU);
    let _ = cr.stroke();
    for (t, x, y) in [("sun", 38.0, cy + 24.0), ("new", cx - r + 24.0, cy), ("full", cx + r - 32.0, cy), ("first quarter", cx, cy + r - 29.0), ("last quarter", cx, cy - r + 29.0)] {
        centered(cr, &st.f.small, t, x, y, p.overlay2);
    }
    let globe = Globe::from_north(t, (cx, cy, 42.0));
    globe.draw(cr, p, st.card, t);
    // the Maldives
    let (mx, my) = globe.place(4.2, 73.5);
    x::set(cr, p.text);
    cr.new_sub_path();
    cr.arc(mx, my, 3.2, 0.0, TAU);
    let _ = cr.fill();
}

fn draw_footer(cr: &cairo::Context, st: &St, k: &Kit) {
    let (w, h) = (st.w as f64, st.h as f64);
    let today = Local::now().date_naive();
    match &st.note {
        Some(n) => k.foot(cr, w, h, n, if n.starts_with("Copied") { k.p.green } else { k.p.peach }, &[("?", "keys")]),
        None if st.cal == today => k.foot(cr, w, h, "Today", k.p.accent, &[("Tab", st.tab.step(1).1), ("]", "next"), ("⏎", "copy"), ("?", "keys")]),
        None => k.foot(cr, w, h, &st.cal.format("%A %-d").to_string(), k.p.accent, &[("t", "today"), ("]", "next"), ("⏎", "copy"), ("?", "keys")]),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// DUSK_CLOCK_PNG=out.png cargo test -p dusk-pick panels::tests::picture
    /// (uses the cached weather; DUSK_CLOCK_SKIES=1 also draws every kind of sky; DUSK_CLOCK_TAB=nakaiy
    /// DUSK_CLOCK_DAY=2027-02-08 choose what's shown, DUSK_CLOCK_DRIFT=1 has the wind on its way)
    #[test]
    pub(crate) fn picture() {
        let Ok(out) = std::env::var("DUSK_CLOCK_PNG") else { return };
        let cfg = Config::load();
        let cache = dusk_core::config::home().join(".cache/dusk/weather.json");
        let wx = std::fs::read_to_string(cache).ok().and_then(|b| parse_weather(&b, &cfg.panels.units)).map(|w| Weather { age: 12, ..w });
        let day = std::env::var("DUSK_CLOCK_DAY").ok().and_then(|d| d.parse().ok());
        let (w, h) = (W as u16, panel_h() as u16);
        let k = Kit::new(&cfg);
        let mut st = St { card: k.card, cfg: cfg.clone(), f: fonts(&cfg), weather: Some(wx), loading: false, tab: Tab::named(std::env::var("DUSK_CLOCK_TAB").ok().as_deref()), globe: None, drift: std::env::var("DUSK_CLOCK_DRIFT").is_ok(), since: Instant::now(), cal: day.unwrap_or(Local::now().date_naive() + CDuration::days(3)), hover: None, hits: vec![], note: None, w, h };
        let surf = x::new_surface(w, h);
        {
            let cr = cairo::Context::new(&surf).unwrap();
            draw_panel(&cr, &mut st, &k);
        }
        surf.write_to_png(&mut std::fs::File::create(&out).unwrap()).unwrap();
        if std::env::var("DUSK_CLOCK_SKIES").is_ok() {
            let p = cfg.palette();
            let all = [Sky::Clear, Sky::Partly, Sky::Cloudy, Sky::Fog, Sky::Drizzle, Sky::Rain, Sky::Heavy, Sky::Sleet, Sky::Snow, Sky::Thunder];
            let s = x::new_surface(all.len() as u16 * 70, 150);
            let cr = cairo::Context::new(&s).unwrap();
            x::set(&cr, p.mantle);
            let _ = cr.paint();
            for (i, k) in all.iter().enumerate() {
                sky_icon(&cr, &p, *k, false, 35.0 + 70.0 * i as f64, 40.0, 44.0, p.mantle);
                sky_icon(&cr, &p, *k, true, 35.0 + 70.0 * i as f64, 110.0, 24.0, p.mantle);
            }
            drop(cr);
            s.write_to_png(&mut std::fs::File::create(out.replace(".png", "-skies.png")).unwrap()).unwrap();
        }
    }

    #[test]
    fn weather_parse() {
        let j = r#"{"current_condition":[{"temp_C":"29","temp_F":"84","FeelsLikeC":"33","weatherDesc":[{"value":"Partly cloudy"}],"weatherCode":"116","windspeedKmph":"14","windspeedMiles":"9","humidity":"74"}],
          "nearest_area":[{"areaName":[{"value":"Colombo"}]}],
          "weather":[{"date":"2026-12-10","maxtempC":"31","mintempC":"25","astronomy":[{"sunrise":"06:11 AM","sunset":"05:55 PM"}],"hourly":[{"time":"0","tempC":"27","tempF":"81","weatherCode":"113","chanceofrain":"10"},{"time":"1200","tempC":"30","weatherCode":"296","chanceofrain":"80"},{"time":"2100","tempC":"28","tempF":"82","weatherCode":"176","chanceofrain":"40"}]},
                     {"date":"2026-12-11","maxtempC":"30","mintempC":"24","hourly":[{"time":"0","tempC":"27","tempF":"81","weatherCode":"113"},{"time":"300","tempC":"26","tempF":"79","weatherCode":"113"},{"time":"600","tempC":"27","tempF":"81","weatherCode":"116"},{"time":"900","tempC":"29","tempF":"84","weatherCode":"119"}]}]}"#;
        let w = parse_weather(j, "c").unwrap();
        assert_eq!((w.temp, w.feels, w.deg), (29, 33, "°C"));
        assert_eq!(w.desc, "Partly cloudy");
        assert_eq!(w.place, "Colombo");
        assert_eq!(w.sky, Sky::Partly);
        assert_eq!(w.sunset, NaiveTime::from_hms_opt(17, 55, 0));
        assert!(!w.hours.is_empty() && w.hours.len() <= 5);
        assert_eq!(w.days.len(), 2);
        assert_eq!((w.days[0].hi, w.days[0].lo, w.days[0].rain, w.days[0].sky), (31, 25, 80, Sky::Drizzle));
        assert_eq!(parse_weather(j, "f").unwrap().temp, 84);
    }

    #[test]
    fn skies_and_words() {
        assert_eq!(Sky::from_code(266), Sky::Drizzle, "light drizzle");
        assert_eq!(Sky::from_code(389), Sky::Thunder);
        assert_eq!(Sky::from_code(338), Sky::Snow);
        let t = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        assert_eq!(relative(t, t), "today");
        assert_eq!(relative(t + CDuration::days(1), t), "tomorrow");
        assert_eq!(relative(t + CDuration::days(3), t), "in 3 days");
        assert_eq!(relative(t - CDuration::days(21), t), "3 weeks ago");
        assert_eq!(hijri_months(t, 0), "Jumada al-Thani – Rajab 1448");
        assert_eq!(hijri_months(NaiveDate::from_ymd_opt(2027, 6, 1).unwrap(), 0), "Dhu al-Hijja 1448 – Muharram 1449");
        assert_eq!(hijri_months(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap(), 0), "");
    }
}
