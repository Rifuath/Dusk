//! Music: a popup with vim keys over mpv, which keeps playing with the popup closed.
//!
//!   dusk-music         open the popup (or close the one that's open)
//!   dusk-music start   go on playing (what the schedule runs)
//!   dusk-music stop    fade out and pause (the schedule, the sleep timer)
//!
//! Every key: `?` in it, or KEYS below.

mod app;
mod art;
mod library;
mod mpv;
mod state;
mod tray;

use art::{Art, BARS, COVER};
use app::{clock, name, App, Flow, Tab, Typing, TABS};
use dusk_core::ui::{self, BtnKind, FieldState, Kit, RowState, BTN, EDGE, FOOT, INSET, ROW, ROW1};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config};
use library::Row;
use mpv::{name_of, Loop, Mpv};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const W: f64 = 780.0;
const H: f64 = 600.0;
/// The list is a popup of its own this wide, at the left; the player is a card right of it.
const LEFT: f64 = 404.0;
const TABS_Y: f64 = ui::TOP;
/// The field in Files; where the other tabs start.
const BODY: f64 = TABS_Y + ui::TABS + 8.0;
const LIST: f64 = BODY + ui::FIELD + 4.0;

/// The player's card, and where what's in it starts and how wide that is.
const CARD: (f64, f64, f64, f64) = (LEFT + 8.0, INSET, W - LEFT - 8.0 - INSET, H - FOOT - INSET * 2.0);
const IN: (f64, f64) = (CARD.0 + 12.0, CARD.2 - 24.0);
const MID: f64 = CARD.0 + CARD.2 / 2.0;
const COVER_Y: f64 = 48.0;
const SEEK_Y: f64 = 378.0;
const BTN_Y: f64 = 434.0;
const VOLUME_Y: f64 = 508.0;

const KEYS: &[ui::Keys] = &[
    ("Playing", &[("Space", "play, pause"), ("n/p", "next, previous"), (",/.", "back, on 5 s"), ("<", "back 30 s"), (">", "on 30 s"), ("-/+", "quieter, louder"), ("[/]", "slower, faster"), ("r", "repeat: all, one, off"), ("b", "repeat a part"), ("z", "shuffle"), ("S", "stop the player")]),
    ("Files and queue", &[("j/k", "down, up"), ("g/G", "first, last"), ("⏎", "play or open"), ("h/l", "up, into a folder"), ("/", "search"), ("a", "add to the queue"), ("J/K", "move in the queue"), ("x", "out of the queue"), ("o", "choose the folder"), ("i", "play an address")]),
    ("Schedule, anywhere", &[("h/l", "earlier, later"), ("H/L", "by a minute"), ("d", "which days"), ("Tab", "next tab"), ("1-3", "that tab"), ("u", "undo"), ("?", "this list"), ("Esc", "back, then close"), ("q", "close")]),
];

const G_MUSIC: &str = "\u{f075a}";
pub(crate) const LOGO: &str = include_str!("../../../assets/music.svg");
const G_FOLDER: &str = "\u{f024b}";
const G_VIDEO: &str = "\u{f0567}";
const G_PLAY: &str = "\u{f040a}";
const G_PAUSE: &str = "\u{f03e4}";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    No,
    Seek,
    /// shuffle, previous, play, next, repeat
    Btn(usize),
    Volume,
    Tab(usize),
    Field,
    Row(usize),
    /// The button of an empty list.
    Empty,
}

/// Where the volume's line starts, how long it is.
const VOLUME: (f64, f64) = (IN.0 + 32.0, IN.1 - 72.0);

fn part_of((x0, w): (f64, f64), x: f64) -> f64 {
    ((x - x0) / w).clamp(0.0, 1.0)
}

fn btn_x(i: usize) -> f64 {
    // previous, play and next in the middle, shuffle and repeat at the sides
    match i {
        0 => IN.0,
        4 => IN.0 + IN.1 - BTN,
        _ => MID - BTN / 2.0 + (i as f64 - 2.0) * (BTN + 8.0),
    }
}

/// Where a tab's list starts, and how high its rows are.
fn rows_at(t: Tab) -> (f64, f64) {
    match t {
        Tab::Files => (LIST, ROW1),
        Tab::Queue => (BODY, ROW1),
        Tab::Schedule => (BODY, ROW),
    }
}

/// An empty list: icon, title, why, the button.
fn empty(a: &App) -> Option<(&'static str, String, &'static str, &'static str)> {
    let t = |i, t: &str, s, b| Some((i, t.to_string(), s, b));
    match a.tab {
        Tab::Files if !a.has_mpv => t(ui::G_ALERT, "mpv isn't installed", "It's what plays the music. Install mpv and mpv-mpris", "Open Packages"),
        Tab::Files if a.s.folder.is_none() => t(G_FOLDER, "Where's your music?", "Its songs and videos show here, with the folders in it", "Choose a folder"),
        Tab::Files if !a.rows.is_empty() => None,
        Tab::Files if a.scanning.is_some() => t(G_FOLDER, "Looking for music…", "", ""),
        Tab::Files if a.query.is_empty() => t(G_MUSIC, "No music in this folder", "Nor in the folders in it", "Choose a folder"),
        Tab::Files => Some((ui::G_SEARCH, format!("Nothing called “{}”", a.query), "It looks at the names of files and folders", "")),
        Tab::Queue if a.now.queue.is_empty() => t(G_MUSIC, "Nothing in the queue", "Play a song, or add one with a", ""),
        _ => None,
    }
}

fn hit(a: &App, px: f64, py: f64) -> Hit {
    let on = |x: f64, w: f64| (x - 6.0..=x + w + 6.0).contains(&px);
    if (SEEK_Y - 20.0..SEEK_Y + 20.0).contains(&py) && on(IN.0, IN.1) {
        return Hit::Seek;
    }
    if (VOLUME_Y - 10.0..VOLUME_Y + 10.0).contains(&py) && on(VOLUME.0, VOLUME.1) {
        return Hit::Volume;
    }
    if px >= LEFT {
        return (0..5).filter(|_| (BTN_Y..BTN_Y + BTN).contains(&py)).find(|i| (btn_x(*i)..btn_x(*i) + BTN).contains(&px)).map_or(Hit::No, Hit::Btn);
    }
    if let Some(i) = Kit::tab_at(EDGE, TABS_Y, LEFT - EDGE * 2.0, 3, px, py) {
        return Hit::Tab(i);
    }
    if let Some((.., b)) = empty(a) {
        let r = Kit::empty_btn(LEFT, (LIST + H - FOOT) / 2.0);
        if !b.is_empty() && (r.0..r.0 + r.2).contains(&px) && (r.1..r.1 + r.3).contains(&py) {
            return Hit::Empty;
        }
    }
    if a.tab == Tab::Files && (BODY..BODY + ui::FIELD).contains(&py) {
        return Hit::Field;
    }
    let (y0, h) = rows_at(a.tab);
    if py >= y0 && (INSET..LEFT - INSET).contains(&px) {
        let i = ((py - y0) / h) as usize;
        let n = a.top[a.tab as usize] + i;
        if i < a.fits() && n < a.len() {
            return Hit::Row(n);
        }
    }
    Hit::No
}

/// The card at the right: the cover, what it is, the wave, the buttons, the volume.
fn player(a: &App, k: &Kit, art: &Art, hov: Hit, cr: &cairo::Context) -> Res<()> {
    let p = &k.p;
    let n = &a.now;
    let playing = !n.path.is_empty();
    k.card(cr, CARD.0, CARD.1, CARD.2, CARD.3);

    let side = COVER as f64;
    let x = MID - side / 2.0;
    if let Some(c) = &art.cover {
        cr.set_source_surface(c, x, COVER_Y)?;
        x::rounded(cr, x, COVER_Y, side, side, ui::RADIUS);
        cr.fill()?;
        // a hairline, so a dark cover doesn't melt into the card
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.1);
        cr.set_line_width(1.0);
        x::rounded(cr, x + 0.5, COVER_Y + 0.5, side - 1.0, side - 1.0, ui::RADIUS - 0.5);
        cr.stroke()?;
    } else {
        fill_rounded(cr, x, COVER_Y, side, side, ui::RADIUS, p.surface0);
        k.hero.draw_centered(cr, if library::is_video(Path::new(&n.path)) { G_VIDEO } else { G_MUSIC }, MID, COVER_Y + side / 2.0, k.quiet);
    }
    let middle = |f: &x::Font, t: &str, cy: f64, c| {
        let w = f.measure(cr, t).0.min(IN.1);
        f.draw_clipped(cr, t, MID - w / 2.0, cy, IN.1, c);
    };
    let (by, from) = if !playing { ("Choose a song, or go on with Space", "") } else if n.artist.is_empty() { (n.album.as_str(), "") } else { (n.artist.as_str(), n.album.as_str()) };
    // fewer lines stay in the middle between the cover and the wave
    let y = 280.0 + [by, from].iter().filter(|t| t.is_empty()).count() as f64 * 10.0;
    middle(&k.t, if playing { &n.title } else { "Nothing playing" }, y, p.text);
    middle(&k.f, by, y + 22.0, p.subtext1);
    middle(&k.s, from, y + 42.0, k.quiet);

    let at = if n.long > 0.0 { n.at / n.long } else { 0.0 };
    if art.wave.is_empty() || n.long <= 0.0 {
        k.level(cr, IN.0, SEEK_Y, IN.1, at, p.accent, n.long > 0.0);
    } else {
        let step = IN.1 / BARS as f64;
        for (i, v) in art.wave.iter().enumerate() {
            let h = (*v as f64 / 255.0 * 40.0).max(2.0);
            let on = (i as f64 + 0.5) / BARS as f64 <= at;
            fill_rounded(cr, IN.0 + i as f64 * step + 1.0, SEEK_Y - h / 2.0, 2.0, h, 1.0, if on { p.accent } else { p.overlay0 });
        }
        fill_rounded(cr, IN.0 + (IN.1 * at.clamp(0.0, 1.0)).round() - 1.0, SEEK_Y - 22.0, 2.0, 44.0, 1.0, p.text);
    }
    if n.long > 0.0 {
        for t in [n.part.0, n.part.1].into_iter().flatten() {
            fill_rounded(cr, IN.0 + IN.1 * (t / n.long).clamp(0.0, 1.0) - 1.0, SEEK_Y - 20.0, 2.0, 40.0, 1.0, p.peach);
        }
    }
    if playing {
        k.s.draw(cr, &clock(n.at), IN.0, SEEK_Y + 32.0, k.quiet);
        k.right(cr, &if n.long <= 0.0 { "live".into() } else { clock(n.long) }, IN.0 + IN.1, SEEK_Y + 32.0, k.quiet);
    }

    let repeat = match a.s.repeat {
        Loop::Off => "\u{f0457}",
        Loop::All => "\u{f0456}",
        Loop::One => "\u{f0458}",
    };
    let icons = [if a.s.shuffle { "\u{f049d}" } else { "\u{f049e}" }, "\u{f04ae}", if playing && !n.paused { G_PAUSE } else { G_PLAY }, "\u{f04ad}", repeat];
    let on = [a.s.shuffle, false, false, false, a.s.repeat != Loop::Off];
    // one accent button: an empty list's own (Choose a folder) comes first
    let main = playing || empty(a).is_none_or(|e| e.3.is_empty());
    for (i, icon) in icons.into_iter().enumerate() {
        let (x, h) = (btn_x(i), hov == Hit::Btn(i));
        let (bg, fg) = match i {
            2 if main => (if h { p.accent.mix(p.text, 0.15) } else { p.accent }, p.crust),
            _ if on[i] => (p.accent.mix(p.base, 0.74), p.accent),
            1 | 3 if !playing => (p.surface0, k.quiet),
            1..=3 => (if h { p.surface1 } else { p.surface0 }, p.text),
            _ => (if h { p.surface1 } else { p.surface0 }, k.quiet_lit),
        };
        fill_rounded(cr, x, BTN_Y, BTN, BTN, 8.0, bg);
        // (the triangle is heavy at its left: 1 px on looks centred)
        let nudge = if icon == G_PLAY { 1.0 } else { 0.0 };
        k.ih.draw_centered(cr, icon, x + BTN / 2.0 + nudge, BTN_Y + BTN / 2.0, fg);
    }
    let vol = if a.player.is_some() { n.volume } else { 100.0 };
    k.i.draw_centered(cr, if vol < 1.0 { "\u{f0581}" } else { "\u{f057e}" }, IN.0 + 9.0, VOLUME_Y, k.quiet);
    k.level(cr, VOLUME.0, VOLUME_Y, VOLUME.1, vol / 100.0, p.accent, a.player.is_some());
    k.right(cr, &format!("{vol:.0}"), IN.0 + IN.1, VOLUME_Y, k.quiet);
    Ok(())
}

fn draw(a: &App, k: &Kit, art: &Art, hov: Hit) -> Res<cairo::ImageSurface> {
    let surf = x::new_surface(W as u16, H as u16);
    let cr = &cairo::Context::new(&surf)?;
    let p = &k.p;
    let n = &a.now;
    let playing = !n.path.is_empty();
    k.frame(cr, W, H);

    // how it's going
    let mut sub: Vec<String> = vec![];
    if playing {
        sub.push(if n.paused { "Paused" } else { "Playing" }.into());
    }
    if let Some(t) = a.s.sleep {
        sub.push(format!("until {}", t.format("%H:%M")));
    }
    if playing && n.speed != 1.0 {
        sub.push(format!("{}×", n.speed));
    }
    match n.part {
        (Some(s), Some(e)) => sub.push(format!("repeats {} to {}", clock(s), clock(e))),
        (Some(s), None) => sub.push(format!("repeats from {}", clock(s))),
        _ => {}
    }
    let sub = if a.opening.is_some() { "Opening…".into() } else if sub.is_empty() { "Your files, radio and videos".into() } else { ui::capital(&sub.join(" · ")) };
    let right = n.pos.filter(|_| playing && n.queue.len() > 1).map(|i| format!("{} of {}", i + 1, n.queue.len())).unwrap_or_default();
    dusk_core::icons::draw_logo(cr, LOGO, 40.0, 38.0, 36);
    k.head_text(cr, LEFT, "Music", &sub, &right);
    player(a, k, art, hov, cr)?;

    let count = |n: usize| if n == 0 { String::new() } else { n.to_string() };
    let planned = [a.s.sleep.is_some(), a.s.start.on, a.s.stop.on].iter().filter(|b| **b).count();
    let tab = if let Hit::Tab(i) = hov { Some(i) } else { None };
    k.tabs(cr, EDGE, TABS_Y, LEFT - EDGE * 2.0, &[("Files", count(a.all.len())), ("Queue", count(n.queue.len())), ("Schedule", count(planned))], a.tab as usize, tab);

    let nothing = empty(a);
    if a.tab == Tab::Files {
        let (icon, text, hint, st) = match a.typing {
            Some(Typing::Address) => ("\u{f0337}", a.address.as_str(), "An address: https://…, then Enter", FieldState::Typing),
            Some(Typing::Search) => (ui::G_SEARCH, a.query.as_str(), "Search every folder", FieldState::Typing),
            None => (ui::G_SEARCH, a.query.as_str(), "", FieldState::Rest),
        };
        // at rest it says where you are
        let root = a.s.folder.as_deref().unwrap_or(Path::new(""));
        let here = match a.dir.strip_prefix(root) {
            Ok(d) if !d.as_os_str().is_empty() => format!("{} › {}", name(root), d.to_string_lossy().replace('/', " › ")),
            _ => name(root),
        };
        k.field(cr, EDGE, BODY, LEFT - EDGE * 2.0, icon, text, if hint.is_empty() { &here } else { hint }, st);
    }
    let (y0, rh) = rows_at(a.tab);
    if let Some((icon, title, sub, btn)) = &nothing {
        let cy = (LIST + H - FOOT) / 2.0;
        k.empty(cr, LEFT, cy, icon, title, sub);
        if !btn.is_empty() {
            k.btn(cr, Kit::empty_btn(LEFT, cy), btn, BtnKind::Main, hov == Hit::Empty, false);
        }
    } else {
        let top = a.top[a.tab as usize];
        for i in top..(top + a.fits()).min(a.len()) {
            let y = y0 + (i - top) as f64 * rh;
            let cy = y + rh / 2.0;
            let st = RowState::of(i == a.at(), hov == Hit::Row(i));
            let bg = k.row(cr, INSET, y, LEFT - INSET * 2.0, rh, st);
            if a.tab == Tab::Schedule {
                let (title, sub, time, on) = a.plan(i);
                k.circle(cr, (36.0, cy, 16.0), ["\u{f0594}", G_PLAY, "\u{f04db}"][i], p.accent, bg);
                k.switch(cr, LEFT - EDGE - 36.0, cy - 10.0, on);
                let tw = k.b.measure(cr, &time).0;
                k.b.draw(cr, &time, LEFT - EDGE - 48.0 - tw, cy, if on { p.text } else { k.quiet_on(st) });
                k.two(cr, 64.0, cy, LEFT - EDGE - 60.0 - tw - 64.0, title, &sub, st);
                continue;
            }
            let (icon, title, right, current) = match a.tab {
                Tab::Files => match &a.rows[i] {
                    Row::Dir(d, n) => (G_FOLDER, name(d), n.to_string(), false),
                    Row::File(f) => {
                        let right = if a.query.is_empty() { dusk_core::filekind::ext(&name(f)) } else { f.parent().map(name).unwrap_or_default() };
                        (if library::is_video(f) { G_VIDEO } else { G_MUSIC }, name_of(&f.to_string_lossy()), right, f.as_path() == Path::new(&n.path))
                    }
                },
                _ => {
                    let f = &n.queue[i];
                    let now = n.pos == Some(i);
                    let from = Path::new(f).parent().filter(|_| !f.contains("://")).map(name).unwrap_or_default();
                    (if library::is_video(Path::new(f)) { G_VIDEO } else { G_MUSIC }, if now && !n.title.is_empty() { n.title.clone() } else { name_of(f) }, from, now)
                }
            };
            let icon = if current { if n.paused { G_PAUSE } else { G_PLAY } } else { icon };
            k.i.draw_centered(cr, icon, 30.0, cy, if current || st.lit() { p.accent } else { k.quiet });
            let rw = k.s.measure(cr, &right).0.min(110.0);
            k.s.draw_clipped(cr, &right, LEFT - EDGE - rw, cy, rw, k.quiet_on(st));
            k.one(cr, 48.0, cy, LEFT - EDGE - rw - 12.0 - 48.0, &title, st);
        }
        k.scroll(cr, LEFT, y0, rh * a.fits() as f64, top, a.fits(), a.len());
    }
    if a.tab == Tab::Schedule {
        for (i, l) in ["It works with this closed. A laptop that's asleep", "doesn't wake up for it."].iter().enumerate() {
            k.s.draw(cr, l, EDGE, BODY + ROW * 3.0 + 20.0 + i as f64 * 17.0, k.quiet);
        }
    }

    let will = a.will();
    let space = if playing && !n.paused { "pause" } else { "play" };
    match (&a.note, a.typing) {
        (Some((t, bad)), _) => k.foot(cr, W, H, t, if *bad { p.red } else { p.accent }, if t.starts_with("Took out") { &[("u", "undo"), ("?", "")] } else { &[("?", "all keys")] }),
        (_, Some(Typing::Search)) => k.foot_mode(cr, W, H, ("SEARCH", p.green), &will, &[("⏎", "play"), ("Esc", "back")]),
        (_, Some(_)) => k.foot_mode(cr, W, H, ("ADDRESS", p.green), "Music, radio or the sound of a video", &[("⏎", "play"), ("Esc", "back")]),
        _ => {
            let keys: &[(&str, &str)] = match a.tab {
                Tab::Files if nothing.is_some() => &[("i", "address"), ("o", "folder"), ("?", "all keys")],
                Tab::Files => &[("Space", space), ("a", "queue"), ("i", "address"), ("?", "keys")],
                Tab::Queue => &[("x", "take out"), ("J/K", "move"), ("?", "keys")],
                Tab::Schedule => &[("h/l", "time"), ("d", "days"), ("?", "all keys")],
            };
            k.foot(cr, W, H, &will, p.accent, keys);
        }
    }
    Ok(surf)
}

/// Close the popup that's open. True: there was one.
fn close_open() -> bool {
    let f = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join("dusk-music.pid");
    if let Some(pid) = std::fs::read_to_string(&f).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
        let ours = std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-music");
        if ours && pid != std::process::id() {
            let _ = std::fs::remove_file(&f);
            return sys::run_ok("kill", &[&pid.to_string()]);
        }
    }
    let _ = std::fs::write(&f, std::process::id().to_string());
    false
}

fn popup() -> Res<()> {
    if close_open() {
        return Ok(());
    }
    let k = Kit::new(&Config::load());
    let xc = Xc::connect()?;
    let mut a = App::new(state::State::load(), Mpv::running(), mpv::installed());
    let mon = xc.primary_monitor();
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + ((mon.h as f64 - H) / 2.4).max(0.0) as i16, w: W as u16, h: H as u16 };
    let (win, gc) = xc.popup(rect, "dusk music")?;
    let keymap = Keymap::load(&xc)?;
    let mut hov = Hit::No;
    let mut art = Art::default();
    art.follow(&a.now.path);
    let mut asked = Instant::now();
    let fd = std::os::fd::AsRawFd::as_raw_fd(xc.conn.stream());
    loop {
        xc.put_surface(win, gc, &draw(&a, &k, &art, hov)?, 0, 0)?;
        xc.conn.flush()?;
        // the next thing that happens; while it plays, the time moves on twice a second
        let ev = loop {
            if let Some(e) = xc.conn.poll_for_event()? {
                break Some(e);
            }
            if let Some(files) = a.scanning.as_ref().and_then(|rx| rx.try_recv().ok()) {
                a.scanned(files);
                break None;
            }
            if art.follow(&a.now.path) {
                break None;
            }
            if a.dirty.is_some_and(|t| t.elapsed() > Duration::from_millis(600)) {
                a.apply();
                break None;
            }
            if asked.elapsed() >= Duration::from_millis(500) {
                asked = Instant::now();
                let before = format!("{:?}{:?}{:?}", a.now, a.note, a.s.sleep);
                // (it may have been started from outside: the schedule)
                a.player = a.player.take().or_else(Mpv::running);
                a.refresh();
                a.s.forget_past(state::now());
                if before != format!("{:?}{:?}{:?}", a.now, a.note, a.s.sleep) {
                    break None;
                }
            }
            let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: one pollfd that lives through the call.
            unsafe { libc::poll(&mut pfd, 1, if a.scanning.is_some() { 30 } else { 250 }) };
        };
        let Some(ev) = ev.and_then(|e| k.event(&xc, &keymap, e)) else { continue };
        let flow = match ev {
            Event::KeyPress(e) => {
                let (c, ctrl) = keymap.lookup(e.detail, e.state);
                a.key(c, ctrl)
            }
            Event::MotionNotify(e) => {
                hov = hit(&a, e.event_x as f64, e.event_y as f64);
                Flow::Stay
            }
            Event::ButtonPress(e) => {
                let (px, py) = (e.event_x as f64, e.event_y as f64);
                if !(0.0..W).contains(&px) || !(0.0..H).contains(&py) {
                    if e.detail == 1 { Flow::Close } else { Flow::Stay }
                } else {
                    click(&mut a, e.detail, px, py)
                }
            }
            _ => Flow::Stay,
        };
        match flow {
            Flow::Stay => {}
            Flow::Close => break,
            Flow::Help => k.open_help(&xc, win, "Music", KEYS)?,
            Flow::Packages => {
                sys::spawn("dusk-pick packages");
                break;
            }
            Flow::Folder => {
                // Dusk's own folder picker, which needs the keyboard meanwhile
                xc.ungrab()?;
                let start = a.s.folder.clone().unwrap_or_else(dusk_core::config::home);
                let got = sys::output("dusk-pick", &["zenity", "--file-selection", "--directory", "--title", "Choose your music folder", "--filename", &format!("{}/", start.display())]);
                for _ in 0..50 {
                    if xc.try_grab(win)? {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                if Path::new(&got).is_dir() {
                    a.set_folder(got.into());
                }
            }
        }
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    a.apply();
    if let Some((t, true)) = a.note {
        sys::run_ok("notify-send", &["-a", "Music", "-h", dusk_core::volume::ERROR_HINT, "Music", &t]);
    }
    Ok(())
}

fn click(a: &mut App, button: u8, px: f64, py: f64) -> Flow {
    let h = hit(a, px, py);
    let key = |a: &mut App, c: char| {
        a.typing = None;
        a.key(x::Key::Char(c), false)
    };
    match (button, h) {
        (1, Hit::Seek) => a.seek_to(part_of(IN, px)),
        (1, Hit::Volume) => a.volume(part_of(VOLUME, px) * 100.0),
        (1, Hit::Btn(i)) => return key(a, ['z', 'p', ' ', 'n', 'r'][i]),
        (1, Hit::Tab(i)) => a.show(TABS[i]),
        (1, Hit::Field) => return key(a, '/'),
        (1, Hit::Empty) => return a.enter(),
        (1, Hit::Row(i)) => {
            a.typing = None;
            a.note = None;
            a.sel[a.tab as usize] = i;
            return a.enter();
        }
        // the wheel turns what it's on; a right click goes up a folder
        (4 | 5, Hit::Seek) => return key(a, if button == 4 { '.' } else { ',' }),
        (4 | 5, Hit::Volume) => return key(a, if button == 4 { '+' } else { '-' }),
        (4 | 5, Hit::Row(i)) if a.tab == Tab::Schedule => {
            a.sel[2] = i;
            a.adjust(if button == 4 { 10 } else { -10 });
        }
        (4 | 5, _) => a.scroll(if button == 4 { -3 } else { 3 }),
        (3, _) if a.tab == Tab::Files => return key(a, 'h'),
        _ => {}
    }
    Flow::Stay
}

/// Go on playing: what the schedule does in the morning.
fn start() -> mpv::Res<()> {
    let s = state::State::load();
    let mut m = Mpv::start()?;
    if !m.now()?.path.is_empty() {
        return m.set("pause", false);
    }
    let f = state::queue_file();
    if !f.exists() {
        let all = s.folder.as_deref().map(library::scan).unwrap_or_default();
        if all.is_empty() {
            return Err("There's no music to play: choose a folder in Music first".into());
        }
        let text: String = all.iter().map(|p| format!("{}\n", p.display())).collect();
        std::fs::write(&f, format!("#EXTM3U\n{text}")).map_err(|e| e.to_string())?;
    }
    m.play(&f, &s.last, s.shuffle, s.repeat)
}

/// The arguments that are files (paths or file:// URIs), as paths.
fn files(args: impl Iterator<Item = String>) -> impl Iterator<Item = std::path::PathBuf> {
    args.map(|a| std::path::PathBuf::from(a.strip_prefix("file://").map_or(a.clone(), |p| dusk_core::sys::percent_decode(p)))).filter(|p| p.is_file()).filter_map(|p| p.canonicalize().ok())
}

fn play_files() -> mpv::Res<()> {
    let s = state::State::load();
    let all: Vec<_> = files(std::env::args().skip(1)).collect();
    let text: String = all.iter().map(|p| format!("{}\n", p.display())).collect();
    let f = state::queue_file();
    std::fs::write(&f, format!("#EXTM3U\n{text}")).map_err(|e| e.to_string())?;
    Mpv::start()?.play(&f, &all[0].to_string_lossy(), false, s.repeat)
}

fn main() {
    let r = match std::env::args().nth(1).as_deref() {
        None => popup().map_err(|e| e.to_string()),
        Some("start") => start(),
        // (what the player's service runs)
        Some("player") => tray::player(std::env::args().skip(2)),
        Some("stop") => Mpv::running().map_or(Ok(()), |mut m| m.fade_out(Duration::from_secs(8))),
        // files from a file manager or Default apps: they become the queue, played now
        Some(_) if files(std::env::args().skip(1)).next().is_some() => play_files(),
        Some("--version" | "-V") => {
            println!("dusk-music {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            println!("dusk-music [FILE… | start | stop | --version]");
            Ok(())
        }
    };
    if let Err(e) = r {
        eprintln!("dusk-music: {e}");
        sys::run_ok("notify-send", &["-a", "Music", "-h", dusk_core::volume::ERROR_HINT, "Music", &e]);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dusk_core::x::Key;

    #[test]
    fn files_to_play() {
        let d = std::env::temp_dir().join(format!("dusk-music-args-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a b.mp3"), "").unwrap();
        let uri = format!("file://{}/a%20b.mp3", d.display());
        let got: Vec<_> = files([uri, "start".into(), d.join("a b.mp3").display().to_string(), d.display().to_string()].into_iter()).collect();
        assert_eq!(got, vec![d.join("a b.mp3").canonicalize().unwrap(); 2], "a folder and a word aren't files");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_mouse_finds_things() {
        let mut a = app::tests::app();
        assert_eq!(hit(&a, btn_x(2) + 5.0, BTN_Y + 5.0), Hit::Btn(2));
        assert_eq!(hit(&a, 100.0, LIST + 2.5 * ROW1), Hit::Row(2));
        assert_eq!(hit(&a, 100.0, LIST + 5.5 * ROW1), Hit::No);
        assert_eq!(hit(&a, 100.0, BODY + 5.0), Hit::Field);
        // the player's side has no rows, tabs or field
        assert_eq!(hit(&a, MID, SEEK_Y), Hit::Seek);
        assert!((0..H as i32).all(|y| !matches!(hit(&a, W - 30.0, y as f64), Hit::Row(_) | Hit::Tab(_) | Hit::Field)));
        assert_eq!(click(&mut a, 1, 100.0, LIST + 4.5 * ROW1), Flow::Stay);
        assert_eq!(a.now.title, "Weightless");
        click(&mut a, 1, VOLUME.0 + VOLUME.1 / 2.0, VOLUME_Y);
        assert_eq!(a.now.volume, 50.0);
        a.s.folder = None;
        a.rows.clear();
        let r = Kit::empty_btn(LEFT, (LIST + H - FOOT) / 2.0);
        assert_eq!(click(&mut a, 1, r.0 + 5.0, r.1 + 5.0), Flow::Folder);
    }

    /// DUSK_MUSIC_PNG=dir cargo test -p dusk-music pictures
    #[test]
    fn pictures() {
        let Some(out) = std::env::var_os("DUSK_MUSIC_PNG").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&out).unwrap();
        let k = Kit::new(&Config::load());
        let mut art = Art::default();
        let save = |a: &App, art: &Art, hov: Hit, f: &str| draw(a, &k, art, hov).unwrap().write_to_png(&mut std::fs::File::create(out.join(f)).unwrap()).unwrap();
        let mut a = app::tests::app();
        save(&a, &art, Hit::No, "1-rest.png");
        a.key(Key::Char('G'), false);
        a.key(Key::Enter, false);
        a.key(Key::Char('r'), false);
        a.note = None;
        (a.now.artist, a.now.album, a.now.at, a.now.long) = ("Marconi Union".into(), "Ambient Transmissions".into(), 187.0, 488.0);
        a.now.part = (Some(150.0), Some(260.0));
        // DUSK_MUSIC_TRACK=file: its cover and wave
        if let Ok(t) = std::env::var("DUSK_MUSIC_TRACK") {
            art.follow(&t);
            while art.wave.is_empty() {
                std::thread::sleep(Duration::from_millis(50));
                art.follow(&t);
            }
        }
        save(&a, &art, Hit::Row(2), "2-files.png");
        let album = std::mem::take(&mut a.now.album);
        a.now.paused = true;
        save(&a, &art, Hit::No, "2-paused.png");
        (a.now.album, a.now.paused) = (album, false);
        a.show(Tab::Queue);
        a.note = Some(("Took out “Concert in Paris”".into(), false));
        save(&a, &art, Hit::Btn(1), "3-queue.png");
        a.note = None;
        a.show(Tab::Schedule);
        a.enter();
        a.s.start.on = true;
        a.s.start.days = state::On::Weekdays;
        save(&a, &art, Hit::No, "4-schedule.png");
        for c in "/air zzz".chars() {
            a.key(Key::Char(c), false);
        }
        save(&a, &art, Hit::No, "5-nothing.png");
        a.key(Key::Escape, false);
        a.key(Key::Char('i'), false);
        save(&a, &art, Hit::No, "6-address.png");
        a.typing = None;
        a.has_mpv = false;
        save(&a, &art, Hit::No, "7-no-mpv.png");
        a.has_mpv = true;
        a.s.folder = None;
        a.rows.clear();
        a.now = Default::default();
        art = Art::default();
        save(&a, &art, Hit::No, "8-no-folder.png");
        let s = x::new_surface(736, 468);
        k.draw_help(&cairo::Context::new(&s).unwrap(), 736.0, 468.0, "Music", KEYS);
        s.write_to_png(&mut std::fs::File::create(out.join("9-keys.png")).unwrap()).unwrap();
    }
}
