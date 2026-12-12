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
use dusk_core::ui::{self, BtnKind, Kit, RowState, BTN, EDGE, FOOT, INSET, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::Config;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 440.0;
const H: f64 = 500.0;
const LIST_Y: f64 = TOP - 4.0;
const ROW: f64 = ui::ROW1;
const CAP: f64 = 30.0;

const G_PKG: &str = "\u{f03d7}";
const G_NEWS: &str = "\u{f0395}";
const G_AUR: &str = "\u{f08c7}";

const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, the button"), ("Tab", "list or button"), ("Ctrl+D", "page down"), ("Ctrl+U", "page up")]),
    ("Updates", &[("⏎", "read or open"), ("u", "update now"), ("r", "check again")]),
    ("Anywhere", ui::ANYWHERE),
];

/// One line of the list.
enum Line {
    Caption(String, usize, bool),
    News(usize),
    Pkg(usize),
}

fn lines(r: &Report) -> Vec<Line> {
    let mut v = vec![];
    if !r.news.is_empty() {
        v.push(Line::Caption("Read first".into(), 0, true));
        v.extend((0..r.news.len()).map(Line::News));
    }
    let official: Vec<usize> = r.pkgs.iter().enumerate().filter(|(_, p)| !p.aur).map(|(i, _)| i).collect();
    let aur: Vec<usize> = r.pkgs.iter().enumerate().filter(|(_, p)| p.aur).map(|(i, _)| i).collect();
    if !official.is_empty() {
        v.push(Line::Caption("Official".into(), official.len(), false));
        v.extend(official.into_iter().map(Line::Pkg));
    }
    if !aur.is_empty() {
        v.push(Line::Caption("AUR".into(), aur.len(), false));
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
    H - FOOT - 20.0 - BTN - 12.0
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
    (EDGE, H - FOOT - 20.0 - BTN, W - EDGE * 2.0, BTN)
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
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
            paint(&cr, &k, st, ls)?;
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
        let msg = match msg {
            Msg::X(e) => match k.event(&xc, &keymap, e) {
                Some(e) => Msg::X(e),
                None => continue,
            },
            m => m,
        };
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
                (Key::Char('?'), _) => k.open_help(&xc, win, "Updates", KEYS)?,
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

/// The button's words: what pressing it does.
fn button_label(st: &St) -> String {
    match st.r.pkgs.len() {
        0 if st.checking => "Checking…".into(),
        0 => "Check again".into(),
        n => format!("Update all {n}"),
    }
}

fn paint(cr: &cairo::Context, k: &Kit, st: &St, ls: &[Line]) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    let n = st.r.pkgs.len();
    let dots = ".".repeat(1 + (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) / 500 % 3) as usize);
    let sub = match (st.checking, st.r.checked) {
        (true, _) => format!("Checking{dots}"),
        (_, 0) => "Not checked yet".to_string(),
        (_, t) => format!("Checked {}", ago(t)),
    };
    k.head(cr, W, G_PKG, p.accent, "Updates", &sub, &if n > 0 { format!("{n} waiting") } else { String::new() });

    // ---- the list (or how things stand)
    if ls.is_empty() {
        let (g, t, s) = match (&st.r.error, st.checking, st.r.checked) {
            (_, true, _) => (G_PKG, "Looking for updates…", "This takes a few seconds."),
            (Some(e), _, _) => (ui::G_ALERT, "Couldn't check", e.as_str()),
            (None, _, 0) => (G_PKG, "Not checked yet", "Press r to check now."),
            _ => (ui::G_CHECK, "Everything is up to date", "Nothing to install."),
        };
        k.empty(cr, W, (LIST_Y + list_bottom()) / 2.0, g, t, s);
    }
    // old and new versions line up in two columns
    let rows = shown(ls, st.top);
    let new_w = rows.iter().filter_map(|(i, _)| if let Line::Pkg(n) = &ls[*i] { Some(k.s.measure(cr, &st.r.pkgs[*n].new).0) } else { None }).fold(0.0, f64::max).min(120.0);
    for (i, y) in &rows {
        let (i, y) = (*i, *y);
        let cy = y + ROW / 2.0;
        let s = RowState::of(i == st.sel && !st.on_btn, st.hover == Some(i));
        match &ls[i] {
            Line::Caption(t, n, warn) => {
                let cy = y + CAP / 2.0 + 2.0;
                k.sb.draw(cr, &t.to_uppercase(), EDGE, cy, if *warn { p.peach } else { k.quiet });
                if *n > 0 {
                    k.right(cr, &n.to_string(), W - EDGE, cy, k.quiet);
                }
            }
            Line::News(n) => {
                k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
                let it = &st.r.news[*n];
                k.i.draw_centered(cr, G_NEWS, EDGE + 8.0, cy, p.peach);
                let dw = k.right(cr, &it.date, W - EDGE, cy, k.quiet_on(s));
                k.one(cr, 48.0, cy, W - 48.0 - EDGE - dw - 12.0, &it.title, s);
            }
            Line::Pkg(n) => {
                k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
                let pk = &st.r.pkgs[*n];
                k.i.draw_centered(cr, if pk.aur { G_AUR } else { G_PKG }, EDGE + 8.0, cy, if pk.aur { p.mauve } else { p.sky });
                let nw = k.s.measure(cr, &pk.new).0.min(new_w);
                k.s.draw_clipped(cr, &pk.new, W - EDGE - nw, cy, new_w, p.text);
                let ax = W - EDGE - new_w - 20.0;
                k.s.draw(cr, "→", ax, cy, k.quiet_on(s));
                let ow = k.s.measure(cr, &pk.old).0.min(120.0);
                k.s.draw_clipped(cr, &pk.old, ax - 6.0 - ow, cy, 120.0, k.quiet_on(s));
                k.one(cr, 48.0, cy, ax - 6.0 - ow - 12.0 - 48.0, &pk.name, s);
            }
        }
    }
    // more below / above: a thin scrollbar
    let total: f64 = ls.iter().map(height).sum();
    let room = list_bottom() - LIST_Y;
    if total > room {
        let before: f64 = ls.iter().take(st.top).map(height).sum();
        let bh = (room * room / total).max(24.0);
        fill_rounded(cr, W - 6.0, LIST_Y + (room - bh) * (before / (total - room)).min(1.0), 3.0, bh, 1.5, p.surface2);
    }

    k.btn(cr, button(), &button_label(st), if n > 0 { BtnKind::Main } else if st.checking { BtnKind::Off } else { BtnKind::Plain }, st.hot_btn, st.on_btn);

    let (left, c, keys): (String, _, &[(&str, &str)]) = match (n > 0, st.on_btn, ls.get(st.sel)) {
        (true, true, _) => ("Opens a terminal".into(), p.accent, &[("⏎", "update"), ("k", "the list"), ("?", "all keys")]),
        (false, true, _) if st.r.error.is_some() => ("Couldn't check".into(), p.red, &[("r", "try again"), ("q", "close")]),
        (false, true, _) => (String::new(), p.accent, &[("r", "check again"), ("q", "close")]),
        (_, _, Some(Line::News(_))) => ("Opens the news".into(), p.peach, &[("⏎", "read"), ("u", "update"), ("?", "all keys")]),
        _ => ("Opens its page".into(), p.accent, &[("⏎", "open"), ("u", "update"), ("?", "all keys")]),
    };
    k.foot(cr, W, H, &left, c, keys);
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
        assert!(matches!(ls[0], Line::Caption(_, _, true)));
        assert!(matches!(ls[1], Line::News(0)));
        assert!(matches!(ls[2], Line::Caption(_, _, false)));
        assert!(matches!(ls[3], Line::Pkg(0)));
        assert!(matches!(ls[5], Line::Pkg(1)));
        assert_eq!(ago(0).contains("days"), true);
    }
}
