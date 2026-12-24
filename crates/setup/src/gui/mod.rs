//! Dusk Settings — the graphical side of `dusk`.
//!
//! Change something, press Apply: your config is saved, i3/kitty configs are regenerated,
//! and the running session reloads (bar, wallpaper, borders, colours) in place.
//!
//! Keyboard: j / k move between settings, h / l change one, Enter toggles or presses, Tab (or
//! J / K, or 1–9, 0) changes page, / searches every setting, q or Esc closes.

mod barmods;
mod defapps;
mod displays;
mod find;
mod fonts;
mod icons;
mod job;
mod term;
mod ui;
mod wallaccent;
mod wallconv;
mod wallthumb;
mod work;

use crate::detect::{detect, Hw};
use crate::render;
use dusk_core::dnd::DndEvent;
use dusk_core::theme::ACCENTS;
use dusk_core::x::{self, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use dusk_core::ui::{BtnKind, FieldState, Keys, Kit, RowState, ANYWHERE, G_ALERT, G_CHECK, G_SEARCH};
use ui::{Act, Fonts, Input, Persist, Ui, R};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

/// Narrowest the sidebar gets; it grows to fit the longest page name in the chosen font.
const SIDEBAR_MIN: f64 = 220.0;
const FOOTER: f64 = 60.0;
const ROW: f64 = 44.0;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Appearance,
    Bar,
    Wallpaper,
    Lock,
    Power,
    Keyboard,
    Terminal,
    Mouse,
    Displays,
    Fonts,
    Comfort,
    Panels,
    Sound,
    Notes,
    Defaults,
    Icons,
    System,
}

const PAGES: [(Page, &str, &str); 17] = [
    (Page::Appearance, "\u{f03d8}", "Appearance"),
    (Page::Bar, "\u{f056e}", "Top bar"),
    (Page::Wallpaper, "\u{f02e9}", "Wallpaper"),
    (Page::Lock, "\u{f033e}", "Lock screen"),
    (Page::Power, "\u{f0594}", "Night & power"),
    (Page::Keyboard, "\u{f030c}", "Keyboard & apps"),
    (Page::Terminal, "\u{f018d}", "Terminal"),
    (Page::Mouse, "\u{f037d}", "Mouse & touchpad"),
    (Page::Displays, "\u{f0379}", "Displays"),
    (Page::Fonts, "\u{f06d6}", "Fonts"),
    (Page::Comfort, "\u{f02e6}", "Comfort"),
    (Page::Panels, "\u{f009a}", "Notifications & sharing"),
    (Page::Sound, "\u{f057e}", "Sound"),
    (Page::Notes, "\u{f082e}", "Notes"),
    (Page::Defaults, "\u{f003b}", "Default apps"),
    (Page::Icons, "\u{f024b}", "Apps & icons"),
    (Page::System, "\u{f0493}", "System"),
];

const MODULES: [(&str, &str); 29] = [
    ("logo", "Logo (app launcher)"),
    ("context", "Contexts (sessions)"),
    ("launchers", "Launcher icons"),
    ("caffeine", "Keep awake button"),
    ("media", "Media controls"),
    ("workspaces", "Workspaces"),
    ("windows", "Window icons"),
    ("mode", "i3 mode (resize…)"),
    ("cpu", "CPU usage"),
    ("mem", "Memory used"),
    ("disk", "Disk free"),
    ("drives", "USB drives (when one is plugged in)"),
    ("tray", "Tray (apps running in the background)"),
    ("updates", "Updates (when there are some)"),
    ("packages", "Package installing (while one runs)"),
    ("theme", "Settings button"),
    ("keyboard", "Keyboard language (with more than one)"),
    ("volume", "Volume"),
    ("brightness", "Brightness"),
    ("battery", "Battery"),
    ("bluetooth", "Bluetooth"),
    ("wifi", "Wi-Fi / network"),
    ("nakaiy", "Nakaiy (its name in Dhivehi)"),
    ("clock", "Clock"),
    ("screenshot", "Screenshot button"),
    ("eyedropper", "Eyedropper (colour picker)"),
    ("quick", "Quick settings"),
    ("status", "Status (Wi-Fi, Bluetooth, volume, battery)"),
    ("power", "Power button"),
];

pub(super) enum Msg {
    X(Event),
    Log(String),
    JobDone(Result<(), String>),
    IconLog(String),
    IconDone(&'static str, Result<(), String>),
    FontDone(Result<Vec<String>, String>),
    ConvLog(String),
    ConvDone(Result<PathBuf, String>),
    /// A task from the work queue finished.
    Done(work::Done),
    /// Something is loading: turn the spinners.
    Tick,
}

/// The wallpaper's thumbnail and accent colour, for `path`.
struct WallPreview {
    path: PathBuf,
    loading: bool,
    surf: Option<cairo::ImageSurface>,
    accent: Option<Rgb>,
}

pub(super) struct App {
    pub(super) cfg: Config,
    saved: String,
    page: Page,
    pub(super) status: (String, bool),
    /// Hardware facts (None until the background check is back).
    hw: Option<Hw>,
    /// Slow work runs here, off the UI thread.
    queue: work::Queue,
    /// For timers that wake the window (the display countdown).
    tx: Sender<Msg>,
    password: String,
    job_running: bool,
    log: Vec<String>,
    browser: Option<Vec<PathBuf>>,
    browser_scroll: usize,
    /// The page scrolled down this far (when it's taller than the window), and for which page.
    page_scroll: (Page, f64),
    /// The pictures list is being (re)scanned.
    browser_loading: bool,
    /// Last scan of the picture folders, shown at once next time while it's re-checked.
    pics: Option<Vec<PathBuf>>,
    wall: Option<WallPreview>,
    wall_text: String,
    /// Installed Nerd Fonts (None while fontconfig is being asked).
    fonts_installed: Option<Vec<String>>,
    /// Families added by the last font install (shown first as chips).
    fonts_new: Vec<String>,
    pub(super) fonts_job: bool,
    font_path: String,
    /// Fonts in ~/.local/share/fonts (None = reload on next view).
    fonts_added: Option<Vec<fonts::Added>>,
    fonts_added_loading: bool,
    /// Keyboard languages X knows (code, name), read once; and what's typed to add one.
    kb_all: Option<Vec<(String, String)>>,
    kb_query: String,
    fonts_scroll: usize,
    /// Added font waiting for a second click to confirm deletion.
    font_confirm: Option<String>,
    /// Something is being dragged over the window.
    drop_over: bool,
    pub(super) screen_w: u16,
    /// Sidebar width for the current font.
    side: f64,
    pub(super) conv_job: bool,
    pub(super) conv_ctl: job::Job,
    pub(super) conv_line: String,
    /// Is ffmpeg installed? Checked once, when first needed.
    ffmpeg: Option<bool>,
    /// Top bar → Modules: the module being dragged.
    mod_drag: Option<barmods::Drag>,
    /// The file browser is choosing a profile picture (not a wallpaper).
    browse_avatar: bool,
    /// The file browser is choosing the lock screen's picture.
    browse_lock: bool,
    /// A wallpaper was just picked in the chooser: set it now (after the frame, not inside it).
    set_wall_now: bool,
    /// The same for the lock and login screens' picture.
    set_lock_now: bool,
    /// Monitors connected now (Displays page; None: read them again).
    monitors: Option<Vec<dusk_core::display::Monitor>>,
    /// A new monitor setup waiting to be kept: since when, and the one to go back to.
    displays_keep: Option<(std::time::Instant, dusk_core::config::DisplaysConfig)>,
    /// Go back to it now (the Displays page's Go back, or the time ran out).
    displays_revert: bool,
    /// A small preview of the lock screen's picture (the file it's of).
    lock_thumb: Option<(PathBuf, Option<cairo::ImageSurface>)>,
    /// the picture chooser's thumbnails, kept while Settings is open
    thumbs: std::collections::HashMap<PathBuf, Thumb>,
    /// ~/.face as drawn in Settings (None = not loaded yet; Some(None) = there isn't one).
    avatar: Option<Option<cairo::ImageSurface>>,
    /// Top bar → Clock format: the list of formats is open; "Custom" was picked.
    clock_open: bool,
    clock_custom: bool,
    pub(super) icons: icons::IconState,
    /// Which app opens what (the Default apps page).
    defapps: defapps::State,
    /// The "/" search over every setting.
    search: Option<Search>,
    /// The accent before "Accent from wallpaper" was switched on (switching off brings it back).
    accent_before: Option<String>,
    /// q / Esc was pressed once with unsaved changes; the next one closes anyway.
    quit_armed: bool,
    /// What Undo took back (the settings as they were): undoing again brings it back.
    undone: Option<String>,
    /// `?` was pressed.
    want_help: bool,
}

/// Only one Dusk Settings at a time. The open one owns this X selection; the X server drops
/// it when that process exits (crash included), so there's no lock file to go stale.
/// Claimed before the window is mapped, and checked after, so two quick launches can't both win.
fn claim_single_instance(xc: &Xc, win: Window) -> Res<bool> {
    let sel = xc.conn.intern_atom(false, b"_DUSK_SETTINGS")?.reply()?.atom;
    if xc.conn.get_selection_owner(sel)?.reply()?.owner != x11rb::NONE {
        return Ok(false);
    }
    xc.conn.set_selection_owner(win, sel, x11rb::CURRENT_TIME)?;
    Ok(xc.conn.get_selection_owner(sel)?.reply()?.owner == win)
}

/// Focus the Dusk Settings that's already open (i3 switches to its workspace).
fn focus_running() {
    if let Ok(mut i3) = dusk_core::i3::I3::connect() {
        let _ = i3.command(r#"[class="dusk-settings"] focus"#);
    }
}

impl App {
    /// Hardware facts; waits for the background check if it isn't back yet (rare: it's quick).
    fn hw(&mut self) -> &Hw {
        self.hw.get_or_insert_with(detect)
    }
}

fn refresh_hw(app: &App) {
    app.queue.push(|| {
        let hw = detect();
        Box::new(move |app: &mut App| app.hw = Some(hw))
    });
}

/// Ask fontconfig for the installed Nerd Fonts (can take a while right after an install).
fn refresh_fonts(app: &mut App) {
    app.queue.push(|| {
        let v = installed_nerd_fonts();
        Box::new(move |app: &mut App| app.fonts_installed = Some(v))
    });
}

struct Search {
    query: String,
    sel: usize,
    entries: Vec<find::Entry>,
}

/// The settings window's state, before anything is shown.
fn new_app(cfg: Config, tx: &Sender<Msg>, screen_w: u16) -> App {
    let queue = work::Queue::new(tx.clone());
    App {
        tx: tx.clone(),
        saved: cfg.to_toml(),
        wall_text: cfg.wallpaper.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
        cfg,
        page: Page::Appearance,
        status: (String::new(), false),
        hw: None,
        queue,
        password: String::new(),
        job_running: false,
        log: vec![],
        browser: None,
        browser_scroll: 0,
        page_scroll: (Page::Appearance, 0.0),
        browser_loading: false,
        pics: None,
        wall: None,
        fonts_installed: None,
        fonts_new: vec![],
        fonts_job: false,
        font_path: String::new(),
        fonts_added: None,
        fonts_added_loading: false,
        kb_all: None,
        kb_query: String::new(),
        fonts_scroll: 0,
        font_confirm: None,
        drop_over: false,
        screen_w,
        side: SIDEBAR_MIN,
        conv_job: false,
        conv_ctl: job::Job::default(),
        conv_line: String::new(),
        ffmpeg: None,
        mod_drag: None,
        browse_avatar: false,
        browse_lock: false,
        set_wall_now: false,
        set_lock_now: false,
        monitors: None,
        displays_keep: None,
        displays_revert: false,
        lock_thumb: None,
        thumbs: Default::default(),
        avatar: None,
        clock_open: false,
        clock_custom: false,
        icons: icons::IconState::default(),
        defapps: defapps::State::default(),
        search: None,
        accent_before: None,
        quit_armed: false,
        undone: None,
        want_help: false,
    }
}

pub fn run() -> Res<()> {
    let cfg = Config::load();
    let xc = Arc::new(Xc::connect()?);
    let (mut w, mut h) = (860u16, 600u16);
    let base = cfg.palette().base;
    let mon = xc.primary_monitor();
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(
        xc.depth,
        win,
        xc.root,
        mon.x + (mon.w as i16 - w as i16) / 2,
        mon.y + (mon.h as i16 - h as i16) / 2,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        xc.visual,
        // the theme's background from the start, not a black flash before the first frame
        &CreateWindowAux::new().background_pixel(((base.0 as u32) << 16) | ((base.1 as u32) << 8) | base.2 as u32).event_mask(
            EventMask::EXPOSURE
                | EventMask::KEY_PRESS
                | EventMask::BUTTON_PRESS
                | EventMask::BUTTON_RELEASE
                | EventMask::POINTER_MOTION
                | EventMask::STRUCTURE_NOTIFY,
        ),
    )?;
    xc.set_title(win, "Dusk Settings", "dusk-settings")?;
    xc.conn.change_property32(PropMode::REPLACE, win, xc.atoms.WM_PROTOCOLS, AtomEnum::ATOM, &[xc.atoms.WM_DELETE_WINDOW])?;
    // WM_NORMAL_HINTS: min size
    let mut hints = [0u32; 18];
    hints[0] = 16; // PMinSize
    hints[5] = 720;
    hints[6] = 500;
    xc.conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_NORMAL_HINTS, AtomEnum::WM_SIZE_HINTS, &hints)?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    if !claim_single_instance(&xc, win)? {
        // already open: bring that window up instead of opening a second one
        focus_running();
        return Ok(());
    }
    xc.conn.map_window(win)?;
    xc.conn.flush()?;
    let keymap = Keymap::load(&xc)?;
    let mut dnd = dusk_core::dnd::Dnd::new(&xc, win)?;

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

    let mut app = new_app(cfg, &tx, xc.primary_monitor().w);
    // the slow checks run behind the first frame
    refresh_hw(&app);
    refresh_fonts(&mut app);
    let mut inp = Input::default();
    let mut st = Persist::default();

    // the "all keys" popup is run by a Kit that lives as long as the window
    let mut help = Kit::new(&app.cfg);
    let mut redraw = true;
    'outer: loop {
        if redraw {
            // Frames run until nothing changes (a click can alter layout).
            for _ in 0..3 {
                let changed = frame(&xc, win, gc, w, h, &mut app, &mut inp, &mut st, &tx)?;
                inp.click = None;
                inp.wheel = 0;
                inp.keys.clear();
                if !changed {
                    break;
                }
            }
            st.act = None;
            st.reveal = false;
            if std::mem::take(&mut app.set_wall_now) {
                set_wallpaper_now(&mut app);
                redraw = true;
                continue;
            }
            if std::mem::take(&mut app.set_lock_now) {
                set_lock_picture_now(&mut app);
                redraw = true;
                continue;
            }
            if std::mem::take(&mut app.displays_revert) || app.displays_keep.as_ref().is_some_and(|(t, _)| t.elapsed().as_secs() >= displays::KEEP_SECS) {
                revert_displays(&mut app);
                redraw = true;
                continue;
            }
        }
        redraw = false;
        let Ok(first) = rx.recv() else { break };
        // Coalesce bursts (mouse motion floods) into a single repaint.
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        for msg in batch {
            let msg = match msg {
                Msg::X(e) => match help.event(&xc, &keymap, e) {
                    Some(e) => Msg::X(e),
                    None => continue,
                },
                m => m,
            };
            match msg {
                Msg::X(Event::Expose(e)) => redraw |= e.count == 0,
                Msg::X(Event::ConfigureNotify(e)) => {
                    if (e.width, e.height) != (w, h) {
                        w = e.width;
                        h = e.height;
                        redraw = true;
                    }
                }
                Msg::X(Event::ClientMessage(e)) => {
                    if dnd.is_dnd(e.type_) {
                        let ev = dnd.client_message(&xc, win, &e);
                        redraw |= on_drop(&mut app, ev, dnd.over, &tx);
                    } else if e.type_ == xc.atoms.WM_PROTOCOLS && e.data.as_data32()[0] == xc.atoms.WM_DELETE_WINDOW {
                        break 'outer;
                    }
                }
                Msg::X(Event::SelectionNotify(e)) => {
                    let ev = dnd.selection_notify(&xc, win, &e);
                    redraw |= on_drop(&mut app, ev, dnd.over, &tx);
                }
                Msg::X(Event::MotionNotify(e)) => {
                    inp.mouse = (e.event_x as f64, e.event_y as f64);
                    redraw = true;
                }
                Msg::X(Event::ButtonPress(e)) => {
                    inp.mouse = (e.event_x as f64, e.event_y as f64);
                    match e.detail {
                        1 => {
                            inp.click = Some(inp.mouse);
                            inp.down = true;
                        }
                        4 => inp.wheel -= 1,
                        5 => inp.wheel += 1,
                        _ => {}
                    }
                    redraw = true;
                }
                Msg::X(Event::ButtonRelease(e)) => {
                    if e.detail == 1 {
                        inp.down = false;
                        st.active = None;
                        redraw = true;
                    }
                }
                Msg::X(Event::KeyPress(e)) => {
                    let (k, ctrl) = keymap.lookup(e.detail, e.state);
                    let shift = e.state.contains(KeyButMask::SHIFT);
                    if on_key(&mut app, &mut st, &mut inp, (k, ctrl, shift), w, &tx) {
                        break 'outer;
                    }
                    if std::mem::take(&mut app.want_help) {
                        help = Kit::new(&app.cfg);
                        help.open_help(&xc, win, "Settings", KEYS)?;
                    }
                    redraw = true;
                }
                Msg::X(_) => {}
                Msg::Log(l) => {
                    app.log.push(l);
                    if app.log.len() > 400 {
                        app.log.drain(..100);
                    }
                    redraw = true;
                }
                Msg::IconLog(l) => {
                    // git/curl progress uses \r to redraw one line: keep only the latest part
                    let last = l.rsplit('\r').find(|s| !s.trim().is_empty()).unwrap_or("").to_string();
                    app.icons.last_line = strip_ansi(&last);
                    redraw = true;
                }
                Msg::IconDone(id, r) => {
                    app.icons.job = None;
                    app.icons.refresh();
                    app.icons.previews.clear();
                    match r {
                        Ok(()) => {
                            // apply what was just installed
                            if let Some(e) = icons::CATALOG.iter().find(|e| e.id == id) {
                                if let Some(t) = e.provides.iter().find(|p| app.icons.installed.iter().any(|t| t.id == **p)) {
                                    if e.kind == icons::Kind::Cursor {
                                        app.cfg.gtk.cursor_theme = t.to_string();
                                    } else {
                                        app.cfg.gtk.icon_theme = t.to_string();
                                    }
                                    apply(&mut app);
                                }
                                app.status = (format!("{} installed ✓", e.name), false);
                                app.icons.last_line.clear();
                            }
                        }
                        Err(e) if e == job::CANCELLED => {
                            app.status = ("Install cancelled — nothing was left behind".into(), false);
                            app.icons.last_line.clear();
                        }
                        Err(e) => app.status = (format!("Install failed: {e}"), true),
                    }
                    redraw = true;
                }
                Msg::Done(f) => {
                    f(&mut app);
                    redraw = true;
                }
                Msg::Tick => redraw = true,
                Msg::FontDone(r) => {
                    app.fonts_job = false;
                    refresh_fonts(&mut app);
                    app.fonts_added = None;
                    match r {
                        Ok(fams) => {
                            app.status = match fams.len() {
                                0 => ("Fonts installed ✓".into(), false),
                                1 => (format!("Installed {} ✓ — click it below to use it", fams[0]), false),
                                n => (format!("Installed {n} font families ✓ — click one below to use it"), false),
                            };
                            app.fonts_new = fams;
                            app.font_path.clear();
                        }
                        Err(e) => app.status = (format!("Font install failed: {e}"), true),
                    }
                    redraw = true;
                }
                Msg::ConvLog(l) => {
                    app.conv_line = l;
                    redraw = true;
                }
                Msg::ConvDone(r) => {
                    app.conv_job = false;
                    app.conv_line.clear();
                    match r {
                        Ok(out) => {
                            let mb = std::fs::metadata(&out).map(|m| m.len() as f64 / 1048576.0).unwrap_or(0.0);
                            app.wall_text = out.display().to_string();
                            apply(&mut app);
                            app.status = (format!("Wallpaper converted ({mb:.1} MB) and applied ✓"), false);
                        }
                        Err(e) if e == job::CANCELLED => app.status = ("Conversion cancelled".into(), false),
                        Err(e) => app.status = (format!("Convert failed: {e}"), true),
                    }
                    redraw = true;
                }
                Msg::JobDone(r) => {
                    app.job_running = false;
                    refresh_hw(&app);
                    app.status = match r {
                        Ok(()) => ("Done ✓".into(), false),
                        Err(e) => (e, true),
                    };
                    redraw = true;
                }
            }
        }
    }
    Ok(())
}

const KEYS: &[Keys] = &[
    ("Move", &[("j", "next setting"), ("k", "the one before"), ("g", "the first"), ("G", "the last"), ("Tab", "next page"), ("⇧Tab", "page before"), ("1-9", "that page")]),
    ("Change", &[("l", "more, or on"), ("h", "less, or off"), ("⏎", "switch, press or type"), ("Ctrl+S", "apply"), ("u", "undo the changes")]),
    ("Find", &[("/", "search every setting")]),
    ("Anywhere", ANYWHERE),
];

/// A key press (key, ctrl, shift). Returns true to close the window.
fn on_key(app: &mut App, st: &mut Persist, inp: &mut Input, (k, ctrl, shift): (x::Key, bool, bool), w: u16, tx: &Sender<Msg>) -> bool {
    use x::Key;
    if ctrl && k == Key::Char('s') {
        apply(app);
        return false;
    }
    if ctrl && k == Key::Char('q') {
        return true;
    }
    let esc = k == Key::Escape || (ctrl && k == Key::Char('['));
    let close = esc || (k == Key::Char('q') && !ctrl);
    if !close {
        app.quit_armed = false;
    }
    // typing into a text field: the field gets everything
    if st.focus.is_some() {
        inp.keys.push((k, ctrl));
        return false;
    }
    if let Some(s) = app.search.as_mut() {
        let hits = find::search(&s.entries, &s.query);
        let last = hits.len().saturating_sub(1);
        match k {
            _ if esc => app.search = None,
            Key::Enter => {
                if let Some(&i) = hits.get(s.sel) {
                    let e = s.entries[i].clone();
                    go(app, st, &e);
                }
            }
            Key::Tab if shift => s.sel = s.sel.saturating_sub(1),
            Key::Down | Key::Tab => s.sel = (s.sel + 1).min(last),
            Key::Char('n' | 'j') if ctrl => s.sel = (s.sel + 1).min(last),
            Key::Up => s.sel = s.sel.saturating_sub(1),
            Key::Char('p' | 'k') if ctrl => s.sel = s.sel.saturating_sub(1),
            Key::Char('u') if ctrl => {
                s.query.clear();
                s.sel = 0;
            }
            Key::Backspace => {
                if s.query.pop().is_none() {
                    app.search = None;
                } else {
                    s.sel = 0;
                }
            }
            Key::Char(c) if !ctrl => {
                s.query.push(c);
                s.sel = 0;
            }
            _ => {}
        }
        return false;
    }
    let at = PAGES.iter().position(|p| p.0 == app.page).unwrap_or(0);
    let act = |st: &mut Persist, a: Act| {
        if st.kbd.is_some() {
            st.act = Some(a);
        }
    };
    match k {
        _ if close => {
            let dirty = app.cfg.to_toml() != app.saved;
            if app.browser.is_some() {
                app.browser = None;
                st.kbd = None;
            } else if let Some(button) = app.defapps.close() {
                st.kbd = Some(button);
                st.reveal = true;
            } else if dirty && !app.quit_armed {
                app.quit_armed = true;
                app.status = ("Not applied yet. q again closes without them, Ctrl+S applies".into(), true);
            } else {
                return true;
            }
        }
        Key::Char('j') | Key::Down => st.move_focus(1),
        Key::Char('k') | Key::Up => st.move_focus(-1),
        Key::Char('d') if ctrl => st.move_focus(5),
        Key::Char('u') if ctrl => st.move_focus(-5),
        Key::PageDown => st.move_focus(5),
        Key::PageUp => st.move_focus(-5),
        Key::Char('g') | Key::Home => st.focus_edge(false),
        Key::Char('G') | Key::End => st.focus_edge(true),
        Key::Char('h') | Key::Left => act(st, Act::Dec),
        Key::Char('l') | Key::Right => act(st, Act::Inc),
        Key::Enter | Key::Char(' ') => act(st, Act::Activate),
        Key::Tab if shift => set_page(app, st, (at + PAGES.len() - 1) % PAGES.len()),
        Key::Tab | Key::Char('J') => set_page(app, st, (at + 1) % PAGES.len()),
        Key::Char('K') => set_page(app, st, (at + PAGES.len() - 1) % PAGES.len()),
        Key::Char(c @ '0'..='9') if !ctrl => {
            let n = c as usize - '0' as usize;
            set_page(app, st, if n == 0 { 9 } else { n - 1 });
        }
        Key::Char('/') if app.browser.is_none() => open_search(app, w, tx),
        Key::Char('?') => app.want_help = true,
        Key::Char('u') if app.browser.is_none() => undo(app),
        _ => inp.keys.push((k, ctrl)),
    }
    false
}

fn set_page(app: &mut App, st: &mut Persist, i: usize) {
    if let Some(p) = PAGES.get(i) {
        app.page = p.0;
        app.browser = None;
        st.kbd = None;
        st.focus = None;
    }
}

/// Open a search result: its page, with its control focused.
fn go(app: &mut App, st: &mut Persist, e: &find::Entry) {
    set_page(app, st, e.page);
    st.kbd = e.id;
    st.reveal = true;
    app.search = None;
}

fn open_search(app: &mut App, w: u16, tx: &Sender<Msg>) {
    let entries = build_index(app, w, tx);
    app.search = Some(Search { query: String::new(), sel: 0, entries });
}

/// Every page drawn once off screen (tall, so nothing scrolls away) to collect its settings.
fn build_index(app: &mut App, w: u16, tx: &Sender<Msg>) -> Vec<find::Entry> {
    const H: f64 = 2400.0;
    let pal = app.cfg.palette();
    let (family, _) = app.cfg.font_parts();
    let fonts = Fonts::new(&pal, &family);
    let Ok(surf) = cairo::ImageSurface::create(cairo::Format::Rgb24, w as i32, H as i32) else { return vec![] };
    let Ok(cr) = cairo::Context::new(&surf) else { return vec![] };
    let mut inp = Input { mouse: (-1e4, -1e4), ..Default::default() };
    let mut st = Persist::default();
    let keep = (app.page, app.icons.scroll, app.fonts_scroll, app.status.clone());
    let mut out = vec![];
    for (i, (pg, _, label)) in PAGES.iter().enumerate() {
        out.push(find::Entry { page: i, page_label: label.to_string(), label: label.to_string(), desc: String::new(), id: None, is_page: true });
        app.page = *pg;
        app.icons.scroll = 0.0;
        app.fonts_scroll = 0;
        let mut ui = Ui::new(&cr, &pal, &fonts, &mut inp, &mut st);
        ui.index = Some(vec![]);
        let area = R::new(app.side + 24.0, 22.0, w as f64 - app.side - 48.0, H - FOOTER - 22.0);
        render_page(&mut ui, app, area, tx);
        for r in ui.index.take().unwrap_or_default() {
            out.push(find::Entry { page: i, page_label: label.to_string(), label: r.label, desc: r.desc, id: r.id, is_page: false });
        }
    }
    (app.page, app.icons.scroll, app.fonts_scroll, app.status) = keep;
    out
}

fn render_page(ui: &mut Ui, app: &mut App, area: R, tx: &Sender<Msg>) {
    match app.page {
        Page::Appearance => page_appearance(ui, app, area),
        Page::Bar => page_bar(ui, app, area),
        Page::Wallpaper => page_wallpaper(ui, app, area, tx),
        Page::Lock => page_lock(ui, app, area),
        Page::Power => page_power(ui, app, area),
        Page::Keyboard => page_keyboard(ui, app, area),
        Page::Terminal => term::page(ui, app, area),
        Page::Mouse => page_mouse(ui, app, area),
        Page::Displays => displays::page(ui, app, area),
        Page::Fonts => page_fonts(ui, app, area, tx),
        Page::Comfort => page_comfort(ui, app, area),
        Page::Panels => page_panels(ui, app, area),
        Page::Sound => page_sound(ui, app, area),
        Page::Notes => page_notes(ui, app, area),
        Page::Defaults => defapps::page(ui, app, area),
        Page::Icons => icons::page(ui, app, area, tx),
        Page::System => page_system(ui, app, area, tx),
    }
    ui.flush_row();
}

/// Dims what's behind a panel over the window.
fn dim(ui: &Ui) {
    let (r, g, b) = ui.p.crust.f();
    ui.cr.set_source_rgba(r, g, b, 0.66);
    let _ = ui.cr.paint();
}

/// A panel over the window, in the popups' look. Draws from its own corner until `restore`.
fn panel(ui: &Ui, r: R) {
    let _ = ui.cr.save();
    ui.cr.translate(r.x, r.y);
    x::rounded(ui.cr, 0.0, 0.0, r.w, r.h, 12.0);
    ui.cr.clip();
    ui.f.k.frame(ui.cr, r.w, r.h);
}

/// The search box and its results, over everything.
fn search_overlay(ui: &mut Ui, app: &mut App, fw: f64, fh: f64) {
    let (p, k) = (ui.p, &ui.f.k);
    dim(ui);
    let Some(s) = app.search.as_mut() else { return };
    let hits = find::search(&s.entries, &s.query);
    s.sel = s.sel.min(hits.len().saturating_sub(1));
    const RH: f64 = 48.0;
    const LIST: f64 = 68.0;
    let pw = (fw - 80.0).min(560.0);
    let max_rows = (((fh - 80.0 - LIST - 48.0) / RH).floor() as usize).clamp(1, 9);
    let shown = hits.len().clamp(if hits.is_empty() { 3 } else { 1 }, max_rows);
    let at = R::new(((fw - pw) / 2.0).round(), 40.0, pw, LIST + shown as f64 * RH + 8.0 + 40.0);
    panel(ui, at);
    k.field(ui.cr, 20.0, 20.0, pw - 40.0, G_SEARCH, &s.query, "Search every setting", FieldState::Typing);
    if !s.query.is_empty() {
        k.right(ui.cr, &format!("{} found", hits.len()), pw - 38.0, 38.0, k.quiet);
    }
    let first = s.sel.saturating_sub(max_rows - 1);
    if hits.is_empty() {
        k.empty(ui.cr, pw, LIST + shown as f64 * RH / 2.0 - 4.0, G_SEARCH, "No setting matches", "Try one word, like gaps or sleep");
    }
    let mut chosen = None;
    for (row, &i) in hits.iter().enumerate().skip(first).take(max_rows) {
        let e = &s.entries[i];
        let y = LIST + (row - first) as f64 * RH;
        let (hov, clicked) = ui.hit(ui::id(&format!("sr/{i}")), R::new(at.x + 8.0, at.y + y, pw - 16.0, RH));
        let st = RowState::of(row == s.sel, hov);
        k.row(ui.cr, 8.0, y, pw - 16.0, RH, st);
        k.i.draw_centered(ui.cr, PAGES[e.page].1, 30.0, y + RH / 2.0, if st.lit() { p.accent } else { k.quiet });
        // which page it's on, at the right
        let pl = if e.is_page { "page" } else { e.page_label.as_str() };
        let w = k.right(ui.cr, pl, pw - 20.0, y + RH / 2.0, k.quiet_on(st));
        let max = pw - 20.0 - w - 12.0 - 52.0;
        if e.desc.is_empty() {
            k.one(ui.cr, 52.0, y + RH / 2.0, max, &e.label, st);
        } else {
            k.two(ui.cr, 52.0, y + RH / 2.0, max, &e.label, &e.desc, st);
        }
        if clicked {
            chosen = Some(e.clone());
        }
    }
    k.scroll(ui.cr, pw, LIST, shown as f64 * RH, first, max_rows, hits.len());
    let on = hits.get(s.sel).map(|&i| format!("Opens {}", s.entries[i].page_label)).unwrap_or_default();
    k.foot(ui.cr, pw, at.h, &on, p.subtext0, &[("↑ ↓", "choose"), ("⏎", "go"), ("Esc", "back")]);
    let _ = ui.cr.restore();
    if let Some(e) = chosen {
        go(app, ui.st, &e);
        ui.inp.click = None;
    } else if let Some(c) = ui.inp.click {
        if !at.contains(c) {
            app.search = None;
            ui.inp.click = None;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn frame(xc: &Xc, win: Window, gc: Gcontext, w: u16, h: u16, app: &mut App, inp: &mut Input, st: &mut Persist, tx: &Sender<Msg>) -> Res<bool> {
    let surf = x::new_surface(w, h);
    let more = paint(&surf, w, h, app, inp, st, tx)?;
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(more)
}

/// One frame of the window onto `surf`. True when something changed and another frame is
/// wanted (the caller runs up to three).
fn paint(surf: &cairo::ImageSurface, w: u16, h: u16, app: &mut App, inp: &mut Input, st: &mut Persist, tx: &Sender<Msg>) -> Res<bool> {
    let before = app.cfg.to_toml();
    // "Wallpaper" accent: follow the wallpaper as it changes
    if app.cfg.accent_from_wallpaper {
        if let Some(c) = wallpaper_accent(app) {
            app.cfg.accent = c.to_hex();
        }
    }
    let pal = app.cfg.palette();
    let (family, _) = app.cfg.font_parts();
    let fonts = Fonts::new(&pal, &family);
    let had_click = inp.click.is_some();
    let again;
    {
        let cr = cairo::Context::new(surf)?;
        let mut ui = Ui::new(&cr, &pal, &fonts, inp, st);
        let (fw, fh) = (w as f64, h as f64);
        // room for the icon, the longest page name and its number key
        let longest = PAGES.iter().map(|p| ui.measure(&ui.f.body, p.2)).fold(0.0, f64::max);
        app.side = (longest + 92.0).clamp(SIDEBAR_MIN, (fw * 0.34).max(SIDEBAR_MIN)).round();
        x::set(&cr, pal.base);
        cr.paint()?;

        // The search box takes the mouse: hide it from what's underneath.
        let hidden = app.search.is_some().then(|| (ui.inp.click.take(), std::mem::replace(&mut ui.inp.mouse, (-1e4, -1e4)), std::mem::take(&mut ui.inp.wheel)));
        let mut want_search = sidebar(&mut ui, app, fh);
        // Modal file browser eats input first.
        if app.browser.is_some() {
            browser(&mut ui, app, fw, fh);
        } else {
            page_scrolled(&mut ui, app, fw, fh, tx);
            footer(&mut ui, app, fw, fh);
        }
        if let Some((click, mouse, wheel)) = hidden {
            (ui.inp.click, ui.inp.mouse, ui.inp.wheel) = (click, mouse, wheel);
            search_overlay(&mut ui, app, fw, fh);
            want_search = false;
        }
        if app.drop_over {
            drop_overlay(&mut ui, fw, fh);
        }
        // A click on empty space drops text focus.
        if ui.inp.click.is_some() {
            ui.st.focus = None;
        }
        ui.st.hover = ui.hovered;
        ui.st.order = std::mem::take(&mut ui.order);
        again = ui.again || want_search;
        if want_search {
            open_search(app, w, tx);
        }
    }
    let changed = app.cfg.to_toml() != before;
    if changed {
        app.status = (String::new(), false);
        app.undone = None;
    }
    Ok(changed || (had_click && inp.click.is_none()) || again)
}

/// The page, clipped above the footer and scrolled when it's taller than the window: the wheel
/// (where nothing inside takes it) scrolls, and the keyboard focus is kept in view.
fn page_scrolled(ui: &mut Ui, app: &mut App, fw: f64, fh: f64, tx: &Sender<Msg>) {
    let view = R::new(app.side, 0.0, fw - app.side, fh - FOOTER);
    if app.page_scroll.0 != app.page {
        app.page_scroll = (app.page, 0.0);
        if app.page == Page::Defaults {
            defapps::refresh(app);
        }
    }
    let scroll = app.page_scroll.1;
    // the page sees the pointer in its own (scrolled) coordinates; a click on the footer isn't its
    let mouse = ui.inp.mouse;
    let click = ui.inp.click;
    ui.inp.mouse = if view.contains(mouse) { (mouse.0, mouse.1 + scroll) } else { (-1e4, -1e4) };
    ui.inp.click = click.filter(|&c| view.contains(c)).map(|c| (c.0, c.1 + scroll));
    let offered = ui.inp.click.is_some();
    let _ = ui.cr.save();
    ui.cr.rectangle(view.x, view.y, view.w, view.h);
    ui.cr.clip();
    ui.cr.translate(0.0, -scroll);
    ui.bottom.set(0.0);
    let area = R::new(app.side + 24.0, 22.0, fw - app.side - 48.0, fh - FOOTER - 22.0);
    render_page(ui, app, area, tx);
    let _ = ui.cr.restore();
    // put back what the page didn't use
    ui.inp.mouse = mouse;
    if !(offered && ui.inp.click.is_none()) {
        ui.inp.click = click;
    }

    let content = ui.bottom.get() + 20.0;
    let max = (content - view.h).max(0.0);
    let mut s = scroll;
    if ui.inp.wheel != 0 && view.contains(mouse) {
        s += ui.inp.wheel as f64 * 48.0;
        ui.inp.wheel = 0;
    }
    if ui.st.reveal {
        if let Some(k) = ui.kbd_r {
            if k.y - 12.0 < s {
                s = k.y - 12.0;
            } else if k.y + k.h + 12.0 > s + view.h {
                s = k.y + k.h + 12.0 - view.h;
            }
        }
    }
    s = s.clamp(0.0, max);
    if s != scroll {
        app.page_scroll.1 = s;
        ui.again = true;
    }
    // a thin scrollbar when there's more
    if max > 0.0 {
        ui.f.k.scroll_px(ui.cr, fw - 4.0, 8.0, view.h - 16.0, scroll * (view.h - 16.0) / view.h, content * (view.h - 16.0) / view.h);
    }
}

// ---------------------------------------------------------------- chrome

/// Returns true when the search box was clicked.
fn sidebar(ui: &mut Ui, app: &mut App, fh: f64) -> bool {
    let (p, k) = (ui.p, &ui.f.k);
    ui.rect(R::new(0.0, 0.0, app.side, fh), 0.0, k.card);
    dusk_core::icons::draw_logo(ui.cr, include_str!("../../../../assets/dusk.svg"), 26.0, 30.0, 26);
    k.t.draw(ui.cr, "Settings", 46.0, 31.0, p.text);
    k.right(ui.cr, &format!("v{}", env!("CARGO_PKG_VERSION")), app.side - 16.0, 31.0, k.quiet);
    let sr = R::new(12.0, 54.0, app.side - 24.0, 36.0);
    let (_, sclick) = ui.hit(ui::id("nav/search"), sr);
    k.field(ui.cr, sr.x, sr.y, sr.w, G_SEARCH, "", "Search", FieldState::Rest);
    // seventeen pages, closer together in a low window
    let rh = ((fh - 102.0 - 12.0) / PAGES.len() as f64).floor().clamp(28.0, 36.0);
    for (i, (pg, icon, label)) in PAGES.into_iter().enumerate() {
        let r = R::new(8.0, 102.0 + i as f64 * rh, app.side - 16.0, rh);
        let (hov, clicked) = ui.hit(ui::id(&format!("nav/{label}")), r);
        if clicked {
            app.page = pg;
            ui.st.focus = None;
            ui.st.kbd = None;
        }
        let st = RowState::of(app.page == pg, hov);
        if st != RowState::Rest {
            // (the Kit's hover fill is this card's own colour)
            ui.rect(r, 8.0, if st.lit() { p.surface0 } else { p.surface0.mix(k.card, 0.5) });
        }
        if st.lit() {
            ui.rect(R::new(r.x, r.y + 9.0, 3.0, r.h - 18.0), 1.5, p.accent);
        }
        let cy = r.y + rh / 2.0;
        k.i.draw_centered(ui.cr, icon, r.x + 22.0, cy, if st.lit() { p.accent } else { p.subtext0 });
        let room = if i < 10 { 62.0 } else { 50.0 };
        (if st.lit() { &k.b } else { &k.f }).draw_clipped(ui.cr, label, r.x + 42.0, cy, r.w - room, if st.lit() { p.text } else { p.subtext0 });
        if i < 10 {
            k.right(ui.cr, &format!("{}", (i + 1) % 10), r.x + r.w - 10.0, cy, k.quiet_on(st));
        }
    }
    sclick
}

/// The bar along the bottom: what's changed and not applied yet, Undo and Apply; when there's
/// nothing to apply, the keys.
fn footer(ui: &mut Ui, app: &mut App, fw: f64, fh: f64) {
    let (p, k) = (ui.p, &ui.f.k);
    let y = fh - FOOTER;
    ui.rect(R::new(app.side, y, fw - app.side, FOOTER), 0.0, k.card);
    let changes = changes(&app.saved, &app.cfg.to_toml());
    let n = changes.len();
    let x0 = app.side + 24.0;
    let cy = y + FOOTER / 2.0;
    let apply_r = R::new(fw - 24.0 - 104.0, cy - 18.0, 104.0, 36.0);
    let undo_r = R::new(apply_r.x - 112.0, cy - 18.0, 104.0, 36.0);
    let undoable = n > 0 || app.undone.is_some();
    let end = if undoable { undo_r.x } else { apply_r.x } - 16.0;
    let (msg, err) = &app.status;
    if !msg.is_empty() {
        let c = if *err { p.red } else { p.green };
        k.f.draw_centered(ui.cr, if *err { G_ALERT } else { G_CHECK }, x0 + 6.0, cy, c);
        k.f.draw_clipped(ui.cr, msg.trim_end_matches(" ✓"), x0 + 20.0, cy, end - x0 - 20.0, c);
    } else if n > 0 {
        let t = format!("{n} change{}: {}", if n == 1 { "" } else { "s" }, changes.join(", "));
        k.f.draw_clipped(ui.cr, &t, x0, cy, end - x0, p.subtext1);
    } else {
        k.foot_row(ui.cr, x0, end + 20.0, cy + 20.0, "Everything is applied", p.subtext0, &[("j/k", "move"), ("h/l", "change"), ("?", "all keys")]);
    }
    if undoable && ui.button("revert", undo_r, if n > 0 { "Undo" } else { "Redo" }, false) {
        undo(app);
    }
    let (label, kind) = if n > 0 { (format!("Apply {n}"), BtnKind::Main) } else { ("Apply".to_string(), BtnKind::Plain) };
    if ui.button_as("apply", apply_r, &label, kind) {
        apply(app);
    }
}

/// Take the changes back; once more brings them back.
fn undo(app: &mut App) {
    let now = app.cfg.to_toml();
    let (to, back) = if now != app.saved {
        (app.saved.clone(), Some(now))
    } else {
        match app.undone.take() {
            Some(t) => (t, None),
            None => return,
        }
    };
    if let Ok(c) = toml_parse(&to) {
        app.cfg = c;
        app.wall_text = app.cfg.wallpaper.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        app.status = match back {
            Some(_) => ("Changes undone. u brings them back".into(), false),
            None => (String::new(), false),
        };
        app.undone = back;
    }
}

/// What differs between two config files, in words ("gaps", "clock format").
fn changes(a: &str, b: &str) -> Vec<String> {
    // "key = value" with its section; a list over several lines is one value
    fn values(t: &str) -> Vec<(String, String)> {
        let (mut section, mut v) = (String::new(), Vec::<(String, String)>::new());
        for l in t.lines().filter(|l| !l.trim().is_empty()) {
            if l.starts_with('[') {
                section = l.trim_matches(['[', ']']).to_string();
            } else if let Some((key, val)) = l.split_once(" = ").filter(|_| !l.starts_with([' ', ']'])) {
                v.push((format!("{section}.{key}"), val.to_string()));
            } else if let Some(last) = v.last_mut() {
                last.1.push_str(l);
            }
        }
        v
    }
    let (a, b) = (values(a), values(b));
    let get = |v: &[(String, String)], k: &str| v.iter().find(|x| x.0 == k).map(|x| x.1.clone());
    let mut keys: Vec<&String> = b.iter().map(|x| &x.0).collect();
    keys.extend(a.iter().map(|x| &x.0).filter(|k| get(&b, k).is_none()));
    let mut out: Vec<String> = vec![];
    for k in keys.into_iter().filter(|k| get(&a, k) != get(&b, k)) {
        let (section, key) = k.rsplit_once('.').unwrap_or(("", k));
        let name = match key {
            "darken" => "background darkness".into(),
            "font" => "font".into(),
            "left" | "center" | "right" if section == "bar" => "bar modules".into(),
            "path" if section == "wallpaper" => "wallpaper".into(),
            "wallpaper" if section == "lock" => "lock picture".into(),
            "opacity" if section == "bar" => "bar opacity".into(),
            "opacity" if section == "term" => "terminal opacity".into(),
            "opacity" if section == "notes" => "notes opacity".into(),
            "name" if section == "localsend" => "LocalSend name".into(),
            "folder" if section == "localsend" => "save folder".into(),
            "size" if section == "comfort" => "size of the bar and popups".into(),
            "labels" if section == "comfort" => "bar labels".into(),
            _ => key.replace('_', " "),
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn toml_parse(s: &str) -> Result<Config, String> {
    // Config implements Deserialize via dusk_core; go through the file format.
    let tmp = std::env::temp_dir().join(format!("dusk-revert-{}.toml", std::process::id()));
    std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
    let c = Config::load_from(&tmp);
    let _ = std::fs::remove_file(tmp);
    Ok(c)
}

/// The wallpaper picked in the chooser, on screen now: only the wallpaper is saved (other
/// unsaved changes stay unsaved, for Apply or Revert).
fn set_wallpaper_now(app: &mut App) {
    let Ok(mut saved) = toml_parse(&app.saved) else { return };
    saved.wallpaper.path = app.cfg.wallpaper.path.clone();
    app.hw();
    let before = toml_parse(&app.saved).unwrap_or_else(|_| saved.clone());
    match render::write_user(&saved, app.hw.as_ref().expect("hw"), false) {
        Ok(log) => {
            render::reload_session(&before, &saved, &log);
            app.saved = saved.to_toml();
            // the login screen shows this one too, unless it has its own
            dusk_core::config::sync_greeter(&saved);
            let name = saved.wallpaper.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            app.status = (format!("Wallpaper set: {name} ✓"), false);
        }
        Err(e) => app.status = (format!("Couldn't set the wallpaper: {e}"), true),
    }
}

/// Put back the monitor setup from before the last Apply (only that: other unsaved changes stay).
fn revert_displays(app: &mut App) {
    let Some((_, old)) = app.displays_keep.take() else { return };
    let Ok(mut saved) = toml_parse(&app.saved) else { return };
    let before = saved.clone();
    saved.displays = old.clone();
    app.cfg.displays = old;
    app.hw();
    match render::write_user(&saved, app.hw.as_ref().expect("hw"), false) {
        Ok(log) => {
            render::reload_session(&before, &saved, &log);
            app.saved = saved.to_toml();
            app.monitors = None;
            app.status = ("Display settings went back".into(), false);
        }
        Err(e) => app.status = (format!("Couldn't go back: {e}"), true),
    }
}

/// The lock and login screens' picture, saved as soon as it's chosen (only that; other unsaved
/// changes stay unsaved). The lock screen reads it the next time it locks.
fn set_lock_picture_now(app: &mut App) {
    let Ok(mut saved) = toml_parse(&app.saved) else { return };
    saved.lock.wallpaper = app.cfg.lock.wallpaper.clone();
    saved.lock.show_wallpaper = app.cfg.lock.show_wallpaper;
    app.hw();
    match render::write_user(&saved, app.hw.as_ref().expect("hw"), false) {
        Ok(_) => {
            app.saved = saved.to_toml();
            let login = if dusk_core::config::sync_greeter(&saved) || !std::path::Path::new("/etc/dusk/config.toml").exists() { "" } else { " (login screen: System → Update login screen)" };
            let what = match saved.lock.wallpaper.as_ref().and_then(|p| p.file_name()) {
                Some(n) => format!("Lock screen picture set: {}", n.to_string_lossy()),
                None => "The lock screen follows the desktop".into(),
            };
            app.status = (format!("{what} ✓{login}"), false);
        }
        Err(e) => app.status = (format!("Couldn't set the lock screen's picture: {e}"), true),
    }
}

pub(super) fn apply(app: &mut App) {
    if wallconv::is_video(&expand(app.wall_text.trim())) {
        app.status = ("A video can't be the wallpaper — use “Make light GIF” on the Wallpaper page".into(), true);
        return;
    }
    let path = app.wall_text.trim();
    app.cfg.wallpaper.path = if path.is_empty() { None } else { Some(expand(path)) };
    app.hw();
    let before = dusk_core::Config::load();
    match render::write_user(&app.cfg, app.hw.as_ref().expect("hw"), false) {
        Ok(log) => {
            render::reload_session(&before, &app.cfg, &log);
            // a new LocalSend name or folder: restart the receiver so it uses them now
            let (was, ls) = (&before.localsend, &app.cfg.localsend);
            if ls.enabled && (was.name != ls.name || was.folder != ls.folder) {
                dusk_core::sys::spawn("dusk-send daemon");
            }
            app.saved = app.cfg.to_toml();
            app.undone = None;
            if format!("{:?}", before.displays.outputs) != format!("{:?}", app.cfg.displays.outputs) {
                app.displays_keep = Some((std::time::Instant::now(), before.displays.clone()));
                app.monitors = None;
                // the countdown on the Displays page, a frame a second until it's decided
                let tx = app.tx.clone();
                std::thread::spawn(move || {
                    for _ in 0..=displays::KEEP_SECS {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        if tx.send(Msg::Tick).is_err() {
                            break;
                        }
                    }
                });
                app.page = Page::Displays;
            }
            // the login screen's copies: kept up to date here once `dusk greeter` made the folder
            let greeter_note = if dusk_core::config::sync_greeter(&app.cfg) || !std::path::Path::new("/etc/dusk/config.toml").exists() { "" } else { " (login screen: System → Update login screen)" };
            app.status = (format!("Applied ✓{greeter_note}"), false);
        }
        Err(e) => app.status = (format!("Couldn't save: {e}"), true),
    }
}

/// Thumbnail and accent of the wallpaper in the path field. The first call for a path queues
/// the work and returns `loading`; the answer arrives a moment later (cached on disk after).
fn wall_preview(app: &mut App) -> &WallPreview {
    let path = expand(app.wall_text.trim());
    if app.wall.as_ref().map(|w| w.path != path).unwrap_or(true) {
        let readable = !app.wall_text.trim().is_empty() && wallconv::is_image(&path) && path.is_file();
        app.wall = Some(WallPreview { path: path.clone(), loading: readable, surf: None, accent: None });
        if readable {
            app.queue.push(move || {
                let l = wallthumb::load(&path);
                Box::new(move |app: &mut App| {
                    let base = app.cfg.palette().base;
                    // the field may have moved on to another file meanwhile
                    if let Some(w) = app.wall.as_mut().filter(|w| w.path == path) {
                        w.loading = false;
                        w.surf = l.thumb.as_ref().and_then(|px| wallthumb::surface(px, base));
                        w.accent = l.accent;
                    }
                })
            });
        }
    }
    app.wall.as_ref().expect("set above")
}

/// The accent colour of the current wallpaper (None while it's still being read).
fn wallpaper_accent(app: &mut App) -> Option<Rgb> {
    wall_preview(app).accent
}

fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(r) => dusk_core::config::home().join(r),
        None => PathBuf::from(p),
    }
}

// ---------------------------------------------------------------- layout helpers

/// Page heading: the name and a line about it.
pub(super) fn title(ui: &mut Ui, area: R, t: &str, sub: &str) -> f64 {
    ui.text(&ui.f.title, t, area.x, area.y + 12.0, ui.p.text);
    if sub.is_empty() {
        return area.y + 38.0;
    }
    ui.f.body.draw_clipped(ui.cr, sub, area.x, area.y + 36.0, area.w, ui.p.overlay2);
    area.y + 56.0
}

pub(super) fn section(ui: &mut Ui, area: R, y: &mut f64, t: &str) {
    ui.flush_row();
    ui.f.k.sb.draw_clipped(ui.cr, t, area.x, *y + 10.0, area.w, ui.p.overlay2);
    *y += 24.0;
}

/// A setting: label (+ description) on the left; returns the vertical centre for the control,
/// which sits at `right(area)`. Rows that touch make one card.
pub(super) fn row(ui: &mut Ui, area: R, y: &mut f64, label: &str, desc: &str) -> f64 {
    ui.flush_row();
    let cy = *y + ROW / 2.0;
    let tile = R::new(area.x - 12.0, *y, area.w + 24.0, ROW);
    let lit = ui.row_card(tile);
    ui.index_row(label, desc, tile);
    // drawn once the control is placed, so the text ends before it
    ui.row_text(label, desc, area.x, cy, right(area), (tile.y, tile.y + tile.h), lit);
    *y += ROW;
    cy
}

pub(super) fn right(area: R) -> f64 {
    area.x + area.w
}

// ---------------------------------------------------------------- pages

fn page_appearance(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Appearance", "Colours, gaps and borders. The preview follows along");
    preview(ui, &app.cfg.palette(), &app.cfg, R::new(area.x - 12.0, y, area.w + 24.0, 100.0));
    y += 112.0;
    section(ui, area, &mut y, "Colour");

    let cy = row(ui, area, &mut y, "Theme", "");
    let before = app.cfg.theme.clone();
    let opts: Vec<(&str, &str)> = dusk_core::theme::THEMES.iter().map(|(id, name, _, _)| (*id, *name)).collect();
    if ui.segmented("theme", right(area), cy, &mut app.cfg.theme, &opts) && app.cfg.theme != before {
        if let Some((_, _, acc, dark)) = dusk_core::theme::THEMES.iter().find(|t| t.0 == app.cfg.theme) {
            app.cfg.accent = acc.to_string();
            app.cfg.darken = *dark;
        }
    }

    let auto = app.cfg.accent_from_wallpaper;
    let cy = row(ui, area, &mut y, "Accent colour", if auto { "Taken from the wallpaper" } else { "Used only for what matters now" });
    let sw_x = right(area) - ACCENTS.len() as f64 * Ui::DOT;
    if ui.swatches("accent", sw_x, cy, &mut app.cfg.accent, &ACCENTS) {
        app.cfg.accent_from_wallpaper = false;
        app.accent_before = None;
    }

    let cy = row(ui, area, &mut y, "Background darkness", "0 % is the theme as designed");
    let mut d = app.cfg.darken;
    let sr = R::new(right(area) - 260.0, cy - 6.0, 200.0, 12.0);
    if ui.slider("darken", sr, &mut d, 0.0, 0.6, 0.05) {
        app.cfg.darken = (d * 100.0).round() / 100.0;
    }
    ui.text_right(&ui.f.bold, &format!("{:.0} %", app.cfg.darken * 100.0), right(area), cy, ui.p.text);

    y += 12.0;
    section(ui, area, &mut y, "Windows");
    let cy = row(ui, area, &mut y, "Gaps between windows", "");
    let mut g = app.cfg.i3.gaps as f64;
    if ui.stepper("gaps", right(area), cy, &mut g, 0.0, 30.0, 1.0, &|v| format!("{v} px")) {
        app.cfg.i3.gaps = g as u16;
    }
    let cy = row(ui, area, &mut y, "Window border", "");
    let mut b = app.cfg.i3.border as f64;
    if ui.stepper("border", right(area), cy, &mut b, 0.0, 6.0, 1.0, &|v| format!("{v} px")) {
        app.cfg.i3.border = b as u16;
    }
    let cy = row(ui, area, &mut y, "Compositor (picom)", "Stops tearing (vsync). Cheapest mode: no blur or shadows");
    ui.toggle("compositor", right(area), cy, &mut app.cfg.i3.compositor);
    let desc = if app.cfg.i3.compositor { "Tiled windows; one alone stays square. Uses the GPU (glx)" } else { "Needs the compositor" };
    let cy = row(ui, area, &mut y, "Rounded corners", desc);
    let mut r = if app.cfg.i3.rounded { app.cfg.i3.radius as f64 } else { 0.0 };
    if ui.stepper("corners", right(area), cy, &mut r, 0.0, 16.0, 2.0, &|v| if v == 0.0 { "Off".into() } else { format!("{v} px") }) {
        app.cfg.i3.rounded = r > 0.0;
        if r > 0.0 {
            app.cfg.i3.radius = r as u16;
        }
    }
    let desc = if app.cfg.i3.compositor { "Darker, so the one you're typing in stands out. Never the bar or popups" } else { "Needs the compositor" };
    let cy = row(ui, area, &mut y, "Dim windows you're not in", desc);
    let mut d = app.cfg.i3.dim_inactive.min(40) as f64;
    if ui.stepper("diminactive", right(area), cy, &mut d, 0.0, 40.0, 5.0, &|v| if v == 0.0 { "Off".into() } else { format!("{v} %") }) {
        app.cfg.i3.dim_inactive = d as u8;
    }
}

/// Miniature desktop drawn with the current settings.
fn preview(ui: &mut Ui, p: &Palette, cfg: &Config, r: R) {
    ui.rect(r, 10.0, p.surface0);
    let inner = R::new(r.x + 2.0, r.y + 2.0, r.w - 4.0, r.h - 4.0);
    ui.rect(inner, 9.0, p.base);
    // bar
    let bh = 14.0;
    let top = cfg.bar.position != "bottom";
    let by = if top { inner.y } else { inner.y + inner.h - bh };
    ui.cr.save().ok();
    x::rounded(ui.cr, inner.x, inner.y, inner.w, inner.h, 9.0);
    ui.cr.clip();
    ui.rect(R::new(inner.x, by, inner.w, bh), 0.0, p.mantle);
    for i in 0..3 {
        let c = if i == 0 { p.accent } else { p.surface1 };
        ui.rect(R::new(inner.x + 6.0 + i as f64 * 14.0, by + 3.0, 11.0, bh - 6.0), 2.0, c);
    }
    ui.rect(R::new(inner.x + inner.w / 2.0 - 20.0, by + 5.0, 40.0, 4.0), 2.0, p.subtext0);
    for i in 0..4 {
        ui.rect(R::new(inner.x + inner.w - 14.0 - i as f64 * 14.0, by + 5.0, 8.0, 4.0), 2.0, [p.red, p.green, p.peach, p.blue][i]);
    }
    // windows
    let g = cfg.i3.gaps as f64 * 0.6 + 2.0;
    let wy = if top { inner.y + bh + g } else { inner.y + g };
    let wh = inner.h - bh - g * 2.0;
    let ww = (inner.w - g * 3.0) / 2.0;
    let bw = (cfg.i3.border as f64).max(1.0) * 0.8;
    for i in 0..2 {
        let wx = inner.x + g + i as f64 * (ww + g);
        let bc = if i == 0 { p.accent } else { p.overlay0 };
        ui.rect(R::new(wx, wy, ww, wh), 3.0, bc);
        ui.rect(R::new(wx + bw, wy + bw, ww - bw * 2.0, wh - bw * 2.0), 2.0, p.base);
        // fake text lines
        let lines: [(f64, dusk_core::Rgb); 5] = [(0.5, p.green), (0.7, p.text), (0.35, p.blue), (0.6, p.subtext0), (0.25, p.accent)];
        for (j, (frac, c)) in lines.iter().enumerate() {
            ui.rect(R::new(wx + 10.0, wy + 12.0 + j as f64 * 11.0, (ww - 20.0) * frac, 4.0), 2.0, *c);
        }
        // the window you're not in, dimmed as picom will
        let dim = cfg.i3.dim_inactive.min(40) as f64 / 100.0;
        if i == 1 && cfg.i3.compositor && dim > 0.0 {
            ui.cr.set_source_rgba(0.0, 0.0, 0.0, dim);
            ui.cr.rectangle(wx, wy, ww, wh);
            ui.cr.fill().ok();
        }
    }
    ui.cr.restore().ok();
}

fn page_bar(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Top bar", "What the bar looks like, and what is on it");
    let cy = row(ui, area, &mut y, "Position", "");
    ui.segmented("pos", right(area), cy, &mut app.cfg.bar.position, &[("top", "Top"), ("bottom", "Bottom")]);
    let cy = row(ui, area, &mut y, "Style", "Calm keeps the icons one quiet colour");
    ui.segmented("barstyle", right(area), cy, &mut app.cfg.bar.style, &[("calm", "Calm"), ("colourful", "Colourful")]);
    let cy = row(ui, area, &mut y, "Height", "");
    let mut hh = app.cfg.bar.height as f64;
    if ui.stepper("height", right(area), cy, &mut hh, 22.0, 48.0, 1.0, &|v| format!("{v} px")) {
        app.cfg.bar.height = hh as u16;
    }
    let desc = if app.cfg.i3.compositor { "Below 100 % the wallpaper shows through" } else { "Needs the compositor (Appearance page)" };
    let cy = row(ui, area, &mut y, "Background opacity", desc);
    let mut o = app.cfg.bar.opacity.clamp(0.3, 1.0);
    let sr = R::new(right(area) - 260.0, cy - 6.0, 200.0, 12.0);
    if ui.slider("baropacity", sr, &mut o, 0.3, 1.0, 0.05) {
        app.cfg.bar.opacity = (o * 100.0).round() / 100.0;
    }
    ui.text_right(&ui.f.bold, &format!("{:.0} %", app.cfg.bar.opacity.clamp(0.3, 1.0) * 100.0), right(area), cy, ui.p.text);
    let cy = row(ui, area, &mut y, "Logo", "The button that opens the app launcher");
    ui.segmented("barlogo", right(area), cy, &mut app.cfg.bar.logo, &[("\u{f303}", "\u{f303}  Arch"), ("\u{f31a}", "\u{f31a}  Linux"), ("\u{f0594}", "\u{f0594}  Moon")]);
    let cy = row(ui, area, &mut y, "Bar on every monitor", "Off: only on the main one");
    ui.toggle("allmons", right(area), cy, &mut app.cfg.bar.all_monitors);
    let cy = row(ui, area, &mut y, "CPU and memory refresh", "Longer uses less power");
    let mut si = app.cfg.bar.sys_interval as f64;
    if ui.stepper("sysint", right(area), cy, &mut si, 1.0, 60.0, 1.0, &|v| format!("{v} s")) {
        app.cfg.bar.sys_interval = si as u64;
    }
    let cy = row(ui, area, &mut y, "Wi-Fi, battery and Bluetooth refresh", "Longer uses less power");
    let mut sl = app.cfg.bar.slow_interval as f64;
    if ui.stepper("slowint", right(area), cy, &mut sl, 2.0, 120.0, 2.0, &|v| format!("{v} s")) {
        app.cfg.bar.slow_interval = sl as u64;
    }
    clock_format(ui, app, area, &mut y);
    y += 16.0;
    barmods::arrange(ui, app, area, y);
}

/// Ready-made clock formats: (strftime, what to call it).
const CLOCK_FORMATS: [(&str, &str); 8] = [
    ("%-I:%M %p", "12-hour"),
    ("%I:%M %p", "12-hour, padded"),
    ("%-I:%M:%S %p", "12-hour with seconds"),
    ("%H:%M", "24-hour"),
    ("%H:%M:%S", "24-hour with seconds"),
    ("%a %-I:%M %p", "Day and 12-hour"),
    ("%a %H:%M", "Day and 24-hour"),
    ("%a %-d %b  %H:%M", "Date and 24-hour"),
];

/// Clock format: a button with the current one that opens the list (each with how it looks
/// now), and "Custom…" with a text box and the codes explained.
fn clock_format(ui: &mut Ui, app: &mut App, area: R, y: &mut f64) {
    let fmt = app.cfg.bar.clock_format.clone();
    let preset = CLOCK_FORMATS.iter().find(|(f, _)| *f == fmt);
    let custom = app.clock_custom || preset.is_none();
    let name = if custom { "Custom".to_string() } else { preset.map(|p| p.1.to_string()).unwrap_or_default() };
    let desc = "The date shows before it";
    let cy = row(ui, area, y, "Clock format", desc);
    let br = R::new(right(area) - 300.0, cy - 16.0, 300.0, 32.0);
    let (hov, pressed) = ui.press("clockfmt", br);
    let p = ui.p;
    ui.rect(br, 8.0, if hov || app.clock_open { p.surface1 } else { p.base });
    ui.f.body.draw_clipped(ui.cr, &format!("{} · {}", chrono_now(&fmt), name), br.x + 12.0, cy, br.w - 40.0, p.text);
    ui.text(&ui.f.body, if app.clock_open { "\u{f0143}" } else { "\u{f0140}" }, br.x + br.w - 24.0, cy, p.subtext0);
    if pressed {
        app.clock_open = !app.clock_open;
    }
    if !app.clock_open {
        return;
    }
    // the list, under the row
    let n = CLOCK_FORMATS.len() + 1;
    let lr = R::new(area.x - 12.0, *y + 8.0, area.w + 24.0, n as f64 * 32.0 + 12.0);
    ui.rect(lr, 8.0, ui.f.k.card);
    let mut ry = lr.y + 6.0;
    let mut pick = None;
    for (i, (f, label)) in CLOCK_FORMATS.iter().enumerate() {
        let r = R::new(lr.x + 6.0, ry, lr.w - 12.0, 30.0);
        let on = !custom && *f == fmt;
        let (h, c) = ui.press(&format!("clockfmt/{i}"), r);
        if on || h {
            ui.rect(r, 6.0, if on { p.surface0 } else { p.surface0.mix(ui.f.k.card, 0.5) });
        }
        ui.text(&ui.f.body, if on { "\u{f012c}" } else { " " }, r.x + 10.0, r.y + 15.0, p.accent);
        ui.text(&ui.f.bold, &chrono_now(f), r.x + 34.0, r.y + 15.0, p.text);
        ui.text_right(&ui.f.small, &format!("{label}   {f}"), r.x + r.w - 10.0, r.y + 15.0, p.overlay2);
        if c {
            pick = Some(f.to_string());
        }
        ry += 32.0;
    }
    let r = R::new(lr.x + 6.0, ry, lr.w - 12.0, 30.0);
    let (h, c) = ui.press("clockfmt/custom", r);
    if custom || h {
        ui.rect(r, 6.0, if custom { p.surface0 } else { p.surface0.mix(ui.f.k.card, 0.5) });
    }
    ui.text(&ui.f.body, if custom { "\u{f012c}" } else { " " }, r.x + 10.0, r.y + 15.0, p.accent);
    ui.text(&ui.f.bold, "Custom…", r.x + 34.0, r.y + 15.0, p.text);
    ui.text_right(&ui.f.small, "write your own", r.x + r.w - 10.0, r.y + 15.0, p.overlay2);
    if c {
        app.clock_custom = true;
        ui.st.focus = Some(ui::id("clock"));
    }
    if let Some(f) = pick {
        app.cfg.bar.clock_format = f;
        app.clock_custom = false;
        app.clock_open = false;
        ui.changed = true;
    }
    *y = lr.y + lr.h + 8.0;
    if custom {
        let cy = row(ui, area, y, "Custom format", &format!("now: {}", chrono_now(&app.cfg.bar.clock_format)));
        ui.text_input("clock", R::new(right(area) - 240.0, cy - 16.0, 240.0, 32.0), &mut app.cfg.bar.clock_format, "%I:%M %p", false);
        for line in ["%H hour (00–23) · %I hour (01–12) · %-I without the 0 · %M minutes · %S seconds · %p AM/PM", "%a Sat · %A Saturday · %-d 5 · %b Dec · %B December · %Y 2026 · anything else is shown as is"] {
            ui.f.small.draw_clipped(ui.cr, line, area.x, *y + 12.0, area.w, p.overlay2);
            *y += 18.0;
        }
    }
}

fn chrono_now(fmt: &str) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    // chrono panics on some invalid formats when displayed; write! returns Err instead.
    if write!(s, "{}", chrono_local().format(fmt)).is_err() {
        return "invalid format".into();
    }
    s
}

fn chrono_local() -> chrono::DateTime<chrono::Local> {
    chrono::Local::now()
}

fn page_wallpaper(ui: &mut Ui, app: &mut App, area: R, tx: &Sender<Msg>) {
    let mut y = title(ui, area, "Wallpaper", "GIFs pause when covered, on battery and while the screen is off");
    // thumbnail
    let tr = R::new(area.x - 12.0, y, wallthumb::W as f64, wallthumb::H as f64);
    let path = expand(app.wall_text.trim());
    let loading = wall_preview(app).loading;
    ui.rect(tr, 8.0, ui.p.surface0);
    if loading {
        ui.spinner(tr.x + tr.w / 2.0, tr.y + tr.h / 2.0 - 8.0, 9.0);
        let t = "loading preview…";
        let w = ui.measure(&ui.f.small, t);
        ui.text(&ui.f.small, t, tr.x + (tr.w - w) / 2.0, tr.y + tr.h / 2.0 + 18.0, ui.p.overlay2);
    } else if let Some(s) = app.wall.as_ref().and_then(|t| t.surf.as_ref()) {
        ui.cr.save().ok();
        x::rounded(ui.cr, tr.x, tr.y, tr.w, tr.h, 8.0);
        ui.cr.clip();
        let _ = ui.cr.set_source_surface(s, tr.x, tr.y);
        let _ = ui.cr.paint();
        ui.cr.restore().ok();
    } else {
        let t = if app.wall_text.trim().is_empty() {
            "solid colour"
        } else if wallconv::is_video(&path) {
            "a video: convert it below"
        } else {
            "can't read this file"
        };
        let w = ui.measure(&ui.f.small, t);
        ui.text(&ui.f.small, t, tr.x + (tr.w - w) / 2.0, tr.y + tr.h / 2.0, ui.p.overlay2);
    }
    let bx = tr.x + tr.w + 20.0;
    ui.f.k.sb.draw(ui.cr, "File", bx, y + 6.0, ui.p.overlay2);
    ui.text_input("wallpath", R::new(bx, y + 20.0, right(area) + 12.0 - bx, 32.0), &mut app.wall_text, "~/Pictures/night.gif, or empty for a colour", false);
    if ui.button("browse", R::new(bx, y + 60.0, 110.0, 32.0), "Browse…", false) {
        app.browse_avatar = false;
        app.browse_lock = false;
        open_browser(app);
        ui.st.kbd = None;
    }
    if ui.button("clearwall", R::new(bx + 118.0, y + 60.0, 110.0, 32.0), "Use colour", false) {
        app.wall_text.clear();
    }
    // the accent colour can follow the wallpaper
    let acy = y + 120.0;
    let wall_c = wallpaper_accent(app);
    let ar = R::new(bx, acy - 18.0, right(area) + 12.0 - bx, 36.0);
    ui.row_card(ar);
    ui.index_row("Accent from wallpaper", "Bar, borders and pickers take the wallpaper's colour", ar);
    ui.f.body.draw_clipped(ui.cr, "Accent from wallpaper", bx + 12.0, acy, right(area) - bx - 84.0, ui.p.text);
    if loading {
        ui.spinner(right(area) - 54.0, acy, 6.0);
    } else {
        let dot = wall_c.unwrap_or(ui.p.overlay0);
        ui.cr.arc(right(area) - 54.0, acy, 6.0, 0.0, std::f64::consts::TAU);
        x::set(ui.cr, dot);
        let _ = ui.cr.fill();
    }
    let mut on = app.cfg.accent_from_wallpaper;
    if ui.toggle("accentwall", right(area), acy, &mut on) {
        if !on {
            app.cfg.accent_from_wallpaper = false;
            // back to the colour from before (or the theme's own)
            app.cfg.accent = app.accent_before.take().unwrap_or_else(|| {
                dusk_core::theme::THEMES.iter().find(|t| t.0 == app.cfg.theme).map(|t| t.2.to_string()).unwrap_or_else(|| "pink".into())
            });
        } else if wall_preview(app).loading {
            ui.changed = false;
            app.status = ("Still reading the wallpaper's colours. Try again in a moment".into(), false);
        } else if let Some(c) = wall_c {
            app.accent_before = Some(app.cfg.accent.clone());
            app.cfg.accent_from_wallpaper = true;
            app.cfg.accent = c.to_hex();
        } else {
            ui.changed = false;
            app.status = ("This wallpaper has no clear colour to use (or there's no wallpaper)".into(), true);
        }
    }
    let new_path = if app.wall_text.trim().is_empty() { None } else { Some(expand(app.wall_text.trim())) };
    if new_path != app.cfg.wallpaper.path {
        app.cfg.wallpaper.path = new_path;
        ui.changed = true;
    }
    y += 150.0;

    // heavy GIF / video → offer a light GIF
    if app.conv_job {
        let paused = app.conv_ctl.paused();
        let what = if paused { "Paused" } else { "Converting…" };
        ui.f.small.draw_clipped(ui.cr, &format!("{what} {}", app.conv_line), area.x, y + 10.0, area.w, ui.p.yellow);
        y += 22.0;
        if ui.button("convpause", R::new(area.x, y, 90.0, 30.0), if paused { "Resume" } else { "Pause" }, false) {
            app.conv_ctl.toggle_pause();
        }
        if ui.button("convcancel", R::new(area.x + 100.0, y, 90.0, 30.0), "Cancel", false) {
            app.conv_ctl.cancel();
            app.conv_line = "cancelling…".into();
        }
        y += 44.0;
    } else if let Some(why) = wallconv::advice(&path) {
        ui.f.small.draw_clipped(ui.cr, &why, area.x, y + 10.0, area.w, ui.p.peach);
        y += 22.0;
        if *app.ffmpeg.get_or_insert_with(wallconv::have_ffmpeg) {
            if ui.button("convwall", R::new(area.x, y, 170.0, 30.0), "Make light GIF", true) {
                wallconv::start(app, path.clone(), tx.clone());
            }
            ui.text(&ui.f.small, &format!("screen width, {} fps, first 20 s", app.cfg.wallpaper.max_fps), area.x + 182.0, y + 15.0, ui.p.overlay2);
        } else {
            ui.text(&ui.f.small, "Needs ffmpeg:  sudo pacman -S ffmpeg", area.x, y + 15.0, ui.p.overlay2);
        }
        y += 44.0;
    }

    section(ui, area, &mut y, "Lock and login screens");
    lock_picture(ui, app, area, &mut y);
    y += 12.0;

    section(ui, area, &mut y, "How the desktop shows it");
    let cy = row(ui, area, &mut y, "Fit", "");
    ui.segmented("mode", right(area), cy, &mut app.cfg.wallpaper.mode, &[("cover", "Fill"), ("contain", "Fit")]);
    let cy = row(ui, area, &mut y, "Max frame rate", "Lower uses less power; the speed stays the same");
    let mut f = app.cfg.wallpaper.max_fps as f64;
    if ui.stepper("fps", right(area), cy, &mut f, 1.0, 30.0, 1.0, &|v| format!("{v} fps")) {
        app.cfg.wallpaper.max_fps = f as u32;
    }
    let cy = row(ui, area, &mut y, "Memory for animation", "More keeps big GIFs smooth; less saves RAM");
    let mut mb = app.cfg.wallpaper.budget_mb as f64;
    if ui.stepper("wallmem", right(area), cy, &mut mb, 64.0, 1024.0, 64.0, &|v| format!("{v} MB")) {
        app.cfg.wallpaper.budget_mb = mb as u32;
    }
    let cy = row(ui, area, &mut y, "Pause on battery", "Show a still frame when unplugged");
    ui.toggle("pbat", right(area), cy, &mut app.cfg.wallpaper.pause_on_battery);
    let cy = row(ui, area, &mut y, "Pause behind windows", "Only animate on an empty workspace");
    ui.toggle("pcov", right(area), cy, &mut app.cfg.wallpaper.pause_when_covered);
}

fn page_lock(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Lock screen", "Locks when idle, before sleep and with mod+Shift+x");
    let cy = row(ui, area, &mut y, "Style", "dusk-lock shows you and the time; i3lock is bare");
    ui.segmented("lockstyle", right(area), cy, &mut app.cfg.lock.style, &[("dusk", "dusk-lock"), ("i3lock", "i3lock")]);
    let cy = row(ui, area, &mut y, "Lock after idle", "0 is never");
    let mut m = app.cfg.lock.idle_minutes as f64;
    if ui.stepper("idle", right(area), cy, &mut m, 0.0, 120.0, 1.0, &|v| if v == 0.0 { "never".to_string() } else { format!("{v} min") }) {
        app.cfg.lock.idle_minutes = m as u32;
    }
    if app.cfg.lock.style == "dusk" {
        let cy = row(ui, area, &mut y, "Wallpaper", "A picture behind the lock screen, a little darker");
        ui.toggle("lockwall", right(area), cy, &mut app.cfg.lock.show_wallpaper);
        if app.cfg.lock.show_wallpaper {
            lock_picture(ui, app, area, &mut y);
            let cy = row(ui, area, &mut y, "Blur the wallpaper", "Soft, like frosted glass; nothing in the picture shows through");
            ui.toggle("lockblur", right(area), cy, &mut app.cfg.lock.blur);
        }
        let cy = row(ui, area, &mut y, "Now playing", "Song, artist and cover from Spotify, browsers, mpv…");
        ui.toggle("lockmedia", right(area), cy, &mut app.cfg.lock.show_media);
        profile_picture(ui, app, area, &mut y);
    }
    let cy = row(ui, area, &mut y, "Login screen", "Graphical looks like the lock screen");
    ui.segmented("login", right(area), cy, &mut app.cfg.lock.login, &[("graphical", "Graphical"), ("text", "Text")]);
    y += 16.0;
    if ui.button("preview-lock", R::new(area.x - 12.0, y, 170.0, 36.0), "Preview lock screen", false) {
        // Save first so the preview uses these settings; --preview unlocks with any password.
        let _ = app.cfg.save();
        dusk_core::sys::spawn("dusk-lock --preview");
    }
    if app.cfg.lock.login == "graphical" && ui.button("preview-login", R::new(area.x + 166.0, y, 170.0, 36.0), "Preview login screen", false) {
        // logs no one in; Esc closes it
        dusk_core::sys::spawn("dusk-greet --x --preview");
    }
    ui.f.small.draw_clipped(ui.cr, "Previews log no one in. Any password closes the first, Esc the second.", area.x, y + 54.0, area.w, ui.p.overlay2);
    ui.f.small.draw_clipped(ui.cr, "System › Update login screen copies these settings and pictures to it.", area.x, y + 72.0, area.w, ui.p.overlay2);
    ui.rect(R::new(area.x, y + 84.0, 1.0, 0.0), 0.0, ui.p.base);
}

/// The lock and login screens' picture: the desktop's wallpaper (a still frame) unless you
/// pick one, which is worth it when the desktop has a video or a busy animation.
fn lock_picture(ui: &mut Ui, app: &mut App, area: R, y: &mut f64) {
    let own = app.cfg.lock.wallpaper.clone();
    let desktop_video = app.cfg.wallpaper.path.as_deref().is_some_and(dusk_core::config::is_video);
    let home = dusk_core::config::home();
    let desc = match &own {
        _ if !app.cfg.lock.show_wallpaper => "A plain colour now; choosing one shows it".to_string(),
        Some(p) => p.strip_prefix(&home).map(|r| format!("~/{}", r.display())).unwrap_or_else(|_| p.display().to_string()),
        None if desktop_video => "Your desktop wallpaper is a video: choose a picture for here".to_string(),
        None => "Same as the desktop".to_string(),
    };
    let cy = row(ui, area, y, "Lock screen picture", &desc);
    let p = ui.p;
    let reset = R::new(right(area) - 120.0, cy - 16.0, 120.0, 32.0);
    let choose = R::new(if own.is_some() { reset.x - 104.0 } else { right(area) - 96.0 }, cy - 16.0, 96.0, 32.0);
    // a small preview, left of the buttons
    let shown = app.cfg.lock_wallpaper();
    if app.lock_thumb.as_ref().map(|t| Some(&t.0)) != Some(shown.as_ref()) {
        app.lock_thumb = shown.map(|f| {
            let t = image::ImageReader::open(&f).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.decode().ok()).map(|i| i.thumbnail(128, 72).to_rgba8()).and_then(|i| dusk_core::icons::from_rgba_rows(i.as_raw(), i.width(), i.height(), i.width() as usize * 4, 4));
            (f, t)
        });
    }
    let tr = R::new(choose.x - 76.0, cy - 18.0, 64.0, 36.0);
    match app.lock_thumb.as_ref().and_then(|t| t.1.as_ref()) {
        Some(t) => draw_cover(ui.cr, t, tr, 6.0),
        None => ui.rect(tr, 6.0, p.crust),
    }
    if ui.button("lockpic-choose", choose, "Choose…", false) {
        app.browse_avatar = false;
        app.browse_lock = true;
        open_browser(app);
    }
    if own.is_some() && ui.button("lockpic-reset", reset, "Use desktop's", false) {
        app.cfg.lock.wallpaper = None;
        app.set_lock_now = true;
        ui.changed = true;
    }
}

/// Profile picture: a round preview of ~/.face, Choose… (the file browser) and Remove.
fn profile_picture(ui: &mut Ui, app: &mut App, area: R, y: &mut f64) {
    let face = dusk_core::config::home().join(".face");
    if app.avatar.is_none() {
        app.avatar = Some(load_avatar(&face));
    }
    let has = matches!(app.avatar, Some(Some(_)));
    let cy = row(ui, area, y, "Profile picture", if has { "On the lock screen (~/.face)" } else { "None yet: the lock screen shows a person icon" });
    let p = ui.p;
    let rem = R::new(right(area) - 84.0, cy - 16.0, 84.0, 32.0);
    let choose = R::new(if has { rem.x - 104.0 } else { right(area) - 96.0 }, cy - 16.0, 96.0, 32.0);
    // the picture, round, left of the buttons
    let (ax, r) = (choose.x - 26.0, 17.0);
    match app.avatar.as_ref().and_then(|a| a.as_ref()) {
        Some(a) => {
            ui.cr.save().ok();
            ui.cr.arc(ax, cy, r, 0.0, std::f64::consts::TAU);
            ui.cr.clip();
            let s = r * 2.0 / a.width() as f64;
            ui.cr.translate(ax - r, cy - r);
            ui.cr.scale(s, s);
            let _ = ui.cr.set_source_surface(a, 0.0, 0.0);
            ui.cr.source().set_filter(cairo::Filter::Good);
            let _ = ui.cr.paint();
            ui.cr.restore().ok();
        }
        None => {
            ui.cr.arc(ax, cy, r, 0.0, std::f64::consts::TAU);
            x::set(ui.cr, p.surface1);
            let _ = ui.cr.fill();
            let w = ui.measure(&ui.f.icon, "\u{f0004}");
            ui.text(&ui.f.icon, "\u{f0004}", ax - w / 2.0, cy, p.overlay2);
        }
    }
    if ui.button("avatar-choose", choose, "Choose…", false) {
        app.browse_avatar = true;
        app.browse_lock = false;
        open_browser(app);
    }
    if has && ui.button("avatar-remove", rem, "Remove", false) {
        let home = dusk_core::config::home();
        let _ = std::fs::remove_file(&face);
        if std::fs::read_link(home.join(".face.icon")).is_ok() {
            let _ = std::fs::remove_file(home.join(".face.icon"));
        }
        app.avatar = None;
        dusk_core::config::sync_greeter(&app.cfg);
        app.status = ("Profile picture removed".into(), false);
    }
}

fn load_avatar(face: &std::path::Path) -> Option<cairo::ImageSurface> {
    let img = image::ImageReader::open(face).ok()?.with_guessed_format().ok()?.decode().ok()?.to_rgba8();
    let img = image::imageops::resize(&img, 96, 96, image::imageops::FilterType::CatmullRom);
    dusk_core::icons::from_rgba_rows(img.as_raw(), 96, 96, 96 * 4, 4)
}

/// Make `src` the profile picture: the middle square, 256 px, round (soft transparent edge),
/// saved as ~/.face (PNG) with ~/.face.icon pointing at it (LightDM, SDDM and KDE read that).
fn save_avatar(src: &std::path::Path) -> Result<(), String> {
    save_avatar_in(src, &dusk_core::config::home())
}

fn save_avatar_in(src: &std::path::Path, home: &std::path::Path) -> Result<(), String> {
    let img = image::ImageReader::open(src).and_then(|r| r.with_guessed_format()).map_err(|e| format!("Can't open that picture: {e}"))?.decode().map_err(|e| format!("Can't open that picture: {e}"))?.to_rgba8();
    let (w, h) = img.dimensions();
    let side = w.min(h);
    let square = image::imageops::crop_imm(&img, (w - side) / 2, (h - side) / 2, side, side).to_image();
    let mut out = image::imageops::resize(&square, 256, 256, image::imageops::FilterType::Lanczos3);
    for (x, y, px) in out.enumerate_pixels_mut() {
        let d = ((x as f64 + 0.5 - 128.0).powi(2) + (y as f64 + 0.5 - 128.0).powi(2)).sqrt();
        px[3] = (px[3] as f64 * (128.0 - d).clamp(0.0, 1.0)) as u8;
    }
    let face = home.join(".face");
    let tmp = home.join(".face.dusk-new");
    out.save_with_format(&tmp, image::ImageFormat::Png).map_err(|e| format!("Couldn't save it: {e}"))?;
    std::fs::rename(&tmp, &face).map_err(|e| format!("Couldn't save it: {e}"))?;
    let icon = home.join(".face.icon");
    if !icon.exists() || std::fs::read_link(&icon).is_ok() {
        let _ = std::fs::remove_file(&icon);
        let _ = std::os::unix::fs::symlink(".face", &icon);
    }
    Ok(())
}

fn page_power(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Night & power", "What happens by itself. Switch them now in quick settings (mod+o)");
    let cy = row(ui, area, &mut y, "Night light on a schedule", "Warmer colours in the evening");
    ui.toggle("nightsched", right(area), cy, &mut app.cfg.night.schedule);
    if app.cfg.night.schedule {
        let cy = row(ui, area, &mut y, "From / until", "24-hour, e.g. 20:00 and 07:00");
        ui.text_input("nightto", R::new(right(area) - 80.0, cy - 16.0, 80.0, 32.0), &mut app.cfg.night.to, "07:00", false);
        ui.text_input("nightfrom", R::new(right(area) - 172.0, cy - 16.0, 80.0, 32.0), &mut app.cfg.night.from, "20:00", false);
    }
    let cy = row(ui, area, &mut y, "Warmth", "Lower is warmer; 6500 K is normal");
    let mut t = app.cfg.night.temperature as f64;
    if ui.stepper("nighttemp", right(area), cy, &mut t, 2500.0, 6000.0, 250.0, &|v| format!("{v} K")) {
        app.cfg.night.temperature = t as u32;
    }
    let cy = row(ui, area, &mut y, "Battery warnings", "At 20 %, 10 % and 5 % while unplugged");
    ui.toggle("batwarn", right(area), cy, &mut app.cfg.power.battery_alerts);
    let cy = row(ui, area, &mut y, "Automatic power saver", "Compositor off, dimmer screen, power-saver profile");
    let mut at = if app.cfg.power.saver_auto { app.cfg.power.saver_at as f64 } else { 0.0 };
    if ui.stepper("saverat", right(area), cy, &mut at, 0.0, 50.0, 5.0, &|v| if v == 0.0 { "never".to_string() } else { format!("below {v} %") }) {
        app.cfg.power.saver_auto = at > 0.0;
        if at > 0.0 {
            app.cfg.power.saver_at = at as u8;
        }
    }
    if dusk_core::msi::driver_loaded() {
        let cy = row(ui, area, &mut y, "Eco on battery", "Eco mode when unplugged, back to your mode on AC");
        ui.toggle("ecobatt", right(area), cy, &mut app.cfg.power.eco_on_battery);
    }
    let cy = row(ui, area, &mut y, "Dim before locking", "The screen fades 10 s first; touch anything to cancel");
    ui.toggle("dimlock", right(area), cy, &mut app.cfg.power.dim_before_lock);
    let cy = row(ui, area, &mut y, "Clipboard history", "Remember copied text and images (mod+Shift+v)");
    ui.toggle("cliphist", right(area), cy, &mut app.cfg.panels.clipboard);
}

fn page_keyboard(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Keyboard & apps", "The modifier key, languages, and every shortcut");
    let vm = if app.hw().is_vm() { "Auto = Alt here (VM)" } else { "Auto = Super" };
    let cy = row(ui, area, &mut y, "Modifier key", vm);
    ui.segmented("modkey", right(area), cy, &mut app.cfg.i3.modkey, &[("auto", "Auto"), ("super", "Super"), ("alt", "Alt")]);
    let cy = row(ui, area, &mut y, "Terminal", "Opened with mod+Enter");
    ui.text_input("term", R::new(right(area) - 220.0, cy - 16.0, 220.0, 32.0), &mut app.cfg.terminal, "kitty", false);
    y += 12.0;
    keyboard_languages(ui, app, area, &mut y);
    y += 12.0;
    section(ui, area, &mut y, "Shortcuts");
    let keys = [
        ("mod+Enter", "terminal"),
        ("mod+d", "apps"),
        ("mod+c", "clock & calendar"),
        ("mod+o", "quick settings"),
        ("mod+Tab", "switch windows"),
        ("mod+Shift+v", "clipboard history"),
        ("mod+Shift+d", "storage"),
        ("mod+m", "system monitor"),
        ("mod+n", "notes"),
        ("mod+g", "notifications"),
        ("mod+grave", "dropdown terminal"),
        ("mod+period", "emoji"),
        ("mod+Shift+n", "Wi-Fi"),
        ("mod+Shift+b", "Bluetooth"),
        ("mod+Shift+a", "audio"),
        ("mod+Esc", "power"),
        ("mod+Shift+x", "lock"),
        ("Print", "screenshot"),
        ("mod+Shift+s", "screenshot area"),
        ("mod+p", "eyedropper"),
        ("mod+comma", "these settings"),
        ("mod+Ctrl+space", "next keyboard language"),
        ("mod+slash", "all popups and shortcuts"),
        ("mod+q", "close window"),
        ("mod+r", "resize mode"),
    ];
    let colw = area.w / 2.0;
    for (i, (k, d)) in keys.iter().enumerate() {
        let (cx, cy) = (area.x + (i % 2) as f64 * colw, y + (i / 2) as f64 * 26.0 + 10.0);
        let w = ui.f.k.key(ui.cr, cx, cy, k);
        ui.text(&ui.f.small, d, cx + w + 8.0, cy, ui.p.overlay2);
        ui.index_row(&format!("{k}: {d}"), "Shortcut", R::new(cx, cy - 9.0, colw, 18.0));
    }
}

/// The keyboard languages to switch between (the bar, mod+Ctrl+Space); the first at login.
fn keyboard_languages(ui: &mut Ui, app: &mut App, area: R, y: &mut f64) {
    section(ui, area, y, "Keyboard languages");
    let all = app.kb_all.get_or_insert_with(dusk_core::keyboard::all).clone();
    let name = |c: &str| all.iter().find(|(x, _)| x == c).map(|(_, n)| n.clone()).unwrap_or_else(|| c.to_string());
    if app.cfg.keyboard.layouts.is_empty() {
        app.cfg.keyboard.layouts.push("us".into());
    }
    let layouts = app.cfg.keyboard.layouts.clone();
    let n = layouts.len();
    let mut remove = None;
    let mut first = None;
    for (i, code) in layouts.iter().enumerate() {
        let desc = match (i, n) {
            (0, 1) => "Add another to switch with mod+Ctrl+Space or the bar".to_string(),
            (0, _) => "First: used at login".to_string(),
            _ => String::new(),
        };
        let label = format!("{}   {}", name(code), dusk_core::keyboard::label(code));
        let cy = row(ui, area, y, &label, &desc);
        let mut bx = right(area);
        if n > 1 {
            let w = 84.0;
            bx -= w;
            if ui.button(&format!("kbrm{i}"), R::new(bx, cy - 16.0, w, 32.0), "Remove", false) {
                remove = Some(i);
            }
            bx -= 8.0;
        }
        if i > 0 {
            let w = 104.0;
            bx -= w;
            if ui.button(&format!("kbfirst{i}"), R::new(bx, cy - 16.0, w, 32.0), "Make first", false) {
                first = Some(i);
            }
        }
    }
    if let Some(i) = remove {
        app.cfg.keyboard.layouts.remove(i);
    }
    if let Some(i) = first {
        let c = app.cfg.keyboard.layouts.remove(i);
        app.cfg.keyboard.layouts.insert(0, c);
    }
    // add one: type a name or a code, pick from what matches
    let cy = row(ui, area, y, "Add a language", "Its name or code: Arabic, de");
    ui.text_input("kbadd", R::new(right(area) - 260.0, cy - 16.0, 260.0, 32.0), &mut app.kb_query, "Search layouts", false);
    let q = app.kb_query.trim().to_lowercase();
    if !q.is_empty() {
        let hits: Vec<&(String, String)> = all
            .iter()
            .filter(|(c, n)| !app.cfg.keyboard.layouts.contains(c) && (c.to_lowercase() == q || n.to_lowercase().contains(&q)))
            .take(6)
            .collect();
        if hits.is_empty() {
            let cy = *y + 16.0;
            ui.text_right(&ui.f.small, "No layout by that name", right(area), cy, ui.p.overlay2);
            *y += 32.0;
        }
        for (i, (c, n)) in hits.into_iter().enumerate() {
            let r = R::new(right(area) - 360.0, *y + 6.0, 360.0, 32.0);
            if ui.button(&format!("kbhit{i}"), r, &format!("+  {n}  ({c})"), false) {
                app.cfg.keyboard.layouts.push(c.clone());
                app.kb_query.clear();
            }
            *y += 36.0;
        }
    }
}

/// Pointer speed as a stepper from -10 to 10 (libinput's -1.0 … 1.0).
fn speed_stepper(ui: &mut Ui, key: &str, cy: f64, area: R, v: &mut f64) {
    let mut s = (*v * 10.0).round();
    if ui.stepper(key, right(area), cy, &mut s, -10.0, 10.0, 1.0, &|v| if v == 0.0 { "normal".to_string() } else { format!("{v:+}") }) {
        *v = s / 10.0;
    }
}

fn page_comfort(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Comfort", "Easier to see, read and hit");
    let c = &mut app.cfg.comfort;
    section(ui, area, &mut y, "Seeing");
    let cy = row(ui, area, &mut y, "Size", "The bar, popups and notifications");
    let mut size = c.size.to_string();
    if ui.segmented("cfsize", right(area), cy, &mut size, &[("100", "100 %"), ("115", "115 %"), ("130", "130 %"), ("150", "150 %")]) {
        c.size = size.parse().unwrap_or(100);
    }
    let cy = row(ui, area, &mut y, "Stronger contrast", "Quiet text and edges stand out more");
    ui.toggle("cfcontrast", right(area), cy, &mut c.contrast);
    let cy = row(ui, area, &mut y, "Less motion", "Sliders jump, long titles stand still");
    ui.toggle("cfmotion", right(area), cy, &mut c.less_motion);
    y += 12.0;
    section(ui, area, &mut y, "Pointing");
    let cy = row(ui, area, &mut y, "Labels on the bar", "Its name and key, under the pointer");
    ui.segmented("cflabels", right(area), cy, &mut c.labels, &[("off", "Off"), ("soon", "After 0.5 s"), ("now", "At once")]);
    let cy = row(ui, area, &mut y, "Keep popups open", "A click outside doesn't close them; Esc or a click on the bar does");
    ui.toggle("cfopen", right(area), cy, &mut c.keep_open);
}

fn page_mouse(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Mouse & touchpad", "Also for one you plug in later");
    section(ui, area, &mut y, "Touchpad");
    let cy = row(ui, area, &mut y, "Tap to click", "Tap the pad with one finger for a left click");
    ui.toggle("tap", right(area), cy, &mut app.cfg.touchpad.tap_to_click);
    if app.cfg.touchpad.tap_to_click {
        let cy = row(ui, area, &mut y, "Two / three finger tap", "The click each tap gives");
        ui.segmented("tapmap", right(area), cy, &mut app.cfg.touchpad.tap_buttons, &[("lrm", "Right / middle"), ("lmr", "Middle / right")]);
    }
    let cy = row(ui, area, &mut y, "Right-click", "How to press the pad down for it");
    ui.segmented("rclick", right(area), cy, &mut app.cfg.touchpad.right_click, &[("corner", "Corner"), ("fingers", "Two fingers")]);
    let cy = row(ui, area, &mut y, "Disable while typing", "Ignore the touchpad while you type");
    ui.toggle("dwt", right(area), cy, &mut app.cfg.touchpad.disable_while_typing);
    if app.cfg.touchpad.disable_while_typing {
        let cy = row(ui, area, &mut y, "Wait after typing", "How long it stays off after your last letter");
        let mut tenths = (app.cfg.touchpad.typing_wait * 10.0).round();
        if ui.stepper("dwtwait", right(area), cy, &mut tenths, 5.0, 20.0, 1.0, &|v| format!("{:.1} s", v / 10.0)) {
            app.cfg.touchpad.typing_wait = tenths / 10.0;
        }
    }
    let cy = row(ui, area, &mut y, "Natural scrolling", "Content follows your fingers, like a phone");
    ui.toggle("tpnatural", right(area), cy, &mut app.cfg.touchpad.natural_scroll);
    let cy = row(ui, area, &mut y, "Scroll speed", "How far two fingers scroll");
    let mut tenths = (app.cfg.touchpad.scroll_speed * 10.0).round();
    if ui.stepper("tpscroll", right(area), cy, &mut tenths, 3.0, 15.0, 1.0, &|v| format!("{} %", v * 10.0)) {
        app.cfg.touchpad.scroll_speed = tenths / 10.0;
    }
    let cy = row(ui, area, &mut y, "Three-finger swipes", "Left or right: the next or previous workspace; up: your windows");
    ui.toggle("tpswipes", right(area), cy, &mut app.cfg.touchpad.swipes);
    let cy = row(ui, area, &mut y, "Pointer speed", "Touchpad");
    speed_stepper(ui, "tpspeed", cy, area, &mut app.cfg.touchpad.speed);
    y += 12.0;
    section(ui, area, &mut y, "Mouse");
    let cy = row(ui, area, &mut y, "Natural scrolling", "The wheel scrolls the other way");
    ui.toggle("mnatural", right(area), cy, &mut app.cfg.mouse.natural_scroll);
    let cy = row(ui, area, &mut y, "Pointer speed", "Mice and trackpoints");
    speed_stepper(ui, "mspeed", cy, area, &mut app.cfg.mouse.speed);
}

fn page_fonts(ui: &mut Ui, app: &mut App, area: R, tx: &Sender<Msg>) {
    if app.fonts_added.is_none() && !app.fonts_added_loading {
        // fc-scan for every added font: queued, it can take a while with many
        app.fonts_added_loading = true;
        app.queue.push(|| {
            let v = fonts::added();
            Box::new(move |app: &mut App| {
                app.fonts_added_loading = false;
                app.fonts_added = Some(v);
            })
        });
    }
    let mut y = title(ui, area, "Fonts", "The font used by the bar, pickers, window titles and kitty");
    let (mut fam, mut size) = app.cfg.font_parts();
    let cy = row(ui, area, &mut y, "Font size", "Bar, pickers, window titles (kitty: +1.5)");
    if ui.stepper("fsize", right(area), cy, &mut size, 7.0, 16.0, 0.5, &|v| format!("{v}")) {
        app.cfg.set_font(&fam, size);
    }
    let cy = row(ui, area, &mut y, "Font", "Needs a Nerd Font for icons");
    if ui.text_input("ffam", R::new(right(area) - 260.0, cy - 16.0, 260.0, 32.0), &mut fam, "JetBrainsMono Nerd Font", false) {
        app.cfg.set_font(&fam, size);
    }
    // just-installed fonts first, then installed nerd fonts, as chips
    let mut x0 = area.x;
    let mut chips: Vec<String> = app.fonts_new.clone();
    if app.fonts_installed.is_none() {
        ui.spinner(area.x + 7.0, y + 18.0, 6.0);
        ui.text(&ui.f.small, "finding installed Nerd Fonts…", area.x + 20.0, y + 18.0, ui.p.overlay2);
    }
    for f in app.fonts_installed.iter().flatten() {
        if !chips.contains(f) {
            chips.push(f.clone());
        }
    }
    chips.truncate(8);
    for f in chips {
        let w = ui.measure(&ui.f.small, &f) + 20.0;
        if x0 + w > right(area) {
            break;
        }
        let r = R::new(x0, y + 10.0, w, 26.0);
        let (hov, clicked) = ui.press(&format!("font/{f}"), r);
        let sel = f == fam;
        ui.rect(r, 13.0, if sel { ui.p.accent.mix(ui.p.base, 0.8) } else if hov { ui.p.surface0 } else { ui.f.k.card });
        if sel {
            ui.f.k.edge(ui.cr, r.x, r.y, r.w, r.h, 13.0, ui.p.accent, 1.5);
        }
        ui.text(&ui.f.small, &f, x0 + 10.0, r.y + 13.0, if sel { ui.p.text } else { ui.p.subtext0 });
        if clicked {
            app.cfg.set_font(&f, size);
        }
        x0 += w + 6.0;
    }
    y += 50.0;
    y = font_drop_zone(ui, app, area, y, tx);

    // ---- fonts the user added (~/.local/share/fonts), with delete
    let list = app.fonts_added.clone().unwrap_or_default();
    if app.fonts_added.is_none() {
        section(ui, area, &mut y, "Added fonts");
        ui.spinner(area.x + 7.0, y + 10.0, 6.0);
        ui.text(&ui.f.small, "reading ~/.local/share/fonts…", area.x + 20.0, y + 10.0, ui.p.overlay2);
        return;
    }
    section(ui, area, &mut y, &format!("Added fonts ({})", list.len()));
    if list.is_empty() {
        ui.text(&ui.f.small, "None yet. Fonts you add here go to ~/.local/share/fonts", area.x, y + 10.0, ui.p.overlay2);
        return;
    }
    const LROW: f64 = 36.0;
    let bottom = area.y + area.h;
    let fits = (((bottom - y) / LROW).floor() as usize).max(1);
    if ui.inp.wheel != 0 && R::new(area.x, y, area.w, bottom - y).contains(ui.inp.mouse) {
        app.fonts_scroll = (app.fonts_scroll as i32 + ui.inp.wheel).max(0) as usize;
        ui.inp.wheel = 0;
    }
    // Delete buttons scrolled away can still take the keyboard focus
    let del_id = |a: &fonts::Added| (!a.families.contains(&fam)).then(|| ui::id(&format!("fdel/{}", a.path.display())));
    if ui.st.reveal {
        if let Some(i) = ui.st.kbd.and_then(|k| list.iter().position(|a| del_id(a) == Some(k))) {
            if i < app.fonts_scroll {
                app.fonts_scroll = i;
            } else if i >= app.fonts_scroll + fits {
                app.fonts_scroll = i + 1 - fits;
            }
        }
    }
    app.fonts_scroll = app.fonts_scroll.min(list.len().saturating_sub(fits));
    for k in list.iter().take(app.fonts_scroll).filter_map(del_id) {
        ui.virtual_focus(k);
    }
    for a in list.iter().skip(app.fonts_scroll).take(fits) {
        let r = R::new(area.x - 12.0, y, area.w + 24.0, LROW);
        ui.row_card(r);
        ui.index_row(&a.name, "Added font", r);
        let fams = if a.families.is_empty() { format!("{} file(s)", a.files) } else { format!("{} · {} file(s)", a.families.join(", "), a.files) };
        ui.f.body.draw_clipped(ui.cr, &a.name, r.x + 12.0, r.y + r.h / 2.0, r.w * 0.38, ui.p.text);
        ui.f.small.draw_clipped(ui.cr, &fams, r.x + 12.0 + r.w * 0.4, r.y + r.h / 2.0, r.w * 0.6 - 120.0, ui.p.overlay2);
        let br = R::new(right(area) - 90.0, r.y + 4.0, 90.0, r.h - 8.0);
        let in_use = a.families.contains(&fam);
        if in_use {
            ui.text_right(&ui.f.small, "in use", right(area), r.y + r.h / 2.0, ui.p.green);
        } else {
            let key = a.path.display().to_string();
            let asking = app.font_confirm.as_deref() == Some(key.as_str());
            if ui.button_as(&format!("fdel/{key}"), br, if asking { "Again" } else { "Delete" }, if asking { BtnKind::Danger } else { BtnKind::Plain }) {
                if asking {
                    // deleting rebuilds the font cache (fc-cache), which is slow: queue it
                    app.status = (format!("Deleting {}…", a.name), false);
                    app.font_confirm = None;
                    let a = a.clone();
                    app.queue.push(move || {
                        let r = fonts::remove(&a);
                        let fams = installed_nerd_fonts();
                        Box::new(move |app: &mut App| {
                            app.status = match r {
                                Ok(()) => (format!("Deleted {} ✓", a.name), false),
                                Err(e) => (e, true),
                            };
                            app.fonts_added = None;
                            app.fonts_installed = Some(fams);
                            app.fonts_new.retain(|f| !a.families.contains(f));
                        })
                    });
                } else {
                    app.status = (format!("Press Again to delete {} for good", a.name), true);
                    app.font_confirm = Some(key);
                }
            }
        }
        y += LROW;
    }
    for k in list.iter().skip(app.fonts_scroll + fits).filter_map(del_id) {
        ui.virtual_focus(k);
    }
    if list.len() > fits {
        ui.text_right(&ui.f.small, "scroll for more", right(area), y + 6.0, ui.p.overlay2);
    }
}

/// "Add fonts" box: drop target hint + type-a-path fallback. Returns the new y.
fn font_drop_zone(ui: &mut Ui, app: &mut App, area: R, y: f64, tx: &Sender<Msg>) -> f64 {
    let r = R::new(area.x - 12.0, y, area.w + 24.0, 84.0);
    ui.rect(r, 8.0, ui.f.k.card);
    ui.cr.save().ok();
    ui.cr.set_dash(&[5.0, 4.0], 0.0);
    ui.stroke(r, 8.0, ui.p.overlay0, 1.2);
    ui.cr.restore().ok();
    ui.text(&ui.f.icon, "\u{f0552}", r.x + 14.0, r.y + 22.0, ui.p.sky);
    let msg = if app.fonts_job { "Installing fonts…" } else { "Drop fonts (.ttf, .otf, .zip, .tar) anywhere on this window" };
    ui.f.body.draw_clipped(ui.cr, msg, r.x + 42.0, r.y + 22.0, r.w - 56.0, if app.fonts_job { ui.p.yellow } else { ui.p.text });
    let br = R::new(right(area) - 90.0, r.y + 42.0, 90.0, 32.0);
    let ir = R::new(r.x + 12.0, r.y + 42.0, br.x - r.x - 12.0 - 8.0, 32.0);
    ui.text_input("fontpath", ir, &mut app.font_path, "or type a path, like ~/Downloads/FiraCode.zip", false);
    let enter = ui.st.focus == Some(ui::id("fontpath")) && ui.inp.keys.iter().any(|(k, _)| *k == x::Key::Enter);
    let kind = if app.font_path.trim().is_empty() { BtnKind::Plain } else { BtnKind::Main };
    if (ui.button_as("fontinstall", br, "Install", kind) || enter) && !app.fonts_job {
        let p = app.font_path.trim();
        if p.is_empty() {
            app.status = ("Type the path of a font file or archive first".into(), true);
        } else {
            let p = expand(p);
            if p.exists() {
                fonts::start_install(app, vec![p], tx.clone());
            } else {
                app.status = (format!("Not found: {}", p.display()), true);
            }
        }
    }
    y + r.h + 14.0
}

/// Dim the window and show a drop hint while files are dragged over it.
fn drop_overlay(ui: &mut Ui, fw: f64, fh: f64) {
    dim(ui);
    let bx = R::new(fw / 2.0 - 220.0, fh / 2.0 - 60.0, 440.0, 120.0);
    ui.rect(bx, 12.0, ui.p.base);
    ui.cr.save().ok();
    ui.cr.set_dash(&[7.0, 5.0], 0.0);
    ui.stroke(bx, 12.0, ui.p.accent, 2.0);
    ui.cr.restore().ok();
    let t = "Drop fonts or a wallpaper";
    let tw = ui.measure(&ui.f.title, t);
    ui.text(&ui.f.title, t, bx.x + (bx.w - tw) / 2.0, bx.y + 48.0, ui.p.text);
    let s = "Fonts: ttf, otf, zip, tar. Wallpaper: gif, png, jpg, mp4";
    let sw = ui.measure(&ui.f.small, s);
    ui.text(&ui.f.small, s, bx.x + (bx.w - sw) / 2.0, bx.y + 80.0, ui.p.overlay2);
}

/// React to a drag-and-drop event; returns whether to repaint.
fn on_drop(app: &mut App, ev: DndEvent, over: bool, tx: &Sender<Msg>) -> bool {
    app.drop_over = over;
    match ev {
        DndEvent::None => false,
        DndEvent::Redraw => true,
        DndEvent::Dropped(paths) => {
            // a single picture or video → wallpaper; anything else → fonts
            if let [one] = paths.as_slice() {
                if wallconv::is_image(one) || wallconv::is_video(one) {
                    app.page = Page::Wallpaper;
                    app.browser = None;
                    app.wall_text = one.display().to_string();
                    app.status = if wallconv::is_video(one) { ("Video picked — convert it to a GIF below".into(), false) } else { ("Wallpaper picked — Apply to use it".into(), false) };
                    return true;
                }
            }
            if app.fonts_job {
                app.status = ("Still installing the last fonts — try again in a moment".into(), true);
            } else {
                app.page = Page::Fonts;
                app.browser = None;
                fonts::start_install(app, paths, tx.clone());
            }
            true
        }
    }
}

fn page_panels(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Notifications & sharing", "The clock panel, notifications and LocalSend");
    section(ui, area, &mut y, "Clock panel");
    let cy = row(ui, area, &mut y, "Weather for", "A city; empty guesses from your connection");
    ui.text_input("wloc", R::new(right(area) - 220.0, cy - 16.0, 220.0, 32.0), &mut app.cfg.panels.weather_location, "e.g. Malé", false);
    let cy = row(ui, area, &mut y, "Units", "");
    ui.segmented("units", right(area), cy, &mut app.cfg.panels.units, &[("c", "°C"), ("f", "°F")]);
    let cy = row(ui, area, &mut y, "Hijri date", "When the moon is announced a day off");
    ui.segmented("hijri", right(area), cy, &mut app.cfg.panels.hijri, &[("earlier", "1 day earlier"), ("calculated", "as calculated"), ("later", "1 day later")]);
    y += 12.0;
    section(ui, area, &mut y, "Notifications");
    let cy = row(ui, area, &mut y, "Show notifications", "dusk-notify popups under the bar");
    ui.toggle("notif", right(area), cy, &mut app.cfg.panels.notifications);
    if ui.button("testnote", R::new(right(area) - 60.0 - 104.0, cy - 16.0, 104.0, 32.0), "Send a test", false) {
        dusk_core::sys::spawn("notify-send 'Hello from dusk' 'Notifications are working.'");
    }
    let cy = row(ui, area, &mut y, "Stay on screen", "Critical ones stay until clicked");
    let mut t = app.cfg.panels.notify_timeout as f64;
    if ui.stepper("ntime", right(area), cy, &mut t, 2.0, 30.0, 1.0, &|v| format!("{v} s")) {
        app.cfg.panels.notify_timeout = t as u32;
    }
    let cy = row(ui, area, &mut y, "Do not disturb", "Only critical notifications show");
    let dnd = dusk_core::config::home().join(".cache/dusk/dnd");
    let mut on = dnd.exists();
    if ui.toggle("dnd", right(area), cy, &mut on) {
        if on {
            let _ = std::fs::create_dir_all(dnd.parent().unwrap());
            let _ = std::fs::write(&dnd, "");
        } else {
            let _ = std::fs::remove_file(&dnd);
        }
        ui.changed = false; // not a config change
    }
    let cy = row(ui, area, &mut y, "Keep a history", "Missed ones too, for mod+g; apps can opt out");
    ui.toggle("nhist", right(area), cy, &mut app.cfg.panels.notify_history);
    let cy = row(ui, area, &mut y, "Screen time", "Time in each app for mod+Shift+t; stays here, kept 14 days");
    ui.toggle("sctime", right(area), cy, &mut app.cfg.panels.screen_time);
    let cy = row(ui, area, &mut y, "Now-playing card", "With controls, when music starts or the track changes");
    ui.toggle("mediacard", right(area), cy, &mut app.cfg.panels.media_card);
    y += 12.0;
    section(ui, area, &mut y, "LocalSend (share with phones)");
    let cy = row(ui, area, &mut y, "Receive files", "Nearby phones and PCs see this one; you Accept each time");
    if ui.toggle("lsend", right(area), cy, &mut app.cfg.localsend.enabled) {
        // takes effect now (dusk-send remembers it in the config itself)
        dusk_core::sys::spawn(if app.cfg.localsend.enabled { "dusk-send on" } else { "dusk-send off" });
    }
    if ui.button("lsendgo", R::new(right(area) - 60.0 - 104.0, cy - 16.0, 104.0, 32.0), "Send files…", false) {
        dusk_core::sys::spawn("dusk-pick send");
    }
    let cy = row(ui, area, &mut y, "Name", "What other devices see");
    let host = dusk_core::config::LocalSendConfig::default().alias();
    ui.text_input("lsname", R::new(right(area) - 220.0, cy - 16.0, 220.0, 32.0), &mut app.cfg.localsend.name, &host, false);
    let cy = row(ui, area, &mut y, "Save to", "Sorted into Pictures, Videos, Music…");
    ui.text_input("lsdir", R::new(right(area) - 220.0, cy - 16.0, 220.0, 32.0), &mut app.cfg.localsend.folder, "~/Downloads", false);
}

fn page_sound(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Sound", "Chimes, clicks and the volume popup");
    let cy = row(ui, area, &mut y, "Notification sound", "A short chime when one pops up, a falling one for errors");
    ui.toggle("nsnd", right(area), cy, &mut app.cfg.panels.notify_sound);
    let cy = row(ui, area, &mut y, "Notification volume", "The same at any main volume, never above it");
    let mut v = app.cfg.panels.notify_volume as f64;
    if ui.slider("nvol", R::new(right(area) - 260.0, cy - 6.0, 200.0, 12.0), &mut v, 0.0, 100.0, 5.0) {
        app.cfg.panels.notify_volume = v as u8;
    }
    ui.text_right(&ui.f.bold, &format!("{v:.0} %"), right(area), cy, ui.p.text);
    let cy = row(ui, area, &mut y, "Notification sound file", "A wav, ogg or flac file");
    ui.text_input("nsndfile", R::new(right(area) - 260.0, cy - 16.0, 260.0, 32.0), &mut app.cfg.panels.notify_sound_file, "built-in", false);
    let cy = row(ui, area, &mut y, "Volume & brightness popup", "Shows the level while you press the keys, and Caps Lock");
    ui.toggle("osd", right(area), cy, &mut app.cfg.panels.osd);
    let cy = row(ui, area, &mut y, "Slider sounds", "A tone for each step of the volume or brightness");
    ui.toggle("volsnd", right(area), cy, &mut app.cfg.panels.volume_sound);
    let cy = row(ui, area, &mut y, "Slider tone", "Equally loud at any volume");
    if ui.segmented("clicktone", right(area), cy, &mut app.cfg.panels.click_tone, &dusk_core::tone::ALL) {
        dusk_core::volume::try_tone(&app.cfg.panels.click_tone);
    }
    let cy = row(ui, area, &mut y, "Your own tone", "A wav, ogg or flac file, used instead");
    ui.text_input("clicksnd", R::new(right(area) - 260.0, cy - 16.0, 260.0, 32.0), &mut app.cfg.panels.click_sound, "built-in", false);
}

fn page_notes(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Notes", "Notes and Claude, shown and hidden with Super+N");
    let cy = row(ui, area, &mut y, "Show as", "Super+N shows it, and hides it again");
    ui.segmented("notesplace", right(area), cy, &mut app.cfg.notes.place, &[("window", "Window"), ("left", "Left side"), ("right", "Right side")]);
    if app.cfg.notes.place != "window" {
        let cy = row(ui, area, &mut y, "Width", "Of the screen");
        let mut wv = app.cfg.notes.width.clamp(25, 70) as f64;
        if ui.stepper("noteswidth", right(area), cy, &mut wv, 25.0, 70.0, 5.0, &|v| format!("{v} %")) {
            app.cfg.notes.width = wv as u8;
        }
    }
    let desc = if app.cfg.i3.compositor { "Below 100 % what's behind shows through; the text stays solid" } else { "Needs the compositor (Appearance page)" };
    let cy = row(ui, area, &mut y, "Background opacity", desc);
    let mut o = app.cfg.notes.opacity.clamp(0.5, 1.0);
    let sr = R::new(right(area) - 260.0, cy - 6.0, 200.0, 12.0);
    if ui.slider("notesopacity", sr, &mut o, 0.5, 1.0, 0.05) {
        app.cfg.notes.opacity = (o * 100.0).round() / 100.0;
    }
    ui.text_right(&ui.f.bold, &format!("{:.0} %", app.cfg.notes.opacity.clamp(0.5, 1.0) * 100.0), right(area), cy, ui.p.text);
    let found = app.cfg.notes.claude_program();
    let cy = row(ui, area, &mut y, "Claude in Notes", "Sums up a class from its files, answers questions, finds dates");
    ui.toggle("claude", right(area), cy, &mut app.cfg.notes.claude);
    if app.cfg.notes.claude {
        let (label, desc) = match &found {
            Some(p) => ("Claude Code", format!("Found: {}", tilde(p))),
            None => ("Claude Code", "Not on this machine. Install it, then sign in once".to_string()),
        };
        let cy = row(ui, area, &mut y, label, &desc);
        let mut bx = right(area);
        // sign in (or check it works): its own window, in the terminal
        let w = 92.0;
        bx -= w;
        if found.is_some() && ui.button("claudelogin", R::new(bx, cy - 16.0, w, 32.0), "Sign in", false) {
            let prog = found.clone().unwrap_or_default();
            dusk_core::sys::spawn(&format!("{} -e {}", app.cfg.terminal, dusk_core::ctx::sh_quote(&prog.display().to_string())));
        }
        if found.is_none() {
            let w = 104.0;
            if ui.button("claudeinst", R::new(right(area) - w, cy - 16.0, w, 32.0), "Install…", true) {
                // Anthropic's installer, in a terminal so you see it (no password: it goes to ~/.local/bin)
                let script = "echo 'Installing Claude Code (claude.ai/install.sh)…'; curl -fsSL https://claude.ai/install.sh | bash && echo && echo 'Done. Now press Sign in in Dusk Settings.' ; echo; read -n1 -p 'Press a key to close' _";
                dusk_core::sys::spawn(&format!("{} -e bash -c {}", app.cfg.terminal, dusk_core::ctx::sh_quote(script)));
            }
        }
        let cy = row(ui, area, &mut y, "Program", "Where claude is; empty finds it");
        ui.text_input("claudepath", R::new(right(area) - 260.0, cy - 16.0, 260.0, 32.0), &mut app.cfg.notes.claude_path, "claude", false);
        let cy = row(ui, area, &mut y, "Model", "Haiku is quickest and uses the least of your plan");
        ui.segmented("claudemodel", right(area), cy, &mut app.cfg.notes.model, &[("", "Default"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")]);
    }
}

fn tilde(p: &std::path::Path) -> String {
    let h = dusk_core::config::home();
    match p.strip_prefix(&h) {
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

fn page_system(ui: &mut Ui, app: &mut App, area: R, tx: &Sender<Msg>) {
    let mut y = title(ui, area, "System", "This computer, and the things that need your password");
    let gpu = dusk_core::gpu::state();
    let hw = app.hw();
    let facts = [
        ("Machine", if hw.is_vm() { format!("virtual machine ({})", hw.virt) } else { "real hardware".into() }),
        ("NVIDIA", hw.nvidia.clone().map(|n| if hw.nvidia_legacy { format!("{n} (needs nvidia-580xx-dkms, AUR)") } else { n }).unwrap_or_else(|| if gpu.is_off() { "turned off".into() } else { "none".into() })),
        ("Laptop battery", if hw.battery { "yes, with TLP power saving".into() } else { "no".into() }),
        ("Login manager", hw.display_manager.clone().unwrap_or_else(|| "none".into())),
        ("Missing tools", if hw.missing_tools.is_empty() { "none".into() } else { hw.missing_tools.join(", ") }),
    ];
    let card = R::new(area.x - 12.0, y, area.w + 24.0, facts.len() as f64 * 24.0 + 12.0);
    ui.rect(card, 8.0, ui.f.k.card);
    for (i, (k, v)) in facts.iter().enumerate() {
        let cy = y + 18.0 + i as f64 * 24.0;
        ui.text(&ui.f.body, k, area.x, cy, ui.p.overlay2);
        ui.f.body.draw_clipped(ui.cr, v, area.x + 120.0, cy, area.w - 120.0, ui.p.text);
    }
    y += card.h + 14.0;
    let cy = row(ui, area, &mut y, "Auto-mount USB drives", "Mount USB sticks and SD cards as soon as they're plugged in");
    ui.toggle("automount", right(area), cy, &mut app.cfg.panels.auto_mount);
    let cy = row(ui, area, &mut y, "Mount internal drives at startup", "Other disks at /mnt, never Windows or recovery; from the next start");
    ui.toggle("mountint", right(area), cy, &mut app.cfg.panels.mount_internal);
    y += 12.0;
    section(ui, area, &mut y, "Password");
    y -= 18.0;
    ui.text_input("sudo", R::new(area.x - 12.0, y + 18.0, 220.0, 32.0), &mut app.password, "your login password", true);
    let bx = area.x + 216.0;
    let mut by = y + 18.0;
    let jobs: [(&str, &str, &[&str]); 3] = [
        ("Install / repair all", "job-all", &["install", "--yes"]),
        ("Update login screen", "job-greet", &["greeter", "--yes"]),
        ("Update binaries", "job-bin", &["install", "--yes", "--no-packages", "--no-greeter"]),
    ];
    let mut x0 = bx;
    for (label, key, args) in jobs {
        let w = ui.measure(&ui.f.bold, label) + 24.0;
        if x0 + w > right(area) + 12.0 {
            (x0, by) = (area.x - 12.0, by + 40.0);
        }
        if ui.button(key, R::new(x0, by, w, 32.0), label, key == "job-all" && !app.password.is_empty()) && !app.job_running {
            if app.password.is_empty() {
                app.status = ("Type your password first".into(), true);
            } else {
                start_job(app, args, tx.clone());
            }
        }
        x0 += w + 8.0;
    }
    y = by + 42.0;
    // the NVIDIA card of a hybrid laptop: off for good, or on (with the same password)
    if gpu != dusk_core::gpu::State::None && !app.hw().nvidia_legacy {
        let label = format!("NVIDIA card: {} · Intel always drives the screen", gpu.label());
        let (blabel, args): (&str, &[&str]) = if gpu.is_off() { ("Turn on", &["gpu", "on", "--yes"]) } else { ("Turn off", &["gpu", "off", "--yes"]) };
        let w = ui.measure(&ui.f.bold, blabel) + 24.0;
        if ui.button("job-gpu", R::new(area.x - 12.0, y, w, 32.0), blabel, false) && !app.job_running {
            if app.password.is_empty() {
                app.status = ("Type your password first".into(), true);
            } else {
                start_job(app, args, tx.clone());
            }
        }
        ui.f.body.draw_clipped(ui.cr, &label, area.x + w + 12.0, y + 15.0, area.w - w - 12.0, ui.p.subtext0);
        y += 42.0;
    }
    // log
    let lr = R::new(area.x - 12.0, y, area.w + 24.0, (area.y + area.h - 20.0 - y).max(60.0));
    ui.rect(lr, 8.0, ui.p.crust);
    let lines = ((lr.h - 12.0) / 16.0).max(1.0) as usize;
    let start = app.log.len().saturating_sub(lines);
    if app.log.is_empty() {
        ui.text(&ui.f.small, if app.job_running { "starting…" } else { "Output appears here." }, lr.x + 12.0, lr.y + 18.0, ui.p.overlay2);
    }
    for (i, l) in app.log[start..].iter().enumerate() {
        let c = if l.contains("error") || l.contains("failed") { ui.p.red } else if l.starts_with("==>") { ui.p.accent } else { ui.p.subtext0 };
        ui.f.small.draw_clipped(ui.cr, l, lr.x + 12.0, lr.y + 18.0 + i as f64 * 16.0, lr.w - 24.0, c);
    }
}

fn start_job(app: &mut App, args: &[&str], tx: Sender<Msg>) {
    app.job_running = true;
    app.log.clear();
    app.status = ("Working…".into(), false);
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let pw = std::mem::take(&mut app.password);
    // Save first so the job uses what's on screen.
    let _ = app.cfg.save();
    std::thread::spawn(move || {
        let r = run_job(&args, &pw, &tx);
        let _ = tx.send(Msg::JobDone(r));
    });
}

/// Run `dusk <args>` with sudo answering through our askpass mode (password in a 0600 file
/// that's deleted afterwards), streaming output into the log.
fn run_job(args: &[String], pw: &str, tx: &Sender<Msg>) -> Result<(), String> {
    use std::io::BufRead;
    use std::os::unix::fs::PermissionsExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let pwfile = PathBuf::from(dir).join(format!("dusk-askpass-{}", std::process::id()));
    {
        let f = std::fs::File::create(&pwfile).map_err(|e| e.to_string())?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        std::fs::write(&pwfile, format!("{pw}\n")).map_err(|e| e.to_string())?;
    }
    let cleanup = || {
        let _ = std::fs::write(&pwfile, "");
        let _ = std::fs::remove_file(&pwfile);
    };
    let env = [("SUDO_ASKPASS", exe.display().to_string()), ("DUSK_ASKPASS", pwfile.display().to_string())];
    // check the password once
    let ok = std::process::Command::new("sudo").args(["-A", "-k", "-v"]).envs(env.clone()).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        cleanup();
        return Err("Wrong password (or you're not in the wheel/sudo group)".into());
    }
    let mut child = std::process::Command::new(&exe)
        .args(args)
        .envs(env)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let err = child.stderr.take();
    let tx2 = tx.clone();
    let errt = std::thread::spawn(move || {
        if let Some(e) = err {
            for l in std::io::BufReader::new(e).lines().map_while(Result::ok) {
                let _ = tx2.send(Msg::Log(strip_ansi(&l)));
            }
        }
    });
    if let Some(o) = child.stdout.take() {
        for l in std::io::BufReader::new(o).lines().map_while(Result::ok) {
            let _ = tx.send(Msg::Log(strip_ansi(&l)));
        }
    }
    let st = child.wait().map_err(|e| e.to_string());
    let _ = errt.join();
    cleanup();
    match st? {
        s if s.success() => Ok(()),
        _ => Err("Something failed — see the log".into()),
    }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for c in s.chars() {
        if esc {
            if c.is_ascii_alphabetic() {
                esc = false;
            }
        } else if c == '\x1b' {
            esc = true;
        } else {
            out.push(c);
        }
    }
    out.trim_end().to_string()
}

// ---------------------------------------------------------------- wallpaper helpers

/// Open the picture chooser: the last list shows at once while the folders are scanned again.
fn open_browser(app: &mut App) {
    app.browser = Some(app.pics.clone().unwrap_or_default());
    app.browser_scroll = 0;
    if app.browser_loading {
        return;
    }
    app.browser_loading = true;
    app.queue.push(|| {
        let found = find_images();
        Box::new(move |app: &mut App| {
            app.browser_loading = false;
            if let Some(b) = app.browser.as_mut() {
                *b = found.clone();
                app.browser_scroll = app.browser_scroll.min(found.len().saturating_sub(1));
            }
            app.pics = Some(found);
        })
    });
}

fn find_images() -> Vec<PathBuf> {
    let home = dusk_core::config::home();
    let mut out = vec![];
    let exts = ["gif", "png", "jpg", "jpeg", "mp4", "m4v", "webm", "mkv", "mov"];
    fn walk(dir: &std::path::Path, depth: u32, exts: &[&str], out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() && depth > 0 {
                walk(&p, depth - 1, exts, out);
            } else if p.extension().and_then(|x| x.to_str()).map(|x| exts.contains(&x.to_lowercase().as_str())).unwrap_or(false) {
                out.push(p);
            }
            if out.len() > 500 {
                return;
            }
        }
    }
    for d in ["Pictures", "Wallpapers", "Downloads", "Desktop"] {
        walk(&home.join(d), 3, &exts, &mut out);
    }
    walk(&home, 0, &exts, &mut out);
    out.sort_by_key(|p| (p.extension().map(|e| e != "gif").unwrap_or(true), p.file_name().map(|n| n.to_ascii_lowercase())));
    out.dedup();
    out
}

fn browser(ui: &mut Ui, app: &mut App, fw: f64, fh: f64) {
    let p = ui.p;
    dim(ui);
    let pr = R::new(app.side + 24.0, 24.0, fw - app.side - 48.0, fh - 48.0);
    ui.rect(pr, 12.0, p.base);
    ui.f.k.edge(ui.cr, pr.x, pr.y, pr.w, pr.h, 12.0, p.lavender.mix(p.base, 0.35), 1.5);
    let avatar = app.browse_avatar;
    let lock = app.browse_lock;
    let t = if avatar { "Choose a profile picture" } else if lock { "Choose the lock screen's picture" } else { "Choose a wallpaper" };
    let _ = ui.cr.save();
    ui.cr.translate(pr.x, pr.y);
    ui.f.k.circle(ui.cr, (40.0, 38.0, 20.0), "\u{f02e9}", p.accent, p.accent.mix(p.base, 0.8));
    ui.f.k.t.draw(ui.cr, t, 72.0, 29.0, p.text);
    ui.f.k.s.draw(ui.cr, "From Pictures, Wallpapers, Downloads and Desktop", 72.0, 49.0, p.overlay2);
    let _ = ui.cr.restore();
    let close = R::new(pr.x + pr.w - 94.0, pr.y + 20.0, 74.0, 36.0);
    if ui.button("browser-close", close, "Close", false) {
        app.browser = None;
        return;
    }
    let mut files = app.browser.clone().unwrap_or_default();
    if avatar {
        // pictures only (it's cropped to the middle square and made round)
        files.retain(|f| f.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg"].contains(&e.to_lowercase().as_str())));
    } else if lock {
        // pictures (a GIF shows its first frame): the lock screen stays still
        files.retain(|f| f.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", "gif"].contains(&e.to_lowercase().as_str())));
    }
    let list = R::new(pr.x + 12.0, pr.y + 76.0, pr.w - 24.0, pr.h - 84.0);
    // a grid of thumbnails; the scroll is counted in rows
    let cols = ((list.w / 175.0) as usize).max(2);
    let tile_w = list.w / cols as f64;
    let img_h = ((tile_w - 16.0) * if avatar { 1.0 } else { 9.0 / 16.0 }).round();
    let tile_h = img_h + 40.0;
    let rows = ((list.h / tile_h) as usize).max(1);
    let total_rows = files.len().div_ceil(cols);
    let max_scroll = total_rows.saturating_sub(rows);
    if ui.inp.wheel != 0 {
        app.browser_scroll = (app.browser_scroll as i32 + ui.inp.wheel).clamp(0, max_scroll as i32) as usize;
        ui.inp.wheel = 0;
    }
    app.browser_scroll = app.browser_scroll.min(max_scroll);
    if app.browser_loading {
        ui.spinner(pr.x + pr.w - 114.0, pr.y + 38.0, 6.0);
        if files.is_empty() {
            ui.text(&ui.f.body, "Looking for pictures…", list.x + 10.0, list.y + 20.0, p.overlay2);
        }
    } else if files.is_empty() {
        let _ = ui.cr.save();
        ui.cr.translate(pr.x, pr.y);
        ui.f.k.empty(ui.cr, pr.w, pr.h / 2.0, "\u{f02e9}", "No pictures yet", "Copy one into ~/Pictures and open this again");
        let _ = ui.cr.restore();
    }
    // j / k past the edge scroll the grid
    let file_id = |f: &PathBuf| ui::id(&format!("file/{}", f.display()));
    if ui.st.reveal {
        if let Some(i) = ui.st.kbd.and_then(|k| files.iter().position(|f| file_id(f) == k)) {
            let row = i / cols;
            if row < app.browser_scroll {
                app.browser_scroll = row;
            } else if row >= app.browser_scroll + rows {
                app.browser_scroll = row + 1 - rows;
            }
        }
    }
    let first = app.browser_scroll * cols;
    let shown_n = rows * cols;
    for f in files.iter().take(first) {
        ui.virtual_focus(file_id(f));
    }
    // the thumbnails on screen (and the next row) that aren't made yet
    let want: Vec<PathBuf> = files.iter().skip(first).take(shown_n + cols).filter(|f| !app.thumbs.contains_key(*f)).cloned().collect();
    if !want.is_empty() {
        for f in &want {
            app.thumbs.insert(f.clone(), Thumb::Loading);
        }
        for batch in want.chunks(8) {
            let batch = batch.to_vec();
            let base = p.base;
            app.queue.push(move || {
                // decoded side by side (cached in ~/.cache/dusk/thumbs, so the next time is instant)
                let made: Vec<_> = std::thread::scope(|sc| {
                    let jobs: Vec<_> = batch.iter().map(|f| sc.spawn(move || if wallconv::is_video(f) { None } else { wallthumb::load(f).thumb })).collect();
                    batch.iter().cloned().zip(jobs.into_iter().map(|j| j.join().ok().flatten())).collect()
                });
                Box::new(move |app: &mut App| {
                    for (f, px) in made {
                        let s = px.as_ref().and_then(|px| wallthumb::surface(px, base));
                        app.thumbs.insert(f, s.map_or(Thumb::None, Thumb::Ready));
                    }
                })
            });
        }
    }
    // what's chosen now, outlined
    let current = if avatar {
        None
    } else if lock {
        app.cfg.lock.wallpaper.as_ref().map(|w| dusk_core::config::expand_home(w))
    } else {
        Some(expand(app.wall_text.trim()))
    };
    let home = dusk_core::config::home();
    for (i, f) in files.iter().enumerate().skip(first).take(shown_n) {
        let (c, rw) = ((i - first) % cols, (i - first) / cols);
        let r = R::new(list.x + c as f64 * tile_w, list.y + rw as f64 * tile_h, tile_w, tile_h - 4.0);
        ui.row_r = Some(r);
        let (hov, clicked) = ui.press(&format!("file/{}", f.display()), r);
        let focused = ui.st.kbd == Some(file_id(f));
        if hov || focused {
            ui.rect(r, 8.0, if focused { p.surface0 } else { ui.f.k.card });
        }
        if focused {
            ui.f.k.edge(ui.cr, r.x, r.y, r.w, r.h, 8.0, p.lavender, 2.0);
        }
        let ir = R::new(r.x + 8.0, r.y + 8.0, r.w - 16.0, img_h);
        let ext = f.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).unwrap_or_default();
        let is_gif = ext == "gif";
        let is_video = wallconv::is_video(f);
        match app.thumbs.get(f) {
            Some(Thumb::Ready(t)) => draw_cover(ui.cr, t, ir, 8.0),
            Some(Thumb::Loading) => {
                ui.rect(ir, 8.0, p.surface1);
                ui.spinner(ir.x + ir.w / 2.0, ir.y + ir.h / 2.0, 6.0);
            }
            _ => {
                ui.rect(ir, 8.0, p.surface1);
                let g = if is_video { "\u{f0567}" } else { "\u{f02e9}" };
                ui.f.bold.draw_centered(ui.cr, g, ir.x + ir.w / 2.0, ir.y + ir.h / 2.0, p.overlay2);
            }
        }
        if current.as_ref() == Some(f) {
            dusk_core::x::set(ui.cr, p.accent);
            ui.cr.set_line_width(2.5);
            dusk_core::x::rounded(ui.cr, ir.x - 1.0, ir.y - 1.0, ir.w + 2.0, ir.h + 2.0, 9.0);
            let _ = ui.cr.stroke();
        }
        // a tag for moving pictures
        if is_gif || is_video {
            let tag = if is_gif { "GIF" } else { "VIDEO" };
            let (tw, _) = ui.f.small.measure(ui.cr, tag);
            let tr = R::new(ir.x + ir.w - tw - 18.0, ir.y + 6.0, tw + 12.0, 18.0);
            ui.rect(tr, 5.0, p.crust);
            ui.text(&ui.f.small, tag, tr.x + 6.0, tr.y + 9.0, p.accent);
        }
        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        ui.f.small.draw_clipped(ui.cr, &name, ir.x + 2.0, ir.y + ir.h + 15.0, ir.w - 4.0, if hov || focused { p.text } else { p.subtext0 });
        let shown = f.strip_prefix(&home).map(|s| format!("~/{}", s.display())).unwrap_or_else(|_| f.display().to_string());
        if clicked && avatar {
            app.browser = None;
            ui.st.kbd = None;
            let src = f.clone();
            app.status = ("Making the profile picture…".into(), false);
            app.queue.push(move || {
                let r = save_avatar(&src);
                Box::new(move |app: &mut App| {
                    app.avatar = None;
                    // the login screen gets it too (when its folder is there)
                    dusk_core::config::sync_greeter(&app.cfg);
                    app.status = match r {
                        Ok(()) => ("Profile picture set: ~/.face".into(), false),
                        Err(e) => (e, true),
                    };
                })
            });
            return;
        }
        if clicked && lock {
            app.cfg.lock.wallpaper = Some(PathBuf::from(&shown));
            app.cfg.lock.show_wallpaper = true;
            app.set_lock_now = true;
            app.browser = None;
            app.browse_lock = false;
            ui.changed = true;
            ui.st.kbd = None;
            return;
        }
        if clicked {
            app.wall_text = shown;
            app.cfg.wallpaper.path = Some(f.clone());
            app.browser = None;
            ui.changed = true;
            ui.st.kbd = None;
            // a picture is the wallpaper right away (a video needs "Make light GIF" first)
            if !is_video {
                app.set_wall_now = true;
            }
            return;
        }
    }
    for f in files.iter().skip(first + shown_n) {
        ui.virtual_focus(file_id(f));
    }
    // where you are in a long list
    if total_rows > rows {
        let track = R::new(pr.x + pr.w - 8.0, list.y, 3.0, list.h);
        let h = (track.h * rows as f64 / total_rows as f64).max(24.0);
        let y = track.y + (track.h - h) * app.browser_scroll as f64 / max_scroll.max(1) as f64;
        ui.rect(R::new(track.x, y, track.w, h), 1.5, p.surface2);
    }
}

/// A picture filling `r` (cropped to fit, never stretched), with rounded corners.
fn draw_cover(cr: &cairo::Context, t: &cairo::ImageSurface, r: R, rad: f64) {
    cr.save().ok();
    dusk_core::x::rounded(cr, r.x, r.y, r.w, r.h, rad);
    cr.clip();
    let s = (r.w / t.width() as f64).max(r.h / t.height() as f64);
    cr.translate(r.x + (r.w - t.width() as f64 * s) / 2.0, r.y + (r.h - t.height() as f64 * s) / 2.0);
    cr.scale(s, s);
    let _ = cr.set_source_surface(t, 0.0, 0.0);
    cr.source().set_filter(cairo::Filter::Good);
    let _ = cr.paint();
    cr.restore().ok();
}

/// A thumbnail in the picture chooser.
enum Thumb {
    Loading,
    Ready(cairo::ImageSurface),
    /// a video, or a picture that wouldn't open
    None,
}

fn installed_nerd_fonts() -> Vec<String> {
    let out = dusk_core::sys::output("fc-list", &[":spacing=mono", "family"]);
    let mut v: Vec<String> = out
        .lines()
        .flat_map(|l| l.split(',').next().map(|s| s.trim().to_string()))
        .filter(|f| f.contains("Nerd Font") && !f.contains("Propo") && !f.ends_with(" Mono"))
        .collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod avatar_tests {
    #[test]
    fn avatar_is_square_and_round() {
        let dir = std::env::temp_dir().join(format!("dusk-avatar-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("wide.png");
        image::RgbaImage::from_pixel(300, 200, image::Rgba([200, 100, 50, 255])).save(&src).unwrap();
        super::save_avatar_in(&src, &dir).unwrap();
        let out = image::ImageReader::open(dir.join(".face")).unwrap().with_guessed_format().unwrap().decode().unwrap().to_rgba8();
        assert_eq!(out.dimensions(), (256, 256));
        assert_eq!(out.get_pixel(0, 0)[3], 0, "corners are transparent");
        assert_eq!(out.get_pixel(128, 128)[3], 255);
        assert_eq!(std::fs::read_link(dir.join(".face.icon")).unwrap(), std::path::PathBuf::from(".face"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod pictures {
    use super::*;

    /// Run frames the way the window does after one event: up to three, while they change.
    fn settle(surf: &cairo::ImageSurface, app: &mut App, inp: &mut Input, st: &mut Persist, tx: &Sender<Msg>) {
        let (w, h) = (surf.width() as u16, surf.height() as u16);
        for _ in 0..3 {
            let more = paint(surf, w, h, app, inp, st, tx).unwrap();
            inp.click = None;
            inp.wheel = 0;
            inp.keys.clear();
            if !more {
                break;
            }
        }
    }

    /// The wallpaper chooser: one click on a picture chooses it, closes the chooser, and the
    /// page shows it straight away (no second click). DUSK_SETUP_PNG=dir also saves the frames.
    #[test]
    fn one_click_chooses_a_wallpaper() {
        let dir = std::env::temp_dir().join(format!("dusk-wallpick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pics: Vec<PathBuf> = ["blue.png", "green.png"].iter().map(|n| dir.join(n)).collect();
        for (p, c) in pics.iter().zip([[40u8, 60, 160], [40, 150, 70]]) {
            image::RgbImage::from_pixel(64, 36, image::Rgb(c)).save(p).unwrap();
        }
        let (tx, _rx) = channel::<Msg>();
        let mut cfg = Config::load();
        cfg.wallpaper.path = None;
        cfg.accent_from_wallpaper = false;
        let mut app = new_app(cfg, &tx, 1920);
        app.page = Page::Wallpaper;
        app.wall_text.clear();
        let surf = cairo::ImageSurface::create(cairo::Format::Rgb24, 1100, 760).unwrap();
        let mut inp = Input { mouse: (-1e4, -1e4), ..Default::default() };
        let mut st = Persist::default();
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        // Browse… opens the chooser (with our two pictures in it)
        app.browse_avatar = false;
        app.browse_lock = false;
        app.browser = Some(pics.clone());
        app.browser_loading = false;
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        let save = |n: &str| {
            if let Ok(d) = std::env::var("DUSK_SETUP_PNG") {
                surf.write_to_png(&mut std::fs::File::create(PathBuf::from(d).join(n)).unwrap()).unwrap();
            }
        };
        save("1-chooser.png");
        // the first tile: where the browser puts it
        let pr_x = app.side + 24.0;
        let (cx, cy) = (pr_x + 10.0 + 60.0, 24.0 + 76.0 + 40.0);
        inp.mouse = (cx, cy);
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        inp.click = Some((cx, cy));
        inp.down = true;
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        inp.down = false;
        st.active = None;
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        save("2-after-one-click.png");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(app.browser.is_none(), "one click closes the chooser");
        assert_eq!(app.wall_text, pics[0].display().to_string(), "one click chooses the picture");
        assert_eq!(app.cfg.wallpaper.path.as_ref(), Some(&pics[0]), "and the settings know it");
        assert!(app.set_wall_now, "and it's set on screen straight away, no Apply needed");
    }

    /// Choosing in the lock screen's chooser sets only the lock's picture, straight away.
    #[test]
    fn lock_picture_is_its_own() {
        let dir = std::env::temp_dir().join(format!("dusk-lockpick-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, lock) = (dir.join("desk.png"), dir.join("lock.png"));
        for p in [&desk, &lock] {
            image::RgbImage::from_pixel(64, 36, image::Rgb([40, 60, 160])).save(p).unwrap();
        }
        let (tx, _rx) = channel::<Msg>();
        let mut cfg = Config::default();
        cfg.wallpaper.path = Some(desk.clone());
        cfg.lock.show_wallpaper = false;
        let mut app = new_app(cfg, &tx, 1920);
        app.page = Page::Wallpaper;
        app.browse_lock = true;
        app.browser = Some(vec![lock.clone()]);
        app.browser_loading = false;
        let surf = cairo::ImageSurface::create(cairo::Format::Rgb24, 1100, 760).unwrap();
        let at = (app.side + 24.0 + 70.0, 140.0);
        let mut inp = Input { mouse: at, ..Default::default() };
        let mut st = Persist::default();
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        inp.click = Some(at);
        inp.down = true;
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(app.browser.is_none());
        assert_eq!(app.cfg.wallpaper.path.as_ref(), Some(&desk), "the desktop keeps its own");
        assert_eq!(app.cfg.lock_wallpaper(), Some(lock), "the lock screen shows the chosen one");
        assert!(app.set_lock_now && !app.set_wall_now);
    }

    /// Every page as the window shows it: DUSK_SETUP_PAGES=dir cargo test -p dusk-setup every_page
    #[test]
    fn every_page() {
        let Ok(dir) = std::env::var("DUSK_SETUP_PAGES") else { return };
        let (tx, _rx) = channel::<Msg>();
        let mut cfg = Config::load();
        if let Ok(f) = std::env::var("DUSK_LOCK_WALL") {
            cfg.lock.wallpaper = Some(f.into());
        }
        let mut app = new_app(cfg, &tx, 1920);
        let surf = cairo::ImageSurface::create(cairo::Format::Rgb24, 860, 600).unwrap();
        let mut inp = Input { mouse: (-1e4, -1e4), ..Default::default() };
        let mut st = Persist::default();
        let save = |n: &str| surf.write_to_png(&mut std::fs::File::create(PathBuf::from(&dir).join(format!("{n}.png"))).unwrap()).unwrap();
        for (i, (pg, _, _)) in PAGES.iter().enumerate() {
            app.page = *pg;
            st.kbd = None;
            settle(&surf, &mut app, &mut inp, &mut st, &tx);
            for _ in 0..i % 4 {
                st.move_focus(1);
                settle(&surf, &mut app, &mut inp, &mut st, &tx);
                st.reveal = false;
            }
            save(&format!("{:02}", i + 1));
        }
        app.page = Page::Appearance;
        app.cfg.i3.gaps += 2;
        app.cfg.accent = "pink".into();
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        save("changed");
        open_search(&mut app, 860, &tx);
        app.search.as_mut().unwrap().query = "wall".into();
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        save("search");
        app.search.as_mut().unwrap().query = "zzz".into();
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        save("nothing");
    }

    /// The Default apps page and its lists: DUSK_SETUP_PAGES=dir cargo test -p dusk-setup default_apps
    #[test]
    fn default_apps() {
        let Ok(dir) = std::env::var("DUSK_SETUP_PAGES") else { return };
        let (tx, _rx) = channel::<Msg>();
        let mut app = new_app(Config::load(), &tx, 1920);
        app.page = Page::Defaults;
        let surf = cairo::ImageSurface::create(cairo::Format::Rgb24, 860, 600).unwrap();
        let mut inp = Input { mouse: (-1e4, -1e4), ..Default::default() };
        let mut st = Persist::default();
        settle(&surf, &mut app, &mut inp, &mut st, &tx);
        app.defapps.load_now();
        let t = std::time::Instant::now();
        for (n, open) in [("page", None), ("pictures", Some(("Pictures", false))), ("archives", Some(("Archives", false))), ("other", Some(("Archives", true)))] {
            if let Some((kind, all)) = open {
                app.defapps.open(kind, all);
            }
            settle(&surf, &mut app, &mut inp, &mut st, &tx);
            st.reveal = false;
            println!("{n} {:?}", t.elapsed());
            surf.write_to_png(&mut std::fs::File::create(PathBuf::from(&dir).join(format!("defapps-{n}.png"))).unwrap()).unwrap();
        }
        // by keys: Enter opens the list on what's used now, Esc closes just the list
        app.defapps.close();
        let press = |k, app: &mut App, st: &mut Persist, inp: &mut Input| {
            let quit = on_key(app, st, inp, (k, false, false), 860, &tx);
            settle(&surf, app, inp, st, &tx);
            st.act = None;
            st.reveal = false;
            quit
        };
        press(x::Key::Char('g'), &mut app, &mut st, &mut inp);
        press(x::Key::Enter, &mut app, &mut st, &mut inp);
        surf.write_to_png(&mut std::fs::File::create(PathBuf::from(&dir).join("defapps-keys.png")).unwrap()).unwrap();
        assert_eq!(st.kbd, Some(ui::id("defapp0/auto")));
        assert!(!press(x::Key::Escape, &mut app, &mut st, &mut inp), "closes the list first");
        assert_eq!(st.kbd, Some(ui::id("defapp0")), "and is back on its button");
        assert!(press(x::Key::Escape, &mut app, &mut st, &mut inp));
        // choosing writes the file: only with a config folder of its own (XDG_CONFIG_HOME=tmp)
        let Ok(conf) = std::env::var("XDG_CONFIG_HOME") else { return };
        for k in [x::Key::Enter, x::Key::Char('j'), x::Key::Enter] {
            press(k, &mut app, &mut st, &mut inp);
        }
        surf.write_to_png(&mut std::fs::File::create(PathBuf::from(&dir).join("defapps-chosen.png")).unwrap()).unwrap();
        assert_eq!(st.kbd, Some(ui::id("defapp0")));
        assert!(!app.status.1, "{}", app.status.0);
        assert!(std::fs::read_to_string(PathBuf::from(conf).join("mimeapps.list")).unwrap().contains("x-scheme-handler/http="));
    }

    #[test]
    fn changes_in_words() {
        let a = Config::default();
        let mut b = Config::default();
        assert!(changes(&a.to_toml(), &b.to_toml()).is_empty());
        b.i3.gaps += 1;
        b.bar.left.push("cpu".into());
        b.bar.right.clear();
        let mut c = changes(&a.to_toml(), &b.to_toml());
        c.sort();
        assert_eq!(c, ["bar modules", "gaps"]);
    }

    /// A page of Settings as a picture: DUSK_SETUP_PNG=out.png DUSK_SETUP_PAGE=keyboard cargo test -p dusk-setup page_picture
    #[test]
    fn page_picture() {
        let Ok(out) = std::env::var("DUSK_SETUP_PNG") else { return };
        let (tx, _rx) = channel::<Msg>();
        let mut cfg = Config::load();
        cfg.keyboard.layouts = vec!["us".into(), "mv".into(), "ara".into()];
        let mut app = new_app(cfg, &tx, 1920);
        app.page = match std::env::var("DUSK_SETUP_PAGE").as_deref() {
            Ok("bar") => Page::Bar,
            Ok("appearance") => Page::Appearance,
            Ok("sound") => Page::Sound,
            Ok("comfort") => Page::Comfort,
            Ok("panels") => Page::Panels,
            _ => Page::Keyboard,
        };
        app.kb_query = std::env::var("DUSK_SETUP_TYPED").unwrap_or_default();
        if std::env::var_os("DUSK_SETUP_STRONG").is_some() {
            (app.cfg.comfort.contrast, app.cfg.comfort.size) = (true, 130);
        }
        let (w, h) = (860.0, 900.0);
        let pal = app.cfg.palette();
        let (family, _) = app.cfg.font_parts();
        let fonts = Fonts::new(&pal, &family);
        let surf = cairo::ImageSurface::create(cairo::Format::Rgb24, w as i32, h as i32).unwrap();
        let cr = cairo::Context::new(&surf).unwrap();
        x::set(&cr, pal.base);
        cr.paint().unwrap();
        let mut inp = Input { mouse: (-1e4, -1e4), ..Default::default() };
        let mut st = Persist::default();
        {
            let mut ui = Ui::new(&cr, &pal, &fonts, &mut inp, &mut st);
            let area = R::new(28.0, 22.0, w - 56.0, h - 44.0);
            render_page(&mut ui, &mut app, area, &tx);
        }
        drop(cr);
        surf.write_to_png(&mut std::fs::File::create(out).unwrap()).unwrap();
    }
}
