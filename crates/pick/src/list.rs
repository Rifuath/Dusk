//! Generic list popup used by apps / wifi / bluetooth / audio.
//!
//! The app launcher has its own look and vim-style keys (`key_launcher`, `draw_launcher`):
//! it opens in normal mode (j k move, ⏎ open, n open on the NVIDIA card, / search, q quit);
//! in search mode typing filters, ⏎ opens, Ctrl+⏎ opens on NVIDIA, Esc goes back. `?` lists
//! every key.

use crate::sources::{self, ic, Item, Kind, Outcome};
use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use crate::quick::{newest, wait};
use dusk_core::ui::{self, BtnKind, FieldState, Glide, Kit, RowState, EDGE, FOOT, INSET, TOP};
use dusk_core::x::{self, Font, Key, Keymap, Res, Xc};
use dusk_core::groups::{self, Popup};
use dusk_core::{Config, Palette, Rgb};
use std::sync::mpsc::{channel, Sender};
use std::collections::HashMap;
use std::sync::Arc;

/// Where a picker's parts are.
#[derive(Clone, Copy)]
struct Lay {
    /// The search field (or the launcher's tabs, in the same place).
    field: f64,
    /// The first row.
    rows: f64,
}

fn lay(kind: Kind, spec: &sources::Spec) -> Lay {
    match kind {
        Kind::Apps => Lay { field: 16.0, rows: 62.0 },
        Kind::Audio => Lay { field: TOP, rows: 108.0 },
        _ if spec.filterable => Lay { field: TOP, rows: TOP + 48.0 },
        _ => Lay { field: TOP, rows: TOP },
    }
}

fn height(l: &Lay, spec: &sources::Spec) -> u16 {
    (l.rows + spec.row * spec.rows as f64 + 10.0 + FOOT) as u16
}

/// The audio picker's level: from here, this long.
const SLIDER: (f64, f64) = (EDGE, TOP + 7.0);
/// The level in a row (an app's, the notifications'): from here, this long.
const APP_SLIDER: (f64, f64) = (170.0, 110.0);
/// The launcher's tabs.
const TABS_W: f64 = 300.0;

const APP_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up"), ("Tab", "All, Starred, Hidden")]),
    ("App", &[("⏎", "open it"), ("n", "open it on NVIDIA"), ("s", "star it"), ("x", "hide it"), ("/", "search")]),
    ("Anywhere", ui::ANYWHERE),
];
const AUDIO_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up")]),
    ("Sound", &[("⏎", "use this one"), ("h/l", "quieter, louder"), ("m", "mute")]),
    ("Anywhere", ui::ANYWHERE),
];

enum Msg {
    X(Event),
    /// The level is gliding: draw it where it is by now.
    Frame,
    Items(Vec<Item>),
    Toggle(Option<bool>),
    Outcome(Outcome),
    Busy(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    All,
    Starred,
    Hidden,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Tab::All => "all",
            Tab::Starred => "starred",
            Tab::Hidden => "hidden",
        }
    }
    fn from(s: &str) -> Tab {
        match s {
            "starred" => Tab::Starred,
            "hidden" => Tab::Hidden,
            _ => Tab::All,
        }
    }
}

struct Ui {
    kind: Kind,
    spec: sources::Spec,
    pal: Palette,
    k: Kit,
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
    /// Launcher: which tab (All, Starred, Hidden), your stars and hidden apps.
    tab: Tab,
    marks: sources::Marks,
    /// Audio: where the level's knob is drawn, and the level the mouse holds: an app's (its
    /// row's id) or the main one ("").
    vol_at: Glide,
    mute_at: Glide,
    drag: Option<String>,
    /// Launcher: Dusk's popups, found by a search, with their keys.
    popups: Vec<(&'static Popup, Option<String>)>,
    /// The lit row's star, for clicks: (x, y, w, h).
    star_hit: Option<(f64, f64, f64, f64)>,
    w: u16,
    h: u16,
}

pub fn run(xc: Xc, cfg: &Config, args: &Args, kind: Kind) -> Res<()> {
    let mut spec = sources::spec(kind);
    let pal = cfg.palette();
    // the sound devices are known at once: the popup is as tall as they need
    let first = if kind == Kind::Audio { sources::load(kind, &pal) } else { vec![] };
    if kind == Kind::Audio {
        spec.rows = first.len().clamp(2, 12);
    }
    let l = lay(kind, &spec);
    let h = height(&l, &spec);
    let w = spec.width;
    let rect = place(&xc, cfg, args, w, h);
    let level = (kind == Kind::Audio).then(|| dusk_core::pulse::level(false)).flatten().unwrap_or((0.0, false));
    let mut ui = Ui {
        kind,
        k: Kit::new(cfg),
        pal,
        items: first,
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
        tab: Tab::All,
        marks: if kind == Kind::Apps { sources::Marks::load() } else { Default::default() },
        vol_at: Glide::at(level.0),
        mute_at: Glide::at(level.1 as u8 as f64),
        drag: None,
        popups: if kind == Kind::Apps { popups(&crate::keys::load_config()) } else { vec![] },
        star_hit: None,
        nvidia: match dusk_core::gpu::state() {
            dusk_core::gpu::State::None => None,
            g => Some(!g.is_off()),
        },
        w,
        h,
        spec,
    };

    // the launcher opens on the tab you were on
    ui.tab = Tab::from(&ui.marks.tab);
    refilter(&mut ui);
    // sound opens on the devices: h and l are the main volume until you go up to an app
    ui.sel = ui.shown.iter().position(|&i| !ui.items[i].header && ui.items[i].level.is_none()).unwrap_or(ui.sel);
    clamp_scroll(&mut ui);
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
    let mut next: Option<Msg> = None;
    let mut moved = std::time::Instant::now();
    loop {
        let gliding = ui.vol_at.moving() || ui.mute_at.moving() || ui.items.iter().any(|i| i.level.is_some_and(|l| l.moving()));
        let Some(m) = next.take().or_else(|| wait(&rx, gliding, || Msg::Frame)) else { break };
        let mut redraw = true;
        let m = match m {
            Msg::X(e) => match ui.k.event(&xc, &keymap, e) {
                Some(e) => Msg::X(e),
                None => continue,
            },
            m => m,
        };
        match m {
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if k == Key::Char('?') && !ui.search && ui.password.is_none() {
                    let (name, keys) = if kind == Kind::Apps { ("Apps", APP_KEYS) } else { ("Sound", AUDIO_KEYS) };
                    ui.k.open_help(&xc, win, name, keys)?;
                    continue;
                }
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
            Msg::X(Event::MotionNotify(e)) if ui.drag.is_some() && e.state.contains(KeyButMask::BUTTON1) => {
                let (e, after) = newest(&rx, &mut moved, e, |m| match m {
                    Msg::X(Event::MotionNotify(e)) => Ok(e),
                    m => Err(m),
                });
                next = after;
                let id = ui.drag.clone().unwrap_or_default();
                level_from_x(&mut ui, &id, e.event_x as f64, true);
            }
            Msg::X(Event::MotionNotify(e)) => {
                ui.drag = None;
                redraw = hover(&mut ui, e.event_x as f64, e.event_y as f64);
            }
            Msg::X(_) => redraw = false,
            Msg::Frame => {}
            Msg::Items(mut items) => {
                // (read before you moved it, maybe)
                for it in items.iter_mut().filter(|i| i.level.is_some()) {
                    if let Some(old) = ui.items.iter().find(|o| o.id == it.id) {
                        it.level = old.level;
                    }
                }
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
        // (also the frame after a glide ends, whatever came in then: it's drawn where it stopped)
        if redraw || gliding {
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

/// Every popup but this one, and the key that opens it.
fn popups(conf: &str) -> Vec<(&'static Popup, Option<String>)> {
    groups::all().filter(|p| p.kinds[0] != "apps").map(|p| (p, p.key(conf))).collect()
}

/// Which apps a tab holds. A search looks through every app you haven't hidden, whatever
/// the tab (from the Hidden tab, through the hidden ones).
fn in_view(ui: &Ui, it: &Item, searching: bool) -> bool {
    if ui.kind != Kind::Apps {
        return true;
    }
    let hidden = ui.marks.hidden.contains(&it.id);
    match (ui.tab, searching) {
        (Tab::Hidden, _) => hidden,
        (_, true) | (Tab::All, false) => !hidden,
        (Tab::Starred, false) => !hidden && ui.marks.starred.contains(&it.id),
    }
}

fn refilter(ui: &mut Ui) {
    // the calculator row and the popups are found anew on every keystroke
    ui.items.retain(|it| it.extra != "calc" && it.extra != "popup");
    let q = ui.query.trim();
    if ui.tab == Tab::Hidden && ui.marks.hidden.is_empty() {
        ui.tab = Tab::All;
    }
    if !ui.spec.filterable || q.is_empty() {
        ui.shown = (0..ui.items.len()).filter(|&i| in_view(ui, &ui.items[i], false)).collect();
    } else {
        let mut scored: Vec<(i32, usize)> = ui
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| in_view(ui, it, true))
            .filter_map(|(i, it)| {
                let s = sources::score(&it.label, q).or_else(|| sources::score(&it.detail, q).map(|s| s - 400))?;
                Some((s, i))
            })
            .collect();
        if ui.tab != Tab::Hidden {
            for (p, _) in &ui.popups {
                let Some(s) = sources::popup_score(p, q) else { continue };
                scored.push((s, ui.items.len()));
                ui.items.push(Item { id: p.kinds[0].into(), detail: format!("Popup · {}", p.what), extra: "popup".into(), ..Item::new(p.icon, ui.pal.accent, p.name) });
            }
        }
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
        Key::Char('q') if !ui.spec.filterable => return false,
        Key::Up => move_sel(ui, -1),
        Key::Down | Key::Tab => move_sel(ui, 1),
        Key::Char('p') if ctrl => move_sel(ui, -1),
        Key::Char('n') if ctrl => move_sel(ui, 1),
        Key::Char('k') if !ui.spec.filterable => move_sel(ui, -1),
        Key::Char('j') if !ui.spec.filterable => move_sel(ui, 1),
        Key::PageUp => move_sel(ui, -(ui.spec.rows as i32)),
        Key::PageDown => move_sel(ui, ui.spec.rows as i32),
        Key::Left | Key::Char('h') if ui.kind == Kind::Audio => volume_step(ui, false),
        Key::Right | Key::Char('l') if ui.kind == Kind::Audio => volume_step(ui, true),
        Key::Char('m') if ui.kind == Kind::Audio => dusk_core::volume::toggle_mute(false),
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
/// The tabs there are: Hidden only once something is hidden.
fn tabs(ui: &Ui) -> Vec<Tab> {
    let mut t = vec![Tab::All, Tab::Starred];
    if !ui.marks.hidden.is_empty() {
        t.push(Tab::Hidden);
    }
    t
}

fn set_tab(ui: &mut Ui, t: Tab) {
    ui.tab = t;
    ui.marks.tab = t.name().into();
    ui.marks.save();
    ui.sel = 0;
    ui.scroll = 0;
    refilter(ui);
}

/// s: star or unstar the lit app (x: hide it, or bring it back from Hidden).
fn mark(ui: &mut Ui, hide: bool) {
    let Some(it) = ui.shown.get(ui.sel).map(|&i| ui.items[i].clone()) else { return };
    if it.extra == "calc" || it.extra == "popup" || it.id.is_empty() {
        return;
    }
    let set = if hide { &mut ui.marks.hidden } else { &mut ui.marks.starred };
    let now = if set.remove(&it.id) { false } else { set.insert(it.id.clone()) };
    ui.status = match (hide, now) {
        (false, true) => format!("Starred “{}”", it.label),
        (false, false) => format!("“{}” isn't starred now", it.label),
        (true, true) => format!("Hid “{}” · it's in the Hidden tab", it.label),
        (true, false) => format!("“{}” is back in the list", it.label),
    };
    ui.marks.save();
    let keep = ui.sel;
    refilter(ui);
    ui.sel = keep.min(ui.shown.len().saturating_sub(1));
    clamp_scroll(ui);
}

fn key_launcher(ui: &mut Ui, k: Key, ctrl: bool, tx: &Sender<Msg>, term: &str) -> bool {
    let half = (ui.spec.rows / 2) as i32;
    ui.status.clear();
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
        Key::Char('j') => move_sel(ui, 1),
        Key::Char('k') => move_sel(ui, -1),
        // the tabs: All, Starred (and Hidden); a search spans them all anyway
        Key::Tab => {
            let t = tabs(ui);
            let i = t.iter().position(|x| *x == ui.tab).unwrap_or(0);
            set_tab(ui, t[(i + 1) % t.len()]);
        }
        Key::Char('s') => mark(ui, false),
        Key::Char('x') => mark(ui, true),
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

/// Is the first word of `cmd` a program?
fn is_program(cmd: &str) -> bool {
    let Some(p) = cmd.split_whitespace().next() else { return false };
    if p.contains('/') {
        return std::path::Path::new(p).is_file();
    }
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| std::path::Path::new(d).join(p).is_file())
}

/// Nothing matches: a program by that name runs, anything else is looked for in Packages.
fn run_or_find(ui: &Ui, nvidia: bool) {
    let cmd = ui.query.trim();
    if is_program(cmd) {
        dusk_core::sys::spawn(&if nvidia { format!("prime-run {cmd}") } else { cmd.to_string() });
    } else {
        dusk_core::sys::spawn(&format!("dusk-pick packages --text '{}'", cmd.replace('\'', "")));
    }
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
    // an app that's playing (or the notifications) has nothing to choose, only its level
    if ui.shown.get(ui.sel).is_some_and(|&i| ui.items[i].level.is_some()) {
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
            if ui.kind == Kind::Apps && !ui.query.trim().is_empty() {
                run_or_find(ui, nvidia);
                return false;
            }
            return true;
        }
    };
    if item.extra == "popup" {
        return !groups::go(&item.id);
    }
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
    ui.lay.rows
}

fn row_at(ui: &Ui, x: f64, y: f64) -> Option<usize> {
    let top = rows_top(ui);
    if x < INSET || x > ui.w as f64 - INSET || y < top {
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
        4 | 5 if app_at(ui, x, y).is_some() => {
            ui.sel = app_at(ui, x, y).unwrap_or(ui.sel);
            volume_step(ui, button == 4);
            return true;
        }
        4 => {
            if ui.kind == Kind::Audio && (y < rows_top(ui) || ui.shown.len() <= ui.spec.rows) {
                sources::volume_step(true);
            } else {
                ui.scroll = ui.scroll.saturating_sub(1);
            }
            return true;
        }
        5 => {
            if ui.kind == Kind::Audio && (y < rows_top(ui) || ui.shown.len() <= ui.spec.rows) {
                sources::volume_step(false);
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
    // launcher: a click on a tab goes there; elsewhere on the search line starts searching
    if ui.kind == Kind::Apps && y < rows_top(ui) {
        if let Some(i) = (!ui.search && ui.query.is_empty()).then(|| Kit::tab_at(EDGE, ui.lay.field, TABS_W, tabs(ui).len(), x, y)).flatten() {
            let t = tabs(ui)[i];
            set_tab(ui, t);
        } else {
            ui.search = true;
        }
        return true;
    }
    // header toggle chip
    // a click on the level sets it, and holds it
    if ui.kind == Kind::Audio && (TOP - 4.0..TOP + 18.0).contains(&y) {
        level_from_x(ui, "", x, false);
        ui.drag = Some(String::new());
        return true;
    }
    if y < TOP && x > ui.w as f64 - 70.0 && ui.toggle.is_some() {
        flip_toggle(ui, tx);
        return true;
    }
    // the lit row's star
    if ui.kind == Kind::Apps && ui.star_hit.is_some_and(|(sx, sy, sw, sh)| x >= sx && x < sx + sw && y >= sy && y < sy + sh) {
        mark(ui, false);
        return true;
    }
    // nothing found: the button under it
    if ui.kind == Kind::Apps && ui.shown.is_empty() && !ui.query.trim().is_empty() {
        let b = Kit::empty_btn(ui.w as f64, empty_y(ui));
        if x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3 {
            run_or_find(ui, false);
            return false;
        }
        return true;
    }
    if let Some(r) = row_at(ui, x, y) {
        if ui.items[ui.shown[r]].header {
            return true;
        }
        ui.sel = r;
        if app_at(ui, x, y).is_some() {
            // (9: the knob's edge)
            if (APP_SLIDER.0 - 9.0..=APP_SLIDER.0 + APP_SLIDER.1 + 9.0).contains(&x) {
                let id = ui.items[ui.shown[r]].id.clone();
                level_from_x(ui, &id, x, false);
                ui.drag = Some(id);
            }
            return true;
        }
        return choose(ui, tx, term, false);
    }
    true
}

/// The row with its own level (an app's, the notifications'), under the mouse.
fn app_at(ui: &Ui, x: f64, y: f64) -> Option<usize> {
    row_at(ui, x, y).filter(|&r| ui.items[ui.shown[r]].level.is_some())
}

/// One step quieter or louder: the lit row's level, or everything.
fn volume_step(ui: &mut Ui, up: bool) {
    let app = ui.shown.get(ui.sel).map(|&i| &ui.items[i]).and_then(|it| Some((it.id.clone(), it.level?.to())));
    let Some((id, v)) = app else { return sources::volume_step(up) };
    let by = dusk_core::volume::STEP as f64;
    set_level(ui, &id, (v + if up { by } else { -by }).clamp(0.0, 100.0), false);
}

/// The mouse is at `x` on a level (`id`, as in `drag`): pressed there, or dragging it (`held`).
fn level_from_x(ui: &mut Ui, id: &str, x: f64, held: bool) {
    let (x0, len) = if id.is_empty() { (SLIDER.0, ui.w as f64 - SLIDER.0 * 2.0) } else { APP_SLIDER };
    set_level(ui, id, ((x - x0) / len).clamp(0.0, 1.0) * 100.0, held);
}

fn set_level(ui: &mut Ui, id: &str, v: f64, held: bool) {
    let at = if id.is_empty() {
        dusk_core::volume::set(v);
        &mut ui.vol_at
    } else {
        let Some(at) = ui.items.iter_mut().find(|i| i.id == id).and_then(|i| i.level.as_mut()) else { return };
        if id == sources::NOTES {
            sources::set_notes(v);
        } else {
            sources::set_app(id, v);
        }
        at
    };
    if held {
        at.hold(v);
        dusk_core::volume::drag(v);
    } else {
        at.go(v);
        dusk_core::volume::click(v);
    }
}

/// An app's icon, `size` px, loaded the first time it's drawn.
fn image<'a>(images: &'a mut HashMap<String, Option<cairo::ImageSurface>>, theme: &str, name: &str, size: u32) -> Option<&'a cairo::ImageSurface> {
    if name.is_empty() {
        return None;
    }
    images.entry(name.into()).or_insert_with(|| dusk_core::icons::lookup(name, size, theme).and_then(|f| dusk_core::icons::load(&f, size))).as_ref()
}

fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &mut Ui) -> Res<()> {
    let surf = if ui.kind == Kind::Apps { paint_launcher(ui)? } else { paint_list(ui)? };
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// Sound (and any other plain list): a title, one-line rows, the key line.
fn paint_list(ui: &mut Ui) -> Res<cairo::ImageSurface> {
    let vol = (ui.kind == Kind::Audio).then(dusk_core::sys::volume).flatten();
    // changed by the keys or the wheel: the knob glides there
    if let Some((v, _)) = vol.filter(|(v, _)| ui.vol_at.to().round() != *v as f64) {
        ui.vol_at.go(v as f64);
    }
    if let Some((_, m)) = vol.filter(|(_, m)| ui.mute_at.to() != *m as u8 as f64) {
        ui.mute_at.go(m as u8 as f64);
    }
    let surf = x::new_surface(ui.w, ui.h);
    let cr = cairo::Context::new(&surf)?;
    let (k, p) = (&ui.k, &ui.pal);
    let row = ui.spec.row;
    let (w, h) = (ui.w as f64, ui.h as f64);
    k.frame(&cr, w, h);
    let on = ui.items.iter().find(|i| i.active).map(|i| i.label.clone());
    let icon = match ui.kind {
        Kind::Audio => "", // drawn: it moves
        Kind::Wifi => "\u{f05a9}",
        Kind::Bluetooth => "\u{f00af}",
        Kind::Apps => ic::APP,
    };
    let sub = match (ui.kind, &on) {
        (Kind::Audio, Some(n)) => format!("Playing on {n}"),
        (Kind::Audio, None) => "Nothing to play on".into(),
        (_, Some(n)) => format!("Connected to {n}"),
        _ => "Not connected".into(),
    };
    let right = vol.map(|(v, m)| if m { "Muted".to_string() } else { format!("{v} %") }).unwrap_or_default();
    k.head(&cr, w, icon, p.accent, ui.spec.title, &sub, &right);
    if ui.kind == Kind::Audio {
        let bg = k.disc(&cr, (40.0, 38.0, 20.0), p.accent, p.base);
        ui::speaker(&cr, (40.0, 38.0, 10.0), ui.vol_at.now(), ui.mute_at.now(), p.accent, bg);
    }
    if let Some(on) = ui.toggle {
        k.switch(&cr, w - EDGE - 36.0, 28.0, on);
    }
    if let Some((_, m)) = vol {
        k.level(&cr, SLIDER.0, SLIDER.1, w - SLIDER.0 * 2.0, ui.vol_at.now() / 100.0, if m { k.quiet } else { p.accent }, true);
    }
    if let Some((it, pw)) = &ui.password {
        k.field(&cr, EDGE, ui.lay.field, w - EDGE * 2.0, ic::LOCK, &"•".repeat(pw.chars().count()), &format!("Password for {}", it.label), FieldState::Typing);
    } else if ui.spec.filterable {
        k.field(&cr, EDGE, ui.lay.field, w - EDGE * 2.0, ui::G_SEARCH, &ui.query, ui.spec.placeholder, FieldState::Typing);
    }

    let y = rows_top(ui);
    if ui.shown.is_empty() {
        let msg = match (ui.kind, ui.toggle) {
            (_, Some(false)) => "Turned off",
            (Kind::Wifi, _) => "Scanning…",
            (Kind::Bluetooth, _) => "Searching for devices…",
            _ => "No sound devices found",
        };
        k.s.draw(&cr, msg, EDGE, y + row / 2.0, k.quiet);
    }
    for r in 0..ui.spec.rows {
        let idx = ui.scroll + r;
        let Some(&i) = ui.shown.get(idx) else { break };
        let it = &ui.items[i];
        let ry = y + r as f64 * row;
        let cy = ry + row / 2.0;
        if it.header {
            k.caption(&cr, EDGE, cy + 2.0, &it.label);
            continue;
        }
        let s = RowState::of(idx == ui.sel, false);
        k.row(&cr, INSET, ry, w - INSET * 2.0, row, s);
        match image(&mut ui.images, &ui.icon_theme, &it.image, 20) {
            Some(i) => {
                cr.set_source_surface(i, EDGE - 2.0, (cy - 10.0).round())?;
                cr.paint()?;
            }
            None => k.i.draw_centered(&cr, it.icon, EDGE + 8.0, cy, it.icon_color),
        }
        if let Some(at) = &it.level {
            k.one(&cr, 48.0, cy, APP_SLIDER.0 - 48.0 - 16.0, &it.label, s);
            k.level(&cr, APP_SLIDER.0, cy, APP_SLIDER.1, at.now() / 100.0, p.accent, true);
            let said = if it.detail.is_empty() { format!("{:.0} %", at.to()) } else { it.detail.clone() };
            k.right(&cr, &said, w - EDGE, cy, k.quiet_on(s));
            continue;
        }
        let (t, c) = if it.active { ("in use".to_string(), p.peach) } else { (it.detail.clone(), k.quiet_on(s)) };
        let rw = if t.is_empty() { 0.0 } else { k.right(&cr, &t, w - EDGE, cy, c) };
        k.one(&cr, 48.0, cy, w - 48.0 - EDGE - rw - 10.0, &it.label, s);
    }
    k.scroll(&cr, w, y, row * ui.spec.rows as f64, ui.scroll, ui.spec.rows, ui.shown.len());

    let lit = ui.shown.get(ui.sel).map(|&i| ui.items[i].label.as_str()).unwrap_or("");
    let app = ui.shown.get(ui.sel).filter(|&&i| ui.items[i].level.is_some()).map(|_| format!("Only {lit}"));
    let keys: &[(&str, &str)] = if app.is_some() {
        &[("h/l", "volume"), ("?", "all keys")]
    } else if ui.kind == Kind::Audio { &[("⏎", "use"), ("h/l", "volume"), ("?", "all keys")] } else { &[("⏎", "connect"), ("?", "all keys")] };
    let (left, c) = match ui.status.as_str() {
        "" if ui.kind == Kind::Audio => (app.as_deref().unwrap_or(""), p.subtext0),
        "" => (lit, p.subtext0),
        s => (s, if ui.busy { p.accent } else { p.peach }),
    };
    k.foot(&cr, w, h, left, c, keys);
    drop(cr);
    Ok(surf)
}

/// Draw `text` with the characters in `marks` (char indices) in `hc`; plain and clipped if
/// it doesn't fit. Returns the width.
pub(crate) fn draw_marked(cr: &cairo::Context, font: &Font, text: &str, marks: &[usize], (x, cy, max_w): (f64, f64, f64), c: Rgb, hc: Rgb) -> f64 {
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

/// The middle of the list, where "nothing found" goes.
fn empty_y(ui: &Ui) -> f64 {
    (rows_top(ui) + ui.h as f64 - FOOT) / 2.0 - 10.0
}

/// The app launcher: tabs (or the search field), two-line rows, the mode and keys below.
fn paint_launcher(ui: &mut Ui) -> Res<cairo::ImageSurface> {
    let surf = x::new_surface(ui.w, ui.h);
    let p = ui.pal.clone();
    let (w, h) = (ui.w as f64, ui.h as f64);
    let row = ui.spec.row;
    let cr = cairo::Context::new(&surf)?;
    let k = &ui.k;
    k.frame(&cr, w, h);

    let fy = ui.lay.field;
    if !ui.search && ui.query.is_empty() {
        let t = tabs(ui);
        let items: Vec<(&str, String)> = t
            .iter()
            .map(|t| match t {
                Tab::All => ("All", ui.items.iter().filter(|i| !ui.marks.hidden.contains(&i.id)).count().to_string()),
                Tab::Starred => ("Starred", ui.marks.starred.iter().filter(|c| !ui.marks.hidden.contains(*c) && ui.items.iter().any(|it| &it.id == *c)).count().to_string()),
                Tab::Hidden => ("Hidden", ui.marks.hidden.len().to_string()),
            })
            .collect();
        k.tabs(&cr, EDGE, fy, TABS_W, &items, t.iter().position(|x| *x == ui.tab).unwrap_or(0), None);
        let sw = k.right(&cr, "search", w - EDGE, fy + 16.0, p.subtext0);
        k.key(&cr, w - EDGE - sw - 6.0 - k.key_w(&cr, "/"), fy + 16.0, "/");
    } else {
        k.field(&cr, EDGE, fy, w - EDGE * 2.0, ui::G_SEARCH, &ui.query, "An app, a popup, a sum or a command", if ui.search { FieldState::Typing } else { FieldState::Rest });
    }

    // rows
    ui.star_hit = None;
    let top = ui.lay.rows;
    let q = ui.query.trim().to_string();
    let program = ui.shown.is_empty() && is_program(&q);
    if ui.shown.is_empty() {
        let cy = empty_y(ui);
        if q.is_empty() && ui.items.is_empty() {
            k.empty(&cr, w, cy, ic::APP, "Loading apps…", "");
        } else if q.is_empty() {
            k.empty(&cr, w, cy, "\u{f04d2}", "No starred apps yet", "Press s on an app and it shows up here");
        } else {
            let (t, d, b) = if program {
                (format!("Run “{q}”?"), "It's a command, not an app.", "Run it")
            } else {
                (format!("No app called “{q}”"), "It may be in Packages.", "Look in Packages")
            };
            k.empty(&cr, w, cy, ui::G_SEARCH, &t, d);
            k.btn(&cr, Kit::empty_btn(w, cy), b, BtnKind::Main, false, false);
        }
    }
    let isz = 32.0;
    for r in 0..ui.spec.rows {
        let idx = ui.scroll + r;
        let Some(&i) = ui.shown.get(idx) else { break };
        let it = &ui.items[i];
        let ry = top + r as f64 * row;
        let cy = ry + row / 2.0;
        let s = RowState::of(idx == ui.sel, false);
        let bg = k.row(&cr, INSET, ry, w - INSET * 2.0, row, s);
        // icon: the app's own when the theme has it, else a glyph in a soft circle
        match image(&mut ui.images, &ui.icon_theme, &it.image, isz as u32) {
            Some(i) => {
                cr.set_source_surface(i, EDGE, (cy - isz / 2.0).round())?;
                cr.paint()?;
            }
            None => k.circle(&cr, (EDGE + 16.0, cy, 16.0), it.icon, it.icon_color, bg),
        }
        // starred: a yellow star at the end of the row, in every tab; the lit row shows an
        // outline one to click
        let mut right = w - EDGE;
        let popup = it.extra == "popup";
        if let Some(key) = ui.popups.iter().find(|(p, _)| popup && p.kinds[0] == it.id).and_then(|(_, key)| key.as_deref()) {
            right -= k.key_w(&cr, key);
            k.key(&cr, right, cy, key);
            right -= 12.0;
        }
        let starred = ui.marks.starred.contains(&it.id) && !popup;
        if (starred || s.lit()) && it.extra != "calc" && !popup && ui.tab != Tab::Hidden {
            right -= 16.0;
            let (g, c) = if starred { ("\u{f04ce}", p.yellow) } else { ("\u{f04d2}", p.subtext0) };
            k.i.draw_centered(&cr, g, right + 8.0, cy, c);
            if s.lit() {
                ui.star_hit = Some((right - 8.0, ry, 36.0, row));
            }
            right -= 12.0;
        }
        let tx = 64.0;
        let marks = if q.is_empty() { vec![] } else { sources::match_positions(&it.label, &q) };
        if it.detail.is_empty() {
            draw_marked(&cr, &k.b, &it.label, &marks, (tx, cy, right - tx), p.text, p.accent);
        } else {
            draw_marked(&cr, &k.b, &it.label, &marks, (tx, cy - 8.0, right - tx), p.text, p.accent);
            k.s.draw_clipped(&cr, &it.detail, tx, cy + 9.0, right - tx, k.quiet_on(s));
        }
    }
    k.scroll(&cr, w, top, row * ui.spec.rows as f64, ui.scroll, ui.spec.rows, ui.shown.len());

    // the mode, where you are, the keys
    let mode = if ui.search { ("SEARCH", p.green) } else { ("NORMAL", p.accent) };
    let calc = ui.shown.get(ui.sel).is_some_and(|&i| ui.items[i].extra == "calc");
    let enter = match (ui.shown.is_empty(), calc) {
        (true, _) if program => "run it",
        (true, _) => "look in Packages",
        (_, true) => "copy",
        _ => "open",
    };
    let popup = ui.shown.get(ui.sel).is_some_and(|&i| ui.items[i].extra == "popup");
    let nv = ui.nvidia == Some(true) && !calc && !popup && !ui.shown.is_empty();
    let mut keys: Vec<(&str, &str)> = vec![];
    if !ui.shown.is_empty() || !q.is_empty() {
        keys.push(("⏎", enter));
    }
    if ui.search {
        if nv {
            keys.push(("Ctrl+⏎", "NVIDIA"));
        }
        keys.push(("Esc", "done"));
    } else {
        if nv {
            keys.push(("n", "NVIDIA"));
        }
        if ui.tab == Tab::Hidden {
            keys.push(("x", "show again"));
        } else if !ui.shown.is_empty() && !popup {
            keys.push(("s", "star"));
        }
        keys.push(("?", "all keys"));
    }
    let left = if !ui.status.is_empty() {
        ui.status.clone()
    } else if ui.shown.is_empty() {
        String::new()
    } else if !q.is_empty() {
        format!("{} found", ui.shown.len())
    } else {
        format!("{} of {}", ui.sel + 1, ui.shown.len())
    };
    k.foot_mode(&cr, w, h, mode, &left, &keys);
    drop(cr);
    Ok(surf)
}

#[cfg(test)]
pub(crate) mod launcher_tests {
    use super::*;

    fn ui(marks: sources::Marks) -> Ui {
        let cfg = Config::load();
        let spec = sources::spec(Kind::Apps);
        let l = lay(Kind::Apps, &spec);
        let h = height(&l, &spec);
        let pal = cfg.palette();
        let app = |name: &str, cmd: &str, what: &str, icon: &str| {
            let mut it = Item::new(sources::ic::APP, pal.accent, name);
            it.id = cmd.into();
            it.detail = what.into();
            it.image = icon.into();
            it
        };
        let items = vec![
            app("Firefox", "firefox", "Web Browser", "firefox"),
            app("kitty", "kitty", "Terminal emulator", "kitty"),
            app("Thunar File Manager", "thunar", "File Manager", "org.xfce.thunar"),
            app("Avahi SSH Server Browser", "bssh", "Browse for Zeroconf-enabled SSH servers", "network-wired"),
            app("Spotify", "spotify", "Music Player", "spotify-client"),
            app("GIMP", "gimp", "Image Editor", "gimp"),
        ];
        let mut u = Ui {
            kind: Kind::Apps,
            k: Kit::new(&cfg),
            pal,
            items,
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
            tab: Tab::from(&marks.tab),
            marks,
            vol_at: Glide::at(0.0),
            mute_at: Glide::at(0.0),
            drag: None,
            popups: popups("bindsym Mod4+Shift+d exec dusk-pick storage\nbindsym Mod4+m exec dusk-pick monitor"),
            star_hit: None,
            nvidia: None,
            w: spec.width,
            h,
            spec,
        };
        refilter(&mut u);
        u
    }

    fn labels(u: &Ui) -> Vec<String> {
        u.shown.iter().map(|&i| u.items[i].label.clone()).collect()
    }

    #[test]
    fn tabs_stars_and_hiding() {
        let mut m = sources::Marks::default();
        m.starred.insert("spotify".into());
        m.hidden.insert("bssh".into());
        let mut u = ui(m);
        assert!(!labels(&u).contains(&"Avahi SSH Server Browser".to_string()), "hidden apps leave the list");
        assert_eq!(tabs(&u), vec![Tab::All, Tab::Starred, Tab::Hidden]);
        u.tab = Tab::Starred;
        refilter(&mut u);
        assert_eq!(labels(&u), vec!["Spotify"]);
        // a search from Starred looks through every app (not the hidden ones)
        u.query = "fire".into();
        refilter(&mut u);
        assert_eq!(labels(&u), vec!["Firefox"]);
        u.query = "avahi".into();
        refilter(&mut u);
        assert!(labels(&u).is_empty());
        // from Hidden, through the hidden ones; x there brings it back
        u.query.clear();
        u.tab = Tab::Hidden;
        refilter(&mut u);
        assert_eq!(labels(&u), vec!["Avahi SSH Server Browser"]);
        u.marks.hidden.remove("bssh"); // (mark() also saves; not in a test)
        refilter(&mut u);
        assert_eq!(u.tab, Tab::All, "no hidden apps left: back to All");
    }

    #[test]
    fn a_search_finds_popups() {
        let mut u = ui(sources::Marks::default());
        assert!(!labels(&u).contains(&"Storage".to_string()), "only when you look for one");
        for (q, first) in [("stor", "Storage"), ("clip", "Clipboard"), ("clean", "Storage"), ("timer", "Now"), ("thu", "Thunar File Manager"), ("spot", "Spotify")] {
            u.query = q.into();
            refilter(&mut u);
            assert_eq!(labels(&u)[0], first, "{q}");
        }
        u.query.clear();
        refilter(&mut u);
        assert_eq!(u.items.len(), 6, "and gone after it");
    }

    /// The audio popup with two apps playing, in both themes: on a device, an app and the
    /// notifications (also with their sound switched off).
    /// DUSK_AUDIO_PNG=dir cargo test -p dusk-pick launcher_tests::sound_picture
    #[test]
    fn sound_picture() {
        use dusk_core::config::PanelsConfig;
        let Ok(out) = std::env::var("DUSK_AUDIO_PNG") else { return };
        for theme in ["manhattan", "mocha"] {
            let cfg = Config { theme: theme.into(), ..Config::load() };
            let mut u = ui(sources::Marks::default());
            (u.kind, u.spec, u.pal, u.k) = (Kind::Audio, sources::spec(Kind::Audio), cfg.palette(), Kit::new(&cfg));
            let row = |icon, label: &str, image: &str, level: Option<f64>| Item { image: image.into(), level: level.map(Glide::at), ..Item::new(icon, u.pal.overlay2, label) };
            let head = |label: &str| Item { header: true, ..row("", label, "", None) };
            u.items = vec![
                sources::notes_row(&PanelsConfig { notify_volume: 60, ..Default::default() }, &u.pal),
                head("PLAYING"),
                row("\u{f075a}", "Firefox", "firefox", Some(40.0)),
                row("\u{f075a}", "A player with a long name", "", Some(100.0)),
                head("OUTPUT"),
                Item { active: true, icon_color: u.pal.peach, ..row(ic::SPEAKER, "Built-in Audio Analog Stereo", "", None) },
                head("INPUT"),
                Item { detail: "80%".into(), ..row(ic::MIC, "Built-in Microphone", "", None) },
            ];
            u.spec.rows = u.items.len();
            u.lay = lay(Kind::Audio, &u.spec);
            (u.w, u.h) = (u.spec.width, height(&u.lay, &u.spec));
            refilter(&mut u);
            for (name, sel) in [("device", 5), ("app", 2), ("notifications", 0), ("off", 0)] {
                u.sel = sel;
                if name == "off" {
                    u.items[0] = sources::notes_row(&PanelsConfig { notify_volume: 60, notify_sound: false, ..Default::default() }, &u.pal);
                }
                paint_list(&mut u).unwrap().write_to_png(&mut std::fs::File::create(format!("{out}/sound-{theme}-{name}.png")).unwrap()).unwrap();
            }
        }
    }

    /// DUSK_LAUNCHER_PNG=dir cargo test -p dusk-pick launcher_tests::pictures
    #[test]
    pub(crate) fn pictures() {
        let Ok(out) = std::env::var("DUSK_LAUNCHER_PNG") else { return };
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let mut m = sources::Marks::default();
        m.starred.insert("firefox".into());
        m.starred.insert("spotify".into());
        m.hidden.insert("bssh".into());
        let mut u = ui(m);
        u.sel = 1;
        paint_launcher(&mut u).unwrap().write_to_png(&mut std::fs::File::create(out.join("1-all.png")).unwrap()).unwrap();
        u.tab = Tab::Starred;
        refilter(&mut u);
        u.status = "Starred “Spotify”".into();
        paint_launcher(&mut u).unwrap().write_to_png(&mut std::fs::File::create(out.join("2-starred.png")).unwrap()).unwrap();
        u.status.clear();
        u.search = true;
        u.query = "th".into();
        refilter(&mut u);
        paint_launcher(&mut u).unwrap().write_to_png(&mut std::fs::File::create(out.join("3-search.png")).unwrap()).unwrap();
        u.query = "s".into();
        refilter(&mut u);
        paint_launcher(&mut u).unwrap().write_to_png(&mut std::fs::File::create(out.join("5-popups.png")).unwrap()).unwrap();
        u.query = "zzkrita".into();
        refilter(&mut u);
        paint_launcher(&mut u).unwrap().write_to_png(&mut std::fs::File::create(out.join("4-none.png")).unwrap()).unwrap();
    }
}
