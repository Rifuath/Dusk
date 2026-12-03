//! Generic list popup used by apps / wifi / bluetooth / audio / power.

use crate::sources::{self, ic, Item, Kind, Outcome};
use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette};
use std::sync::mpsc::{channel, Sender};
use std::collections::HashMap;
use std::sync::Arc;

const PAD: f64 = 8.0;
const HEAD: f64 = 24.0;
const INPUT: f64 = 28.0;
const STATUS: f64 = 20.0;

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
    /// App icons by name, loaded the first time a row shows them.
    images: HashMap<String, Option<cairo::ImageSurface>>,
    icon_theme: String,
    w: u16,
    h: u16,
}

pub fn run(xc: Xc, cfg: &Config, args: &Args, kind: Kind) -> Res<()> {
    let spec = sources::spec(kind);
    let pal = cfg.palette();
    let font = Font::new(&cfg.font);
    let input_h = if spec.filterable { INPUT + 6.0 } else { 0.0 };
    let h = (PAD * 2.0 + HEAD + input_h + spec.row * spec.rows as f64 + STATUS) as u16;
    let w = spec.width;
    let rect = place(&xc, args, w, h);
    let mut ui = Ui {
        kind,
        bold: font.bold(),
        small: font.sized(0.9),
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
        images: HashMap::new(),
        icon_theme: if cfg.gtk.icon_theme.is_empty() { dusk_core::icons::current_theme() } else { cfg.gtk.icon_theme.clone() },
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
        Key::Enter => return choose(ui, tx, term),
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

fn choose(ui: &mut Ui, tx: &Sender<Msg>, term: &str) -> bool {
    if ui.busy {
        return true;
    }
    let item = match ui.shown.get(ui.sel).map(|&i| ui.items[i].clone()) {
        Some(i) if !i.header => i,
        _ => {
            // Launcher: run whatever was typed.
            if ui.kind == Kind::Apps && !ui.query.trim().is_empty() {
                dusk_core::sys::spawn(ui.query.trim());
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
        let out = sources::activate(kind, &item, &term);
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
    PAD + HEAD + if ui.spec.filterable { INPUT + 6.0 } else { 0.0 }
}

fn row_at(ui: &Ui, x: f64, y: f64) -> Option<usize> {
    let top = rows_top(ui);
    if x < PAD || x > ui.w as f64 - PAD || y < top {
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
        _ => return true,
    }
    // header toggle chip
    if y < PAD + HEAD && x > ui.w as f64 - 60.0 && ui.toggle.is_some() {
        flip_toggle(ui, tx);
        return true;
    }
    if let Some(r) = row_at(ui, x, y) {
        if ui.items[ui.shown[r]].header {
            return true;
        }
        ui.sel = r;
        return choose(ui, tx, term);
    }
    true
}

fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &mut Ui) -> Res<()> {
    let surf = x::new_surface(ui.w, ui.h);
    let p = &ui.pal;
    let row = ui.spec.row;
    let (w, h) = (ui.w as f64, ui.h as f64);
    {
        let cr = cairo::Context::new(&surf)?;
        x::panel_bg(&cr, w, h, p.base, p.surface1);

        // header
        let hy = PAD + HEAD / 2.0;
        ui.bold.draw(&cr, ui.spec.title, PAD + 2.0, hy, p.text);
        if let Some(on) = ui.toggle {
            let (cw, ch) = (34.0, 16.0);
            let cx = w - PAD - cw;
            fill_rounded(&cr, cx, hy - ch / 2.0, cw, ch, ch / 2.0, if on { p.green } else { p.surface1 });
            let knob = if on { cx + cw - ch + 2.0 } else { cx + 2.0 };
            fill_rounded(&cr, knob, hy - ch / 2.0 + 2.0, ch - 4.0, ch - 4.0, (ch - 4.0) / 2.0, if on { p.crust } else { p.overlay1 });
        } else if ui.kind == Kind::Audio {
            if let Some((v, m)) = dusk_core::sys::volume() {
                let t = if m { "muted".to_string() } else { format!("{v}%  ◂ ▸") };
                let (tw, _) = ui.small.measure(&cr, &t);
                ui.small.draw(&cr, &t, w - PAD - tw, hy, p.subtext0);
            }
        }

        // input
        let mut y = PAD + HEAD;
        if ui.spec.filterable || ui.password.is_some() {
            let iy = y + 2.0;
            fill_rounded(&cr, PAD, iy, w - PAD * 2.0, INPUT, 6.0, p.surface0);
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
            ui.font.draw(&cr, icon, PAD + 8.0, iy + INPUT / 2.0, p.accent);
            let tx = PAD + 28.0;
            let tw = ui.font.draw_clipped(&cr, &text, tx, iy + INPUT / 2.0, w - PAD * 2.0 - 40.0, color);
            // caret
            let typed = ui.password.as_ref().map(|p| !p.1.is_empty()).unwrap_or(!ui.query.is_empty());
            let cx = if typed { tx + tw + 1.0 } else { tx };
            x::set(&cr, p.rosewater);
            cr.rectangle(cx, iy + 7.0, 1.5, INPUT - 14.0);
            cr.fill()?;
            y += INPUT + 6.0;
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
            ui.small.draw(&cr, msg, PAD + 10.0, y + row / 2.0, p.overlay1);
        }
        for r in 0..ui.spec.rows {
            let idx = ui.scroll + r;
            let Some(&i) = ui.shown.get(idx) else { break };
            let it = &ui.items[i];
            let ry = y + r as f64 * row;
            let cy = ry + row / 2.0;
            if it.header {
                ui.small.draw(&cr, &it.label, PAD + 6.0, cy + 2.0, p.overlay1);
                continue;
            }
            let selected = idx == ui.sel;
            if selected {
                fill_rounded(&cr, PAD, ry + 1.0, w - PAD * 2.0, row - 2.0, 6.0, p.surface0);
                x::set(&cr, p.accent);
                cr.rectangle(PAD, ry + 6.0, 2.0, row - 12.0);
                cr.fill()?;
            }
            // real app icon when the theme has one, else the Nerd Font glyph
            let isz = (row - 14.0).clamp(16.0, 32.0);
            let mut text_x = PAD + 30.0;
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
                text_x = PAD + 12.0 + isz + 12.0;
            }
            if let Some(s) = img {
                cr.set_source_surface(s, PAD + 12.0, (cy - isz / 2.0).round())?;
                cr.paint()?;
            } else if row > 30.0 {
                ui.font.draw_centered(&cr, it.icon, PAD + 12.0 + isz / 2.0, cy, it.icon_color);
            } else {
                ui.font.draw(&cr, it.icon, PAD + 9.0, cy, it.icon_color);
            }
            let mut right = w - PAD - 8.0;
            if it.active {
                let (cw, _) = ui.font.measure(&cr, ic::CHECK);
                ui.font.draw(&cr, ic::CHECK, right - cw, cy, p.green);
                right -= cw + 6.0;
            }
            if !it.detail.is_empty() {
                let max_detail = (w * 0.35).min(right - PAD - 80.0);
                let (dw, _) = ui.small.measure(&cr, &it.detail);
                let dw = dw.min(max_detail);
                ui.small.draw_clipped(&cr, &it.detail, right - dw, cy, max_detail, p.overlay2);
                right -= dw + 8.0;
            }
            let lc = if it.active || selected { p.text } else { p.subtext1 };
            ui.font.draw_clipped(&cr, &it.label, text_x, cy, right - text_x, lc);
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
            let sy = h - PAD - STATUS / 2.0;
            let c = if ui.busy { p.yellow } else if ui.confirm.is_some() { p.peach } else { p.red };
            ui.small.draw_clipped(&cr, &ui.status, PAD + 4.0, sy, w - PAD * 2.0, c);
        } else {
            let hint = match ui.kind {
                Kind::Audio => "Enter: set default   ←/→: volume",
                Kind::Wifi | Kind::Bluetooth if ui.spec.filterable => "Enter: connect",
                Kind::Bluetooth => "Enter: connect   Space: on/off",
                Kind::Power => "Enter: choose   Esc: close",
                _ => "",
            };
            if !hint.is_empty() {
                ui.small.draw(&cr, hint, PAD + 4.0, h - PAD - STATUS / 2.0, p.overlay0);
            }
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}
