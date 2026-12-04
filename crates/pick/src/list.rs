//! Generic list popup used by apps / wifi / bluetooth / audio / power.
//!
//! The app launcher has its own look and vim-style keys (`key_launcher`, `draw_launcher`):
//! it opens in normal mode (j k move, ⏎ open, n open on the NVIDIA card, / search, q quit);
//! in search mode typing filters, ⏎ opens, Ctrl+⏎ opens on NVIDIA, Esc goes back.

use crate::sources::{self, ic, Item, Kind, Outcome};
use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::sync::mpsc::{channel, Sender};
use std::collections::HashMap;
use std::sync::Arc;

/// Paddings and band heights of a picker.
#[derive(Clone, Copy)]
struct Lay {
    pad: f64,
    head: f64,
    input: f64,
    /// space under the search box
    gap: f64,
    status: f64,
}

fn lay(kind: Kind, spec: &sources::Spec) -> Lay {
    if kind == Kind::Apps {
        // search line on top, mode line at the bottom
        Lay { pad: 14.0, head: 0.0, input: 40.0, gap: 10.0, status: 38.0 }
    } else if spec.compact {
        Lay { pad: 14.0, head: 0.0, input: 38.0, gap: 10.0, status: 0.0 }
    } else {
        Lay { pad: 8.0, head: 24.0, input: 28.0, gap: 6.0, status: 20.0 }
    }
}

enum Msg {
    X(Event),
    Items(Vec<Item>),
    Toggle(Option<bool>),
    Outcome(Outcome),
    Busy(String),
}

struct Ui {
    kind: Kind,
    spec: sources::Spec,
    pal: Palette,
    font: Font,
    bold: Font,
    small: Font,
    /// Row label font in the launcher style.
    big: Font,
    items: Vec<Item>,
    shown: Vec<usize>,
    sel: usize,
    scroll: usize,
    query: String,
    password: Option<(Item, String)>,
    status: String,
    toggle: Option<bool>,
    confirm: Option<String>,
    /// Item whose activation is in flight (so a NeedPassword reply knows the network).
    pending: Option<Item>,
    busy: bool,
    lay: Lay,
    /// App icons by name, loaded the first time a row shows them.
    images: HashMap<String, Option<cairo::ImageSurface>>,
    icon_theme: String,
    /// Launcher: typing goes to the search (else keys are vim-style commands).
    search: bool,
    /// The NVIDIA card: None = there isn't one, Some(false) = turned off.
    nvidia: Option<bool>,
    w: u16,
    h: u16,
}

pub fn run(xc: Xc, cfg: &Config, args: &Args, kind: Kind) -> Res<()> {
    let spec = sources::spec(kind);
    let pal = cfg.palette();
    let font = Font::new(&cfg.font);
    let l = lay(kind, &spec);
    let input_h = if spec.filterable { l.input + l.gap } else { 0.0 };
    let h = (l.pad * 2.0 + l.head + input_h + spec.row * spec.rows as f64 + l.status) as u16;
    let w = spec.width;
    let rect = place(&xc, args, w, h);
    let mut ui = Ui {
        kind,
        bold: font.bold(),
        small: font.sized(0.9),
        big: font.sized(1.12),
        font,
        pal,
        items: vec![],
        shown: vec![],
        sel: 0,
        scroll: 0,
        query: String::new(),
        password: None,
        status: String::new(),
        toggle: None,
        confirm: None,
        pending: None,
        busy: false,
        lay: l,
        images: HashMap::new(),
        icon_theme: if cfg.gtk.icon_theme.is_empty() { dusk_core::icons::current_theme() } else { cfg.gtk.icon_theme.clone() },
        search: false,
        nvidia: match dusk_core::gpu::state() {
            dusk_core::gpu::State::None => None,
            g => Some(!g.is_off()),
        },
        w,
        h,
        spec,
    };

    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, &format!("dusk {}", ui.spec.title))?;
    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel::<Msg>();
    {
        let xc = xc.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
        });
    }

    // Load fast data synchronously-ish on a thread so the window paints instantly.
    load_async(&tx, kind, ui.pal.clone(), true);

    let terminal = cfg.terminal.clone();
    draw(&xc, win, gc, &mut ui)?;
    while let Ok(m) = rx.recv() {
        let mut redraw = true;
        match m {
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if !key(&mut ui, k, ctrl, &tx, &terminal) {
                    break;
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > ui.w as f64 || y > ui.h as f64 {
                    break; // click outside closes
                }
                if !click(&mut ui, x, y, e.detail, &tx, &terminal) {
                    break;
                }
            }
            Msg::X(Event::MotionNotify(e)) => {
                redraw = hover(&mut ui, e.event_x as f64, e.event_y as f64);
            }
            Msg::X(_) => redraw = false,
            Msg::Items(items) => {
                let keep = ui.shown.get(ui.sel).and_then(|&i| ui.items.get(i)).map(|i| i.id.clone());
                ui.items = items;
                refilter(&mut ui);
                if let Some(id) = keep {
                    if let Some(pos) = ui.shown.iter().position(|&i| ui.items[i].id == id) {
                        ui.sel = pos;
                    }
                }
                clamp_scroll(&mut ui);
            }
            Msg::Toggle(t) => ui.toggle = t,
            Msg::Busy(s) => {
                ui.busy = true;
                ui.status = s;
            }
            Msg::Outcome(o) => {
                ui.busy = false;
                match o {
                    Outcome::Close => break,
                    Outcome::Status(s) => ui.status = s,
                    Outcome::NeedPassword => {
                        if let Some(it) = ui.pending.take() {
                            ui.status.clear();
                            ui.password = Some((it, String::new()));
                        }
                    }
                    Outcome::Reload => {
                        ui.status.clear();
                        load_async(&tx, kind, ui.pal.clone(), false);
                    }
                }
            }
        }
        if redraw {
            draw(&xc, win, gc, &mut ui)?;
        }
    }
    xc.conn.ungrab_keyboard(x11rb_time())?;
    xc.conn.ungrab_pointer(x11rb_time())?;
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    Ok(())
}

fn x11rb_time() -> u32 {
    0
}

/// Keycodes of the Alt (Mod1) and Super (Mod4) keys.
fn load_async(tx: &Sender<Msg>, kind: Kind, pal: Palette, with_refresh: bool) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(Msg::Toggle(sources::toggle_state(kind)));
        let _ = tx.send(Msg::Items(sources::load(kind, &pal)));
        if with_refresh {
            if let Some(items) = sources::refresh(kind, &pal) {
                let _ = tx.send(Msg::Items(items));
            }
        }
    });
}

fn refilter(ui: &mut Ui) {
    // the calculator row is rebuilt on every keystroke
    ui.items.retain(|it| it.extra != "calc");
    let q = ui.query.trim();
    if !ui.spec.filterable || q.is_empty() {
        ui.shown = (0..ui.items.len()).collect();
    } else {
        let mut scored: Vec<(i32, usize)> = ui
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| {
                let s = sources::score(&it.label, q).or_else(|| sources::score(&it.detail, q).map(|s| s - 400))?;
                Some((s, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        ui.shown = scored.into_iter().map(|(_, i)| i).collect();
    }
    if ui.kind == Kind::Apps {
        if let Some(a) = crate::calc::answer(&ui.query) {
            let mut it = Item::new("\u{f00ec}", ui.pal.green, format!("= {a}"));
            it.detail = "Enter copies it".into();
            it.id = a;
            it.extra = "calc".into();
            ui.items.push(it);
            ui.shown.insert(0, ui.items.len() - 1);
            ui.sel = 0;
        }
    }
    if ui.sel >= ui.shown.len() {
        ui.sel = 0;
    }
    skip_headers(ui, 1);
}

fn skip_headers(ui: &mut Ui, dir: i32) {
    let n = ui.shown.len();
    for _ in 0..n {
        let i = ui.shown[ui.sel];
        if !ui.items[i].header {
            return;
        }
        ui.sel = ((ui.sel as i32 + dir).rem_euclid(n as i32)) as usize;
    }
}

fn clamp_scroll(ui: &mut Ui) {
    let rows = ui.spec.rows;
    if ui.sel < ui.scroll {
        ui.scroll = ui.sel;
    } else if ui.sel >= ui.scroll + rows {
        ui.scroll = ui.sel + 1 - rows;
    }
    let max = ui.shown.len().saturating_sub(rows);
    ui.scroll = ui.scroll.min(max);
}

fn move_sel(ui: &mut Ui, d: i32) {
    let n = ui.shown.len() as i32;
    if n == 0 {
        return;
    }
    ui.sel = (ui.sel as i32 + d).rem_euclid(n) as usize;
    skip_headers(ui, if d < 0 { -1 } else { 1 });
    ui.confirm = None;
    clamp_scroll(ui);
}

/// Returns false to close.
fn key(ui: &mut Ui, k: Key, ctrl: bool, tx: &Sender<Msg>, term: &str) -> bool {
    // Password entry mode
    if let Some((item, pw)) = ui.password.as_mut() {
        match k {
            Key::Escape => {
                ui.password = None;
                ui.status.clear();
            }
            Key::Backspace => {
                pw.pop();
            }
            Key::Char('u') if ctrl => pw.clear(),
            Key::Char(c) if !ctrl => pw.push(c),
            Key::Enter if !pw.is_empty() => {
                let (item, pw) = (item.clone(), pw.clone());
                ui.password = None;
                let kind = ui.kind;
                let tx = tx.clone();
                let _ = tx.send(Msg::Busy(format!("Connecting to {}…", item.label)));
                std::thread::spawn(move || {
                    let _ = tx.send(Msg::Outcome(sources::activate_with_secret(kind, &item, &pw)));
                });
            }
            _ => {}
        }
        return true;
    }
    if ui.kind == Kind::Apps {
        return key_launcher(ui, k, ctrl, tx, term);
    }
    match k {
        Key::Escape => return false,
        Key::Up => move_sel(ui, -1),
        Key::Down | Key::Tab => move_sel(ui, 1),
        Key::Char('p') if ctrl => move_sel(ui, -1),
        Key::Char('n') if ctrl => move_sel(ui, 1),
        Key::Char('k') if !ui.spec.filterable => move_sel(ui, -1),
        Key::Char('j') if !ui.spec.filterable => move_sel(ui, 1),
        Key::PageUp => move_sel(ui, -(ui.spec.rows as i32)),
        Key::PageDown => move_sel(ui, ui.spec.rows as i32),
        Key::Left if ui.kind == Kind::Audio => step_volume(ui, false, tx),
        Key::Right if ui.kind == Kind::Audio => step_volume(ui, true, tx),
        Key::Enter => return choose(ui, tx, term, false),
        Key::Backspace if ui.spec.filterable => {
            ui.query.pop();
            refilter(ui);
            clamp_scroll(ui);
        }
        Key::Char('u') if ctrl && ui.spec.filterable => {
            ui.query.clear();
            refilter(ui);
        }
        Key::Char(' ') if !ui.spec.filterable && ui.toggle.is_some() => flip_toggle(ui, tx),
        Key::Char(c) if ui.spec.filterable && !ctrl => {
            ui.query.push(c);
            ui.sel = 0;
            ui.scroll = 0;
            refilter(ui);
        }
        _ => {}
    }
    true
}

/// The launcher's keys: normal mode (vim-style commands) or search mode (typing filters).
fn key_launcher(ui: &mut Ui, k: Key, ctrl: bool, tx: &Sender<Msg>, term: &str) -> bool {
    let half = (ui.spec.rows / 2) as i32;
    // both modes
    match k {
        Key::Up => return step(ui, -1),
        Key::Down => return step(ui, 1),
        Key::Char('p') | Key::Char('k') if ctrl => return step(ui, -1),
        Key::Char('n') | Key::Char('j') if ctrl => return step(ui, 1),
        Key::Char('d') if ctrl => return step(ui, half),
        Key::Char('u') if ctrl && !ui.search => return step(ui, -half),
        Key::PageUp => return step(ui, -(ui.spec.rows as i32)),
        Key::PageDown => return step(ui, ui.spec.rows as i32),
        Key::Enter => return choose(ui, tx, term, ctrl),
        Key::Char('c') | Key::Char('[') if ctrl && !ui.search => return false,
        _ => {}
    }
    if ui.search {
        match k {
            Key::Escape => ui.search = false,
            Key::Char('c') | Key::Char('[') if ctrl => ui.search = false,
            Key::Tab => move_sel(ui, 1),
            Key::Backspace if ui.query.is_empty() => ui.search = false,
            Key::Backspace => set_query(ui, |q| {
                q.pop();
            }),
            Key::Char('u') if ctrl => set_query(ui, String::clear),
            Key::Char('w') if ctrl => set_query(ui, |q| {
                let keep = q.trim_end().rfind(' ').map(|i| i + 1).unwrap_or(0);
                q.truncate(keep);
            }),
            Key::Char(c) if !ctrl => set_query(ui, |q| q.push(c)),
            _ => {}
        }
        return true;
    }
    match k {
        Key::Escape if !ui.query.is_empty() => set_query(ui, String::clear),
        Key::Escape | Key::Char('q') => return false,
        Key::Char('j') | Key::Tab => move_sel(ui, 1),
        Key::Char('k') => move_sel(ui, -1),
        Key::Char('g') | Key::Home => {
            ui.sel = 0;
            skip_headers(ui, 1);
            clamp_scroll(ui);
        }
        Key::Char('G') | Key::End => {
            ui.sel = ui.shown.len().saturating_sub(1);
            skip_headers(ui, -1);
            clamp_scroll(ui);
        }
        Key::Char('l') | Key::Char('o') | Key::Right => return choose(ui, tx, term, false),
        Key::Char('n') => return choose(ui, tx, term, true),
        // a new search
        Key::Char('/') => {
            set_query(ui, String::clear);
            ui.search = true;
        }
        // back into the current one
        Key::Char('i') | Key::Char('a') => ui.search = true,
        _ => {}
    }
    true
}

/// Move by `d` rows (clamped at the ends, not wrapping, like vim).
fn step(ui: &mut Ui, d: i32) -> bool {
    let n = ui.shown.len() as i32;
    if n > 0 {
        let to = (ui.sel as i32 + d).clamp(0, n - 1);
        ui.sel = to as usize;
        skip_headers(ui, if d < 0 { -1 } else { 1 });
        clamp_scroll(ui);
    }
    ui.status.clear();
    true
}

fn set_query(ui: &mut Ui, f: impl FnOnce(&mut String)) {
    f(&mut ui.query);
    ui.sel = 0;
    ui.scroll = 0;
    ui.status.clear();
    refilter(ui);
    clamp_scroll(ui);
}

fn step_volume(ui: &mut Ui, up: bool, tx: &Sender<Msg>) {
    let (tx, kind, pal) = (tx.clone(), ui.kind, ui.pal.clone());
    std::thread::spawn(move || {
        sources::volume_step(up);
        let _ = tx.send(Msg::Items(sources::load(kind, &pal)));
    });
}

fn flip_toggle(ui: &mut Ui, tx: &Sender<Msg>) {
    let Some(on) = ui.toggle else { return };
    let (tx, kind, pal) = (tx.clone(), ui.kind, ui.pal.clone());
    ui.toggle = Some(!on);
    ui.items.clear();
    ui.shown.clear();
    ui.status = if on { "Turning off…".into() } else { "Turning on…".into() };
    std::thread::spawn(move || {
        sources::set_toggle(kind, !on);
        std::thread::sleep(std::time::Duration::from_millis(800));
        let _ = tx.send(Msg::Toggle(sources::toggle_state(kind)));
        let _ = tx.send(Msg::Outcome(Outcome::Reload));
        if let Some(items) = sources::refresh(kind, &pal) {
            let _ = tx.send(Msg::Items(items));
        }
    });
}

/// Choose the selected row. `nvidia`: start the app on the NVIDIA card (launcher only).
fn choose(ui: &mut Ui, tx: &Sender<Msg>, term: &str, nvidia: bool) -> bool {
    if ui.busy {
        return true;
    }
    if nvidia && ui.kind == Kind::Apps {
        match ui.nvidia {
            None => {
                ui.status = "There's no NVIDIA card".into();
                return true;
            }
            Some(false) => {
                ui.status = "The NVIDIA card is off: turn it on in quick settings".into();
                return true;
            }
            Some(true) => {}
        }
    }
    let item = match ui.shown.get(ui.sel).map(|&i| ui.items[i].clone()) {
        Some(i) if !i.header => i,
        _ => {
            // Launcher: run whatever was typed.
            if ui.kind == Kind::Apps && !ui.query.trim().is_empty() {
                let cmd = ui.query.trim();
                dusk_core::sys::spawn(&if nvidia { format!("prime-run {cmd}") } else { cmd.to_string() });
                return false;
            }
            return true;
        }
    };
    if item.extra == "confirm" && ui.confirm.as_deref() != Some(item.label.as_str()) {
        ui.confirm = Some(item.label.clone());
        ui.status = format!("Press Enter again to {}", item.label.to_lowercase());
        return true;
    }
    let (kind, term) = (ui.kind, term.to_string());
    let tx2 = tx.clone();
    let label = item.label.clone();
    if matches!(kind, Kind::Wifi | Kind::Bluetooth) {
        let verb = if item.active { "Disconnecting" } else { "Connecting to" };
        let _ = tx.send(Msg::Busy(format!("{verb} {label}…")));
    }
    ui.pending = Some(item.clone());
    std::thread::spawn(move || {
        let out = if nvidia && kind == Kind::Apps && item.extra != "calc" { sources::launch(&item, &term, true) } else { sources::activate(kind, &item, &term) };
        let _ = tx2.send(Msg::Outcome(out));
    });
    true
}

fn hover(ui: &mut Ui, x: f64, y: f64) -> bool {
    if let Some(r) = row_at(ui, x, y) {
        if r != ui.sel && !ui.items[ui.shown[r]].header {
            ui.sel = r;
            ui.confirm = None;
            return true;
        }
    }
    false
}

fn rows_top(ui: &Ui) -> f64 {
    ui.lay.pad + ui.lay.head + if ui.spec.filterable { ui.lay.input + ui.lay.gap } else { 0.0 }
}

fn row_at(ui: &Ui, x: f64, y: f64) -> Option<usize> {
    let top = rows_top(ui);
    if x < ui.lay.pad || x > ui.w as f64 - ui.lay.pad || y < top {
        return None;
    }
    let r = ((y - top) / ui.spec.row) as usize;
    if r >= ui.spec.rows {
        return None;
    }
    let idx = ui.scroll + r;
    (idx < ui.shown.len()).then_some(idx)
}

fn click(ui: &mut Ui, x: f64, y: f64, button: u8, tx: &Sender<Msg>, term: &str) -> bool {
    match button {
        4 => {
            if ui.kind == Kind::Audio && y < rows_top(ui) {
                step_volume(ui, true, tx);
            } else {
                ui.scroll = ui.scroll.saturating_sub(1);
            }
            return true;
        }
        5 => {
            if ui.kind == Kind::Audio && y < rows_top(ui) {
                step_volume(ui, false, tx);
            } else {
                let max = ui.shown.len().saturating_sub(ui.spec.rows);
                ui.scroll = (ui.scroll + 1).min(max);
            }
            return true;
        }
        1 => {}
        3 if ui.kind == Kind::Apps => {
            if let Some(r) = row_at(ui, x, y) {
                ui.sel = r;
                return choose(ui, tx, term, true);
            }
            return true;
        }
        _ => return true,
    }
    // launcher: clicking the search line starts searching
    if ui.kind == Kind::Apps && y < rows_top(ui) {
        ui.search = true;
        return true;
    }
    // header toggle chip
    if y < ui.lay.pad + ui.lay.head && x > ui.w as f64 - 60.0 && ui.toggle.is_some() {
        flip_toggle(ui, tx);
        return true;
    }
    if let Some(r) = row_at(ui, x, y) {
        if ui.items[ui.shown[r]].header {
            return true;
        }
        ui.sel = r;
        return choose(ui, tx, term, false);
    }
    true
}

fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &mut Ui) -> Res<()> {
    if ui.kind == Kind::Apps {
        return draw_launcher(xc, win, gc, ui);
    }
    let surf = x::new_surface(ui.w, ui.h);
    let p = &ui.pal;
    let row = ui.spec.row;
    let (w, h) = (ui.w as f64, ui.h as f64);
    {
        let cr = cairo::Context::new(&surf)?;
        let compact = ui.spec.compact;
        let pad = ui.lay.pad;
        x::panel_bg(&cr, w, h, p.base, p.surface1);
        if compact {
            // a slightly stronger outline, following the window's rounded corners
            x::set(&cr, p.lavender.mix(p.base, 0.35));
            cr.set_line_width(1.5);
            x::rounded(&cr, 0.75, 0.75, w - 1.5, h - 1.5, 12.0);
            cr.stroke()?;
        }

        // header
        let hy = pad + ui.lay.head / 2.0;
        if !compact {
            ui.bold.draw(&cr, ui.spec.title, pad + 2.0, hy, p.text);
        }
        if let Some(on) = ui.toggle {
            let (cw, ch) = (34.0, 16.0);
            let cx = w - ui.lay.pad - cw;
            fill_rounded(&cr, cx, hy - ch / 2.0, cw, ch, ch / 2.0, if on { p.green } else { p.surface1 });
            let knob = if on { cx + cw - ch + 2.0 } else { cx + 2.0 };
            fill_rounded(&cr, knob, hy - ch / 2.0 + 2.0, ch - 4.0, ch - 4.0, (ch - 4.0) / 2.0, if on { p.crust } else { p.overlay1 });
        } else if ui.kind == Kind::Audio {
            if let Some((v, m)) = dusk_core::sys::volume() {
                let t = if m { "muted".to_string() } else { format!("{v}%  ◂ ▸") };
                let (tw, _) = ui.small.measure(&cr, &t);
                ui.small.draw(&cr, &t, w - ui.lay.pad - tw, hy, p.subtext0);
            }
        }

        // input
        let mut y = ui.lay.pad + ui.lay.head;
        if ui.spec.filterable || ui.password.is_some() {
            let iy = if compact { y } else { y + 2.0 };
            let ih = ui.lay.input;
            fill_rounded(&cr, pad, iy, w - pad * 2.0, ih, if compact { 8.0 } else { 6.0 }, p.surface0);
            let (text, color) = if let Some((it, pw)) = &ui.password {
                if pw.is_empty() {
                    (format!("Password for {}", it.label), p.overlay1)
                } else {
                    ("•".repeat(pw.chars().count()), p.text)
                }
            } else if ui.query.is_empty() {
                (ui.spec.placeholder.to_string(), p.overlay1)
            } else {
                (ui.query.clone(), p.text)
            };
            let icon = if ui.password.is_some() { ic::LOCK } else { "\u{f0349}" };
            let tx = if compact {
                // square icon cell on the left of the search box
                fill_rounded(&cr, pad, iy, ih, ih, 8.0, p.crust);
                ui.font.draw_centered(&cr, icon, pad + ih / 2.0, iy + ih / 2.0, p.text);
                pad + ih + 12.0
            } else {
                ui.font.draw(&cr, icon, pad + 8.0, iy + ih / 2.0, p.accent);
                pad + 28.0
            };
            let tw = ui.font.draw_clipped(&cr, &text, tx, iy + ih / 2.0, w - pad - tx - 10.0, color);
            // caret
            let typed = ui.password.as_ref().map(|p| !p.1.is_empty()).unwrap_or(!ui.query.is_empty());
            let cx = if typed { tx + tw + 1.0 } else { tx };
            x::set(&cr, p.rosewater);
            cr.rectangle(cx, iy + ih * 0.25, 1.5, ih * 0.5);
            cr.fill()?;
            y += ui.lay.input + ui.lay.gap;
        }

        // rows
        if ui.shown.is_empty() {
            let msg = match (ui.kind, ui.toggle) {
                (_, Some(false)) => "Turned off",
                (Kind::Wifi, _) => "Scanning…",
                (Kind::Bluetooth, _) => "Searching for devices…",
                (Kind::Apps, _) if !ui.query.is_empty() => "Enter runs it as a command",
                _ => "Nothing here",
            };
            ui.small.draw(&cr, msg, ui.lay.pad + 10.0, y + row / 2.0, p.overlay1);
        }
        for r in 0..ui.spec.rows {
            let idx = ui.scroll + r;
            let Some(&i) = ui.shown.get(idx) else { break };
            let it = &ui.items[i];
            let ry = y + r as f64 * row;
            let cy = ry + row / 2.0;
            if it.header {
                ui.small.draw(&cr, &it.label, ui.lay.pad + 6.0, cy + 2.0, p.overlay1);
                continue;
            }
            let selected = idx == ui.sel;
            if selected && compact {
                fill_rounded(&cr, pad, ry + 2.0, w - pad * 2.0, row - 4.0, 6.0, p.surface0);
            } else if selected {
                fill_rounded(&cr, pad, ry + 1.0, w - pad * 2.0, row - 2.0, 6.0, p.surface0);
                x::set(&cr, p.accent);
                cr.rectangle(pad, ry + 6.0, 2.0, row - 12.0);
                cr.fill()?;
            }
            // real app icon when the theme has one, else the Nerd Font glyph
            let isz = (row - 16.0).clamp(16.0, 32.0);
            let ix = if compact { pad + 10.0 } else { pad + 12.0 };
            let mut text_x = pad + 30.0;
            let img = if it.image.is_empty() {
                None
            } else {
                let theme = &ui.icon_theme;
                ui.images
                    .entry(it.image.clone())
                    .or_insert_with(|| dusk_core::icons::lookup(&it.image, isz as u32, theme).and_then(|f| dusk_core::icons::load(&f, isz as u32)))
                    .as_ref()
            };
            if row > 30.0 {
                text_x = ix + isz + 14.0;
            }
            if let Some(s) = img {
                cr.set_source_surface(s, ix, (cy - isz / 2.0).round())?;
                cr.paint()?;
            } else if row > 30.0 {
                ui.font.draw_centered(&cr, it.icon, ix + isz / 2.0, cy, it.icon_color);
            } else {
                ui.font.draw(&cr, it.icon, ui.lay.pad + 9.0, cy, it.icon_color);
            }
            let mut right = w - ui.lay.pad - 8.0;
            if it.active {
                let (cw, _) = ui.font.measure(&cr, ic::CHECK);
                ui.font.draw(&cr, ic::CHECK, right - cw, cy, p.green);
                right -= cw + 6.0;
            }
            if !it.detail.is_empty() && !compact {
                let max_detail = (w * 0.35).min(right - ui.lay.pad - 80.0);
                let (dw, _) = ui.small.measure(&cr, &it.detail);
                let dw = dw.min(max_detail);
                ui.small.draw_clipped(&cr, &it.detail, right - dw, cy, max_detail, p.overlay2);
                right -= dw + 8.0;
            }
            let lc = if compact || it.active || selected { p.text } else { p.subtext1 };
            let lf = if compact { &ui.big } else { &ui.font };
            lf.draw_clipped(&cr, &it.label, text_x, cy, right - text_x, lc);
        }

        // scroll hint
        if ui.shown.len() > ui.spec.rows {
            let track = row * ui.spec.rows as f64;
            let frac = ui.spec.rows as f64 / ui.shown.len() as f64;
            let th = (track * frac).max(12.0);
            let ty = y + (track - th) * ui.scroll as f64 / (ui.shown.len() - ui.spec.rows) as f64;
            fill_rounded(&cr, w - 4.0, ty, 2.0, th, 1.0, p.surface2);
        }

        // status
        if !ui.status.is_empty() {
            let sy = if compact { h - pad / 2.0 } else { h - pad - ui.lay.status / 2.0 };
            let c = if ui.busy { p.yellow } else if ui.confirm.is_some() { p.peach } else { p.red };
            ui.small.draw_clipped(&cr, &ui.status, ui.lay.pad + 4.0, sy, w - ui.lay.pad * 2.0, c);
        } else {
            let hint = match ui.kind {
                Kind::Audio => "Enter: set default   ←/→: volume",
                Kind::Wifi | Kind::Bluetooth if ui.spec.filterable => "Enter: connect",
                Kind::Bluetooth => "Enter: connect   Space: on/off",
                Kind::Power => "Enter: choose   Esc: close",
                _ => "",
            };
            if !hint.is_empty() {
                ui.small.draw(&cr, hint, ui.lay.pad + 4.0, h - ui.lay.pad - ui.lay.status / 2.0, p.overlay0);
            }
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// Draw `text` with the characters in `marks` (char indices) in `hc`; plain and clipped if
/// it doesn't fit. Returns the width.
fn draw_marked(cr: &cairo::Context, font: &Font, text: &str, marks: &[usize], (x, cy, max_w): (f64, f64, f64), c: Rgb, hc: Rgb) -> f64 {
    if marks.is_empty() || font.measure(cr, text).0 > max_w {
        return font.draw_clipped(cr, text, x, cy, max_w, c);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut cx = x;
    let mut i = 0;
    while i < chars.len() {
        let on = marks.contains(&i);
        let mut j = i;
        while j < chars.len() && marks.contains(&j) == on {
            j += 1;
        }
        let run: String = chars[i..j].iter().collect();
        cx += font.draw(cr, &run, cx, cy, if on { hc } else { c });
        i = j;
    }
    cx - x
}

/// A key and what it does ("⏎ open"), for the hint lines. Returns the width used.
fn key_hint(cr: &cairo::Context, ui: &Ui, key: &str, what: &str, x: f64, cy: f64, bg: Rgb) -> f64 {
    let p = &ui.pal;
    let (kw, _) = ui.small.measure(cr, key);
    let bw = kw + 10.0;
    fill_rounded(cr, x, cy - 9.0, bw, 18.0, 5.0, bg);
    ui.small.draw(cr, key, x + 5.0, cy, p.subtext1);
    let tw = ui.small.draw(cr, what, x + bw + 5.0, cy, p.overlay1);
    bw + 5.0 + tw
}

/// The app launcher: a vim-style search line, two-line rows, a mode line at the bottom.
fn draw_launcher(xc: &Xc, win: Window, gc: Gcontext, ui: &mut Ui) -> Res<()> {
    let surf = x::new_surface(ui.w, ui.h);
    let p = ui.pal.clone();
    let (w, h) = (ui.w as f64, ui.h as f64);
    let (pad, row) = (ui.lay.pad, ui.spec.row);
    {
        let cr = cairo::Context::new(&surf)?;
        x::panel_bg(&cr, w, h, p.base, p.surface1);
        x::set(&cr, p.lavender.mix(p.base, 0.35));
        cr.set_line_width(1.5);
        x::rounded(&cr, 0.75, 0.75, w - 1.5, h - 1.5, 12.0);
        cr.stroke()?;

        // search line: "/" prompt, the query, a caret while searching
        let (iy, ih, iw) = (pad, ui.lay.input, w - pad * 2.0);
        let cy = iy + ih / 2.0;
        if ui.search {
            fill_rounded(&cr, pad, iy, iw, ih, 10.0, p.crust);
            x::set(&cr, p.accent.mix(p.crust, 0.25));
            cr.set_line_width(1.5);
            x::rounded(&cr, pad + 0.75, iy + 0.75, iw - 1.5, ih - 1.5, 10.0);
            cr.stroke()?;
        } else {
            fill_rounded(&cr, pad, iy, iw, ih, 10.0, p.mantle);
        }
        let bold = ui.big.bold();
        let tx = pad + 16.0;
        if !ui.search && ui.query.is_empty() {
            // nothing searched: just a title
            bold.draw(&cr, "Apps", tx, cy, p.text);
        } else {
            // vim's search line: "/" then the query, with a caret while typing
            let slash = bold.draw(&cr, "/", tx, cy, if ui.search { p.accent } else { p.overlay1 });
            let qx = tx + slash + 6.0;
            let max_q = iw - (qx - pad) - 110.0;
            let typed = if ui.query.is_empty() {
                ui.big.draw_clipped(&cr, ui.spec.placeholder, qx + 4.0, cy, max_q, p.overlay0);
                0.0
            } else {
                ui.big.draw_clipped(&cr, &ui.query, qx, cy, max_q, if ui.search { p.text } else { p.subtext0 })
            };
            if ui.search {
                fill_rounded(&cr, qx + typed + 1.0, cy - 9.0, 2.0, 18.0, 1.0, p.rosewater);
            }
        }
        // right end: the keys that matter here
        let keys: &[(&str, &str)] = match (ui.search, ui.query.is_empty()) {
            (true, _) => &[("Esc", "done")],
            (false, false) => &[("/", "new"), ("Esc", "clear")],
            (false, true) => &[("/", "search"), ("q", "quit")],
        };
        let mut rx = w - pad - 12.0;
        for (k, what) in keys.iter().rev() {
            rx -= ui.small.measure(&cr, k).0 + 15.0 + ui.small.measure(&cr, what).0;
            key_hint(&cr, ui, k, what, rx, cy, p.surface0);
            rx -= 10.0;
        }

        // rows
        let top = rows_top(ui);
        if ui.shown.is_empty() {
            let msg = if ui.query.trim().is_empty() { "Loading apps…".to_string() } else { format!("No app matches — ⏎ runs “{}” as a command", ui.query.trim()) };
            ui.small.draw_clipped(&cr, &msg, pad + 16.0, top + row / 2.0, w - pad * 2.0 - 32.0, p.overlay1);
        }
        let isz = 30.0;
        let q = if ui.query.trim().is_empty() { String::new() } else { ui.query.trim().to_string() };
        for r in 0..ui.spec.rows {
            let idx = ui.scroll + r;
            let Some(&i) = ui.shown.get(idx) else { break };
            let it = ui.items[i].clone();
            let ry = top + r as f64 * row;
            let cy = ry + row / 2.0;
            let selected = idx == ui.sel;
            if selected {
                fill_rounded(&cr, pad, ry + 2.0, w - pad * 2.0, row - 4.0, 10.0, p.surface0);
                fill_rounded(&cr, pad + 5.0, ry + 14.0, 3.0, row - 28.0, 1.5, p.accent);
            }
            // icon: the app's own when the theme has it, else a glyph in a soft square
            let ix = pad + 18.0;
            let theme = ui.icon_theme.clone();
            let img = if it.image.is_empty() {
                None
            } else {
                ui.images
                    .entry(it.image.clone())
                    .or_insert_with(|| dusk_core::icons::lookup(&it.image, isz as u32, &theme).and_then(|f| dusk_core::icons::load(&f, isz as u32)))
                    .as_ref()
            };
            if let Some(s) = img {
                cr.set_source_surface(s, ix, (cy - isz / 2.0).round())?;
                cr.paint()?;
            } else {
                fill_rounded(&cr, ix, cy - isz / 2.0, isz, isz, 8.0, if selected { p.surface1 } else { p.surface0 });
                ui.font.draw_centered(&cr, it.icon, ix + isz / 2.0, cy, it.icon_color);
            }
            let text_x = ix + isz + 14.0;
            // what the keys do, on the selected row
            let mut right = w - pad - 12.0;
            if selected {
                let hints: Vec<(&str, &str)> = if it.extra == "calc" {
                    vec![("⏎", "copy")]
                } else if ui.nvidia == Some(true) {
                    vec![("⏎", "open"), (if ui.search { "C-⏎" } else { "n" }, "NVIDIA")]
                } else {
                    vec![("⏎", "open")]
                };
                for (k, what) in hints.iter().rev() {
                    let hw = ui.small.measure(&cr, k).0 + 15.0 + ui.small.measure(&cr, what).0;
                    right -= hw;
                    key_hint(&cr, ui, k, what, right, cy, p.surface1);
                    right -= 10.0;
                }
            }
            let max = right - text_x - 6.0;
            let marks = if q.is_empty() { vec![] } else { sources::match_positions(&it.label, &q) };
            let lc = if selected { p.text } else { p.subtext1 };
            if it.detail.is_empty() {
                draw_marked(&cr, &ui.big, &it.label, &marks, (text_x, cy, max), lc, p.accent);
            } else {
                draw_marked(&cr, &ui.big, &it.label, &marks, (text_x, cy - 8.0, max), lc, p.accent);
                ui.small.draw_clipped(&cr, &it.detail, text_x, cy + 11.0, max, if selected { p.subtext0 } else { p.overlay1 });
            }
        }

        // scrollbar
        if ui.shown.len() > ui.spec.rows {
            let track = row * ui.spec.rows as f64 - 8.0;
            let th = (track * ui.spec.rows as f64 / ui.shown.len() as f64).max(16.0);
            let ty = top + 4.0 + (track - th) * ui.scroll as f64 / (ui.shown.len() - ui.spec.rows) as f64;
            fill_rounded(&cr, w - 7.0, ty, 3.0, th, 1.5, p.surface2);
        }

        // mode line: NORMAL / SEARCH, the keys, how many apps
        let fy = h - pad - ui.lay.status / 2.0 + 6.0;
        x::set(&cr, p.surface0);
        cr.rectangle(pad, h - pad - ui.lay.status + 2.0, w - pad * 2.0, 1.0);
        cr.fill()?;
        let sb = ui.small.bold();
        let (mode, mc) = if ui.search { ("SEARCH", p.green) } else { ("NORMAL", p.accent) };
        let mw = sb.measure(&cr, mode).0 + 16.0;
        fill_rounded(&cr, pad, fy - 10.0, mw, 20.0, 6.0, mc);
        sb.draw(&cr, mode, pad + 8.0, fy, p.crust);
        let mut hx = pad + mw + 12.0;
        let count = format!("{}/{}", ui.shown.len().min(ui.sel + 1), ui.shown.len());
        let cw = ui.small.measure(&cr, &count).0;
        ui.small.draw(&cr, &count, w - pad - cw - 2.0, fy, p.overlay0);
        if !ui.status.is_empty() {
            ui.small.draw_clipped(&cr, &ui.status, hx, fy, w - hx - pad - cw - 12.0, p.peach);
        } else {
            let hints: &[(&str, &str)] = if ui.search {
                &[("C-n/p", "move"), ("⏎", "open"), ("C-u", "clear")]
            } else {
                &[("j/k", "move"), ("g/G", "top/end"), ("C-d/u", "page")]
            };
            for (k, what) in hints {
                let need = ui.small.measure(&cr, k).0 + 15.0 + ui.small.measure(&cr, what).0;
                if hx + need > w - pad - cw - 12.0 {
                    break;
                }
                hx += key_hint(&cr, ui, k, what, hx, fy, p.surface0) + 12.0;
            }
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}
