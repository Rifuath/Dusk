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
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 600.0;
const H: f64 = 560.0;
const PAD: f64 = 16.0;
const HEAD: f64 = 44.0;
const CARDS_Y: f64 = 76.0;
const GAP: f64 = 8.0;
const FOOT: f64 = 30.0;
const CARD_W: f64 = (W - PAD * 2.0 - GAP) / 2.0;
const CARD_H: f64 = (H - CARDS_Y - PAD - FOOT - GAP) / 2.0;
const GRAPH_Y: f64 = 50.0;
const GRAPH_H: f64 = 62.0;
const APPS_Y: f64 = 122.0;
const APP_H: f64 = 26.0;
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
    hot_btop: bool,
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
    (PAD + (i % 2) as f64 * (CARD_W + GAP), CARDS_Y + (i / 2) as f64 * (CARD_H + GAP))
}

fn row_at(x: f64, y: f64) -> Option<(usize, usize)> {
    (0..4).find_map(|i| {
        let (cx, cy) = card_rect(i);
        let ry = y - cy - APPS_Y;
        (x >= cx && x < cx + CARD_W && ry >= 0.0 && ry < APP_H * 3.0).then(|| (i, (ry / APP_H) as usize))
    })
}

fn btop_rect() -> (f64, f64, f64, f64) {
    (W - PAD - 150.0, PAD + HEAD / 2.0 - 10.0, 64.0, 20.0)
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
    let p = cfg.palette();
    let ui = Ui { font: Font::new(&cfg.font), bold: Font::new(&cfg.font).bold(), small: Font::new(&cfg.font).sized(0.88), big: Font::new(&cfg.font).bold().sized(1.35), icon: Font::new(&cfg.font).sized(1.4), cap: Font::new(&cfg.font).bold().sized(0.88) };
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
    let mut st = St { s: None, h: Hist::default(), sel: (0, 0), sel_name: None, hover: None, hot_btop: false, armed: None, note: None };
    let draw = |st: &St| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &ui, &p, st)?;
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
                    (Key::Escape | Key::Char('q'), _) | (Key::Char('c' | '['), true) => break,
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
                let b = btop_rect();
                if e.detail == 1 && x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3 {
                    btop = true;
                    break;
                }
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
                let b = btop_rect();
                let (h, hb) = (row_at(x, y), x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3);
                if (h, hb) == (st.hover, st.hot_btop) {
                    continue;
                }
                st.hover = h;
                st.hot_btop = hb;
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
    let (c, r) = st.sel;
    if let Some(a) = st.s.as_ref().and_then(|s| apps(s, c).get(r)) {
        st.sel_name = Some(a.name.clone());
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

struct Ui {
    font: Font,
    bold: Font,
    small: Font,
    big: Font,
    icon: Font,
    cap: Font,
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
        x::set(cr, c.mix(p.mantle, 0.78));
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

fn paint(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St) -> Res<()> {
    x::panel_bg(cr, W, H, p.base, p.surface1);
    x::set(cr, p.lavender.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
    cr.stroke()?;

    // ---- header
    let (ax, ay) = (PAD + 20.0, PAD + HEAD / 2.0);
    x::set(cr, p.accent);
    cr.arc(ax, ay, 20.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.icon.draw_centered(cr, G_CHIP, ax, ay, p.crust);
    ui.bold.draw(cr, "System", ax + 32.0, ay - 9.0, p.text);
    ui.small.draw_clipped(cr, &format!("{} · updated every second", uptime()), ax + 32.0, ay + 10.0, 260.0, p.overlay1);
    let b = btop_rect();
    fill_rounded(cr, b.0, b.1, b.2, b.3, 5.0, if st.hot_btop { p.surface1 } else { p.surface0 });
    let (bw, _) = ui.small.measure(cr, "b  btop");
    ui.small.draw(cr, "b  btop", b.0 + (b.2 - bw) / 2.0, ay, p.subtext1);
    let (kw, _) = ui.small.measure(cr, "Esc");
    let (cw, _) = ui.small.measure(cr, "close");
    let kx = W - PAD - cw - 6.0 - kw - 10.0;
    fill_rounded(cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
    ui.small.draw(cr, "Esc", kx + 5.0, ay, p.subtext1);
    ui.small.draw(cr, "close", kx + kw + 16.0, ay, p.overlay1);

    // ---- the four cards
    let s = st.s.as_ref();
    let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    for i in 0..4 {
        let (x0, y0) = card_rect(i);
        fill_rounded(cr, x0, y0, CARD_W, CARD_H, 12.0, p.mantle);
        let (title, glyph, c) = [("CPU", G_CPU, p.blue), ("MEMORY", G_MEM, p.green), ("GPU", G_GPU, p.mauve), ("NETWORK", G_NET, p.peach)][i];
        ui.font.draw_centered(cr, glyph, x0 + 22.0, y0 + 20.0, c);
        ui.cap.draw(cr, title, x0 + 36.0, y0 + 20.0, p.overlay1);
        let (value, sub) = match (i, s) {
            (_, None) => ("…".to_string(), "Measuring…".to_string()),
            (0, Some(s)) => (format!("{:.0} %", s.cpu), format!("{ncpu} cores · load {}", load())),
            (1, Some(s)) => (format!("{:.0} %", s.mem_used as f64 / s.mem_total.max(1) as f64 * 100.0), format!("{} of {} in use", human(s.mem_used), human(s.mem_total))),
            (2, Some(s)) => (
                s.gpu.map(|g| format!("{g:.0} %")).unwrap_or_else(|| "—".into()),
                match s.nvidia {
                    None => "Built-in graphics".to_string(),
                    Some(None) => "Built-in · NVIDIA asleep".to_string(),
                    Some(Some(n)) => format!("Built-in · NVIDIA {n:.0} %"),
                },
            ),
            (_, Some(s)) => (rate(s.rx), format!("↓ {} · ↑ {}", rate(s.rx), rate(s.tx))),
        };
        let (vw, _) = ui.big.measure(cr, &value);
        ui.big.draw(cr, &value, x0 + CARD_W - 14.0 - vw, y0 + 20.0, p.text);
        ui.small.draw_clipped(cr, &sub, x0 + 14.0, y0 + 38.0, CARD_W - 28.0, p.overlay1);
        // the graph: a faint grid line at half, then the last minute
        let g = (x0 + 12.0, y0 + GRAPH_Y, CARD_W - 24.0, GRAPH_H);
        fill_rounded(cr, g.0, g.1 + g.3 / 2.0, g.2, 1.0, 0.0, p.surface0);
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
                2 => "Nothing drawing",
                3 => "Quiet (apps' TCP traffic shows here)",
                _ => "Nothing busy",
            };
            ui.small.draw(cr, t, x0 + 14.0, y0 + APPS_Y + APP_H / 2.0, p.overlay0);
        }
        for r in 0..3 {
            let ry = y0 + APPS_Y + r as f64 * APP_H;
            let cy = ry + APP_H / 2.0;
            let sel = st.sel == (i, r);
            let hot = st.hover == Some((i, r));
            let Some(a) = list.get(r) else {
                if sel {
                    fill_rounded(cr, x0 + 6.0, ry + 1.0, CARD_W - 12.0, APP_H - 2.0, 8.0, p.surface0.mix(p.mantle, 0.5));
                }
                continue;
            };
            let armed = st.armed.as_ref() == Some(&(i, a.name.clone()));
            if armed {
                fill_rounded(cr, x0 + 6.0, ry + 1.0, CARD_W - 12.0, APP_H - 2.0, 8.0, p.red.mix(p.mantle, 0.75));
            } else if sel || hot {
                fill_rounded(cr, x0 + 6.0, ry + 1.0, CARD_W - 12.0, APP_H - 2.0, 8.0, if sel { p.surface0 } else { p.surface0.mix(p.mantle, 0.5) });
            }
            let v = match i {
                0 | 2 => format!("{:.1} %", a.value),
                1 => human(a.value as u64),
                _ => rate(a.value),
            };
            let (vw, _) = ui.small.measure(cr, &v);
            ui.small.draw(cr, &v, x0 + CARD_W - 14.0 - vw, cy, if sel { p.text } else { p.subtext0 });
            // a dot sized by its share
            x::set(cr, c.mix(p.mantle, 0.25));
            cr.arc(x0 + 18.0, cy, 3.0, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            (if sel { &ui.bold } else { &ui.font }).draw_clipped(cr, &a.name, x0 + 30.0, cy, CARD_W - 60.0 - vw, if sel { p.text } else { p.subtext1 });
        }
        // the selected card: its outline
        if st.sel.0 == i {
            x::set(cr, c.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(cr, x0 + 0.75, y0 + 0.75, CARD_W - 1.5, CARD_H - 1.5, 12.0);
            cr.stroke()?;
        }
    }

    // ---- footer
    let (line, c) = if let Some((t, err, _)) = &st.note {
        (t.clone(), if *err { p.peach } else { p.green })
    } else if let Some((_, name)) = &st.armed {
        (format!("Press x again to ask {name} to quit"), p.red)
    } else {
        ("h j k l move · x end the app · b btop · q close".to_string(), p.overlay0)
    };
    let (lw, _) = ui.small.measure(cr, &line);
    ui.small.draw(cr, &line, (W - lw) / 2.0, H - PAD - FOOT / 2.0 + 4.0, c);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_fit_and_rows_are_found() {
        assert!(APPS_Y + APP_H * 3.0 + 8.0 <= CARD_H, "three app rows fit in a card ({CARD_H})");
        let (x, y) = card_rect(3);
        assert_eq!(row_at(x + 40.0, y + APPS_Y + APP_H * 1.5), Some((3, 1)));
        assert_eq!(row_at(x + 40.0, y + 10.0), None);
    }
}
