//! System monitor (the bar's CPU / memory pill, mod+m): CPU, memory, GPU and network as
//! graphs of the last minute, each with the three apps using most of it. Measures once a
//! second, only while it's open.
//!
//!   h j k l   move between the apps (across the four cards)
//!   x x       end the selected app (asks it to quit; the desktop's own programs can't be)
//!   b ⏎       open btop in the terminal        q Esc   close

use crate::{place, Args};
use dusk_core::monitor::{self, rate, App, Sample, Sampler};
use dusk_core::storage::human;
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, Kit, RowState, FOOT, INSET, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 600.0;
const H: f64 = 600.0;
const GAP: f64 = 8.0;
const CARD_W: f64 = (W - INSET * 2.0 - GAP) / 2.0;
const CARD_H: f64 = (H - TOP - 12.0 - FOOT - GAP) / 2.0;
const GRAPH_Y: f64 = 70.0;
const GRAPH_H: f64 = 60.0;
const APPS_Y: f64 = 140.0;
const APP_H: f64 = 28.0;

const KEYS: &[ui::Keys] = &[
    ("Move", &[("h/l", "left, right box"), ("j/k", "down, up"), ("Tab", "next box"), ("g/G", "first, last")]),
    ("System", &[("x", "quit the app (twice)"), ("b", "open btop")]),
    ("Anywhere", ui::ANYWHERE),
];

/// Seconds of history in the graphs.
const KEEP: usize = 60;

const G_CHIP: &str = "\u{f061a}";
const G_CPU: &str = "\u{f0ee0}";
const G_MEM: &str = "\u{f035b}";
const G_GPU: &str = "\u{f08ae}";
const G_NET: &str = "\u{f06f3}";

enum Msg {
    X(Event),
    Sample(Box<Sample>),
}

#[derive(Default)]
struct Hist {
    cpu: VecDeque<f64>,
    mem: VecDeque<f64>,
    gpu: VecDeque<f64>,
    rx: VecDeque<f64>,
    tx: VecDeque<f64>,
}

fn push(q: &mut VecDeque<f64>, v: f64) {
    if q.len() == KEEP {
        q.pop_front();
    }
    q.push_back(v);
}

struct St {
    s: Option<Sample>,
    h: Hist,
    /// (card 0..4: CPU, memory, GPU, network; row 0..3)
    sel: (usize, usize),
    /// The selected app's name: the highlight follows it as the lists reorder.
    sel_name: Option<String>,
    hover: Option<(usize, usize)>,
    /// The app asked about with x: its card and name.
    armed: Option<(usize, String)>,
    note: Option<(String, bool, Instant)>,
}

fn apps(s: &Sample, card: usize) -> &[App] {
    match card {
        0 => &s.cpu_top,
        1 => &s.mem_top,
        2 => &s.gpu_top,
        _ => &s.net_top,
    }
}

fn card_rect(i: usize) -> (f64, f64) {
    (INSET + (i % 2) as f64 * (CARD_W + GAP), TOP + (i / 2) as f64 * (CARD_H + GAP))
}

fn row_at(x: f64, y: f64) -> Option<(usize, usize)> {
    (0..4).find_map(|i| {
        let (cx, cy) = card_rect(i);
        let ry = y - cy - APPS_Y;
        (x >= cx && x < cx + CARD_W && ry >= 0.0 && ry < APP_H * 3.0).then(|| (i, (ry / APP_H) as usize))
    })
}

fn open_btop(cfg: &Config) {
    let on_path = |b: &str| dusk_core::updates::has(b);
    let tool = if on_path("btop") || !on_path("htop") { "btop" } else { "htop" };
    let _ = std::process::Command::new(&cfg.terminal).args(["-e", tool]).spawn();
}

fn uptime() -> String {
    let s: f64 = std::fs::read_to_string("/proc/uptime").ok().and_then(|t| t.split_whitespace().next()?.parse().ok()).unwrap_or(0.0);
    let m = (s / 60.0) as u64;
    match m {
        0..=59 => format!("up {m} min"),
        60..=1439 => format!("up {} h {} min", m / 60, m % 60),
        _ => format!("up {} days", m / 1440),
    }
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg").ok().and_then(|t| t.split_whitespace().next().map(String::from)).unwrap_or_default()
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let rect = place(&xc, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk monitor")?;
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
    // the measuring: a first look soon, then once a second until the popup goes
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut s = Sampler::new();
            std::thread::sleep(Duration::from_millis(400));
            loop {
                if tx.send(Msg::Sample(Box::new(s.sample()))).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    }
    let mut st = St { s: None, h: Hist::default(), sel: (0, 0), sel_name: None, hover: None, armed: None, note: None };
    let draw = |st: &St| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &k, st)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    draw(&st)?;
    let mut btop = false;
    loop {
        let msg = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let msg = match msg {
            Msg::X(e) => match k.event(&xc, &keymap, e) {
                Some(e) => Msg::X(e),
                None => continue,
            },
            m => m,
        };
        match msg {
            Msg::Sample(s) => {
                push(&mut st.h.cpu, s.cpu);
                push(&mut st.h.mem, if s.mem_total > 0 { s.mem_used as f64 / s.mem_total as f64 * 100.0 } else { 0.0 });
                push(&mut st.h.gpu, s.gpu.unwrap_or(0.0));
                push(&mut st.h.rx, s.rx);
                push(&mut st.h.tx, s.tx);
                st.s = Some(*s);
                follow(&mut st);
                if st.note.as_ref().is_some_and(|n| n.2.elapsed() > Duration::from_secs(5)) {
                    st.note = None;
                }
            }
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let armed = st.armed.take();
                let (c, r) = st.sel;
                match keymap.lookup(e.detail, e.state) {
                    // Esc keeps the app that was about to quit
                    (Key::Escape, _) if armed.is_some() => {}
                    (Key::Escape | Key::Char('q'), _) | (Key::Char('c' | '['), true) => break,
                    (Key::Char('?'), _) => k.open_help(&xc, win, "System", KEYS)?,
                    (Key::Char('b') | Key::Enter, _) => {
                        btop = true;
                        break;
                    }
                    (Key::Char('l') | Key::Right, _) => st.sel = (c | 1, r),
                    (Key::Char('h') | Key::Left, _) => st.sel = (c & 2, r),
                    (Key::Tab, _) => st.sel = ((c + 1) % 4, 0),
                    (Key::Char('j') | Key::Down, _) => st.sel = if r < 2 { (c, r + 1) } else if c < 2 { (c + 2, 0) } else { (c, r) },
                    (Key::Char('k') | Key::Up, _) => st.sel = if r > 0 { (c, r - 1) } else if c >= 2 { (c - 2, 2) } else { (c, r) },
                    (Key::Char('g') | Key::Home, _) => st.sel = (0, 0),
                    (Key::Char('G') | Key::End, _) => st.sel = (3, 2),
                    (Key::Char('x') | Key::Delete, false) => press_end(&mut st, armed),
                    _ => {}
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes
                }
                let armed = st.armed.take();
                if let Some(at) = row_at(x, y) {
                    st.sel = at;
                    // right-click: end it (asks first, like x)
                    if e.detail == 3 {
                        press_end(&mut st, armed);
                    }
                }
            }
            Msg::X(Event::MotionNotify(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                let h = row_at(x, y);
                if h == st.hover {
                    continue;
                }
                st.hover = h;
            }
            _ => continue,
        }
        remember(&mut st);
        draw(&st)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if btop {
        open_btop(cfg);
    }
    Ok(())
}

/// Note which app is under the highlight.
fn remember(st: &mut St) {
    let (c, _) = st.sel;
    let list = st.s.as_ref().map(|s| apps(s, c)).unwrap_or(&[]);
    // a box with fewer apps: its last one
    let r = st.sel.1.min(list.len().saturating_sub(1));
    st.sel_name = list.get(r).map(|a| a.name.clone());
    if !list.is_empty() {
        st.sel.1 = r;
    }
}

/// After a new sample: keep the highlight on the same app if it's still in the top three.
fn follow(st: &mut St) {
    let (c, _) = st.sel;
    let want = st.armed.as_ref().filter(|a| a.0 == c).map(|a| a.1.clone()).or(st.sel_name.clone());
    if let Some(r) = want.and_then(|n| st.s.as_ref().and_then(|s| apps(s, c).iter().position(|a| a.name == n))) {
        st.sel.1 = r;
    }
}

/// x on an app: the first press asks, the second asks the app to quit.
fn press_end(st: &mut St, armed: Option<(usize, String)>) {
    let (c, r) = st.sel;
    let Some(app) = st.s.as_ref().and_then(|s| apps(s, c).get(r)).cloned() else { return };
    if monitor::essential(&app.name) {
        st.note = Some((format!("{} is part of the desktop: it stays", app.name), true, Instant::now()));
        return;
    }
    if armed.as_ref() != Some(&(c, app.name.clone())) {
        st.armed = Some((c, app.name));
        return;
    }
    let n = monitor::end(&app);
    st.note = Some(if n > 0 { (format!("Asked {} to quit", app.name), false, Instant::now()) } else { (format!("Couldn't end {}: it isn't yours", app.name), true, Instant::now()) });
}

/// A graph of `vals` (newest on the right) scaled to `max`, filled in a tint of `c`.
fn graph(cr: &cairo::Context, p: &Palette, (x0, y0, w, h): (f64, f64, f64, f64), vals: &VecDeque<f64>, max: f64, c: Rgb, fill: bool) {
    if vals.is_empty() {
        return;
    }
    let step = w / (KEEP - 1) as f64;
    let start = x0 + w - step * (vals.len() - 1) as f64;
    let pt = |i: usize, v: f64| (start + step * i as f64, y0 + h - (v / max).clamp(0.0, 1.0) * (h - 2.0) - 1.0);
    cr.new_path();
    for (i, v) in vals.iter().enumerate() {
        let (x, y) = pt(i, *v);
        if i == 0 {
            cr.move_to(x, y);
        } else {
            cr.line_to(x, y);
        }
    }
    if fill {
        let path = cr.copy_path().ok();
        cr.line_to(x0 + w, y0 + h);
        cr.line_to(start, y0 + h);
        cr.close_path();
        x::set(cr, c.mix(p.base, 0.78));
        let _ = cr.fill();
        if let Some(pa) = path {
            cr.append_path(&pa);
        }
    }
    x::set(cr, c);
    cr.set_line_width(1.5);
    cr.set_line_join(cairo::LineJoin::Round);
    let _ = cr.stroke();
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    k.head(cr, W, G_CHIP, p.accent, "System", &format!("{} · every second", uptime()), "");

    // ---- four boxes, outlined; the one you're in has its own colour as its edge
    let s = st.s.as_ref();
    let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    for i in 0..4 {
        let (x0, y0) = card_rect(i);
        let (title, glyph, c) = [("CPU", G_CPU, p.blue), ("Memory", G_MEM, p.green), ("Graphics", G_GPU, p.mauve), ("Network", G_NET, p.peach)][i];
        k.edge(cr, x0, y0, CARD_W, CARD_H, 8.0, if st.sel.0 == i { c } else { p.surface1 }, 1.0);
        let (l, r) = (x0 + 12.0, x0 + CARD_W - 12.0);
        k.i.draw_centered(cr, glyph, l + 8.0, y0 + 20.0, c);
        k.f.draw(cr, title, l + 24.0, y0 + 20.0, p.subtext0);
        let (value, sub) = match (i, s) {
            (_, None) => ("…".to_string(), "Measuring…".to_string()),
            (0, Some(s)) => (format!("{:.0} %", s.cpu), format!("{ncpu} cores · load {}", load())),
            (1, Some(s)) => (format!("{:.0} %", s.mem_used as f64 / s.mem_total.max(1) as f64 * 100.0), format!("{} of {}", human(s.mem_used), human(s.mem_total))),
            (2, Some(s)) => (
                s.gpu.map(|g| format!("{g:.0} %")).unwrap_or_else(|| "—".into()),
                match s.nvidia {
                    None => "Built-in".to_string(),
                    Some(None) => "Built-in · NVIDIA asleep".to_string(),
                    Some(Some(n)) => format!("Built-in · NVIDIA {n:.0} %"),
                },
            ),
            (_, Some(s)) => (rate(s.rx), format!("{} up", rate(s.tx))),
        };
        k.n.draw(cr, &value, l, y0 + 48.0, p.text);
        k.right(cr, &sub, r, y0 + 50.0, k.quiet);
        // the last minute
        let g = (l, y0 + GRAPH_Y, CARD_W - 24.0, GRAPH_H);
        fill_rounded(cr, g.0, g.1 + g.3, g.2, 1.0, 0.0, p.surface0);
        match i {
            0 => graph(cr, p, g, &st.h.cpu, 100.0, c, true),
            1 => graph(cr, p, g, &st.h.mem, 100.0, c, true),
            2 => graph(cr, p, g, &st.h.gpu, 100.0, c, true),
            _ => {
                let max = st.h.rx.iter().chain(&st.h.tx).copied().fold(100_000.0, f64::max) * 1.15;
                graph(cr, p, g, &st.h.rx, max, c, true);
                graph(cr, p, g, &st.h.tx, max, c.mix(p.overlay1, 0.5), false);
            }
        }
        // the top three apps
        let list = s.map(|s| apps(s, i)).unwrap_or(&[]);
        if list.is_empty() && s.is_some() {
            let t = match i {
                2 => "Nothing is drawing",
                3 => "Quiet",
                _ => "Nothing busy",
            };
            k.s.draw(cr, t, l, y0 + APPS_Y + APP_H / 2.0, k.quiet);
        }
        for row in 0..3 {
            let ry = y0 + APPS_Y + row as f64 * APP_H;
            let cy = ry + APP_H / 2.0;
            let Some(a) = list.get(row) else { continue };
            let rs = RowState::of(st.sel == (i, row), st.hover == Some((i, row)));
            k.row(cr, x0 + 4.0, ry, CARD_W - 8.0, APP_H, rs);
            let armed = st.armed.as_ref() == Some(&(i, a.name.clone()));
            let v = match i {
                _ if armed => "quit?".to_string(),
                0 | 2 => format!("{:.1} %", a.value),
                1 => human(a.value as u64),
                _ => rate(a.value),
            };
            let vw = k.right(cr, &v, r, cy, if armed { p.red } else { k.quiet_lit });
            k.one(cr, l + if rs.lit() { 4.0 } else { 0.0 }, cy, CARD_W - 40.0 - vw, &a.name, rs);
        }
    }

    // ---- the key line
    if let Some((t, err, _)) = &st.note {
        k.foot(cr, W, H, t, if *err { p.peach } else { p.green }, &[("?", "all keys")]);
    } else if let Some((_, name)) = &st.armed {
        k.foot(cr, W, H, &format!("Press again to quit {name}"), p.red, &[("x", "quit it"), ("Esc", "keep")]);
    } else {
        k.foot(cr, W, H, st.sel_name.as_deref().unwrap_or(""), p.accent, &[("x", "quit it"), ("b", "btop"), ("?", "all keys")]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_fit_and_rows_are_found() {
        assert!(APPS_Y + APP_H * 3.0 + 4.0 <= CARD_H, "three app rows fit in a card ({CARD_H})");
        let (x, y) = card_rect(3);
        assert_eq!(row_at(x + 40.0, y + APPS_Y + APP_H * 1.5), Some((3, 1)));
        assert_eq!(row_at(x + 40.0, y + 10.0), None);
    }
}
