//! dusk-bar — the top bar.
//!
//!   ▌logo▐ >_ ◉ ▢ ▤ [👁] [⏮ ⏯ ⏭] Artist - Title      [1 2 3] [▤ 2%] [◔ 2.9G] [▣ 9.2G]      [🎨] [🔊 70%] [☾ 20%] … [⏻]
//!
//! Two styles (`[bar] style`):
//! - "calm" (default): one quiet icon colour, with colour only for state (low battery,
//!   charging, muted, above 100 %). Volume, brightness, battery, Bluetooth, Wi-Fi and quick
//!   settings fold into one status pill (each icon opens its own page, the rest of the pill
//!   quick settings); utility buttons are plain icons that light up under the pointer; CPU /
//!   RAM / disk only show when busy or nearly full.
//! - "colourful": the same bar, with colour: each icon its own (Wi-Fi peach, volume sky,
//!   battery teal, CPU pink…), the launchers and utility buttons a colour each.
//! Which modules show, and where, is `[bar] left/center/right` in config.toml (or the Top bar
//! page in Dusk Settings); the calm style draws the same list its own way.
//!
//! Power: event-driven. i3 (workspaces), PipeWire (volume) and MPRIS (media) push changes;
//! the clock wakes once a minute; cpu/mem/disk every `sys_interval` s, the rest every
//! `slow_interval` s. Nothing is redrawn unless a value changed.

mod day;
mod drives;
mod icons;
mod label;
mod now;
mod pad;
mod players;
mod sysbus;
mod tray;

use chrono::{Local, NaiveDate};
use dusk_core::calendars::{nakaiy, Span, NAKAIY};
use dusk_core::ui;
use dusk_core::dnd::{Dnd, DndEvent};
use dusk_core::i3::{self, WinInfo, Workspace, I3};
use dusk_core::sys::{self, Battery, WifiStatus};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEvent, SelectionEventMask};
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::x11rb::wrapper::ConnectionExt as _;
use dusk_core::x::{self, fill_rounded, Font, Rect, Res, Xc};
use dusk_core::{groups, Config, Palette, Rgb};
use std::io::{BufRead, BufReader};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

enum Msg {
    X(Event),
    Workspaces(Vec<Workspace>, Vec<WinInfo>),
    Mode(String),
    Clock(String),
    /// cpu %, memory used, disk free, memory used %, disk used %
    Sys(u8, String, String, u8, u8),
    Slow(Option<WifiStatus>, Option<Battery>, Option<(bool, Option<String>, Option<u8>)>, Option<u8>),
    Volume(Option<(u8, bool)>),
    /// The screen's brightness changed (percent).
    Light(Option<u8>),
    Media(Option<Media>),
    /// A frame of a long title scrolling by.
    Scroll,
    /// The compositor started or stopped (only watched when the bar is see-through).
    Compositor(bool),
    /// Removable drives plugged in (and where they're mounted).
    Drives(Vec<drives::Drive>),
    /// Apps in the system tray.
    Tray(Vec<tray::Item>),
    /// Waiting updates and whether there's Arch news to read first.
    Updates(usize, bool),
    /// Notifications missed since Notifications was last opened.
    Missed(usize),
    /// A package job running in the background: (what to show, waiting for an answer); and it
    /// and the transfers as the context pill shows them.
    Pkg(Option<(String, bool)>, Vec<now::Thing>),
    /// Timers and reminders to show now.
    Now(Vec<now::Thing>),
    /// Enough said about the files that were dropped.
    ShelfSaid,
    /// The session running (its icon and "College › Mathematics · 42 min"), or the next
    /// class today ("Mathematics 9:00", on now).
    Ctx(CtxShow),
    XGone,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum CtxShow {
    #[default]
    Idle,
    Next(String, bool),
    /// A class about to start: "Mathematics", " in 5 min".
    Soon(String, String),
    Running(String, String),
}

fn ctx_show() -> CtxShow {
    use dusk_core::ctx;
    match ctx::active() {
        Some(a) => CtxShow::Running(a.icon.clone(), a.label()),
        None => match (now::class_soon(ctx::now()), ctx::next_today(ctx::now())) {
            (Some((name, tail)), _) => CtxShow::Soon(name, tail),
            (_, Some((t, on))) => CtxShow::Next(t, on),
            _ => CtxShow::Idle,
        },
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Media {
    playing: bool,
    label: String,
}

#[derive(Clone)]
enum Action {
    Workspace(String),
    Window(i64),
    Picker(&'static str),
    /// 5 more minutes for what rang.
    Snooze(u64),
    Run(String),
    Volume,
    Brightness,
    Caffeine,
    /// The keyboard language: a click goes to the next.
    Keyboard,
    /// The calm style's status pill: quick settings; scroll changes the volume.
    Status,
    Media(&'static str),
    /// The battery in the status pill: quick settings.
    Battery,
    /// A removable drive ("sdb"): click opens (mounting first), right-click ejects.
    Drive(String),
}

struct Hit {
    x0: f64,
    x1: f64,
    action: Action,
}

#[derive(Default)]
struct State {
    ctx: CtxShow,
    ws: Vec<Workspace>,
    wins: Vec<WinInfo>,
    mode: String,
    clock: String,
    cpu: u8,
    mem: String,
    disk: String,
    mem_pct: u8,
    disk_pct: u8,
    wifi: Option<WifiStatus>,
    bat: Option<Battery>,
    /// (on, connected device, its battery)
    bt: Option<(bool, Option<String>, Option<u8>)>,
    light: Option<u8>,
    vol: Option<(u8, bool)>,
    media: Option<Media>,
    /// When the title now playing came: a long one scrolls from there.
    media_since: Option<std::time::Instant>,
    caffeine: bool,
    /// The keyboard language in use ("us").
    kb: String,
    drives: Vec<drives::Drive>,
    tray: Vec<tray::Item>,
    /// (updates waiting, unread Arch news)
    updates: (usize, bool),
    missed: usize,
    /// Do not disturb is on.
    dnd: bool,
    /// The package job running now (dusk-pkg), if any.
    pkg: Option<(String, bool)>,
    /// That job and files on their way; timers and reminders.
    jobs: Vec<now::Thing>,
    /// Files held over the bar, or just kept (for a few seconds).
    shelf: Option<now::Thing>,
    plans: Vec<now::Thing>,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dusk-bar: {e}");
        std::process::exit(1);
    }
}

fn run() -> Res<()> {
    // `dusk-bar` runs the bar on the primary monitor and starts one `dusk-bar --monitor NAME`
    // per other monitor; those stop when the main one does.
    let args: Vec<String> = std::env::args().collect();
    let child_of = args.iter().position(|a| a == "--monitor").and_then(|i| args.get(i + 1)).cloned();
    if child_of.is_some() {
        // SAFETY: ask the kernel to SIGTERM us when the parent bar exits.
        unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) };
    } else {
        sys::replace_previous_instance("dusk-bar");
    }
    // SIGUSR1 = "something changed, refresh now" (sent by the quick settings panel). Block it
    // before any thread starts so only the waiting thread below receives it.
    let usr1 = block_usr1();
    let cfg = Config::load();
    x::comfort(&cfg);
    let pal = cfg.palette();
    let xc = Arc::new(Xc::connect()?);
    let mons = xc.monitors_named();
    let multi = cfg.bar.all_monitors && mons.len() > 1;
    let (output, mon) = match &child_of {
        Some(name) => mons.iter().find(|m| &m.0 == name).map(|m| (m.0.clone(), m.1)).ok_or("no such monitor")?,
        None => mons.iter().find(|m| m.2).or(mons.first()).map(|m| (m.0.clone(), m.1)).unwrap_or((String::new(), Rect { x: 0, y: 0, w: xc.screen_w, h: xc.screen_h })),
    };
    if multi && child_of.is_none() {
        if let Ok(me) = std::env::current_exe() {
            for (name, _, _) in mons.iter().filter(|m| m.0 != output && !m.0.is_empty()) {
                let _ = std::process::Command::new(&me).args(["--monitor", name]).spawn();
            }
        }
    }
    // the window is in pixels, what's in it in units
    let h = cfg.bar_px() as u16;
    let bottom = cfg.bar.position == "bottom";
    let y = if bottom { mon.y + mon.h as i16 - h as i16 } else { mon.y };

    // ---- dock window: 32-bit (with alpha) when it's meant to be see-through
    let opacity = cfg.bar.opacity.clamp(0.3, 1.0);
    let argb = if opacity < 1.0 { xc.argb_visual() } else { None };
    let depth = if argb.is_some() { 32 } else { xc.depth };
    let mut aux = CreateWindowAux::new().background_pixel(0).event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::STRUCTURE_NOTIFY | EventMask::POINTER_MOTION | EventMask::LEAVE_WINDOW);
    if let Some(v) = argb {
        // a window of another depth than its parent needs its own colormap and border pixel
        let cmap = xc.conn.generate_id()?;
        xc.conn.create_colormap(ColormapAlloc::NONE, cmap, xc.root, v)?;
        aux = aux.colormap(cmap).border_pixel(0);
    }
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(depth, win, xc.root, mon.x, y, mon.w, h, 0, WindowClass::INPUT_OUTPUT, argb.unwrap_or(xc.visual), &aux)?;
    xc.set_title(win, "dusk-bar", "dusk-bar")?;
    let a = &xc.atoms;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[a._NET_WM_WINDOW_TYPE_DOCK])?;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_STATE, AtomEnum::ATOM, &[a._NET_WM_STATE_STICKY, a._NET_WM_STATE_ABOVE])?;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_DESKTOP, AtomEnum::CARDINAL, &[0xFFFF_FFFF])?;
    let (x0, x1) = (mon.x as u32, (mon.x as u32 + mon.w as u32).saturating_sub(1));
    let strut: [u32; 12] = if bottom {
        let b = xc.screen_h as u32 - (mon.y as u32 + mon.h as u32) + h as u32;
        [0, 0, 0, b, 0, 0, 0, 0, 0, 0, x0, x1]
    } else {
        [0, 0, mon.y as u32 + h as u32, 0, 0, 0, 0, 0, x0, x1, 0, 0]
    };
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_STRUT_PARTIAL, AtomEnum::CARDINAL, &strut)?;
    xc.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_STRUT, AtomEnum::CARDINAL, &strut[..4])?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    xc.conn.map_window(win)?;
    // which popup is open (its window holds this selection until it goes): its pill stays lit
    if let Ok(c) = xc.conn.xfixes_query_version(5, 0) {
        if c.reply().is_ok() {
            let when = SelectionEventMask::SET_SELECTION_OWNER | SelectionEventMask::SELECTION_WINDOW_DESTROY | SelectionEventMask::SELECTION_CLIENT_CLOSE;
            xc.conn.xfixes_select_selection_input(win, xc.atoms._DUSK_POPUP, when)?;
        }
    }
    xc.conn.flush()?;

    let all: Vec<&String> = cfg.bar.left.iter().chain(&cfg.bar.center).chain(&cfg.bar.right).collect();
    let uses = |m: &str| all.iter().any(|x| x.as_str() == m);

    let (tx, rx) = channel::<Msg>();
    let (poke_tx, poke_rx) = channel::<()>();
    spawn_x(xc.clone(), tx.clone());
    spawn_i3(tx.clone(), uses("windows"));
    // the nakaiy changes at midnight, with the clock
    if uses("clock") || uses("nakaiy") {
        spawn_clock(tx.clone(), cfg.bar.clock_format.clone());
    }
    if uses("cpu") || uses("mem") || uses("disk") {
        spawn_sys(tx.clone(), cfg.bar.sys_interval.max(1));
    }
    let (power_tx, power_rx) = channel::<()>();
    let power_tx2 = power_tx.clone();
    let (now_tx, now_rx) = channel::<()>();
    {
        let poke = poke_tx.clone();
        std::thread::spawn(move || loop {
            let mut sig = 0;
            // SAFETY: waits on the signal set blocked in block_usr1().
            if unsafe { libc::sigwait(&usr1, &mut sig) } != 0 || poke.send(()).is_err() {
                break;
            }
            let _ = power_tx.send(());
            let _ = now_tx.send(());
        });
    }
    // the charger in or out (the kernel says at once): the bar and the power thread look now
    spawn_power_events(tx.clone(), poke_tx.clone(), power_tx2);
    // Bluetooth devices connecting and going: the bar at once, and a notification
    sysbus::watch_bluetooth(poke_tx.clone());
    // Wi-Fi or wired connecting and going (after a wake it reconnects ~10 s later): at once
    sysbus::watch_network(poke_tx.clone());
    if child_of.is_none() {
        spawn_power(cfg.clone(), power_rx);
    }
    spawn_slow(tx.clone(), poke_rx, cfg.bar.slow_interval.max(2), uses("context"));
    if uses("volume") || uses("status") {
        spawn_volume(tx.clone(), cfg.bar.slow_interval.max(2));
    }
    // (without the music buttons too: it keeps to one thing playing at a time)
    players::watch(tx.clone());
    if uses("media") {
        spawn_scroller(tx.clone());
    }
    if argb.is_some() {
        spawn_compositor_watch(xc.clone(), tx.clone());
    }
    // the main bar says when a drive comes and goes; the others only show it
    spawn_drives(tx.clone(), child_of.is_none());
    if child_of.is_none() {
        spawn_kernel_watch();
        spawn_mount_notice();
    }
    // the tray host lives on the main bar (one app per session can be it)
    spawn_pkg(tx.clone());
    // every bar shows the timers, the main one rings them
    now::spawn(tx.clone(), now_rx, child_of.is_none(), cfg.bar.clock_format.clone());
    if child_of.is_none() {
        spawn_focus_keeper(xc.clone());
        day::spawn(xc.clone());
        tray::spawn(tx.clone());
        spawn_updates(tx.clone());
        spawn_reminders();
        spawn_caps();
        pad::spawn();
        // during a session, new downloads (and other tools' screenshots) move into it
        std::thread::spawn(dusk_core::ctx::watch);
    } else {
        // the other bars show what the main bar found
        spawn_updates_follow(tx.clone());
    }

    let takes_files = uses("context");
    let (fam, size) = cfg.font_parts();
    let mut st = State { caffeine: sys::caffeine_file().exists(), kb: dusk_core::keyboard::current(), ..Default::default() };
    let mut bar = Bar {
        xc: xc.clone(),
        win,
        gc,
        w: x::units(mon.w as i32) as u16,
        h: cfg.bar.height,
        size: (mon.w, h),
        bold: Font::new(&format!("{fam} Bold {size}")),
        icon: Font::new(&format!("{fam} {}", size + 2.0)),
        logo: Font::new(&format!("{fam} {}", size + 6.0)),
        dhivehi: dhivehi(size),
        font: Font::new(&cfg.font),
        label: label::Label::new(&cfg),
        pal,
        cfg,
        hits: vec![],
        mon_x: mon.x,
        bar_y: y,
        output: multi.then_some(output),
        depth,
        opacity,
        composited: argb.is_some() && xc.compositor_running(),
        spans: vec![],
        hover: None,
        hover_hit: None,
        open: None,
        main: child_of.is_none(),
        places: [0; 5],
        // the context pill says what happens to them
        dnd: if takes_files { Some(Dnd::new(&xc, win)?) } else { None },
        title: Default::default(),
        scroll_due: false,
    };
    bar.draw(&st)?;
    loop {
        let msg = match bar.label.due {
            // the pointer rests on something: its label is next, unless something comes first
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(std::time::Instant::now())) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    bar.show_label(&st)?;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(m) => m,
                Err(_) => break,
            },
        };
        let mut dirty = apply(&mut st, msg, &mut bar, &poke_tx, &tx)?;
        // Coalesce bursts (e.g. many workspace events) into one repaint.
        while let Ok(m) = rx.try_recv() {
            dirty |= apply(&mut st, m, &mut bar, &poke_tx, &tx)?;
        }
        if dirty {
            bar.draw(&st)?;
            bar.follow_label(&st)?;
        } else if std::mem::take(&mut bar.scroll_due) {
            bar.draw_title(&st)?;
        }
    }
    Ok(())
}

fn apply(st: &mut State, msg: Msg, bar: &mut Bar, poke: &Sender<()>, tx: &Sender<Msg>) -> Res<bool> {
    Ok(match msg {
        Msg::X(Event::Expose(e)) if bar.is_label(e.window) => {
            bar.redraw_label()?;
            false
        }
        Msg::X(Event::Expose(e)) => e.count == 0,
        Msg::X(Event::ConfigureNotify(e)) if e.window == bar.win => {
            if (e.width, e.height) != bar.size {
                bar.size = (e.width, e.height);
                bar.w = x::units(e.width as i32) as u16;
                bar.h = x::units(e.height as i32).round() as u16;
                true
            } else {
                false
            }
        }
        Msg::X(Event::ButtonPress(e)) => {
            // (the wheel changes what a label says)
            if !matches!(e.detail, 4 | 5) {
                bar.hide_label();
            }
            bar.click(x::units(e.event_x as i32), e.detail, st, poke)
        }
        // hover highlight: only repaint when the pointer moves onto another module
        Msg::X(Event::MotionNotify(e)) => bar.set_hover(Some(x::units(e.event_x as i32))),
        Msg::X(Event::LeaveNotify(_)) => bar.set_hover(None),
        Msg::X(Event::XfixesSelectionNotify(e)) if e.selection == bar.xc.atoms._DUSK_POPUP => {
            let g = (e.subtype == SelectionEvent::SET_SELECTION_OWNER).then(|| bar.xc.popup_group(e.owner)).flatten();
            replace(&mut bar.open, g)
        }
        Msg::X(Event::ClientMessage(e)) => {
            let ev = bar.dnd.as_mut().map_or(DndEvent::None, |d| d.client_message(&bar.xc, bar.win, &e));
            dropped(st, ev, bar, tx)
        }
        Msg::X(Event::SelectionNotify(e)) => {
            let ev = bar.dnd.as_mut().map_or(DndEvent::None, |d| d.selection_notify(&bar.xc, bar.win, &e));
            dropped(st, ev, bar, tx)
        }
        Msg::X(_) => false,
        Msg::XGone => std::process::exit(0),
        Msg::Workspaces(mut w, wins) => {
            if let Some(o) = &bar.output {
                w.retain(|ws| &ws.output == o);
            }
            replace(&mut st.ws, w) | replace(&mut st.wins, wins)
        }
        Msg::Mode(m) => replace(&mut st.mode, m),
        Msg::Clock(c) => replace(&mut st.clock, c),
        Msg::Sys(c, m, d, mp, dp) => {
            let changed = st.cpu.abs_diff(c) >= 2 || st.mem != m || st.disk != d || (c == 0) != (st.cpu == 0) || st.mem_pct != mp || st.disk_pct != dp;
            if changed {
                st.cpu = c;
                st.mem = m;
                st.disk = d;
                st.mem_pct = mp;
                st.disk_pct = dp;
            }
            changed
        }
        Msg::Slow(w, b, bt, l) => {
            // keep-awake can be switched from the quick settings panel too
            let cafe = sys::caffeine_file().exists();
            // the keyboard language can be switched with the keys or `dusk kb`
            let kb = dusk_core::keyboard::current();
            replace(&mut st.dnd, sys::dnd_file().exists()) | replace(&mut st.wifi, w) | replace(&mut st.bat, b) | replace(&mut st.bt, bt) | replace(&mut st.light, l) | replace(&mut st.caffeine, cafe) | replace(&mut st.kb, kb)
        }
        Msg::Volume(v) => replace(&mut st.vol, v),
        Msg::Light(l) => replace(&mut st.light, l),
        Msg::Media(m) => {
            if m.as_ref().map(|m| &m.label) != st.media.as_ref().map(|m| &m.label) {
                st.media_since = Some(std::time::Instant::now());
            }
            replace(&mut st.media, m)
        }
        Msg::Scroll => {
            bar.scroll_due = true;
            false
        }
        Msg::Compositor(on) => replace(&mut bar.composited, on),
        Msg::Drives(d) => replace(&mut st.drives, d),
        Msg::Tray(t) => replace(&mut st.tray, t),
        Msg::Updates(n, news) => replace(&mut st.updates, (n, news)),
        Msg::Missed(n) => replace(&mut st.missed, n),
        Msg::Pkg(j, things) => replace(&mut st.pkg, j) | replace(&mut st.jobs, things),
        Msg::Now(p) => replace(&mut st.plans, p),
        Msg::ShelfSaid => st.shelf.as_ref().is_some_and(|t| t.what == now::What::Kept) && replace(&mut st.shelf, None),
        Msg::Ctx(c) => replace(&mut st.ctx, c),
    })
}

/// Files over the bar: say where they'd go; let go: keep them on the shelf.
fn dropped(st: &mut State, ev: DndEvent, bar: &Bar, tx: &Sender<Msg>) -> bool {
    match ev {
        DndEvent::None => false,
        DndEvent::Redraw => {
            let over = bar.dnd.as_ref().is_some_and(|d| d.over);
            replace(&mut st.shelf, over.then(|| now::Thing::new(now::What::Drop, "Drop to keep")))
        }
        DndEvent::Dropped(paths) => {
            st.shelf = Some(now::keep(&paths));
            let tx = tx.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                let _ = tx.send(Msg::ShelfSaid);
            });
            true
        }
    }
}

fn replace<T: PartialEq>(slot: &mut T, v: T) -> bool {
    if *slot != v {
        *slot = v;
        true
    } else {
        false
    }
}

// ---------------------------------------------------------------- producers

fn spawn_x(xc: Arc<Xc>, tx: Sender<Msg>) {
    std::thread::spawn(move || loop {
        match xc.conn.wait_for_event() {
            Ok(e) => {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
            Err(_) => {
                let _ = tx.send(Msg::XGone);
                break;
            }
        }
    });
}

/// Watch for the compositor coming and going (power saver stops it, for one): without it the
/// see-through background would show as a dark smear, so the bar goes solid meanwhile.
fn spawn_compositor_watch(xc: Arc<Xc>, tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let mut was = xc.compositor_running();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let now = xc.compositor_running();
            if now != was {
                was = now;
                if tx.send(Msg::Compositor(now)).is_err() {
                    break;
                }
            }
        }
    });
}

fn snapshot(q: &mut I3, with_windows: bool) -> Option<Msg> {
    let ws = q.workspaces().ok()?;
    let wins = if with_windows {
        let focused = ws.iter().find(|w| w.focused).map(|w| w.name.clone()).unwrap_or_default();
        q.tree().map(|t| i3::windows_on_workspace(&t, &focused)).unwrap_or_default()
    } else {
        vec![]
    };
    Some(Msg::Workspaces(ws, wins))
}

fn spawn_i3(tx: Sender<Msg>, with_windows: bool) {
    std::thread::spawn(move || loop {
        // Reconnect forever: i3 restarts (Mod+Shift+R) drop the socket.
        if let (Ok(mut q), Ok(mut ev)) = (I3::connect(), I3::connect()) {
            if let Some(m) = snapshot(&mut q, with_windows) {
                let _ = tx.send(m);
            }
            let mut events = vec!["workspace", "mode", "output"];
            if with_windows {
                events.push("window");
            }
            if ev.subscribe(&events).unwrap_or(false) {
                while let Ok((kind, v)) = ev.recv() {
                    if kind & 0x8000_0000 == 0 {
                        continue;
                    }
                    let change = v.get("change").and_then(|c| c.as_str()).unwrap_or("");
                    match kind & 0x7f {
                        2 => {
                            let _ = tx.send(Msg::Mode(if change == "default" { String::new() } else { change.to_string() }));
                            continue;
                        }
                        3 if !matches!(change, "new" | "close" | "focus" | "move" | "floating" | "urgent") => continue,
                        _ => {}
                    }
                    if let Some(m) = snapshot(&mut q, with_windows) {
                        if tx.send(m).is_err() {
                            return;
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });
}

/// When the window you were on goes (closed, or an app hiding itself in the tray) and the
/// workspace is left empty, i3 has nothing to give the keyboard to, and X leaves it with that
/// app's hidden window: your keys still reach it (a lone Alt opens its menu). Give the keyboard
/// to the desktop (the root window) then; i3's shortcuts work from there.
fn spawn_focus_keeper(xc: Arc<Xc>) {
    std::thread::spawn(move || loop {
        if let (Ok(mut q), Ok(mut ev)) = (I3::connect(), I3::connect()) {
            if ev.subscribe(&["window", "workspace"]).unwrap_or(false) {
                while let Ok((kind, v)) = ev.recv() {
                    let change = v.get("change").and_then(|c| c.as_str()).unwrap_or("");
                    let window_gone = kind & 0x7f == 3 && matches!(change, "close" | "move");
                    let switched = kind & 0x7f == 0 && change == "focus";
                    if !(window_gone || switched) {
                        continue;
                    }
                    if q.tree().is_ok_and(|t| focused_workspace_is_empty(&t)) {
                        let _ = xc.conn.set_input_focus(InputFocus::POINTER_ROOT, xc.root, dusk_core::x::x11rb::CURRENT_TIME);
                        let _ = xc.conn.flush();
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });
}

/// The focus is on a workspace that has no windows at all.
fn focused_workspace_is_empty(tree: &serde_json::Value) -> bool {
    fn kids(n: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
        n.get("nodes").and_then(|v| v.as_array()).into_iter().flatten().chain(n.get("floating_nodes").and_then(|v| v.as_array()).into_iter().flatten())
    }
    fn find(n: &serde_json::Value) -> Option<&serde_json::Value> {
        if n.get("focused").and_then(|f| f.as_bool()) == Some(true) {
            return Some(n);
        }
        kids(n).find_map(find)
    }
    fn has_window(n: &serde_json::Value) -> bool {
        n.get("window").and_then(|w| w.as_u64()).is_some() || kids(n).any(has_window)
    }
    find(tree).is_some_and(|n| n.get("type").and_then(|t| t.as_str()) == Some("workspace") && !has_window(n))
}

fn spawn_clock(tx: Sender<Msg>, fmt: String) {
    let has_secs = fmt.contains("%S") || fmt.contains("%T") || fmt.contains("%s") || fmt.contains("%r");
    std::thread::spawn(move || loop {
        let now = Local::now();
        if tx.send(Msg::Clock(now.format(&fmt).to_string())).is_err() {
            break;
        }
        let ms = now.timestamp_subsec_millis() as u64;
        let sleep = if has_secs {
            1000 - ms
        } else {
            let secs = now.format("%S").to_string().parse::<u64>().unwrap_or(0);
            (60 - secs) * 1000 - ms
        };
        std::thread::sleep(Duration::from_millis(sleep.max(50) + 20));
    });
}

/// Night light schedule, battery warnings and power saver. Wakes once a minute (and when
/// the quick settings panel pokes the bar), does nothing unless something changed.
fn spawn_power(cfg: Config, wake: Receiver<()>) {
    use dusk_core::gamma;
    std::thread::spawn(move || {
        let mut temp: Option<u32> = None;
        let mut saver: Option<bool> = None;
        let mut warned = 101u8;
        let mut on_battery: Option<bool> = None;
        // MSI laptops forget their mode when restarted: set the one you picked again
        dusk_core::msi::restore();
        loop {
            // MSI laptops: Eco on battery, the earlier mode back on AC
            let batt = sys::on_battery();
            if on_battery != Some(batt) {
                let eco = eco_on_battery(batt);
                let pc = sys::battery().map(|b| format!("Battery at {}%", b.percent)).unwrap_or_default();
                // unplugged, or in Eco mode since start-up: say so, with the level
                if batt && (eco || on_battery == Some(false)) {
                    let eco = if eco { " · Eco mode" } else { "" };
                    sys::spawn(&format!("notify-send -a Power -i battery-good -t 3000 -h boolean:transient:true -h string:sound-name:power-unplug 'On battery' '{pc}{eco}'"));
                }
                // plugged in (not at start-up)
                if on_battery == Some(true) && !batt {
                    sys::spawn(&format!("notify-send -a Power -i battery-good-charging -t 3000 -h boolean:transient:true 'Charging' '{pc}'"));
                }
                on_battery = Some(batt);
            }
            let t = gamma::current_temp(&cfg.night);
            if temp != Some(t) {
                let _ = gamma::set(t, 1.0);
                temp = Some(t);
            }
            if let Some(b) = sys::battery() {
                if b.charging {
                    warned = 101;
                    if matches!(gamma::saver_state().as_str(), "auto" | "off") {
                        gamma::set_saver("");
                    }
                } else {
                    if cfg.power.battery_alerts {
                        if let Some(&lvl) = [5u8, 10, 20].iter().find(|&&l| b.percent <= l && warned > l) {
                            warned = lvl;
                            let (urg, body) = match lvl {
                                5 => ("critical", "Plug in now — the laptop will shut down soon."),
                                10 => ("critical", "Plug in soon."),
                                _ => ("normal", "Consider plugging in."),
                            };
                            sys::spawn(&format!("notify-send -u {urg} -i battery-caution 'Battery at {}%' '{body}'", b.percent));
                        }
                    }
                    if cfg.power.saver_auto && b.percent <= cfg.power.saver_at && gamma::saver_state().is_empty() {
                        gamma::set_saver("auto");
                    }
                }
            }
            let on = gamma::saver_on();
            if saver != Some(on) {
                // at start-up only act if it's on (don't restart picom for nothing)
                if saver.is_some() || on {
                    apply_saver(on, &cfg);
                }
                saver = Some(on);
            }
            let now = Local::now();
            let secs = now.format("%S").to_string().parse::<u64>().unwrap_or(0);
            let _ = wake.recv_timeout(Duration::from_secs(60 - secs.min(59)) + Duration::from_millis(50));
            while wake.try_recv().is_ok() {}
        }
    });
}

/// Check for updates a minute and a half after login, then every 3 hours, and again soon
/// after anything is installed or upgraded (the package database changes). Network for a few
/// seconds each time; nothing in between.
fn spawn_updates(tx: Sender<Msg>) {
    use dusk_core::updates;
    std::thread::spawn(move || {
        let send = |tx: &Sender<Msg>, r: &updates::Report| tx.send(Msg::Updates(r.pkgs.len(), !r.news.is_empty())).is_ok();
        // what we knew last time, right away
        if let Some(r) = updates::load() {
            if !send(&tx, &r) {
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(90));
        let mut stamp = updates::db_stamp();
        let mut last = std::time::Instant::now() - Duration::from_secs(4 * 3600);
        // a stat every 5 s: an upgrade (here or in a terminal) clears the count as soon as
        // pacman is done (local, ~15 ms). The full check (network, ~1 s of CPU) is every 3 h,
        // and once pacman has been quiet for 2 min after a change: a yay build or a queue of
        // installs runs pacman several times, and that's one check, not one each.
        let mut recheck: Option<std::time::Instant> = None;
        loop {
            if updates::db_stamp() != stamp && !updates::pacman_busy() {
                stamp = updates::db_stamp();
                if let Some(mut r) = updates::load() {
                    let before = r.pkgs.len() + r.news.len();
                    updates::prune(&mut r, &updates::installed());
                    if r.pkgs.len() + r.news.len() != before {
                        updates::save(&r);
                        if !send(&tx, &r) {
                            return;
                        }
                    }
                }
                recheck = Some(std::time::Instant::now() + Duration::from_secs(120));
            }
            let due = recheck.is_some_and(|t| std::time::Instant::now() >= t) && !updates::pacman_busy();
            if due || last.elapsed() >= Duration::from_secs(3 * 3600) {
                recheck = None;
                let r = updates::check();
                updates::save(&r);
                stamp = updates::db_stamp();
                last = std::time::Instant::now();
                if !send(&tx, &r) {
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

/// The Caps Lock card (dusk-osd caps) each time Caps Lock goes on or off. Watched in X's own
/// state, not as a key binding: popups grab the keyboard, and i3 never sees the key then.
fn spawn_caps() {
    std::thread::spawn(|| {
        if let Err(e) = watch_caps() {
            eprintln!("dusk-bar: Caps Lock card off: {e}");
        }
    });
}

fn watch_caps() -> Res<()> {
    use dusk_core::x::x11rb::protocol::xkb::{self, ConnectionExt as _};
    let xc = Xc::connect()?;
    xc.conn.xkb_use_extension(1, 0)?.reply()?;
    let part = xkb::StatePart::MODIFIER_LOCK;
    let aux = xkb::SelectEventsAux::new().state_notify(xkb::SelectEventsAuxStateNotify { affect_state: part, state_details: part });
    let none = xkb::EventType::from(0u16);
    xc.conn.xkb_select_events(xkb::ID::USE_CORE_KBD.into(), none, none, xkb::MapPart::from(0u16), xkb::MapPart::from(0u16), &aux)?;
    xc.conn.flush()?;
    let mut on = xc.caps_lock();
    loop {
        if let Event::XkbStateNotify(e) = xc.conn.wait_for_event()? {
            let now = e.locked_mods.contains(ModMask::LOCK);
            // the lock screen shows Caps Lock itself
            if now != on && !sys::locked() {
                if let Ok(mut c) = std::process::Command::new("dusk-osd").arg("caps").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
                    // the bar lives on: reap it, or each press leaves a zombie
                    std::thread::spawn(move || c.wait());
                }
            }
            on = now;
        }
    }
}

/// Schedule reminders (the main bar only): "Mathematics starts at 9:00" five minutes before,
/// with Start; "End Mathematics?" when it's over and still running. Sleeps until the next one
/// (at most two minutes, so a new schedule or a suspend is noticed).
/// "Normal" is no session.
fn spawn_reminders() {
    use dusk_core::ctx;
    std::thread::spawn(move || {
        let mut done: std::collections::HashSet<(String, String, chrono::NaiveDateTime, bool)> = Default::default();
        let started = ctx::now();
        loop {
            let now = ctx::now();
            let soon = ctx::upcoming(now - chrono::Duration::minutes(1), 1);
            let mut next_at = now + chrono::Duration::minutes(2);
            for u in soon.iter().filter(|u| u.reminders) {
                let remind = u.start - chrono::Duration::minutes(5);
                let running = ctx::active().is_some_and(|a| a.context == u.ctx && a.session == u.session);
                // the start: from 5 minutes before until it's half over (not for one already
                // half over when the bar started)
                let key = (u.ctx.clone(), u.session.clone(), u.start, true);
                if now >= remind && now < u.start + (u.end - u.start) / 2 && !running && !done.contains(&key) && u.end > started {
                    done.insert(key);
                    let at = ctx::fmt_time((chrono::Timelike::hour(&u.start) * 60 + chrono::Timelike::minute(&u.start)) as u16);
                    let title = if now >= u.start { format!("{} has started", u.session) } else { format!("{} starts at {at}", u.session) };
                    let cmd = format!("dusk-pick ctx --mode start --cmd {}", ctx::sh_quote(&format!("{}/{}", u.ctx, u.session)));
                    ask(&title, &format!("{} · start the session?", u.ctx), "start=Start", &cmd);
                } else if now < remind {
                    next_at = next_at.min(remind);
                }
                // the end
                let key = (u.ctx.clone(), u.session.clone(), u.start, false);
                if now >= u.end && now < u.end + chrono::Duration::minutes(30) && running && !done.contains(&key) {
                    done.insert(key);
                    ask(&format!("End {}?", u.session), "Its time is up · back to Normal", "end=End", "dusk-pick ctx --mode end");
                } else if now < u.end {
                    next_at = next_at.min(u.end);
                }
            }
            let wait = (next_at - ctx::now()).num_milliseconds().clamp(1_000, 120_000) as u64;
            std::thread::sleep(Duration::from_millis(wait));
        }
    });
}

/// A notification with one button; `cmd` runs when it's pressed.
fn ask(title: &str, body: &str, action: &str, cmd: &str) {
    let q = dusk_core::ctx::sh_quote;
    let key = action.split('=').next().unwrap_or("");
    sys::spawn(&format!(
        "sh -c {}",
        q(&format!("a=$(notify-send -a Context -i appointment-soon -t 600000 -A {} --wait {} {}); [ \"$a\" = {key} ] && {cmd}", q(action), q(title), q(body)))
    ));
}

/// A package job (dusk-pkg) in the background and files on their way (dusk-send): a short line
/// for the bar, every second while one runs, every 3 s otherwise (a file check).
fn spawn_pkg(tx: Sender<Msg>) {
    let mut last: Option<(Option<(String, bool)>, Vec<now::Thing>)> = None;
    std::thread::spawn(move || loop {
        let j = dusk_pkg::current();
        let show = j.as_ref().map(|j| {
            let what = match j.pkgs.as_slice() {
                [] => "system".into(),
                [one] => truncate(one, 16),
                many => format!("{} packages", many.len()),
            };
            let text = match (j.question.is_some(), j.percent) {
                (true, _) => format!("{what} · answer needed"),
                (false, Some(pc)) if j.stage != "build" => format!("{what} · {} {:.0}%", j.stage_label().to_lowercase(), pc),
                _ => format!("{what} · {}", j.stage_label().to_lowercase()),
            };
            (text, j.question.is_some())
        });
        let mut things = now::transfers();
        if let (Some((text, asking)), Some(j)) = (&show, &j) {
            let what = if *asking { now::What::Asking } else { now::What::Pkg };
            let percent = j.percent.filter(|_| !asking).map(|p| p as u8);
            // the figure stands by itself in the pill: not said twice
            let value = percent.map(|p| format!("{p}%")).unwrap_or_default();
            let text = text.strip_suffix(&format!(" {value}")).unwrap_or(text).to_string();
            things.push(now::Thing { value, percent, ..now::Thing::new(what, text) });
        }
        let busy = !things.is_empty();
        let show = (show, things);
        // only when it changed: an unchanged "nothing running" needn't wake the bar
        if last.as_ref() != Some(&show) {
            last = Some(show.clone());
            if tx.send(Msg::Pkg(show.0, show.1)).is_err() {
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(if busy { 1 } else { 3 }));
    });
}

/// Other bars: follow the main bar's findings (its file).
fn spawn_updates_follow(tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let file = dusk_core::sys::cache_dir().join("updates");
        let mut seen = None;
        loop {
            // a stat every 5 s; read it when it changed
            let m = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            if m != seen {
                seen = m;
                if let Some(r) = dusk_core::updates::load() {
                    if tx.send(Msg::Updates(r.pkgs.len(), !r.news.is_empty())).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

/// MSI laptops with msi-ec ("Eco on battery" in Fans & power): switch to Eco when the
/// charger comes out (remembering the mode), and back when it goes in. Quietly does nothing
/// until the Fans page has set up its helper (the first change there asks for the password).
/// True when it switched to Eco.
fn eco_on_battery(battery: bool) -> bool {
    use dusk_core::msi;
    if !Config::load().power.eco_on_battery || !msi::driver_loaded() {
        return false;
    }
    let saved = sys::cache_dir().join("msi-mode-on-ac");
    let mode = msi::state().map(|s| s.mode).unwrap_or_default();
    if battery {
        if !mode.is_empty() && mode != "eco" && msi::set("mode", "eco", None).is_ok() {
            let _ = std::fs::create_dir_all(sys::cache_dir());
            let _ = std::fs::write(&saved, &mode);
            return true;
        }
    } else if let Ok(prev) = std::fs::read_to_string(&saved) {
        let _ = std::fs::remove_file(&saved);
        let prev = prev.trim();
        if mode == "eco" && ["comfort", "sport", "turbo"].contains(&prev) {
            let _ = msi::set("mode", prev, None);
        }
    }
    false
}

/// The kernel's device events (netlink uevents): when one is about a power supply (the charger
/// going in or out, the battery's state), poke the bar and the power thread; when it's the
/// backlight (keys, a slider, another program), the bar shows the new brightness. Blocks in the
/// kernel between events: no polling.
fn spawn_power_events(tx: Sender<Msg>, poke: Sender<()>, power: Sender<()>) {
    std::thread::spawn(move || {
        // SAFETY: plain socket calls on a socket we own; the buffer outlives each recv.
        let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_KOBJECT_UEVENT) };
        if fd < 0 {
            return;
        }
        let mut sa: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        sa.nl_family = libc::AF_NETLINK as u16;
        sa.nl_groups = 1; // the kernel's own events
        if unsafe { libc::bind(fd, &sa as *const libc::sockaddr_nl as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as u32) } < 0 {
            unsafe { libc::close(fd) };
            return;
        }
        let mut buf = vec![0u8; 8192];
        loop {
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            let msg = &buf[..n as usize];
            if is_event(msg, b"power_supply") {
                let _ = power.send(());
                if poke.send(()).is_err() {
                    break;
                }
            }
            // only the brightness: a slider sends many of these
            if is_event(msg, b"backlight") && tx.send(Msg::Light(sys::brightness())).is_err() {
                break;
            }
        }
        unsafe { libc::close(fd) };
    });
}

/// A uevent ("change@/devices/…\0ACTION=change\0SUBSYSTEM=power_supply\0…") from `subsystem`.
fn is_event(msg: &[u8], subsystem: &[u8]) -> bool {
    msg.split(|&b| b == 0).any(|f| f.strip_prefix(b"SUBSYSTEM=") == Some(subsystem))
}

/// Power saver: no compositor, the system's power-saver profile, a dimmer screen.
fn apply_saver(on: bool, cfg: &Config) {
    let ppd = !sys::output("sh", &["-c", "command -v powerprofilesctl"]).is_empty();
    if on {
        sys::spawn("pkill -x picom");
        if ppd {
            sys::spawn("powerprofilesctl set power-saver");
        }
        if sys::brightness().map(|b| b > 40).unwrap_or(false) {
            sys::spawn("brightnessctl -q set 40%");
        }
        sys::spawn("notify-send -t 3000 -i power-profile-power-saver 'Power saver on' 'Compositor off, screen dimmer, slower CPU'");
    } else {
        if cfg.i3.compositor {
            sys::spawn("picom --config ~/.config/picom/picom.conf");
        }
        if ppd {
            sys::spawn("powerprofilesctl set balanced");
        }
        sys::spawn("notify-send -t 3000 -i power-profile-power-saver 'Power saver off' ''");
    }
}

fn spawn_sys(tx: Sender<Msg>, every: u64) {
    std::thread::spawn(move || {
        let sample = |cpu: u8| {
            let (used, _) = sys::mem_gib();
            let space = sys::disk_space("/");
            let disk = space.map(|(free, _)| sys::human(free as f64)).unwrap_or_default();
            let disk_pct = space.map(|(free, total)| if total == 0 { 0 } else { (100 - free * 100 / total) as u8 }).unwrap_or(0);
            Msg::Sys(cpu, format!("{used:.1}G"), disk, sys::mem_percent(), disk_pct)
        };
        let mut prev = sys::cpu_sample();
        let _ = tx.send(sample(0));
        loop {
            std::thread::sleep(Duration::from_secs(every));
            let cur = sys::cpu_sample();
            let (di, dt) = (cur.0.saturating_sub(prev.0), cur.1.saturating_sub(prev.1));
            prev = cur;
            let cpu = if dt == 0 { 0 } else { (100 - di * 100 / dt) as u8 };
            if tx.send(sample(cpu)).is_err() {
                break;
            }
        }
    });
}

/// At or below this, the earbuds' battery shows on the bar (in red).
const BUDS_LOW: u8 = 15;

/// Warn once when the connected earbuds (or headphones, a mouse…) run low: at 15 % and 5 %.
fn buds_low(warned: &mut (String, u8), bt: Option<&(bool, Option<String>, Option<u8>)>) {
    let Some((true, Some(name), Some(pct))) = bt else { return };
    if warned.0 != *name || *pct > warned.1 + 10 {
        // another device, or charged since: start over
        *warned = (name.clone(), 101);
    }
    let Some(&level) = [5u8, 15].iter().find(|&&l| *pct <= l && l < warned.1) else { return };
    warned.1 = level;
    let _ = std::process::Command::new("notify-send")
        .args(["-a", "Bluetooth", "-i", "battery-caution", "-u", if level <= 5 { "critical" } else { "normal" }, &format!("{name} battery low"), &format!("{pct}% left")])
        .spawn();
}

fn spawn_slow(tx: Sender<Msg>, poke: Receiver<()>, every: u64, ctx: bool) {
    std::thread::spawn(move || {
        let has_nm = !sys::output("sh", &["-c", "command -v nmcli"]).is_empty();
        // NetworkManager and BlueZ over D-Bus (see sysbus); the tools if that doesn't answer
        let bus = sysbus::SysBus::connect();
        let mut fast_left = 0u32;
        let mut warned = (String::new(), 101u8);
        let notes = sys::cache_dir().join("notes");
        let changed = || [notes.clone(), notes.with_extension("seen")].map(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
        let mut counted = None;
        loop {
            let wifi = if has_nm { bus.as_ref().and_then(|b| b.wifi()).or_else(|| Some(sys::wifi_status())) } else { None };
            let bt = match &bus {
                Some(b) => b.bluetooth(),
                None => sys::bluetooth().map(|(on, d)| (on, d, sys::bt_connected_battery())),
            };
            buds_low(&mut warned, bt.as_ref());
            if tx.send(Msg::Slow(wifi, sys::battery(), bt, sys::brightness())).is_err() {
                break;
            }
            // the session (a start or an end pokes the bar, so it shows at once)
            if ctx && tx.send(Msg::Ctx(ctx_show())).is_err() {
                break;
            }
            // the notifications are read again only when something came or was seen
            let now = changed();
            if counted.as_ref() != Some(&now) {
                counted = Some(now);
                if tx.send(Msg::Missed(dusk_core::notes::missed(&notes))).is_err() {
                    break;
                }
            }
            // After a picker opens / brightness scroll, re-check quickly a few times.
            let wait = if fast_left > 0 {
                fast_left -= 1;
                Duration::from_millis(600)
            } else {
                Duration::from_secs(every)
            };
            match poke.recv_timeout(wait) {
                Ok(()) => fast_left = 6,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

/// Watch removable drives (a few small sysfs reads every 2 s). `notify` (the main bar): send a
/// notification when one is plugged in, mounted or unmounted, and mount new drives if
/// `panels.auto_mount` is on (read when a drive appears, so the switch works without a restart).
fn spawn_drives(tx: Sender<Msg>, notify: bool) {
    let auto = move || notify && Config::load().panels.auto_mount;
    std::thread::spawn(move || {
        let mut last = drives::scan();
        if auto() && last.iter().any(|d| d.parts.iter().any(|p| p.mount.is_none())) {
            last.iter().for_each(drives::mount_all);
            last = drives::scan();
        }
        if tx.send(Msg::Drives(last.clone())).is_err() {
            return;
        }
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let mut now = drives::scan();
            if now == last {
                continue;
            }
            // mount what was just plugged in, so it's one "connected · mounted at" notification
            let new: Vec<&drives::Drive> = now.iter().filter(|d| !last.iter().any(|b| b.dev == d.dev)).collect();
            if !new.is_empty() && auto() {
                new.into_iter().for_each(drives::mount_all);
                now = drives::scan();
            }
            if notify {
                for (title, body) in drives::changes(&last, &now) {
                    let _ = std::process::Command::new("notify-send").args(["-a", "Drives", "-i", "drive-removable-media", &title, &body]).spawn();
                }
            }
            last = now;
            if tx.send(Msg::Drives(last.clone())).is_err() {
                break;
            }
        }
    });
}

/// Internal disks dusk-mounts.service couldn't mount this boot (/run/dusk-mounts: "name\treason"
/// lines), said once per boot even if the bar restarts. It runs in the background, so wait a bit.
fn spawn_mount_notice() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(30));
        let told = std::path::Path::new(&std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())).join("dusk-mounts-told");
        let Ok(text) = std::fs::read_to_string("/run/dusk-mounts") else { return };
        if text.trim().is_empty() || told.exists() {
            return;
        }
        let _ = std::fs::write(&told, "");
        for name in text.lines().filter_map(|l| l.split('\t').next()).filter(|n| !n.is_empty()) {
            let _ = std::process::Command::new("notify-send")
                .args(["-a", "Drives", "-i", "drive-harddisk", "-h", dusk_core::volume::ERROR_HINT, &format!("{name} wasn't mounted"), "Windows may have left it locked: turn off Fast Startup in Windows, then restart."])
                .spawn();
        }
    });
}

/// After a kernel upgrade, say once (this session) that a restart is needed. Checked every 10 min.
fn spawn_kernel_watch() {
    std::thread::spawn(|| {
        while !dusk_core::updates::kernel_pending() {
            std::thread::sleep(Duration::from_secs(600));
        }
        let _ = std::process::Command::new("sh")
            .args(["-c", "a=$(notify-send -a Updates -i system-reboot -A restart=Restart --wait -- 'New kernel installed' 'Restart when you can, so new drivers (like USB drives) load.'); [ \"$a\" = restart ] && dusk-pick power"])
            .spawn();
    });
}

fn spawn_volume(tx: Sender<Msg>, fallback_every: u64) {
    std::thread::spawn(move || {
        let _ = tx.send(Msg::Volume(sys::volume()));
        // Event-driven via `pactl subscribe` (pipewire-pulse). Falls back to slow polling.
        let child = sys::dies_with_parent(&mut std::process::Command::new("pactl"))
            .arg("subscribe")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn();
        if let Ok(mut c) = child {
            if let Some(out) = c.stdout.take() {
                // when the default output changes (headphones connect, or you pick another),
                // every playing stream follows it, even ones an app pinned to a device
                let mut default = dusk_core::volume::default_sink();
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    // Bluetooth headphones connected: switch to them even if the system
                    // didn't make them the default (off this thread: it waits a moment)
                    if let Some(name) = dusk_core::volume::new_sink_index(&line).and_then(dusk_core::volume::sink_name) {
                        if name.starts_with("bluez_output.") {
                            std::thread::spawn(move || dusk_core::volume::switch_to_new_headphones(&name));
                        }
                    }
                    if line.contains("on server") || line.contains("'new' on sink #") {
                        let now = dusk_core::volume::default_sink();
                        // only toward headphones: when they go, the system moves the normal
                        // streams back to the speaker itself, and following that would pin an
                        // app's call to the speaker (and a mode change while earbuds connect
                        // drops them for a moment)
                        if let Some(name) = now.clone().filter(|n| now != default && dusk_core::volume::is_headphones(n)) {
                            dusk_core::volume::log(&format!("default output is now {name}"));
                            std::thread::spawn(move || dusk_core::volume::settle_on(&name));
                        }
                        default = now;
                    }
                    // (not "sink-input": that's any app starting or stopping a sound)
                    if (line.contains("on sink #") || line.contains("on server")) && tx.send(Msg::Volume(sys::volume())).is_err() {
                        return;
                    }
                }
            }
        }
        loop {
            std::thread::sleep(Duration::from_secs(fallback_every));
            if tx.send(Msg::Volume(sys::volume())).is_err() {
                return;
            }
        }
    });
}

// ---------------------------------------------------------------- drawing

/// Dhivehi beside text of this size. Faruma is what it's read in, but Dusk can't bring it.
fn dhivehi(size: f64) -> Font {
    Font::new(&format!("Faruma, Noto Sans Thaana {}", size * 1.25))
}

struct Bar {
    xc: Arc<Xc>,
    win: Window,
    gc: Gcontext,
    /// What's drawn is in units (Settings › Comfort): its size in them, and in pixels.
    w: u16,
    h: u16,
    size: (u16, u16),
    pal: Palette,
    font: Font,
    bold: Font,
    icon: Font,
    logo: Font,
    dhivehi: Font,
    cfg: Config,
    hits: Vec<Hit>,
    mon_x: i16,
    bar_y: i16,
    /// With a bar per monitor: this bar's i3 output (only its workspaces are shown).
    output: Option<String>,
    /// Window depth: 32 when see-through (ARGB), else the screen's.
    depth: u8,
    /// Background opacity from the config (1 = solid).
    opacity: f64,
    /// A compositor is running, so the alpha actually shows.
    composited: bool,
    /// Where each module was drawn (x0, x1), for the hover highlight.
    spans: Vec<(f64, f64)>,
    /// The module under the pointer.
    hover: Option<(f64, f64)>,
    /// The click area under the pointer (for modules with several buttons, like media).
    hover_hit: Option<(f64, f64)>,
    /// The group whose popup is open.
    open: Option<usize>,
    /// The bar the popups open at (not one of another monitor).
    main: bool,
    /// Where each group's pill has its middle, as the popups were told last.
    places: [u32; 5],
    dnd: Option<Dnd>,
    label: label::Label,
    /// Where the scrolling title was last drawn (x, width): a scroll frame repaints only that.
    title: std::cell::Cell<Option<(f64, f64)>>,
    /// A scroll frame is due (the next one is drawn alone unless the whole bar redraws).
    scroll_due: bool,
}

/// What a module looks like.
#[derive(Clone)]
enum Look {
    /// Two-tone pill: coloured icon cell + value cell. `sign`: what it warns of, never by colour
    /// alone: "!" in a circle, or a word.
    Pill { icon: String, color: Rgb, text: String, sign: &'static str },
    /// Square button: glyph `fg` on `bg`.
    Button { icon: String, bg: Rgb, fg: Rgb },
    /// Full-height block at the bar's edge (calm: a rounded pill).
    Logo,
    /// A plain glyph (calm utility buttons); a soft background under the pointer. `on`: a
    /// switched-on toggle (keep awake), shown by a soft cell and an accent glyph.
    Icon { icon: String, fg: Rgb, on: bool },
    /// Calm status pill: (glyph, colour, text after it, what clicking it does).
    Status(Vec<(String, Rgb, String, Action)>),
    /// Calm clock: the bell (with how many notifications you missed; None: no history to open),
    /// a dim date, then the time in bold.
    Clock { missed: Option<usize>, date: String, time: String },
    /// The nakaiy a day is in: a star (each is named after some) in a ring that fills over its
    /// days, and its name in Dhivehi (`named`; without, on a bar that's too full).
    Nakaiy { span: Span, day: NaiveDate, named: bool },
    /// The context pill at rest: where you are, and a quiet line after it.
    Context { icon: String, color: Rgb, name: String, quiet: String },
    /// Something running, in the context pill: the most urgent, then the others.
    Now(now::Thing, Vec<now::Thing>),
    Workspaces,
    Windows,
    /// The music's buttons (pause alone without `skip`), then its title in at most `room` (0: none).
    Media { room: f64, skip: bool },
}

const GAP: f64 = 8.0;
/// Where the context pill's words start, after its icon.
const PILL_TEXT: f64 = 28.0;
/// Between the pill and its chips, and where a chip's words start.
const CHIP_GAP: f64 = 4.0;
const CHIP_TEXT: f64 = 27.0;
/// The button on what rang (5 more minutes).
const SNOOZE: &str = "snooze";
/// Space between the icons of the status pill.
const STATUS_GAP: f64 = 12.0;
/// Calm style: these fold into the status pill.
const STATUS_PARTS: [&str; 6] = ["volume", "brightness", "battery", "bluetooth", "wifi", "quick"];
/// Calm style: these fold into one system pill.
const SYS_PARTS: [&str; 3] = ["cpu", "mem", "disk"];

/// Modules added after your bar layout was made (the package job, updates, the tray, USB
/// drives) join the right section by themselves, before the status modules or the clock,
/// unless you've placed (or removed) them yourself in the bar arranger.
fn with_newer_modules(cfg: &Config, names: &[String]) -> Vec<String> {
    let mut names = names.to_vec();
    let all = || cfg.bar.left.iter().chain(&cfg.bar.center).chain(&cfg.bar.right);
    // which section this is, decided before adding any (adding one changes `names`)
    if names != cfg.bar.right {
        return names;
    }
    for extra in ["keyboard", "packages", "updates", "tray", "drives"] {
        if all().any(|n| n == extra) {
            continue;
        }
        let before = |n: &String| {
            STATUS_PARTS.contains(&n.as_str())
                || n == "status"
                || n == "clock"
                || (extra == "tray" && n == "drives")
                || (extra == "updates" && (n == "tray" || n == "drives"))
                || (extra == "packages" && (n == "updates" || n == "tray" || n == "drives"))
                || (extra == "keyboard" && (n == "packages" || n == "updates" || n == "tray" || n == "drives"))
        };
        let at = names.iter().position(before).unwrap_or(names.len());
        names.insert(at, extra.into());
    }
    names
}

/// Battery icon colour: red when low, yellow when getting low, green while charging; else
/// quiet (calm) or teal.
fn battery_colour(p: &Palette, b: &Battery, calm: bool) -> Rgb {
    if b.charging {
        p.green
    } else if b.percent <= 15 {
        p.red
    } else if b.percent <= 30 {
        p.yellow
    } else if calm {
        p.subtext0
    } else {
        p.teal
    }
}

impl Bar {
    fn geom(&self) -> (f64, f64, f64) {
        let h = self.h as f64;
        let pad = ((h - (h * 0.7).round()) / 2.0).floor();
        let ph = h - pad * 2.0;
        (pad, ph, (ph * 0.28).round())
    }

    /// The shapes: both styles share the calm layout (status and system pills, plain icon
    /// buttons, the clock with its date). Kept as a switch for the drawing code's two paths.
    fn calm(&self) -> bool {
        true
    }

    /// The colours: calm keeps icons one quiet colour (colour only for state); colourful gives
    /// each its own.
    fn quiet(&self) -> bool {
        self.cfg.bar.style != "colourful"
    }

    /// The modules of one section as the style draws them: calm folds volume, brightness,
    /// battery, Bluetooth, Wi-Fi and quick settings into one `status` pill, at the first of
    /// them (`placed`: it's already in an earlier section).
    fn modules(&self, names: &[String], placed: &mut bool) -> Vec<String> {
        // drives show up even in a config from before they existed: before the status
        // modules (or the clock) on the right
        let names = with_newer_modules(&self.cfg, names);
        if !self.calm() {
            return names;
        }
        let mut out = vec![];
        let mut sys_placed = false;
        for n in &names {
            if STATUS_PARTS.contains(&n.as_str()) || n == "status" {
                if !*placed {
                    out.push("status".to_string());
                    *placed = true;
                }
            } else if SYS_PARTS.contains(&n.as_str()) {
                if !sys_placed {
                    out.push("sys".to_string());
                    sys_placed = true;
                }
            } else {
                out.push(n.clone());
            }
        }
        out
    }

    /// A module's looks: one, except calm launchers, which are separate icons (each with its own
    /// hover, quiet like the utility buttons next to them).
    fn looks(&self, name: &str, st: &State) -> Vec<(Look, Option<Action>)> {
        let p = &self.pal;
        match name {
            "launchers" => {
                // calm: all one quiet colour; colourful: a colour each
                let rainbow = [p.pink, p.peach, p.yellow, p.green, p.sky, p.mauve];
                self.cfg
                    .bar
                    .launchers
                    .iter()
                    .enumerate()
                    .map(|(i, [ic, cmd])| (Look::Icon { icon: ic.clone(), fg: if self.quiet() { p.overlay1 } else { rainbow[i % rainbow.len()] }, on: false }, Some(Action::Run(cmd.clone()))))
                    .collect()
            }
            "context" => {
                let mut things = now::most_urgent_first(st);
                if !things.is_empty() {
                    let first = things.remove(0);
                    let opens = if matches!(first.what, now::What::Drop | now::What::Kept) { "shelf" } else { "now" };
                    let mut v = vec![(Look::Now(first, things), Some(Action::Picker(opens)))];
                    // the running session stays, by its name alone
                    if let CtxShow::Running(icon, text) = &st.ctx {
                        let name = text.rsplit_once(" · ").map_or(text.as_str(), |(n, _)| n);
                        let name = name.split_once(" › ").map_or(name, |(_, s)| s);
                        v.insert(0, (Look::Context { icon: icon.clone(), color: p.accent, name: truncate(name, 40), quiet: String::new() }, Some(Action::Picker("ctx"))));
                    }
                    return v;
                }
                let quiet = if self.quiet() { p.subtext0 } else { p.mauve };
                let at_rest = |icon: &str, color: Rgb, name: &str, after: &str| Look::Context { icon: icon.into(), color, name: truncate(name, 40), quiet: truncate(after, 32) };
                let l = match &st.ctx {
                    // "College › Mathematics · 42 min": the session, then how long
                    CtxShow::Running(icon, text) => {
                        let (name, long) = text.rsplit_once(" · ").unwrap_or((text, ""));
                        at_rest(icon, p.accent, name, long)
                    }
                    // Normal (no session), with the next class today when there is one
                    CtxShow::Next(text, on) => at_rest(icons::NORMAL, if *on { p.peach } else { quiet }, "Normal", text),
                    CtxShow::Idle | CtxShow::Soon(..) => at_rest(icons::NORMAL, quiet, "Normal", ""),
                };
                vec![(l, Some(Action::Picker("ctx")))]
            }
            "drives" => st
                .drives
                .iter()
                .map(|d| {
                    let mounted = d.mount().is_some();
                    let c = match (mounted, self.quiet()) {
                        (false, _) => p.overlay1,
                        (true, true) => p.subtext0,
                        (true, false) => p.teal,
                    };
                    (Look::Pill { icon: drive_icon(d).into(), color: c, text: truncate(&d.label(), 14), sign: "" }, Some(Action::Drive(d.dev.clone())))
                })
                .collect(),
            _ => self.look(name, st).into_iter().collect(),
        }
    }

    fn look(&self, name: &str, st: &State) -> Option<(Look, Option<Action>)> {
        let p = &self.pal;
        let calm = self.calm();
        let quiet = self.quiet();
        let signed = |icon: &str, color: Rgb, text: String, sign: &'static str| Look::Pill { icon: icon.to_string(), color, text, sign };
        let pill = |icon: &str, color: Rgb, text: String| signed(icon, color, text, "");
        // calm colours: every icon the same quiet colour unless its state says otherwise
        let tint = |rainbow: Rgb, state: Option<Rgb>| state.unwrap_or(if quiet { p.subtext0 } else { rainbow });
        // utility buttons: a plain glyph (in its own colour when colourful)
        let button = |icon: &str, bg: Rgb| if calm { Look::Icon { icon: icon.into(), fg: if quiet { p.overlay1 } else { bg }, on: false } } else { Look::Button { icon: icon.into(), bg, fg: p.base } };
        Some(match name {
            "logo" => (Look::Logo, Some(Action::Picker("apps"))),
            "caffeine" => {
                // off is the normal state: keep it quiet; on is a clear green cup
                let l = match (st.caffeine, calm) {
                    (true, true) => Look::Icon { icon: icons::COFFEE.into(), fg: if quiet { p.accent } else { p.green }, on: true },
                    (true, false) => Look::Button { icon: icons::COFFEE.into(), bg: p.green, fg: p.base },
                    (false, true) => Look::Icon { icon: icons::COFFEE_OFF.into(), fg: p.overlay1, on: false },
                    (false, false) => Look::Button { icon: icons::COFFEE_OFF.into(), bg: p.surface0, fg: p.overlay2 },
                };
                (l, Some(Action::Caffeine))
            }
            "media" => {
                st.media.as_ref()?;
                (Look::Media { room: f64::MAX, skip: true }, None)
            }
            // a package installing in the background: what it's doing; peach when it's
            // waiting for an answer
            "packages" => {
                // the context pill says so when there is one
                let b = &self.cfg.bar;
                if [&b.left, &b.center, &b.right].iter().any(|s| s.iter().any(|m| m == "context")) {
                    return None;
                }
                let (text, asking) = st.pkg.clone()?;
                (pill(icons::PKG_JOB, if asking { p.peach } else { tint(p.sky, Some(p.accent)) }, text), Some(Action::Picker("packages")))
            }
            // updates waiting: how many; peach and the word when there's Arch news to read first
            "updates" => {
                let (n, news) = st.updates;
                if n == 0 && !news {
                    return None;
                }
                (signed(icons::UPDATES, if news { p.peach } else { tint(p.green, None) }, if n == 0 { String::new() } else { n.to_string() }, if news { "news" } else { "" }), Some(Action::Picker("updates")))
            }
            // one icon for the apps running in the background, with how many; peach and a "!" when
            // one wants attention. The list (and their menus) is a popup.
            "tray" => {
                let n = st.tray.iter().filter(|t| t.status != "Passive").count();
                if n == 0 {
                    return None;
                }
                let attention = st.tray.iter().any(|t| t.status == "NeedsAttention");
                (signed(icons::TRAY, if attention { p.peach } else { tint(p.lavender, None) }, n.to_string(), if attention { "!" } else { "" }), Some(Action::Picker("tray")))
            }
            "workspaces" => {
                if st.ws.is_empty() {
                    return None;
                }
                (Look::Workspaces, None)
            }
            "windows" => {
                if st.wins.is_empty() {
                    return None;
                }
                (Look::Windows, None)
            }
            "mode" => {
                if st.mode.is_empty() {
                    return None;
                }
                (pill(icons::RESIZE, p.peach, st.mode.clone()), None)
            }
            // (calm draws these as one "sys" pill instead)
            "cpu" => {
                let warn = calm.then(|| if st.cpu >= 90 { p.red } else { p.peach });
                (pill(icons::CPU, tint(p.pink, warn), format!("{}%", st.cpu)), Some(Action::Picker("monitor cpu")))
            }
            "mem" => {
                let warn = calm.then(|| if st.mem_pct >= 90 { p.red } else { p.peach });
                (pill(icons::MEM, tint(p.green, warn), st.mem.clone()), Some(Action::Picker("monitor memory")))
            }
            "disk" => {
                let warn = calm.then(|| if st.disk_pct >= 95 { p.red } else { p.peach });
                let text = if calm { format!("{} free", st.disk) } else { st.disk.clone() };
                (pill(icons::DISK, tint(p.peach, warn), text), Some(Action::Picker("storage")))
            }
            "sys" => (Look::Status(self.sys_items(st)), None),
            "theme" => (button(icons::PALETTE, p.mauve), Some(Action::Run("dusk".into()))),
            // the keyboard language, when there's more than one: a click switches
            "keyboard" if self.cfg.keyboard.layouts.len() < 2 => return None,
            "keyboard" => (pill(icons::KEYBOARD, tint(p.teal, None), dusk_core::keyboard::label(&st.kb)), Some(Action::Keyboard)),
            "status" => (Look::Status(self.status_items(st)), Some(Action::Status)),
            "volume" => {
                let (v, muted) = st.vol?;
                let l = if muted { pill(icons::VOL_MUTE, p.overlay1, "mute".into()) } else { pill(icons::volume(v), tint(p.sky, (v > dusk_core::volume::SAFE).then_some(p.peach)), format!("{v}%")) };
                (l, Some(Action::Volume))
            }
            "brightness" => (pill(icons::SUN, tint(p.yellow, None), format!("{}%", st.light?)), Some(Action::Brightness)),
            "battery" => {
                let b = st.bat.as_ref()?;
                (pill(icons::battery(b.percent, b.charging), battery_colour(p, b, quiet), format!("{}%", b.percent)), None)
            }
            "bluetooth" => {
                let (on, dev, bat) = st.bt.as_ref()?;
                let l = match (on, dev) {
                    (false, _) => pill(icons::BT_OFF, p.overlay1, "off".into()),
                    (true, Some(d)) if !d.is_empty() => match bat.filter(|b| *b <= BUDS_LOW) {
                        Some(b) => pill(icons::BT_CONNECTED, p.red, format!("{} {b}%", truncate(d, 9))),
                        None => pill(icons::BT_CONNECTED, tint(p.green, None), truncate(d, 12)),
                    },
                    _ => pill(icons::BT, tint(p.green, None), "on".into()),
                };
                (l, Some(Action::Picker("bluetooth")))
            }
            "wifi" => {
                let w = st.wifi.as_ref()?;
                let l = if w.wired && w.ssid.is_none() {
                    pill(icons::ETHERNET, tint(p.peach, None), "wired".into())
                } else if !w.enabled {
                    pill(icons::WIFI_OFF, p.overlay1, "off".into())
                } else if let Some(s) = &w.ssid {
                    pill(icons::WIFI, tint(p.peach, None), truncate(s, 14))
                } else {
                    pill(icons::WIFI_OFF, p.overlay1, "offline".into())
                };
                (l, Some(Action::Picker("wifi")))
            }
            "nakaiy" => {
                let today = Local::now().date_naive();
                (Look::Nakaiy { span: nakaiy(today), day: today, named: true }, Some(Action::Picker("clock nakaiy")))
            }
            "clock" if calm => (Look::Clock { missed: (st.dnd || self.cfg.panels.notifications && self.cfg.panels.notify_history).then_some(st.missed), date: Local::now().format("%a %-d").to_string(), time: st.clock.clone() }, Some(Action::Picker("clock"))),
            "clock" => (pill(icons::CLOCK, p.sky, st.clock.clone()), Some(Action::Picker("clock"))),
            "screenshot" => (button(icons::SCREENSHOT, p.sky), Some(Action::Picker("screenshot"))),
            "eyedropper" => (button(icons::EYEDROPPER, p.pink), Some(Action::Picker("color"))),
            "quick" => (button(icons::QUICK, p.lavender), Some(Action::Picker("quick"))),
            // the one coloured button left in the calm style
            "power" if calm => (Look::Button { icon: icons::POWER.into(), bg: p.surface0, fg: p.pink }, Some(Action::Picker("power"))),
            "power" => (Look::Button { icon: icons::POWER.into(), bg: p.pink, fg: p.base }, Some(Action::Picker("power"))),
            _ => return None,
        })
    }

    /// The calm system pill: CPU, memory used and disk free, quiet unless they're high. Nearly
    /// full, the icon is a warning sign (`paint` makes the figure bold on red then).
    fn sys_items(&self, st: &State) -> Vec<(String, Rgb, String, Action)> {
        let p = &self.pal;
        // quiet unless high; colourful: CPU pink, memory green, disk peach
        let warn = |v: u8, hi: u8, top: u8, own: Rgb| if v >= top { p.red } else if v >= hi { p.peach } else if self.quiet() { p.subtext0 } else { own };
        let icon = |v: u8, top: u8, own: &str| (if v >= top { icons::ALERT } else { own }).to_string();
        let names = |n: &str| self.cfg.bar.left.iter().chain(&self.cfg.bar.center).chain(&self.cfg.bar.right).any(|x| x == n);
        let mut v = vec![];
        if names("cpu") {
            // always room for two digits: the pill is centred, so it would move with each one
            v.push((icon(st.cpu, 90, icons::CPU), warn(st.cpu, 70, 90, p.pink), format!("{:<3}", format!("{}%", st.cpu)), Action::Picker("monitor cpu")));
        }
        if names("mem") {
            v.push((icon(st.mem_pct, 90, icons::MEM), warn(st.mem_pct, 80, 90, p.green), st.mem.clone(), Action::Picker("monitor memory")));
        }
        if names("disk") {
            v.push((icon(st.disk_pct, 95, icons::DISK), warn(st.disk_pct, 90, 95, p.peach.mix(p.yellow, 0.5)), st.disk.clone(), Action::Picker("storage")));
        }
        v
    }

    /// The calm status pill: Wi-Fi, Bluetooth (when on), volume, battery with its percent.
    fn status_items(&self, st: &State) -> Vec<(String, Rgb, String, Action)> {
        let p = &self.pal;
        // quiet, or (colourful) the module's own colour
        let quiet = self.quiet();
        let own = |c: Rgb| if quiet { p.subtext0 } else { c };
        let mut v = vec![];
        if let Some(w) = &st.wifi {
            let (g, c) = if w.wired && w.ssid.is_none() {
                (icons::ETHERNET, own(p.peach))
            } else if !w.enabled || w.ssid.is_none() {
                (icons::WIFI_OFF, p.overlay1)
            } else {
                (icons::WIFI, own(p.peach))
            };
            v.push((g.to_string(), c, String::new(), Action::Picker("wifi")));
        }
        if let Some((true, dev, bat)) = &st.bt {
            let connected = dev.as_ref().is_some_and(|d| !d.is_empty());
            // the earbuds' battery next to the icon only when it's low (red); quick settings
            // always has it
            let bat = bat.filter(|b| connected && *b <= BUDS_LOW);
            let c = match bat {
                Some(_) => p.red,
                _ if connected && quiet => p.text,
                _ => own(p.green),
            };
            v.push(((if connected { icons::BT_CONNECTED } else { icons::BT }).to_string(), c, bat.map(|b| format!("{b}%")).unwrap_or_default(), Action::Picker("bluetooth")));
        }
        if let Some((vol, muted)) = st.vol {
            let (g, c, t) = if muted {
                (icons::VOL_MUTE, p.overlay1, String::new())
            } else if vol > dusk_core::volume::SAFE {
                (icons::volume(vol), p.peach, format!("{vol}%"))
            } else {
                (icons::volume(vol), own(p.sky), String::new())
            };
            v.push((g.to_string(), c, t, Action::Volume));
        }
        if let Some(b) = &st.bat {
            v.push((icons::battery(b.percent, b.charging).to_string(), battery_colour(p, b, quiet), format!("{}%", b.percent), Action::Battery));
        }
        v
    }

    /// Width of a module (no drawing).
    fn width(&self, cr: &cairo::Context, l: &Look, st: &State) -> f64 {
        let (_, ph, _) = self.geom();
        match l {
            Look::Pill { icon, text, sign, .. } if self.calm() => 10.0 + self.icon.measure(cr, icon).0 + 7.0 + self.font.measure(cr, text).0 + self.sign_width(cr, text, sign) + 11.0,
            Look::Pill { icon: _, text, .. } => ph + 4.0 + 10.0 + self.font.measure(cr, text).0 + 10.0,
            Look::Button { .. } | Look::Icon { .. } => ph + 4.0,
            Look::Status(items) => {
                let inner: f64 = items.iter().map(|(g, _, t, _)| self.icon.measure(cr, g).0 + if t.is_empty() { 0.0 } else { 5.0 + self.font.measure(cr, t).0 }).sum();
                (12.0 + inner + STATUS_GAP * (items.len() as f64 - 1.0).max(0.0) + 12.0).max(ph + 4.0)
            }
            Look::Clock { missed, date, time } => missed.map_or(0.0, |n| self.bell_width(cr, bell(st), n)) + 12.0 + self.font.measure(cr, date).0 + 8.0 + self.bold.measure(cr, time).0 + 12.0,
            Look::Nakaiy { named: false, .. } => 26.0,
            Look::Nakaiy { span: s, .. } => PILL_TEXT + self.dhivehi.measure(cr, NAKAIY[s.i].dhivehi).0 + 11.0,
            Look::Context { name, quiet, .. } => {
                let after = if quiet.is_empty() { 0.0 } else { 8.0 + self.font.measure(cr, quiet).0 };
                PILL_TEXT + self.bold.measure(cr, name).0 + after + 11.0
            }
            Look::Now(t, rest) => {
                let (first, _, chips) = self.now_widths(cr, t, rest);
                first + chips.iter().map(|c| CHIP_GAP + c).sum::<f64>()
            }
            Look::Logo => ph + 14.0,
            Look::Workspaces => {
                let cells: f64 = st.ws.iter().map(|w| self.ws_cell(cr, &w.name)).sum();
                cells + 4.0 * (st.ws.len() as f64 - 1.0) + 8.0
            }
            Look::Windows => st.wins.len().min(16) as f64 * (ph + 2.0) + 6.0,
            Look::Media { room, skip } => {
                let title = self.title_width(cr, st).min(*room);
                (if *skip { 3.0 } else { 1.0 }) * (ph - 2.0) + 16.0 + if title > 0.0 { 10.0 + title } else { 0.0 }
            }
        }
    }

    /// The bell in the clock and its number, up to where the date's own room starts.
    fn bell_width(&self, cr: &cairo::Context, bell: &str, missed: usize) -> f64 {
        10.0 + self.icon.measure(cr, bell).0 + if missed > 0 { 5.0 + self.bold.measure(cr, &missed.to_string()).0 } else { 0.0 }
    }

    /// What a pill's sign takes after its text, with the gap before it.
    fn sign_width(&self, cr: &cairo::Context, text: &str, sign: &str) -> f64 {
        let gap = if text.is_empty() { 0.0 } else { 6.0 };
        match sign {
            "" => 0.0,
            "!" => gap + 14.0,
            word => gap + self.bold.measure(cr, word).0,
        }
    }

    /// The context pill while something runs: the first cell's width, its snooze button's
    /// (0: none) and each chip's.
    fn now_widths(&self, cr: &cairo::Context, t: &now::Thing, rest: &[now::Thing]) -> (f64, f64, Vec<f64>) {
        let loud = matches!(t.what, now::What::Rang | now::What::Drop);
        let value = if t.value.is_empty() { 0.0 } else { self.bold.measure(cr, &t.value).0 + if words(t).is_empty() { 0.0 } else { 7.0 } };
        let text = (if loud { &self.bold } else { &self.font }).measure(cr, &words(t)).0;
        let button = if t.snooze.is_some() { self.bold.measure(cr, SNOOZE).0 + 14.0 } else { 0.0 };
        let first = PILL_TEXT + value + text + if button > 0.0 { 10.0 + button + 3.0 } else { 11.0 };
        let chips = rest.iter().map(|o| CHIP_TEXT + self.font.measure(cr, &chip_text(o)).0 + 8.0).collect();
        (first, button, chips)
    }

    /// The soft circle behind the pill's icon.
    fn dot(&self, cr: &cairo::Context, cx: f64, cy: f64, c: Rgb) {
        self.dot_of(cr, cx, cy, 9.0, c);
    }

    fn dot_of(&self, cr: &cairo::Context, cx: f64, cy: f64, r: f64, c: Rgb) {
        x::set(cr, c);
        cr.new_sub_path();
        cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }

    fn ws_cell(&self, cr: &cairo::Context, name: &str) -> f64 {
        let (_, ph, _) = self.geom();
        (self.bold.measure(cr, name).0 + 14.0).max(ph - 2.0)
    }

    /// Draw module at x, returns hits. `lit`: its popup is open.
    #[allow(clippy::too_many_arguments)]
    fn paint(&self, cr: &cairo::Context, x: f64, l: &Look, action: Option<Action>, st: &State, lit: bool, hits: &mut Vec<Hit>) {
        let p = &self.pal;
        let (pad, ph, r) = self.geom();
        let cy = self.h as f64 / 2.0;
        let w = self.width(cr, l, st);
        // under the pointer (calm modules light up a little)
        let hot = lit || self.hover.is_some_and(|(a, _)| (a - x).abs() < 0.5);
        let calm = self.calm();
        let cell = if hot { p.surface1 } else { p.surface0 };
        match l {
            Look::Pill { icon, color, text, sign } if calm => {
                fill_rounded(cr, x, pad, w, ph, r, cell);
                let gw = self.icon.draw(cr, icon, x + 10.0, cy, *color);
                let tx = x + 10.0 + gw + 7.0;
                let tx = tx + self.font.draw(cr, text, tx, cy, p.text) + self.sign_width(cr, text, sign);
                match *sign {
                    "" => {}
                    "!" => {
                        self.dot_of(cr, tx - 7.0, cy, 7.0, *color);
                        self.bold.sized(0.85).draw_centered(cr, "!", tx - 7.0, cy, p.crust);
                    }
                    word => {
                        self.bold.draw(cr, word, tx - self.bold.measure(cr, word).0, cy, *color);
                    }
                }
            }
            Look::Nakaiy { span: s, day, named } => {
                fill_rounded(cr, x, pad, w, ph, r, cell);
                let c = if s.iruvai() { p.yellow } else { p.teal };
                ui::arc(cr, (x + 13.0, cy, 8.0), 2.0, Some(s.day(*day) as f64 / s.len as f64), c, p.surface2);
                self.icon.sized(0.58).draw_centered(cr, icons::NAKAIY, x + 13.0, cy, c);
                // Faruma's letters sit high in their line
                if *named {
                    self.dhivehi.draw(cr, NAKAIY[s.i].dhivehi, x + PILL_TEXT, cy + 1.75, p.text);
                }
            }
            Look::Context { icon, color, name, quiet } => {
                fill_rounded(cr, x, pad, w, ph, r, cell);
                self.dot(cr, x + 13.0, cy, color.mix(p.surface0, 0.72));
                self.font.sized(0.9).draw_centered(cr, icon, x + 13.0, cy, *color);
                let tw = self.bold.draw(cr, name, x + PILL_TEXT, cy, p.text);
                self.font.draw(cr, quiet, x + PILL_TEXT + tw + 8.0, cy, p.subtext0);
            }
            Look::Now(t, rest) => {
                let (first, button, chips) = self.now_widths(cr, t, rest);
                let c = t.what.colour(p);
                // time is up, or files held over it: the whole cell says so
                let loud = matches!(t.what, now::What::Rang | now::What::Drop);
                let share = t.percent.map(|pc| pc.min(100) as f64 / 100.0);
                fill_rounded(cr, x, pad, first, ph, r, if loud { c.mix(p.base, if hot { 0.62 } else { 0.72 }) } else { cell });
                let ic = x + 13.0;
                if loud {
                    self.dot(cr, ic, cy, c);
                } else if share.is_some() {
                    ui::arc(cr, (ic, cy, 8.0), 2.0, share, c, p.surface2);
                } else {
                    self.dot(cr, ic, cy, c.mix(p.surface0, 0.72));
                }
                self.font.sized(if share.is_some() && !loud { 0.75 } else { 0.9 }).draw_centered(cr, t.what.icon(), ic, cy, if loud { p.crust } else { c });
                let mut tx = x + PILL_TEXT;
                if !t.value.is_empty() {
                    tx += self.bold.draw(cr, &t.value, tx, cy, p.text) + 7.0;
                }
                let f = if loud { &self.bold } else { &self.font };
                f.draw(cr, &words(t), tx, cy, if t.value.is_empty() { p.text } else { p.subtext0 });
                if let Some(id) = t.snooze {
                    let (bx, bw) = (x + first - button - 3.0, button);
                    let over = self.hover_hit.is_some_and(|(a, _)| (a - bx).abs() < 0.5);
                    fill_rounded(cr, bx, pad + 3.0, bw, ph - 6.0, (r - 2.0).max(2.0), if over { c.mix(p.text, 0.15) } else { c });
                    let tw = self.bold.measure(cr, SNOOZE).0;
                    self.bold.draw(cr, SNOOZE, bx + (bw - tw) / 2.0, cy, p.crust);
                    // before the pill's own: the first one found is clicked
                    hits.push(Hit { x0: bx, x1: bx + bw, action: Action::Snooze(id) });
                }
                let mut cx = x + first;
                for (other, cw) in rest.iter().zip(&chips) {
                    cx += CHIP_GAP;
                    let c = other.what.colour(p);
                    fill_rounded(cr, cx, pad, *cw, ph, r, cell);
                    self.icon.draw_centered(cr, other.what.icon(), cx + 14.0, cy, c);
                    self.font.draw(cr, &chip_text(other), cx + CHIP_TEXT, cy, p.text);
                    if let Some(pc) = other.percent {
                        fill_rounded(cr, cx + 8.0, pad + ph - 2.0, ((cw - 16.0) * pc.min(100) as f64 / 100.0).max(2.0), 2.0, 1.0, c);
                    }
                    cx += cw;
                }
            }
            Look::Icon { icon, fg, on } if calm => {
                if hot || *on {
                    fill_rounded(cr, x, pad, w, ph, r, if hot && *on { p.surface1 } else { p.surface0 });
                }
                self.icon.draw_centered(cr, icon, x + w / 2.0, pad + ph / 2.0, if *on { *fg } else if hot { p.text } else { *fg });
            }
            // colourful: the glyph keeps its colour; a tint of it under the pointer
            Look::Icon { icon, fg, .. } => {
                if hot {
                    fill_rounded(cr, x, pad, w, ph, r, fg.mix(p.base, 0.78));
                }
                self.icon.draw_centered(cr, icon, x + w / 2.0, pad + ph / 2.0, *fg);
            }
            Look::Status(items) => {
                fill_rounded(cr, x, pad, w, ph, r, cell);
                let mut cx = x + 12.0;
                for (g, c, t, a) in items {
                    let start = cx;
                    let full = g == icons::ALERT;
                    let f = if full { &self.bold } else { &self.font };
                    if full {
                        let iw = self.icon.measure(cr, g).0 + 5.0 + f.measure(cr, t.trim_end()).0;
                        fill_rounded(cr, cx - 5.0, pad + 3.0, iw + 10.0, ph - 6.0, (r - 2.0).max(2.0), c.mix(cell, 0.7));
                    }
                    if g == icons::WIFI {
                        // (as wide as the glyph, with the signal in its arcs)
                        let (w, signal) = (self.icon.measure(cr, g).0, st.wifi.as_ref().map_or(0, |w| w.signal));
                        ui::wifi(cr, &self.icon, (cx, cy), signal, false, *c, cell);
                        cx += w;
                    } else {
                        cx += self.icon.draw(cr, g, cx, cy, *c);
                    }
                    if !t.is_empty() {
                        cx += 5.0 + f.draw(cr, t, cx + 5.0, cy, p.text);
                    }
                    hits.push(Hit { x0: start - STATUS_GAP / 2.0, x1: cx + STATUS_GAP / 2.0, action: a.clone() });
                    cx += STATUS_GAP;
                }
            }
            Look::Clock { missed, date, time } => {
                fill_rounded(cr, x, pad, w, ph, r, cell);
                let mut x = x;
                if let Some(n) = missed {
                    let bw = self.bell_width(cr, bell(st), *n);
                    let gw = self.icon.draw(cr, bell(st), x + 10.0, cy, if *n > 0 { p.peach } else { p.subtext0 });
                    if *n > 0 {
                        self.bold.draw(cr, &n.to_string(), x + 10.0 + gw + 5.0, cy, p.text);
                    }
                    // before the pill's own: the first one found is clicked
                    hits.push(Hit { x0: x, x1: x + bw + 6.0, action: Action::Picker("notes") });
                    x += bw;
                }
                let dw = self.font.draw(cr, date, x + 12.0, cy, if self.quiet() { p.overlay2 } else { p.sky });
                self.bold.draw(cr, time, x + 12.0 + dw + 8.0, cy, p.text);
            }
            Look::Logo if calm => {
                fill_rounded(cr, x, pad, w, ph, r, cell);
                self.logo.draw_centered(cr, &self.cfg.bar.logo, x + w / 2.0, pad + ph / 2.0, p.accent);
            }
            // colourful pill: an icon cell tinted with the module's colour, then the value;
            // both brighten under the pointer
            Look::Pill { icon, color, text, .. } => {
                let icw = ph + 4.0;
                fill_rounded(cr, x, pad, w, ph, r, cell);
                let tint = color.mix(p.base, if hot { 0.62 } else { 0.76 });
                fill_rounded(cr, x, pad, icw, ph, r, tint);
                x::set(cr, tint);
                cr.rectangle(x + icw - r, pad, r, ph);
                let _ = cr.fill();
                self.icon.draw_centered(cr, icon, x + icw / 2.0, pad + ph / 2.0, *color);
                self.font.draw(cr, text, x + icw + 10.0, cy, p.text);
            }
            // colourful buttons: a soft tint of their colour with the glyph in it; a switched-on
            // toggle (keep awake) stays solid, a switched-off one stays grey
            Look::Button { icon, bg, fg } if !calm && *fg == p.base && *bg != p.green => {
                fill_rounded(cr, x, pad, w, ph, r, bg.mix(p.base, if hot { 0.6 } else { 0.76 }));
                self.icon.draw_centered(cr, icon, x + w / 2.0, pad + ph / 2.0, *bg);
            }
            Look::Button { icon, bg, fg } if !calm && *fg != p.base => {
                fill_rounded(cr, x, pad, w, ph, r, if hot { p.surface1 } else { *bg });
                self.icon.draw_centered(cr, icon, x + w / 2.0, pad + ph / 2.0, *fg);
            }
            Look::Button { icon, bg, fg } => {
                fill_rounded(cr, x, pad, w, ph, r, if hot { bg.mix(p.text, 0.12) } else { *bg });
                self.icon.draw_centered(cr, icon, x + w / 2.0, pad + ph / 2.0, *fg);
            }
            Look::Logo => {
                fill_rounded(cr, x, pad, w, ph, r, p.mauve.mix(p.base, if hot { 0.62 } else { 0.76 }));
                self.logo.draw_centered(cr, &self.cfg.bar.logo, x + w / 2.0, pad + ph / 2.0, p.mauve);
            }
            Look::Workspaces => {
                fill_rounded(cr, x, pad, w, ph, r, p.surface0);
                let mut cx = x + 4.0;
                for ws in &st.ws {
                    let cw = self.ws_cell(cr, &ws.name);
                    let (bg, fg) = if ws.urgent {
                        (Some(p.red), p.base)
                    } else if ws.focused {
                        (Some(p.accent), p.base)
                    } else if ws.visible {
                        (Some(p.surface1), p.text)
                    } else if self.hover_hit.is_some_and(|(a, _)| (a - cx).abs() < 0.5) {
                        (Some(p.surface1), p.text)
                    } else {
                        (None, p.overlay2)
                    };
                    if let Some(bg) = bg {
                        fill_rounded(cr, cx, pad + 3.0, cw, ph - 6.0, (r - 2.0).max(2.0), bg);
                    }
                    let f = if ws.focused { &self.bold } else { &self.font };
                    let tw = f.measure(cr, &ws.name).0;
                    f.draw(cr, &ws.name, cx + (cw - tw) / 2.0, cy, fg);
                    hits.push(Hit { x0: cx, x1: cx + cw, action: Action::Workspace(ws.name.clone()) });
                    cx += cw + 4.0;
                }
                return;
            }
            Look::Windows => {
                fill_rounded(cr, x, pad, w, ph, r, p.surface0);
                let mut cx = x + 3.0;
                for wi in st.wins.iter().take(16) {
                    let (g, c) = icons::app(&wi.class, p);
                    if wi.focused || wi.urgent {
                        fill_rounded(cr, cx, pad + 3.0, ph, ph - 6.0, (r - 2.0).max(2.0), if wi.urgent { p.red } else { p.accent });
                    } else if self.hover_hit.is_some_and(|(a, _)| (a - cx).abs() < 0.5) {
                        fill_rounded(cr, cx, pad + 3.0, ph, ph - 6.0, (r - 2.0).max(2.0), p.surface1);
                    }
                    let gw = self.icon.measure(cr, g).0;
                    self.icon.draw(cr, g, cx + (ph - gw) / 2.0, cy, if wi.focused || wi.urgent { p.base } else { c });
                    hits.push(Hit { x0: cx, x1: cx + ph + 2.0, action: Action::Window(wi.id) });
                    cx += ph + 2.0;
                }
                return;
            }
            Look::Media { room, skip } => {
                let m = st.media.as_ref().unwrap();
                let bw = ph - 2.0;
                let btns = [(icons::PREV, "previous"), (if m.playing { icons::PAUSE } else { icons::PLAY }, "play-pause"), (icons::NEXT, "next")];
                let btns = if *skip { &btns[..] } else { &btns[1..2] };
                let box_w = btns.len() as f64 * bw + 16.0;
                fill_rounded(cr, x, pad, box_w, ph, r, p.surface0);
                for (i, (g, cmd)) in btns.iter().enumerate() {
                    let bx = x + 8.0 + i as f64 * bw;
                    // the button under the pointer lights up
                    let on = self.hover_hit.is_some_and(|(a, _)| (a - bx).abs() < 0.5);
                    if on {
                        fill_rounded(cr, bx, pad + 3.0, bw, ph - 6.0, r - 2.0, p.surface2);
                    }
                    let gw = self.icon.measure(cr, g).0;
                    self.icon.draw(cr, g, bx + (bw - gw) / 2.0, cy, p.text);
                    hits.push(Hit { x0: bx, x1: bx + bw, action: Action::Media(cmd) });
                }
                let tx = x + box_w + 10.0;
                let room = self.title_width(cr, st).min(*room);
                // a title longer than its room scrolls round in it, while it plays
                if room > 0.0 && m.playing && !x::still() && self.bold.measure(cr, &m.label).0 > room {
                    self.title.set(Some((tx, room)));
                    self.scrolled_title(cr, st, tx, room);
                    scroll_on();
                } else if room > 0.0 {
                    self.bold.draw_clipped(cr, &m.label, tx, cy, room.ceil(), p.text);
                }
                return;
            }
        }
        if let Some(a) = action {
            hits.push(Hit { x0: x, x1: x + w, action: a });
        }
    }

    /// The room the song's title would like: all of it, up to TITLE_CHARS.
    fn title_width(&self, cr: &cairo::Context, st: &State) -> f64 {
        st.media.as_ref().map_or(0.0, |m| self.bold.measure(cr, &truncate(&m.label, TITLE_CHARS)).0)
    }

    /// The long title at its place in the scroll, clipped to `room` from `tx`.
    fn scrolled_title(&self, cr: &cairo::Context, st: &State, tx: f64, room: f64) {
        let Some(m) = st.media.as_ref() else { return };
        let text = format!("{}{TITLE_GAP}", m.label);
        let lap = self.bold.measure(cr, &text).0;
        let t = st.media_since.map_or(0.0, |t| t.elapsed().as_secs_f64()) % (TITLE_REST + lap / TITLE_SPEED);
        let off = ((t - TITLE_REST).max(0.0) * TITLE_SPEED).round();
        let cy = self.h as f64 / 2.0;
        cr.save().ok();
        cr.rectangle(tx, 0.0, room, self.h as f64);
        cr.clip();
        self.bold.draw(cr, &text, tx - off, cy, self.pal.text);
        self.bold.draw(cr, &text, tx - off + lap, cy, self.pal.text);
        cr.restore().ok();
    }

    /// A scroll frame: repaint and send only the title's strip, not the whole bar
    /// (a full redraw 15 times a second cost the bar ~9% CPU and Xorg ~5%).
    fn draw_title(&self, st: &State) -> Res<()> {
        let Some((tx, room)) = self.title.get() else { return Ok(()) };
        // whole pixels
        let (x0, x1) = ((tx * x::scale()).floor() as i32, ((tx + room) * x::scale()).ceil().min(self.size.0 as f64) as i32);
        let see_through = self.depth == 32;
        let surf = x::surface(if see_through { cairo::Format::ARgb32 } else { cairo::Format::Rgb24 }, x1 - x0, self.size.1 as i32);
        {
            let cr = cairo::Context::new(&surf)?;
            // the bar's own background, as `draw` paints it
            let (r, g, b) = self.pal.base.f();
            let alpha = if see_through && self.composited { self.opacity } else { 1.0 };
            cr.set_operator(cairo::Operator::Source);
            cr.set_source_rgba(r, g, b, alpha);
            cr.paint()?;
            cr.set_operator(cairo::Operator::Over);
            cr.translate(-x::units(x0), 0.0);
            self.scrolled_title(&cr, st, tx, room);
        }
        self.xc.put_surface_depth(self.win, self.gc, &surf, x0 as i16, 0, self.depth)?;
        self.xc.conn.flush()?;
        scroll_on();
        Ok(())
    }

    fn draw(&mut self, st: &State) -> Res<()> {
        let surf = self.compose(st)?;
        self.xc.put_surface_depth(self.win, self.gc, &surf, 0, 0, self.depth)?;
        let places = self.places();
        if self.main && places != self.places {
            self.places = places;
            self.xc.conn.change_property32(PropMode::REPLACE, self.xc.root, self.xc.atoms._DUSK_BAR, AtomEnum::CARDINAL, &places)?;
        }
        self.xc.conn.flush()?;
        Ok(())
    }

    /// The middle of each group's pill on the screen, and one more: 0 is "not on the bar".
    fn places(&self) -> [u32; 5] {
        std::array::from_fn(|g| {
            let pill = self.spans.iter().find(|(a, b)| self.hits.iter().any(|h| h.x0 >= *a - STATUS_GAP && h.x1 <= *b + STATUS_GAP && group_of(&h.action) == Some(g)));
            pill.map_or(0, |(a, b)| (self.mon_x as f64 + x::scale() * (a + b) / 2.0).max(0.0) as u32 + 1)
        })
    }

    /// The whole bar as a picture, with where everything is for the mouse.
    fn compose(&mut self, st: &State) -> Res<cairo::ImageSurface> {
        self.title.set(None);
        self.scroll_due = false;
        let see_through = self.depth == 32;
        let surf = x::surface(if see_through { cairo::Format::ARgb32 } else { cairo::Format::Rgb24 }, self.size.0 as i32, self.size.1 as i32);
        let mut hits = Vec::new();
        {
            let cr = cairo::Context::new(&surf)?;
            let (r, g, b) = self.pal.base.f();
            let alpha = if see_through && self.composited { self.opacity } else { 1.0 };
            cr.set_operator(cairo::Operator::Source);
            cr.set_source_rgba(r, g, b, alpha);
            cr.paint()?;
            cr.set_operator(cairo::Operator::Over);
            let w = x::units(self.size.0 as i32);
            let mut placed = false;
            let (left, center, right) = (self.modules(&self.cfg.bar.left, &mut placed), self.modules(&self.cfg.bar.center, &mut placed), self.modules(&self.cfg.bar.right, &mut placed));
            let collect = |names: &Vec<String>| -> Vec<(Look, Option<Action>)> { names.iter().flat_map(|n| self.looks(n, st)).collect() };
            // calm: plain icons side by side form one tight group; everything else gets GAP
            let gap = |a: &Look, b: &Look| {
                let plain = |l: &Look| matches!(l, Look::Icon { .. });
                if plain(a) && plain(b) {
                    2.0
                } else {
                    GAP
                }
            };
            // a section's modules with their widths and the gap before each
            let lay = |mods: Vec<(Look, Option<Action>)>| -> (Vec<(Look, Option<Action>, f64, f64)>, f64) {
                let mut out: Vec<(Look, Option<Action>, f64, f64)> = vec![];
                let mut total = 0.0;
                for (l, a) in mods {
                    let mw = self.width(&cr, &l, st);
                    let g = out.last().map(|prev| gap(&prev.0, &l)).unwrap_or(0.0);
                    total += g + mw;
                    out.push((l, a, mw, g));
                }
                (out, total)
            };
            let mut spans = vec![];

            let (mut right, total_r) = lay(collect(&right));
            let mut right_start = w - GAP - total_r;

            // CPU, memory and disk sit in the middle of the screen (without them, the workspaces),
            // with the rest of the centre around them; never over the right side
            let middle = ["sys", "workspaces"].iter().find_map(|m| center.iter().position(|n| n == m));
            let middle = middle.map(|i| collect(&center[..i].to_vec()).len());
            let (center, total) = lay(collect(&center));
            let mut before = 0.0;
            let (mut from, mut len) = (0.0, total);
            for (i, (_, _, mw, g)) in center.iter().enumerate() {
                if Some(i) == middle {
                    (from, len) = (before + g, *mw);
                }
                before += g + mw;
            }
            let mid = if center.is_empty() { right_start } else { ((w - len) / 2.0 - from).round().min(right_start - GAP - total) };

            // the left side gives way to them before they move
            let mut mods = collect(&left);
            let (_, total_l) = lay(mods.clone());
            let over = total_l - (mid - 2.0 * GAP);
            if over > 0.0 {
                let title = self.title_width(&cr, st);
                squeeze(&mut mods, over, (title, title.min(self.bold.measure(&cr, &"0".repeat(TITLE_LEAST)).0)), |l| self.width(&cr, l, st));
            }
            let (left, total_l) = lay(mods);
            let center_start = mid.max(total_l + 2.0 * GAP);
            // still too much: the nakaiy keeps just its ring, then the bell goes
            for bell in [true, false] {
                if center_start + total + GAP <= right_start {
                    break;
                }
                let mut mods: Vec<_> = right.into_iter().map(|(l, a, _, _)| (l, a)).collect();
                for (l, _) in mods.iter_mut() {
                    match l {
                        Look::Nakaiy { named, .. } => *named = false,
                        Look::Clock { missed, .. } if !bell => *missed = None,
                        _ => {}
                    }
                }
                let (less, total_r) = lay(mods);
                (right, right_start) = (less, w - GAP - total_r);
            }

            for (mods, start) in [(left, GAP), (right, right_start), (center, center_start)] {
                let mut x = start;
                for (l, a, mw, g) in mods {
                    x += g;
                    let on = match (&l, &a) {
                        (Look::Status(items), None) => items.first().and_then(|i| group_of(&i.3)),
                        (_, a) => a.as_ref().and_then(group_of),
                    };
                    let lit = on.is_some() && on == self.open;
                    self.paint(&cr, x, &l, a, st, lit, &mut hits);
                    if lit {
                        // a line too: never colour alone
                        let (pad, ph, _) = self.geom();
                        fill_rounded(&cr, x + 10.0, pad + ph - 2.0, mw - 20.0, 2.0, 1.0, self.pal.accent);
                    }
                    spans.push((x, x + mw));
                    x += mw;
                }
            }
            self.spans = spans;
        }
        self.hits = hits;
        Ok(surf)
    }

    /// The pointer moved to `x` (None = left the bar). True if another module is now under it.
    fn set_hover(&mut self, x: Option<f64>) -> bool {
        let now = x.and_then(|x| self.spans.iter().copied().find(|(a, b)| x >= *a && x <= *b));
        let hit = x.and_then(|x| self.hits.iter().find(|h| x >= h.x0 && x <= h.x1).map(|h| (h.x0, h.x1)));
        let moved = replace(&mut self.hover_hit, hit);
        if moved {
            self.label_later(hit.is_some());
        }
        replace(&mut self.hover, now) | moved
    }

    /// Returns true if the bar needs a repaint right away.
    fn click(&self, x: f64, button: u8, st: &mut State, poke: &Sender<()>) -> bool {
        let under = |h: &&Hit| x >= h.x0 && x <= h.x1;
        // scrolling anywhere on the status pill changes the volume, whichever icon is under it
        let status = matches!(button, 4 | 5).then(|| self.hits.iter().filter(under).find(|h| matches!(h.action, Action::Status))).flatten();
        let Some(hit) = status.or_else(|| self.hits.iter().find(under)) else {
            match button {
                4 => i3_cmd("workspace prev_on_output"),
                5 => i3_cmd("workspace next_on_output"),
                _ => {}
            }
            return false;
        };
        match (&hit.action, button) {
            (Action::Workspace(n), 1) => i3_cmd(&format!("workspace \"{}\"", n.replace('"', "\\\""))),
            (Action::Workspace(_), 4) => i3_cmd("workspace prev_on_output"),
            (Action::Workspace(_), 5) => i3_cmd("workspace next_on_output"),
            (Action::Window(id), 1) => i3_cmd(&format!("[con_id={id}] focus")),
            (Action::Window(id), 2) => i3_cmd(&format!("[con_id={id}] kill")),
            (Action::Run(c), 1) => sys::spawn(c),
            (Action::Media(c), 1) => sys::spawn(&format!("playerctl -p '{}' {c}", sys::player().replace('\'', ""))),
            (Action::Drive(dev), 1) => drive_open(st, dev),
            // ask first (a popup under the drive), then eject
            (Action::Drive(dev), 3) => self.ask_eject(st, dev, hit),
            (Action::Status | Action::Battery, 1) => self.picker("quick", hit),
            (Action::Status | Action::Volume, 3) => dusk_core::volume::toggle_mute(false),
            (Action::Status, 4) => sys::spawn("dusk-osd volume up"),
            (Action::Status, 5) => sys::spawn("dusk-osd volume down"),
            (Action::Volume, 1) => self.picker("audio", hit),
            // through dusk-osd: the same stop at 100 %, beep and popup as the keys
            (Action::Volume, 4) => sys::spawn("dusk-osd volume up"),
            (Action::Volume, 5) => sys::spawn("dusk-osd volume down"),
            (Action::Brightness, 1 | 4) => sys::spawn("dusk-osd brightness up"),
            (Action::Brightness, 3 | 5) => sys::spawn("dusk-osd brightness down"),
            (Action::Keyboard, 1 | 3) => {
                if let Ok(k) = dusk_core::keyboard::next(&self.cfg.keyboard.layouts) {
                    st.kb = k;
                }
                return true;
            }
            (Action::Caffeine, 1) => {
                st.caffeine = !st.caffeine;
                sys::set_caffeine(st.caffeine, &self.cfg);
                return true;
            }
            (Action::Snooze(id), 1) => {
                let _ = dusk_core::now::more(*id, 5 * 60);
                sys::poke_bar();
            }
            // the context pill is two things: the other one is a right-click away
            (Action::Picker("now") | Action::Snooze(_), 3) => self.picker("ctx", hit),
            (Action::Picker("ctx"), 3) => self.picker("now", hit),
            (Action::Picker(p), 1) => {
                self.picker(p, hit);
                let _ = poke.send(());
            }
            _ => {}
        }
        false
    }

    /// "Eject MY STICK?" under the drive's icon; Eject runs the eject script.
    fn ask_eject(&self, st: &State, dev: &str, hit: &Hit) {
        let (Some(d), Some(script)) = (st.drives.iter().find(|d| d.dev == dev), eject_script(st, dev)) else { return };
        let text = if d.mount().is_some() { "Unmounts it so it's safe to unplug" } else { "Powers it off so it's safe to unplug" }.to_string();
        let anchor = self.mon_x as f64 + x::scale() * (hit.x0 + hit.x1) / 2.0;
        let gap = 6;
        let bottom = self.cfg.bar.position == "bottom";
        let y = if bottom { self.bar_y as i32 - gap } else { self.bar_y as i32 + self.size.1 as i32 + gap };
        let mut cmd = std::process::Command::new("dusk-pick");
        cmd.args(["confirm", "--x", &(anchor.round() as i32).to_string(), "--y", &y.to_string()]);
        if bottom {
            cmd.arg("--up");
        }
        cmd.args(["--title", &format!("Eject {}?", d.label()), "--text", &text, "--ok", "Eject", "--icon", drive_icon(d), "--cmd", &script]);
        let _ = cmd.spawn();
    }

    fn picker(&self, name: &str, hit: &Hit) {
        let anchor = self.mon_x as f64 + x::scale() * (hit.x0 + hit.x1) / 2.0;
        let gap = 6;
        let y = if self.cfg.bar.position == "bottom" { self.bar_y as i32 - gap } else { self.bar_y as i32 + self.size.1 as i32 + gap };
        let up = if self.cfg.bar.position == "bottom" { " --up" } else { "" };
        sys::spawn(&format!("dusk-pick {name} --x {} --y {y}{up}", anchor.round() as i32));
    }
}


/// The part of the bar something belongs to (the nakaiy has its own pill beside the clock).
fn group_of(a: &Action) -> Option<usize> {
    match a {
        Action::Status | Action::Volume | Action::Battery => Some(groups::CONTROLS),
        Action::Picker("clock nakaiy") => None,
        Action::Picker(p) => groups::find(p.split(' ').next()?).map(|(g, _)| g),
        _ => None,
    }
}

/// The clock's bell: crossed out while Do not disturb is on.
fn bell(st: &State) -> &'static str {
    if st.dnd { icons::BELL_OFF } else { icons::BELL }
}

/// What the pill says after its figure.
fn words(t: &now::Thing) -> String {
    truncate(&t.text, 48) + &t.tail + &others(t)
}

/// What a chip says: the figure, else the start of the name.
fn chip_text(t: &now::Thing) -> String {
    (if t.value.is_empty() { truncate(&t.text, 14) } else { t.value.clone() }) + &others(t)
}

/// " +2": the others of its kind.
fn others(t: &now::Thing) -> String {
    if t.more > 0 { format!(" +{}", t.more) } else { String::new() }
}

fn drive_icon(d: &drives::Drive) -> &'static str {
    match d.kind {
        drives::Kind::Disk => icons::USB,
        drives::Kind::Phone => icons::PHONE,
        drives::Kind::Camera => icons::CAMERA,
    }
}

/// Open a drive in the file manager, mounting it first (udisksctl, or gio for a phone) if it isn't.
fn drive_open(st: &State, dev: &str) {
    let Some(d) = st.drives.iter().find(|d| d.dev == dev) else { return };
    if let Some(m) = d.mount() {
        let _ = std::process::Command::new("xdg-open").arg(m).spawn();
        return;
    }
    let label = d.label().replace('\'', "");
    if let Some(uri) = &d.uri {
        // gvfs puts it at /run/user/$UID/gvfs/<scheme>:host=<serial>
        let dir = format!("/run/user/$(id -u)/gvfs/{}", d.dev.replacen(':', ":host=", 1));
        let script = format!(
            "out=$(gio mount '{uri}' 2>&1) || {{ notify-send -a Drives -i dialog-error 'Couldn'\\''t open {label}' \"Unlock it and choose File transfer. $out\"; exit; }}; xdg-open \"{dir}\""
        );
        let _ = std::process::Command::new("sh").args(["-c", &script]).spawn();
        return;
    }
    let part = d.parts.iter().find(|p| p.mount.is_none()).map(|p| p.name.clone()).unwrap_or_default();
    // "Mounted /dev/sdb1 at /run/media/you/STICK" (older udisks add a full stop)
    let script = format!(
        "command -v udisksctl >/dev/null || {{ notify-send -a Drives -i dialog-error 'Can'\\''t mount {label}' 'Install udisks2 to mount drives from the bar (sudo pacman -S udisks2)'; exit; }}; \
         out=$(udisksctl mount --no-user-interaction -b /dev/{part} 2>&1) || {{ notify-send -a Drives -i dialog-error 'Couldn'\\''t mount {label}' \"$out\"; exit; }}; \
         m=$(printf %s \"$out\" | sed -n 's/^Mounted .* at \\(.*\\)$/\\1/p' | sed 's/\\.$//'); [ -n \"$m\" ] && xdg-open \"$m\""
    );
    let _ = std::process::Command::new("sh").args(["-c", &script]).spawn();
}

/// The shell script that unmounts every partition of a drive and powers it off, so it's safe
/// to unplug (and says so, or why not). None if the drive is gone.
fn eject_script(st: &State, dev: &str) -> Option<String> {
    let d = st.drives.iter().find(|d| d.dev == dev)?;
    let label = d.label().replace('\'', "");
    if let Some(uri) = &d.uri {
        if d.mount().is_none() {
            return Some(format!("notify-send -a Drives -i drive-removable-media '{label}' 'Not open, safe to unplug.'"));
        }
        return Some(format!(
            "out=$(gio mount -u '{uri}' 2>&1) || {{ notify-send -a Drives -i dialog-error 'Couldn'\\''t eject {label}' \"$out\"; exit; }}; notify-send -a Drives -i drive-removable-media '{label} ejected' 'Safe to unplug.'"
        ));
    }
    let unmounts: String = d.parts.iter().filter(|p| p.mount.is_some()).map(|p| format!("udisksctl unmount --no-user-interaction -b /dev/{} >/tmp/dusk-eject.$$ 2>&1 || {{ notify-send -a Drives -i dialog-error 'Couldn'\\''t eject {label}' \"$(cat /tmp/dusk-eject.$$)\"; rm -f /tmp/dusk-eject.$$; exit; }}; ", p.name)).collect();
    let script = format!(
        "command -v udisksctl >/dev/null || {{ notify-send -a Drives -i dialog-error 'Can'\\''t eject {label}' 'Install udisks2 to eject drives from the bar (sudo pacman -S udisks2)'; exit; }}; \
         {unmounts}rm -f /tmp/dusk-eject.$$; udisksctl power-off --no-user-interaction -b /dev/{dev} >/dev/null 2>&1; \
         notify-send -a Drives -i drive-removable-media '{label} ejected' 'Safe to unplug.'"
    );
    Some(script)
}

fn i3_cmd(c: &str) {
    if let Ok(mut i) = I3::connect() {
        let _ = i.command(c);
    }
}

/// A song's title takes up to this much room, and scrolls round (while playing) in less than
/// it needs. It's the last thing to go, with TITLE_LEAST letters left.
const TITLE_CHARS: usize = 48;
const TITLE_LEAST: usize = 12;
/// What runs gives up its words down to this many letters before the title gets shorter.
const WORDS_LEAST: usize = 24;
/// A name is never cut shorter than this.
const NAME_LEAST: usize = 12;
const TITLE_GAP: &str = "     ";
/// pixels a second, and seconds it rests at the start of each round
const TITLE_SPEED: f64 = 30.0;
const TITLE_REST: f64 = 2.0;

static SCROLLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SCROLLER: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();

/// Frames for a scrolling title, ~15 a second, only while one is drawn (it sleeps otherwise).
fn spawn_scroller(tx: Sender<Msg>) {
    let t = std::thread::spawn(move || loop {
        if !SCROLLING.swap(false, std::sync::atomic::Ordering::Relaxed) {
            std::thread::park();
            continue;
        }
        std::thread::sleep(Duration::from_millis(66));
        if tx.send(Msg::Scroll).is_err() {
            return;
        }
    });
    let _ = SCROLLER.set(t.thread().clone());
}

/// A drawn frame asks for the next one.
fn scroll_on() {
    SCROLLING.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(t) = SCROLLER.get() {
        t.unpark();
    }
}

/// The left side is `over` pixels too long: what gives way, each only if the one before wasn't
/// enough. What rang drops ": time is up" (its colour and button say so) and a long reminder gets
/// shorter; the song's title (its width, the least worth showing) does; previous and next go;
/// names end in "…"; the words beside a figure go; and last the title, never the pause button.
fn squeeze(mods: &mut Vec<(Look, Option<Action>)>, over: f64, (title, least): (f64, f64), width: impl Fn(&Look) -> f64) {
    let total = |mods: &[(Look, Option<Action>)]| mods.iter().map(|(l, _)| width(l)).sum::<f64>();
    let goal = total(mods) - over + 0.01;
    let set = |mods: &mut Vec<(Look, Option<Action>)>, to: f64, with_skip: bool| {
        for (l, _) in mods.iter_mut() {
            if let Look::Media { room, skip } = l {
                (*room, *skip) = (to, with_skip);
            }
        }
    };
    // the title in the room that's left for it
    let music = |mods: &mut Vec<(Look, Option<Action>)>, skip: bool| {
        set(mods, title, skip);
        let extra = (total(mods) - goal).max(0.0);
        set(mods, (title - extra).max(least), skip);
        total(mods) <= goal
    };
    // the longest first, a letter at a time
    let cut = |mods: &mut Vec<(Look, Option<Action>)>, to: usize, all: bool| {
        for n in (to..48).rev() {
            if total(mods) <= goal {
                break;
            }
            for (l, _) in mods.iter_mut() {
                match l {
                    Look::Now(t, _) => t.text = truncate(&t.text, n),
                    Look::Context { name, quiet, .. } if all => (*name, *quiet) = (truncate(name, n), truncate(quiet, n)),
                    _ => {}
                }
            }
        }
        total(mods) <= goal
    };
    for (l, _) in mods.iter_mut() {
        match l {
            Look::Now(t, _) if t.what == now::What::Rang => t.tail.clear(),
            _ => {}
        }
    }
    if cut(mods, WORDS_LEAST, false) || music(mods, true) || music(mods, false) {
        return;
    }
    // names give way again after each of these, so none is shorter than it has to be
    let mut whole = mods.clone();
    if cut(mods, NAME_LEAST, true) {
        return;
    }
    for (l, _) in whole.iter_mut() {
        match l {
            Look::Now(t, _) if !t.value.is_empty() => t.text.clear(),
            _ => {}
        }
    }
    mods.clone_from(&whole);
    if music(mods, false) || cut(mods, NAME_LEAST, true) {
        return;
    }
    set(&mut whole, 0.0, false);
    *mods = whole;
    cut(mods, NAME_LEAST, true);
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

/// Block SIGUSR1 for this thread and every thread started after it; returns the set to sigwait on.
fn block_usr1() -> libc::sigset_t {
    // SAFETY: plain signal-mask setup on a zeroed sigset_t, before other threads exist.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn power_events() {
        assert!(is_event(b"change@/devices/LNXSYSTM:00/ACPI0003:00/power_supply/ADP1\0ACTION=change\0SUBSYSTEM=power_supply\0POWER_SUPPLY_ONLINE=1\0", b"power_supply"));
        assert!(!is_event(b"add@/devices/usb1\0ACTION=add\0SUBSYSTEM=usb\0", b"power_supply"));
        assert!(is_event(b"change@/x\0SUBSYSTEM=backlight\0", b"backlight"));
    }

    #[test]
    fn newer_modules_all_join_the_right() {
        let mut cfg = Config::default();
        cfg.bar.left = vec!["logo".into()];
        cfg.bar.center = vec!["workspaces".into()];
        cfg.bar.right = vec!["theme".into(), "volume".into(), "wifi".into(), "clock".into()];
        let r = with_newer_modules(&cfg, &cfg.bar.right);
        assert_eq!(r, vec!["theme", "keyboard", "packages", "updates", "tray", "drives", "volume", "wifi", "clock"]);
        // other sections are left alone (and an empty workspace with the focus is noticed)
        let ws = |win: bool| serde_json::json!({"nodes":[{"type":"workspace","focused":true,"nodes": if win { serde_json::json!([{"type":"con","window":7,"nodes":[]}]) } else { serde_json::json!([]) }}]});
        assert!(focused_workspace_is_empty(&ws(false)));
        assert!(!focused_workspace_is_empty(&ws(true)));
        assert_eq!(with_newer_modules(&cfg, &cfg.bar.center), vec!["workspaces"]);
        // placed by hand (here: the tray on the left): not added again
        cfg.bar.left.push("tray".into());
        assert!(!with_newer_modules(&cfg, &cfg.bar.right).contains(&"tray".to_string()));
    }

    pub(crate) fn test_bar(cfg: Config, w: u16) -> Bar {
        let f = Font::new(&cfg.font);
        Bar {
            xc: Arc::new(Xc::connect().unwrap()),
            win: 0,
            gc: 0,
            w,
            h: cfg.bar.height,
            size: (x::px(w as f64) as u16, cfg.bar_px() as u16),
            pal: cfg.palette(),
            bold: f.bold(),
            icon: f.sized(1.2),
            logo: f.sized(1.5),
            dhivehi: dhivehi(cfg.font_parts().1),
            font: f,
            label: label::Label::new(&cfg),
            cfg,
            hits: vec![],
            mon_x: 0,
            bar_y: 0,
            output: None,
            depth: 24,
            opacity: 1.0,
            composited: false,
            spans: vec![],
            hover: None,
            hover_hit: None,
            open: None,
            main: false,
            places: [0; 5],
            dnd: None,
            title: Default::default(),
            scroll_due: false,
        }
    }

    #[test]
    fn the_left_side_gives_way_in_order() {
        use now::{Thing, What};
        // 7 px a letter, as on the bar: buttons and their title, a name, a figure and its words
        let letters = |t: &str| 7.0 * t.chars().count() as f64;
        let width = |l: &Look| match l {
            Look::Media { room, skip } => (if *skip { 85.0 } else { 39.0 }) + if *room > 0.0 { 10.0 + room.min(280.0) } else { 0.0 },
            Look::Context { name, .. } => letters(name),
            Look::Now(t, _) => letters(&t.value) + letters(&words(t)),
            _ => 0.0,
        };
        // the class, the words, the title's room, all three buttons, and whether it's enough
        let after = |over: f64, thing: Thing| {
            let name = Look::Context { icon: String::new(), color: Config::default().palette().text, name: "Foundational Mathematics 1".into(), quiet: String::new() };
            let mut mods = vec![(name, None), (Look::Now(thing, vec![]), None), (Look::Media { room: f64::MAX, skip: true }, None)];
            let was: f64 = mods.iter().map(|m| width(&m.0)).sum();
            squeeze(&mut mods, over, (280.0, 84.0), width);
            let enough = was - mods.iter().map(|m| width(&m.0)).sum::<f64>() >= over - 0.1;
            match &mods[..] {
                [(Look::Context { name, .. }, _), (Look::Now(t, _), _), (Look::Media { room, skip }, _)] => (name.clone(), words(t), room.min(280.0).round(), *skip, enough),
                _ => unreachable!(),
            }
        };
        let is = |name: &str, words: &str, title: f64, skip: bool, enough: bool| (name.to_string(), words.to_string(), title, skip, enough);
        let timer = |over| after(over, Thing { value: "6:13".into(), ..Thing::new(What::Timer, "Wake her up") });
        let class = "Foundational Mathematics 1";
        // the title gets shorter, then previous and next go (and it gets that room)
        assert_eq!(timer(100.0), is(class, "Wake her up", 180.0, true, true));
        assert_eq!(timer(196.0), is(class, "Wake her up", 84.0, true, true));
        assert_eq!(timer(197.0), is(class, "Wake her up", 129.0, false, true));
        assert_eq!(timer(242.0), is(class, "Wake her up", 84.0, false, true));
        // names, a letter at a time, then the timer's words, and at last the title
        assert_eq!(timer(249.0), is("Foundational Mathematics…", "Wake her up", 84.0, false, true));
        assert_eq!(timer(340.0), is("Foundationa…", "Wake her up", 84.0, false, true));
        assert_eq!(timer(341.0), is("Foundational Mathemat…", "", 84.0, false, true));
        assert_eq!(timer(418.0), is("Foundational Mathematics…", "", 0.0, false, true));
        // as short as it gets, and it says when that wasn't enough by staying too long
        assert_eq!(timer(900.0), is("Foundationa…", "", 0.0, false, false));

        // a long reminder gives way before the title: first its ending, once it rang
        let long = "Remind me to so do that and that and that";
        let rang = |over| after(over, Thing { tail: ": time is up".into(), ..Thing::new(What::Rang, long) });
        assert_eq!(rang(5.0), is(class, long, 280.0, true, true));
        assert_eq!(rang(84.0 + 17.0 * 7.0), is(class, "Remind me to so do that…", 280.0, true, true));
        assert_eq!(rang(84.0 + 17.0 * 7.0 + 50.0), is(class, "Remind me to so do that…", 230.0, true, true));
        // when it's due is never cut
        assert_eq!(after(900.0, Thing { tail: " in 5 min".into(), ..Thing::new(What::Soon, long) }), is("Foundationa…", "Remind me t… in 5 min", 0.0, false, false));
    }

    /// DUSK_BAR_PNG=dir cargo test -p dusk-bar bar_picture: the whole bar on two screens
    #[test]
    fn bar_picture() {
        let Ok(out) = std::env::var("DUSK_BAR_PNG") else { return };
        use now::{Thing, What};
        let thing = |what, text: &str, value: &str, percent| Thing { value: value.into(), percent, ..Thing::new(what, text) };
        let session = |name: &str| CtxShow::Running(icons::SCHOOL.into(), format!("College › {name} · 42 min"));
        let timer = thing(What::Timer, "Wake her up", "6:13", Some(45));
        let more = [thing(What::Transfer, "3 photos", "62%", Some(62)), thing(What::Pkg, "obs-studio", "42%", Some(42)), thing(What::Paused, "Focus", "9:00", Some(30))];
        let rang = |text: &str| Thing { snooze: Some(1), tail: ": time is up".into(), ..thing(What::Rang, text, "", None) };
        let song = |label: &str| Some(Media { playing: true, label: label.into() });
        let long = "Ghibli Music Ensemble - Tranquil Melodies";
        // weak, fair, strong, not connected, off
        let wifi = |i: usize| WifiStatus { enabled: i % 5 != 4, ssid: (i % 5 < 3).then(|| "Home".into()), signal: [35, 47, 73, 0, 0][i % 5], wired: false };
        let all = [
            (CtxShow::Next("Writing 7:30 PM".into(), false), vec![], None),
            (CtxShow::Idle, vec![], song("Nujabes - Feather")),
            (session("Foundational Mathematics 1"), vec![timer.clone()], song(long)),
            (session("Foundational Mathematics 1"), [&[timer.clone()], &more[..2]].concat(), song(long)),
            (session("Foundational Mathematics 1"), [&[rang("Wake her up")], &more[..2]].concat(), song(long)),
            // the title used to go in these
            (session("Foundational Mathematics 1"), vec![rang("Remind me to so do that and that and that"), Thing { more: 1, ..thing(What::Timer, "Tea", "19:34", Some(25)) }], song(long)),
            (session("Foundational Mathematics 1"), vec![Thing { more: 1, ..thing(What::Timer, "Remind me to so do that and that and that", "0:52", Some(10)) }], song(long)),
            (session("Foundational Mathematics 1"), vec![Thing { more: 2, ..rang("Remind ma asap") }], song(long)),
            (session("Introduction to Academic Writing"), [&[rang("Submit the statistics assignment")], &more[..]].concat(), song(long)),
        ];
        for (theme, w) in [("manhattan", 1920u16), ("manhattan", 1366), ("mocha", 1920), ("mocha", 1366)] {
            let mut cfg = Config::load();
            cfg.theme = theme.into();
            let mut bar = test_bar(cfg, w);
            let step = bar.h as f64 + 12.0;
            let page = x::new_surface(w, (step * all.len() as f64) as u16);
            let cr = cairo::Context::new(&page).unwrap();
            for (i, (ctx, plans, media)) in all.clone().into_iter().enumerate() {
                let ws = |name: &str, focused| Workspace { num: 0, name: name.into(), visible: focused, focused, urgent: false, output: String::new(), rect: Default::default() };
                let st = State {
                    ctx,
                    plans,
                    media,
                    ws: (1..=2 + i % 4).map(|n| ws(&n.to_string(), n == 2)).collect(),
                    clock: "08:09 PM".into(),
                    cpu: [5, 42][i % 2],
                    mem: "2.6G".into(),
                    disk: "118G".into(),
                    wifi: Some(wifi(i)),
                    bt: Some((true, None, None)),
                    vol: Some((200, false)),
                    bat: Some(Battery { percent: 100, charging: true }),
                    kb: "us".into(),
                    missed: [0, 2, 14][i % 3],
                    ..State::default()
                };
                bar.open = [None, Some(0), Some(1), Some(2), Some(3), Some(4)][i % 6];
                let surf = bar.compose(&st).unwrap();
                cr.set_source_surface(&surf, 0.0, 0.0).unwrap();
                cr.paint().unwrap();
                cr.translate(0.0, step);
                // nothing on top of anything else (the last one is too much for a small screen),
                // and CPU, memory and disk in the middle
                let mut spans = bar.spans.clone();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                assert!(w < 1920 && i == all.len() - 1 || spans.windows(2).all(|p| p[0].1 <= p[1].0), "{w}: {spans:?}");
                let sys: Vec<&Hit> = bar.hits.iter().filter(|h| matches!(h.action, Action::Picker("monitor cpu" | "monitor memory" | "storage"))).collect();
                if w == 1920 {
                    // pause and part of the title are always there
                    let pause = bar.hits.iter().find(|h| matches!(h.action, Action::Media("play-pause")));
                    assert!(pause.is_none_or(|h| bar.spans.iter().any(|s| s.0 < h.x0 && s.1 >= h.x1 + 90.0)), "{i}: no title");
                    assert!(((sys[0].x0 + sys[sys.len() - 1].x1) / 2.0 - w as f64 / 2.0).abs() <= 1.0);
                    // the popups hear where each group is, in the order of the bar
                    let at = bar.places();
                    assert!(at[0] > 0 && at.windows(2).all(|p| p[0] < p[1]), "{at:?}");
                    assert!(at[2].abs_diff(961) <= 1);
                }
            }
            drop(cr);
            page.write_to_png(&mut std::fs::File::create(format!("{out}/bar-{theme}-{w}.png")).unwrap()).unwrap();
        }
    }

    /// The bar at 130 %: every pixel of its window drawn, everything on it, the last module at the
    /// right edge. In a process of its own: the size is for the whole program.
    #[test]
    fn a_larger_bar() {
        if std::env::var_os("DUSK_LARGER").is_none() {
            let me = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "tests::a_larger_bar"]).env("DUSK_LARGER", "1").output().unwrap();
            assert!(me.status.success(), "{}", String::from_utf8_lossy(&me.stdout));
            return;
        }
        let mut cfg = Config::default();
        (cfg.bar.height, cfg.bar.style, cfg.comfort.size) = (35, "colourful".into(), 130);
        x::comfort(&cfg);
        let mut bar = test_bar(cfg, 1476);
        bar.size.0 = 1920;
        let st = State { cpu: 12, mem: "9.4G".into(), mem_pct: 60, disk: "134G".into(), disk_pct: 30, clock: "06:54 PM".into(), missed: 2, ..State::default() };
        let surf = bar.compose(&st).unwrap();
        assert_eq!((surf.width(), surf.height()), (1920, 46));
        let end = bar.spans.iter().map(|s| s.1).fold(0.0, f64::max);
        assert!(((end + GAP) * 1.3 - 1920.0).abs() < 1.0, "{end}");
        // where the popups go is in pixels
        assert!(bar.places()[groups::TIME] > 1700);
        if let Ok(f) = std::env::var("DUSK_LARGER_PNG") {
            surf.write_to_png(&mut std::fs::File::create(f).unwrap()).unwrap();
        }
    }

    /// Each warning has a sign of its own, not only a colour. The bar as it is when all is well,
    /// then with every warning, in colour and in grey: DUSK_SIGNS_PNG=file cargo test -p dusk-bar signs
    #[test]
    fn warnings_have_signs() {
        let mut cfg = Config::default();
        cfg.bar.style = "colourful".into();
        cfg.bar.center = ["cpu", "mem", "disk"].map(String::from).to_vec();
        cfg.bar.right = ["tray", "updates", "clock"].map(String::from).to_vec();
        let mut bar = test_bar(cfg, 900);
        let app = |status: &str| tray::Item { title: "Chat".into(), status: status.into() };
        let calm = State { tray: vec![app("Active")], updates: (14, false), cpu: 12, mem: "9.4G".into(), mem_pct: 60, disk: "134G".into(), disk_pct: 30, clock: "06:54 PM".into(), missed: 2, ..State::default() };
        let loud = State { tray: vec![app("NeedsAttention")], updates: (14, true), cpu: 97, mem: "14.6G".into(), mem_pct: 93, disk: "4G".into(), disk_pct: 98, clock: "06:54 PM".into(), missed: 2, dnd: true, ..State::default() };
        let signs = |bar: &Bar, st: &State| -> Vec<String> {
            let mut v: Vec<String> = bar.sys_items(st).into_iter().map(|i| i.0).collect();
            for m in ["tray", "updates"] {
                if let Some((Look::Pill { sign, .. }, _)) = bar.look(m, st) {
                    v.push(sign.into());
                }
            }
            v.push(bell(st).into());
            v
        };
        for (a, b) in signs(&bar, &calm).iter().zip(&signs(&bar, &loud)) {
            assert_ne!(a, b);
        }
        // news and nothing to update: the word alone
        assert!(matches!(bar.look("updates", &State { updates: (0, true), ..State::default() }), Some((Look::Pill { text, sign: "news", .. }, _)) if text.is_empty()));
        let page = x::new_surface(900, 3 * 47);
        let cr = cairo::Context::new(&page).unwrap();
        for (i, st) in [&calm, &loud, &loud].into_iter().enumerate() {
            let surf = bar.compose(st).unwrap();
            assert!(bar.spans.iter().all(|s| s.0 >= 0.0 && s.1 <= 900.0));
            cr.set_source_surface(&surf, 0.0, i as f64 * 47.0).unwrap();
            cr.paint().unwrap();
        }
        // the last one without its colours
        cr.set_operator(cairo::Operator::HslColor);
        cr.set_source_rgb(0.5, 0.5, 0.5);
        cr.rectangle(0.0, 94.0, 900.0, 47.0);
        cr.fill().unwrap();
        drop(cr);
        if let Ok(f) = std::env::var("DUSK_SIGNS_PNG") {
            page.write_to_png(&mut std::fs::File::create(f).unwrap()).unwrap();
        }
    }

    /// DUSK_PILL_PNG=file cargo test -p dusk-bar pill_picture
    #[test]
    fn pill_picture() {
        let Ok(out) = std::env::var("DUSK_PILL_PNG") else { return };
        let bar = test_bar(Config::load(), 760);
        let (w, h) = (bar.w, bar.h);
        use now::What;
        let thing = |what, text: &str, value: &str, percent| now::Thing { value: value.into(), percent, ..now::Thing::new(what, text) };
        let tea = thing(What::Timer, "Tea", "4:12", Some(62));
        let rang = now::Thing { snooze: Some(1), tail: ": time is up".into(), ..thing(What::Rang, "Tea", "", None) };
        let all = [
            (CtxShow::Idle, vec![]),
            (CtxShow::Next("Writing 7:30 PM".into(), false), vec![]),
            (CtxShow::Running(icons::NORMAL.into(), "College › Mathematics · 42 min".into()), vec![]),
            (CtxShow::Idle, vec![tea.clone()]),
            (CtxShow::Idle, vec![thing(What::Transfer, "3 photos to Pixel 8", "62%", Some(62))]),
            (CtxShow::Idle, vec![tea.clone(), thing(What::Transfer, "3 photos", "62%", Some(62)), thing(What::Pkg, "obs-studio · downloading", "42%", Some(42)), thing(What::Paused, "Focus", "9:00", Some(30))]),
            (CtxShow::Idle, vec![now::Thing { tail: " in 5 min".into(), ..thing(What::Class, "Academic Writing", "", None) }]),
            (CtxShow::Idle, vec![thing(What::Drop, "Drop to keep", "", None)]),
            (CtxShow::Idle, vec![rang.clone()]),
            (CtxShow::Idle, vec![rang.clone(), tea.clone(), thing(What::Asking, "gimp · answer needed", "", None)]),
            (CtxShow::Running(icons::NORMAL.into(), "College › Mathematics · 42 min".into()), vec![tea.clone()]),
            (CtxShow::Running(icons::NORMAL.into(), "College › Foundational Mathematics 1 · 1 h 5 min".into()), vec![rang, tea, thing(What::Transfer, "3 photos", "62%", Some(62))]),
        ];
        let surf = x::new_surface(w, h * all.len() as u16);
        let cr = cairo::Context::new(&surf).unwrap();
        x::set(&cr, bar.pal.base);
        cr.paint().unwrap();
        for (ctx, things) in all {
            let st = State { ctx, plans: things, ..State::default() };
            let looks = bar.looks("context", &st);
            // a running session stays beside what runs; Normal makes way for it
            if matches!(st.ctx, CtxShow::Running(..)) && !st.plans.is_empty() {
                assert!(matches!(&looks[..], [(Look::Context { .. }, Some(Action::Picker("ctx"))), (Look::Now(..), Some(Action::Picker("now")))]));
            } else {
                assert_eq!(looks.len(), 1);
            }
            let mut x = 10.0;
            for (l, a) in looks {
                let mut hits = vec![];
                bar.paint(&cr, x, &l, a, &st, false, &mut hits);
                // the button is found before the pill under it, and both lie inside what's drawn
                let end = x + bar.width(&cr, &l, &st);
                assert!(hits.iter().all(|h| h.x0 >= x && h.x1 <= end + 0.5));
                if matches!(&l, Look::Now(t, _) if t.snooze.is_some()) {
                    assert!(matches!(hits[0].action, Action::Snooze(1)));
                }
                x = end + GAP;
            }
            cr.translate(0.0, h as f64);
        }
        drop(cr);
        surf.write_to_png(&mut std::fs::File::create(out).unwrap()).unwrap();
    }

    /// DUSK_NAKAIY_PNG=file cargo test -p dusk-bar nakaiy_picture: all 27, on their last day but one
    #[test]
    fn nakaiy_picture() {
        let Ok(out) = std::env::var("DUSK_NAKAIY_PNG") else { return };
        let bar = test_bar(Config::load(), 1100);
        let surf = x::new_surface(bar.w, bar.h * 3);
        let cr = cairo::Context::new(&surf).unwrap();
        x::set(&cr, bar.pal.base);
        cr.paint().unwrap();
        let (mut d, st) = (NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(), State::default());
        for i in 0..27 {
            if i % 9 == 0 {
                cr.identity_matrix();
                cr.translate(8.0, bar.h as f64 * (i / 9) as f64);
            }
            let s = nakaiy(d);
            let l = Look::Nakaiy { span: s, day: d, named: true };
            let w = bar.width(&cr, &l, &st);
            assert!((45.0..=110.0).contains(&w), "{}: {w}", NAKAIY[s.i].name);
            bar.paint(&cr, 0.0, &l, None, &st, false, &mut vec![]);
            cr.translate(w + GAP, 0.0);
            d = s.first + chrono::Duration::days(s.len + 8);
        }
        drop(cr);
        surf.write_to_png(&mut std::fs::File::create(out).unwrap()).unwrap();
    }

    #[test]
    fn logo_sits_in_the_middle() {
        let cfg = Config::default();
        let (w, h) = (39, 25);
        let mut surf = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).unwrap();
        {
            let cr = cairo::Context::new(&surf).unwrap();
            let f = Font::new(&cfg.font).sized(1.5);
            f.draw_centered(&cr, &cfg.bar.logo, w as f64 / 2.0, h as f64 / 2.0, cfg.palette().accent);
        }
        let stride = surf.stride() as usize;
        let d = surf.data().unwrap();
        let cols: Vec<i32> = (0..w).filter(|&x| (0..h).any(|y| d[y as usize * stride + x as usize * 4 + 3] > 40)).collect();
        let (left, right) = (cols[0], w - 1 - cols[cols.len() - 1]);
        println!("room: {left} left, {right} right");
        assert!((left - right).abs() <= 2, "{left} left, {right} right");
    }
}
