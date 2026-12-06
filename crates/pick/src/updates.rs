//! Updates: what's waiting (official packages and AUR), and the Arch news since your last
//! upgrade, read first. Update opens a terminal running the upgrade, so you see and answer
//! every question; nothing is ever updated behind your back.
//!
//!   j k / ↑ ↓   move (past the last row: the Update button)   g G   first / the button
//!   Tab         the list ⇄ the button      Ctrl+D / Ctrl+U   page
//!   ⏎ l         open the news post or the package's page; on the button, update
//!   u           update now (a terminal: yay -Syu)      r   check again      q Esc   close

use crate::{place, Args};
use dusk_core::updates::{self, Report};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 440.0;
const H: f64 = 480.0;
const PAD: f64 = 16.0;
const HEAD: f64 = 44.0;
const LIST_Y: f64 = 84.0;
const ROW: f64 = 34.0;
const CAP: f64 = 26.0;
const BTN_H: f64 = 34.0;
const FOOT: f64 = 30.0;

const G_PKG: &str = "\u{f03d7}";
const G_NEWS: &str = "\u{f0395}";
const G_AUR: &str = "\u{f08c7}";
const G_CHECK: &str = "\u{f012c}";

/// One line of the list.
enum Line {
    Caption(String, bool),
    News(usize),
    Pkg(usize),
}

fn lines(r: &Report) -> Vec<Line> {
    let mut v = vec![];
    if !r.news.is_empty() {
        v.push(Line::Caption("ARCH NEWS · READ FIRST".into(), true));
        v.extend((0..r.news.len()).map(Line::News));
    }
    let official: Vec<usize> = r.pkgs.iter().enumerate().filter(|(_, p)| !p.aur).map(|(i, _)| i).collect();
    let aur: Vec<usize> = r.pkgs.iter().enumerate().filter(|(_, p)| p.aur).map(|(i, _)| i).collect();
    if !official.is_empty() {
        v.push(Line::Caption(format!("OFFICIAL · {}", official.len()), false));
        v.extend(official.into_iter().map(Line::Pkg));
    }
    if !aur.is_empty() {
        v.push(Line::Caption(format!("AUR · {}", aur.len()), false));
        v.extend(aur.into_iter().map(Line::Pkg));
    }
    v
}

fn height(l: &Line) -> f64 {
    if matches!(l, Line::Caption(..)) {
        CAP
    } else {
        ROW
    }
}

fn selectable(l: &Line) -> bool {
    !matches!(l, Line::Caption(..))
}

fn list_bottom() -> f64 {
    H - PAD - BTN_H - 12.0 - FOOT
}

/// "12 min ago", "3 h ago", "yesterday".
fn ago(t: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let s = now.saturating_sub(t);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        86400..=172799 => "yesterday".into(),
        _ => format!("{} days ago", s / 86400),
    }
}

/// Run the upgrade in a terminal.
fn update(cfg: &Config) -> Result<(), String> {
    let script = dusk_core::sys::cache_dir().join("upgrade.sh");
    std::fs::create_dir_all(dusk_core::sys::cache_dir()).map_err(|e| e.to_string())?;
    std::fs::write(&script, updates::upgrade_script()).map_err(|e| e.to_string())?;
    std::process::Command::new(&cfg.terminal).arg("-e").arg("sh").arg(&script).spawn().map_err(|e| format!("{}: {e}", cfg.terminal))?;
    Ok(())
}

fn open(url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

struct St {
    r: Report,
    sel: usize,
    top: usize,
    hover: Option<usize>,
    checking: bool,
    hot_btn: bool,
    /// The keyboard is on the button (Update / Check again) instead of the list.
    on_btn: bool,
}

/// The rows that fit, from `top`.
fn shown(ls: &[Line], top: usize) -> Vec<(usize, f64)> {
    let mut y = LIST_Y;
    let mut out = vec![];
    for (i, l) in ls.iter().enumerate().skip(top) {
        let h = height(l);
        if y + h > list_bottom() {
            break;
        }
        out.push((i, y));
        y += h;
    }
    out
}

fn follow(st: &mut St, ls: &[Line]) {
    if st.sel < st.top {
        st.top = st.sel;
        // show the caption above the first row of a section
        if st.top > 0 && matches!(ls.get(st.top - 1), Some(Line::Caption(..))) {
            st.top -= 1;
        }
    }
    while !shown(ls, st.top).iter().any(|(i, _)| *i == st.sel) && st.top < st.sel {
        st.top += 1;
    }
}

fn button() -> (f64, f64, f64, f64) {
    (PAD, H - PAD - FOOT - BTN_H, W - PAD * 2.0, BTN_H)
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let p = cfg.palette();
    let ui = Ui { font: Font::new(&cfg.font), bold: Font::new(&cfg.font).bold(), small: Font::new(&cfg.font).sized(0.88), icon: Font::new(&cfg.font).sized(1.4) };
    let rect = place(&xc, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk updates")?;
    let keymap = Keymap::load(&xc)?;
    enum Msg {
        X(Event),
        Checked(Report),
    }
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
    let check = |tx: &std::sync::mpsc::Sender<Msg>| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let r = updates::check();
            updates::save(&r);
            let _ = tx.send(Msg::Checked(r));
        });
    };
    let mut st = St { r: updates::load().unwrap_or_default(), sel: 0, top: 0, hover: None, checking: false, hot_btn: false, on_btn: false };
    // nothing known yet, or it's old: look now (the list shows what we had meanwhile)
    let age = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).saturating_sub(st.r.checked);
    if st.r.checked == 0 || age > 3 * 3600 {
        st.checking = true;
        check(&tx);
    }
    let mut ls = lines(&st.r);
    st.sel = ls.iter().position(selectable).unwrap_or(0);
    // nothing to list: the keyboard starts on the button
    st.on_btn = !ls.iter().any(selectable);

    let draw = |st: &St, ls: &[Line]| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &ui, &p, st, ls)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    draw(&st, &ls)?;
    let mut go_update = false;
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => {
                if st.checking {
                    draw(&st, &ls)?;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let last = ls.len().saturating_sub(1);
        match msg {
            Msg::Checked(r) => {
                st.r = r;
                st.checking = false;
                ls = lines(&st.r);
                st.sel = ls.iter().position(selectable).unwrap_or(0);
                st.top = 0;
                st.on_btn = !ls.iter().any(selectable);
            }
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => match keymap.lookup(e.detail, e.state) {
                (Key::Escape | Key::Char('q'), _) => break,
                (Key::Char('c' | '['), true) => break,
                // the list, then the button below it
                (Key::Down | Key::Char('j'), _) if !st.on_btn => match (st.sel + 1..ls.len()).find(|&i| selectable(&ls[i])) {
                    Some(n) => st.sel = n,
                    None => st.on_btn = true,
                },
                (Key::Down | Key::Char('j'), _) => {}
                (Key::Tab, _) => st.on_btn = !st.on_btn || !ls.iter().any(selectable),
                (Key::Up | Key::Char('k'), _) if st.on_btn => st.on_btn = !ls.iter().any(selectable),
                (Key::Up | Key::Char('k'), _) => {
                    if let Some(n) = (0..st.sel).rev().find(|&i| selectable(&ls[i])) {
                        st.sel = n;
                    }
                }
                // on the button: press it
                (Key::Enter | Key::Char(' '), _) if st.on_btn => {
                    if !st.r.pkgs.is_empty() {
                        go_update = true;
                        break;
                    }
                    if !st.checking {
                        st.checking = true;
                        check(&tx);
                    }
                }
                (Key::Char('d'), true) => st.sel = (st.sel + 8).min(last),
                (Key::Char('u'), true) => st.sel = st.sel.saturating_sub(8),
                (Key::Char('g') | Key::Home, _) => {
                    st.sel = ls.iter().position(selectable).unwrap_or(0);
                    st.on_btn = !ls.iter().any(selectable);
                }
                (Key::Char('G') | Key::End, _) => {
                    st.sel = (0..ls.len()).rev().find(|&i| selectable(&ls[i])).unwrap_or(last);
                    st.on_btn = true;
                }
                (Key::Enter | Key::Char('l' | ' ' | 'o'), _) => match ls.get(st.sel) {
                    Some(Line::News(i)) => {
                        open(&st.r.news[*i].link);
                        break;
                    }
                    Some(Line::Pkg(i)) => {
                        let pk = &st.r.pkgs[*i];
                        open(&if pk.aur { format!("https://aur.archlinux.org/packages/{}", pk.name) } else { format!("https://archlinux.org/packages/?q={}", pk.name) });
                        break;
                    }
                    _ => {}
                },
                (Key::Char('u' | 'U'), false) if !st.r.pkgs.is_empty() => {
                    go_update = true;
                    break;
                }
                (Key::Char('r'), _) if !st.checking => {
                    st.checking = true;
                    check(&tx);
                }
                _ => {}
            },
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes
                }
                let b = button();
                if e.detail == 1 && x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3 {
                    if !st.r.pkgs.is_empty() {
                        go_update = true;
                        break;
                    }
                    if !st.checking {
                        st.checking = true;
                        check(&tx);
                    }
                }
                match e.detail {
                    4 => st.top = st.top.saturating_sub(2),
                    5 => {
                        if shown(&ls, st.top).last().is_some_and(|(i, _)| *i < last) {
                            st.top += 2;
                        }
                    }
                    1 => {
                        if let Some((i, _)) = shown(&ls, st.top).into_iter().find(|(i, ry)| y >= *ry && y < ry + height(&ls[*i])) {
                            if selectable(&ls[i]) {
                                st.sel = i;
                                match &ls[i] {
                                    Line::News(n) => {
                                        open(&st.r.news[*n].link);
                                        break;
                                    }
                                    Line::Pkg(n) => {
                                        let pk = &st.r.pkgs[*n];
                                        open(&if pk.aur { format!("https://aur.archlinux.org/packages/{}", pk.name) } else { format!("https://archlinux.org/packages/?q={}", pk.name) });
                                        break;
                                    }
                                    Line::Caption(..) => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Msg::X(Event::MotionNotify(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                let b = button();
                st.hot_btn = x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3;
                st.hover = shown(&ls, st.top).into_iter().find(|(i, ry)| y >= *ry && y < ry + height(&ls[*i]) && selectable(&ls[*i])).map(|(i, _)| i);
            }
            _ => continue,
        }
        if !st.on_btn {
            follow(&mut st, &ls);
        }
        draw(&st, &ls)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if go_update {
        if let Err(e) = update(cfg) {
            let _ = std::process::Command::new("notify-send").args(["-a", "Updates", "Couldn't start the update", &e]).spawn();
        }
    }
    Ok(())
}

struct Ui {
    font: Font,
    bold: Font,
    small: Font,
    icon: Font,
}

fn paint(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St, ls: &[Line]) -> Res<()> {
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
    ui.icon.draw_centered(cr, G_PKG, ax, ay, p.crust);
    ui.bold.draw(cr, "Updates", ax + 32.0, ay - 9.0, p.text);
    let n = st.r.pkgs.len();
    let sub = if st.checking {
        format!("Checking{}", ".".repeat(1 + (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) / 500 % 3) as usize))
    } else if st.r.checked == 0 {
        "Not checked yet".to_string()
    } else if n == 0 {
        format!("Up to date · checked {}", ago(st.r.checked))
    } else {
        format!("{n} waiting · checked {}", ago(st.r.checked))
    };
    ui.small.draw_clipped(cr, &sub, ax + 32.0, ay + 10.0, W - ax - 32.0 - 90.0, p.overlay1);
    let (kw, _) = ui.small.measure(cr, "Esc");
    let (cw, _) = ui.small.measure(cr, "close");
    let kx = W - PAD - cw - 6.0 - kw - 10.0;
    fill_rounded(cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
    ui.small.draw(cr, "Esc", kx + 5.0, ay, p.subtext1);
    ui.small.draw(cr, "close", kx + kw + 16.0, ay, p.overlay1);

    // ---- the list (or how things stand)
    if ls.is_empty() {
        let cy = (LIST_Y + list_bottom()) / 2.0;
        let (g, c, t, s) = match (&st.r.error, st.checking, st.r.checked) {
            (_, true, _) => (G_PKG, p.surface2, "Looking for updates…".to_string(), "This takes a few seconds.".to_string()),
            (Some(e), _, _) => (G_PKG, p.peach, "Couldn't check".to_string(), e.clone()),
            (None, _, 0) => (G_PKG, p.surface2, "Not checked yet".to_string(), "Press r to check now.".to_string()),
            _ => (G_CHECK, p.green, "Everything is up to date".to_string(), "Nothing to install.".to_string()),
        };
        ui.font.sized(2.2).draw_centered(cr, g, W / 2.0, cy - 40.0, c);
        let (tw, _) = ui.bold.measure(cr, &t);
        ui.bold.draw(cr, &t, (W - tw) / 2.0, cy, p.subtext1);
        let (sw, _) = ui.small.measure(cr, &s);
        ui.small.draw(cr, &s, (W - sw) / 2.0, cy + 20.0, p.overlay1);
    }
    let rows = shown(ls, st.top);
    for (i, y) in &rows {
        let (i, y) = (*i, *y);
        match &ls[i] {
            Line::Caption(t, warn) => {
                ui.small.bold().draw(cr, t, PAD + 2.0, y + CAP / 2.0 + 2.0, if *warn { p.peach } else { p.overlay1 });
            }
            line => {
                let (sel, hot) = (i == st.sel && !st.on_btn, st.hover == Some(i));
                if sel || hot {
                    fill_rounded(cr, PAD - 4.0, y + 1.0, W - PAD * 2.0 + 8.0, ROW - 2.0, 8.0, if sel { p.surface0 } else { p.surface0.mix(p.base, 0.5) });
                }
                let cy = y + ROW / 2.0;
                match line {
                    Line::News(n) => {
                        let it = &st.r.news[*n];
                        ui.font.sized(1.15).draw_centered(cr, G_NEWS, PAD + 10.0, cy, p.peach);
                        let (dw, _) = ui.small.measure(cr, &it.date);
                        ui.small.draw(cr, &it.date, W - PAD - dw, cy, p.overlay1);
                        ui.font.draw_clipped(cr, &it.title, PAD + 28.0, cy, W - PAD * 2.0 - 40.0 - dw, if sel { p.text } else { p.subtext1 });
                    }
                    Line::Pkg(n) => {
                        let pk = &st.r.pkgs[*n];
                        ui.font.sized(1.1).draw_centered(cr, if pk.aur { G_AUR } else { G_PKG }, PAD + 10.0, cy, if pk.aur { p.mauve } else { p.sky });
                        let ver = format!("{} → {}", pk.old, pk.new);
                        let (vw, _) = ui.small.measure(cr, &ver);
                        let vw = vw.min(200.0);
                        ui.small.draw_clipped(cr, &ver, W - PAD - vw, cy, vw, p.overlay1);
                        (if sel { &ui.bold } else { &ui.font }).draw_clipped(cr, &pk.name, PAD + 28.0, cy, W - PAD * 2.0 - 40.0 - vw, if sel { p.text } else { p.subtext1 });
                    }
                    Line::Caption(..) => {}
                }
            }
        }
    }
    // more below / above: a thin scrollbar
    let total: f64 = ls.iter().map(height).sum();
    let room = list_bottom() - LIST_Y;
    if total > room {
        let before: f64 = ls.iter().take(st.top).map(height).sum();
        let bh = (room * room / total).max(20.0);
        let by = LIST_Y + (room - bh) * (before / (total - room)).min(1.0);
        fill_rounded(cr, W - 7.0, by, 3.0, bh, 1.5, p.surface2);
    }

    // ---- the button: update, or check again
    let b = button();
    let (label, bg, fg) = if n > 0 {
        let news = !st.r.news.is_empty();
        (if news { format!("Update {n} after reading the news") } else { format!("Update {n} now") }, if st.hot_btn { p.accent.mix(p.text, 0.15) } else { p.accent }, p.crust)
    } else {
        (if st.checking { "Checking…".to_string() } else { "Check again".to_string() }, if st.hot_btn { p.surface1 } else { p.surface0 }, p.text)
    };
    fill_rounded(cr, b.0, b.1, b.2, b.3, 10.0, bg);
    if st.on_btn {
        // the keyboard is here: a ring 3 px outside, corners parallel
        x::set(cr, p.accent);
        cr.set_line_width(1.5);
        x::rounded(cr, b.0 - 3.0, b.1 - 3.0, b.2 + 6.0, b.3 + 6.0, 13.0);
        cr.stroke()?;
    }
    let f = if n > 0 { &ui.bold } else { &ui.font };
    let (lw, _) = f.measure(cr, &label);
    f.draw(cr, &label, b.0 + (b.2 - lw) / 2.0, b.1 + b.3 / 2.0, fg);

    // ---- footer
    let line = match (n > 0, st.on_btn) {
        (true, true) => "⏎ update (in a terminal) · k back to the list · q close",
        (true, false) => "⏎ open · j past the end or Tab: Update · u update · r · q",
        (false, true) => "⏎ check again · q close",
        (false, false) => "r check again · q close",
    };
    let (lw, _) = ui.small.measure(cr, line);
    ui.small.draw(cr, line, (W - lw) / 2.0, H - PAD - FOOT / 2.0 + 4.0, p.overlay0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dusk_core::updates::{News, Pkg};

    #[test]
    fn news_comes_first_then_official_then_aur() {
        let pk = |n: &str, aur| Pkg { name: n.into(), old: "1".into(), new: "2".into(), aur };
        let r = Report { pkgs: vec![pk("linux", false), pk("yay-bin", true)], news: vec![News { title: "t".into(), link: "l".into(), date: "d".into(), when: 1 }], checked: 1, error: None };
        let ls = lines(&r);
        assert!(matches!(ls[0], Line::Caption(_, true)));
        assert!(matches!(ls[1], Line::News(0)));
        assert!(matches!(ls[2], Line::Caption(_, false)));
        assert!(matches!(ls[3], Line::Pkg(0)));
        assert!(matches!(ls[5], Line::Pkg(1)));
        assert_eq!(ago(0).contains("days"), true);
    }
}
