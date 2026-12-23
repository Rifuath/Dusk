//! Remote: your other PCs. Enter opens the screen of one that runs TailRemote, and wakes it
//! first when it's asleep.
//!
//!   dusk-remote         open the popup (or close the one that's open)
//!   dusk-remote list    the PCs and what they are, as text
//!
//! Every key: `?` in it, or KEYS below.

mod pcs;

use dusk_core::ui::{self, BtnKind, Kit, RowState, EDGE, FOOT, HERO, INSET, ROW, ROW1, TOP};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, Key, Keymap, Rect, Res, Xc};
use dusk_core::{sys, Config, Rgb};
use pcs::{Is, Lan, Pc, Status, Tail};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const W: f64 = 440.0;
/// Rows shown at once.
const ROWS: usize = 7;
/// How long a PC gets to wake up, in seconds.
const WAIT: u64 = 90;

const KEYS: &[ui::Keys] = &[
    ("Your PCs", &[("j/k", "down, up"), ("g/G", "first, last"), ("⏎", "open, or wake it"), ("1-9", "that one"), ("o", "its details"), ("r", "look again")]),
    ("Anywhere", ui::ANYWHERE),
];

const G_REMOTE: &str = "\u{f08b9}";
const G_LAPTOP: &str = "\u{f0322}";
const G_DESKTOP: &str = "\u{f0379}";

const CHECKS: [&str; 3] = ["Both PCs are on the same home network", "It’s asleep and plugged in, not on battery", "Waking by network is on, in its BIOS and in Windows"];

struct Waking {
    host: String,
    since: Instant,
    /// Tells the thread that sends the signals to stop.
    stop: Arc<AtomicBool>,
    failed: bool,
}

enum View {
    List,
    Details,
    Waking(Waking),
}

#[derive(Debug, PartialEq)]
enum Flow {
    Stay,
    Close,
    Help,
    Packages,
    /// Look for PCs again.
    Look,
    /// Open its screen, and close.
    Open(String),
    Wake(String, Vec<Lan>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    No,
    Row(usize),
    /// The button of an empty list.
    Empty,
    /// The buttons of the waking card.
    Btn(usize),
}

struct App {
    /// None: there's a list. Else Tailscale is missing, not running or off.
    off: Option<Tail>,
    pcs: Vec<Pc>,
    sel: usize,
    top: usize,
    view: View,
    hover: Hit,
    /// Enter came before the PC had answered: do it when it does.
    wanted: bool,
}

impl App {
    fn new(t: Tail) -> App {
        let mut a = App { off: None, pcs: vec![], sel: 0, top: 0, view: View::List, hover: Hit::No, wanted: false };
        a.found(t);
        a
    }

    fn found(&mut self, t: Tail) {
        let at = self.pcs.get(self.sel).map(|p| p.host.clone());
        (self.off, self.pcs) = match t {
            Tail::On(pcs) => (None, pcs),
            t => (Some(t), vec![]),
        };
        self.view = View::List;
        self.go(self.pcs.iter().position(|p| Some(&p.host) == at.as_ref()).unwrap_or(0));
    }

    fn go(&mut self, i: usize) {
        self.wanted = false;
        self.sel = i.min(self.pcs.len().saturating_sub(1));
        self.top = self.top.clamp((self.sel + 1).saturating_sub(ROWS), self.sel);
    }

    fn pc(&self) -> Option<&Pc> {
        self.pcs.get(self.sel)
    }

    /// A PC answered, or didn't.
    fn answer(&mut self, host: &str, s: Option<Status>) -> Flow {
        let Some(i) = self.pcs.iter().position(|p| p.host == host) else { return Flow::Stay };
        let up = s.is_some();
        self.pcs[i].is = if up { Is::Ready } else { Is::Silent };
        if up {
            self.pcs[i].info = s;
            pcs::remember(&self.pcs);
        }
        if i == self.sel && std::mem::take(&mut self.wanted) { self.enter() } else { Flow::Stay }
    }

    /// The PC that was asked to wake is up, or its time is over.
    fn woke(&mut self, host: &str, s: Option<Status>) -> Flow {
        match &mut self.view {
            View::Waking(w) if w.host == host => w.failed = s.is_none(),
            _ => return Flow::Stay, // stopped meanwhile
        }
        if s.is_none() {
            return Flow::Stay;
        }
        self.answer(host, s);
        Flow::Open(host.into())
    }

    fn enter(&mut self) -> Flow {
        let Some(p) = self.pc() else { return Flow::Stay };
        match p.is {
            Is::Ready => Flow::Open(p.host.clone()),
            Is::Checking => {
                self.wanted = true;
                Flow::Stay
            }
            // (one that just fell asleep is still on for Tailscale)
            _ if !p.lan().is_empty() => Flow::Wake(p.host.clone(), p.lan().to_vec()),
            _ => Flow::Stay,
        }
    }

    fn stop(&mut self) {
        if let View::Waking(w) = &self.view {
            w.stop.store(true, Ordering::Relaxed);
        }
        self.view = View::List;
    }

    fn key(&mut self, k: Key, ctrl: bool) -> Flow {
        match k {
            Key::Char('q') => return Flow::Close,
            Key::Char('c') if ctrl => return Flow::Close,
            Key::Char('?') => return Flow::Help,
            _ => {}
        }
        let back = k == Key::Escape || (ctrl && k == Key::Char('['));
        if let View::Waking(w) = &self.view {
            match k {
                _ if back => self.stop(),
                Key::Left | Key::Char('h') => self.stop(),
                Key::Enter | Key::Char('r' | ' ') if w.failed => return self.enter(),
                _ => {}
            }
            return Flow::Stay;
        }
        let details = matches!(self.view, View::Details);
        match k {
            _ if back && !details => return Flow::Close,
            _ if back => self.view = View::List,
            Key::Left | Key::Char('h' | 'o') if details => self.view = View::List,
            Key::Char('r') => return Flow::Look,
            _ if self.pcs.is_empty() => {
                if matches!(k, Key::Enter | Key::Char(' ')) {
                    return if self.off == Some(Tail::Missing) { Flow::Packages } else { Flow::Look };
                }
            }
            Key::Char('o') => self.view = View::Details,
            Key::Down | Key::Tab | Key::Char('j') => self.go(self.sel + 1),
            Key::Up | Key::Char('k') => self.go(self.sel.saturating_sub(1)),
            Key::Home | Key::Char('g') => self.go(0),
            Key::End | Key::Char('G') => self.go(usize::MAX - 1),
            Key::Enter | Key::Right | Key::Char('l' | ' ') => return self.enter(),
            Key::Char(d @ '1'..='9') if (d as usize - '1' as usize) < self.pcs.len() => {
                self.go(d as usize - '1' as usize);
                return self.enter();
            }
            _ => {}
        }
        Flow::Stay
    }

    fn click(&mut self, button: u8, x: f64, y: f64) -> Flow {
        match (button, self.hit(x, y)) {
            (1, Hit::Row(i)) => {
                self.go(i);
                self.enter()
            }
            (3, Hit::Row(i)) => {
                self.go(i);
                self.key(Key::Char('o'), false)
            }
            (1, Hit::Empty | Hit::Btn(1)) => self.key(Key::Enter, false),
            (1, Hit::Btn(_)) => self.key(Key::Escape, false),
            (3, _) if matches!(self.view, View::Details) => self.key(Key::Escape, false),
            (4, _) if !matches!(self.view, View::Waking(_)) => self.key(Key::Up, false),
            (5, _) if !matches!(self.view, View::Waking(_)) => self.key(Key::Down, false),
            _ => Flow::Stay,
        }
    }

    fn hit(&self, x: f64, y: f64) -> Hit {
        let on = |r: (f64, f64, f64, f64)| (r.0..r.0 + r.2).contains(&x) && (r.1..r.1 + r.3).contains(&y);
        match &self.view {
            View::Waking(w) => {
                let n = 1 + w.failed as usize;
                (0..n).find(|i| on(Kit::hero_btn(W, TOP, *i, n))).map_or(Hit::No, Hit::Btn)
            }
            View::List if self.pcs.is_empty() => if on(Kit::empty_btn(W, EMPTY)) { Hit::Empty } else { Hit::No },
            View::List if y >= TOP && (INSET..W - INSET).contains(&x) => {
                let row = ((y - TOP) / ROW) as usize;
                if row < ROWS && self.top + row < self.pcs.len() { Hit::Row(self.top + row) } else { Hit::No }
            }
            _ => Hit::No,
        }
    }

    fn height(&self) -> f64 {
        FOOT + TOP
            + match &self.view {
                View::List if self.pcs.is_empty() => 184.0,
                View::List => self.pcs.len().min(ROWS) as f64 * ROW + INSET,
                View::Details => 5.0 * ROW1 + INSET,
                View::Waking(w) => HERO + 16.0 + if w.failed { 92.0 } else { 0.0 },
            }
    }

    /// What Enter does, for the key line.
    fn will(&self) -> (String, bool) {
        let Some(p) = self.pc() else { return (String::new(), false) };
        let n = p.name();
        match p.is {
            Is::Ready => (format!("Open {n}"), true),
            Is::Checking if self.wanted => (format!("Opens when {n} answers"), true),
            Is::Checking => (format!("Asking {n}…"), true),
            _ if !p.lan().is_empty() => (format!("Wake {n}, then open"), true),
            Is::Silent => ("Open TailRemote on it".into(), false),
            Is::Off => ("Turn it on once first".into(), false),
        }
    }
}

/// The middle of an empty popup.
const EMPTY: f64 = TOP + 76.0;

/// "2 h ago"
fn ago(secs: i64) -> String {
    match secs / 60 {
        ..=1 => "just now".into(),
        m @ 2..=59 => format!("{m} min ago"),
        m @ 60..=1439 => format!("{} h ago", m / 60),
        m if m < 2880 => "yesterday".into(),
        m => format!("{} days ago", m / 1440),
    }
}

fn sub(p: &Pc, now: i64) -> String {
    let more = match p.is {
        Is::Off => p.seen.map(|t| format!("last on {}", ago(now - t))),
        // (one it knows was here before: Tailscale notices a minute or so late)
        Is::Silent => Some(if p.lan().is_empty() { "is TailRemote running?" } else { "may have just gone to sleep" }.into()),
        _ => p.screen().map(size),
    };
    more.map_or(p.system().into(), |m| format!("{} · {m}", p.system()))
}

fn size(s: &pcs::Screen) -> String {
    format!("{} × {}", s.pixel_width, s.pixel_height)
}

fn glyph(p: &Pc) -> &'static str {
    if p.info.as_ref().is_some_and(|i| i.device_type == "laptop") { G_LAPTOP } else { G_DESKTOP }
}

/// How it is, in a word and a colour.
fn state(k: &Kit, p: &Pc) -> (&'static str, Option<Rgb>) {
    match p.is {
        Is::Ready => ("ready", Some(k.p.green)),
        Is::Checking => ("checking…", None),
        Is::Silent => ("no answer", Some(k.p.peach)),
        Is::Off => ("asleep or off", None),
    }
}

/// The lines of the details: what, and how it is. None: it never answered.
fn details(p: &Pc, near: bool) -> Option<[(&'static str, String); 5]> {
    let i = p.info.as_ref()?;
    let on = |b: bool| if b { "On" } else { "Off" }.to_string();
    let screen = p.screen().map_or("None".into(), |s| {
        let hz = if s.refresh_rate > 0.0 { format!(", {:.0} Hz", s.refresh_rate) } else { String::new() };
        let more = if i.displays.len() > 1 { format!(" and {} more", i.displays.len() - 1) } else { String::new() };
        format!("{}{hz}{more}", size(s))
    });
    let (network, wake) = match near {
        _ if i.lan.is_empty() => ("Not known", "It didn’t say where to send it"),
        true => ("The same as this laptop", "Can be sent from here"),
        false => ("Another one, through Tailscale", "Only works on its own network"),
    };
    Some([("Screen", screen), ("Network", network.into()), ("Wake signal", wake.into()), ("Remote unlock", on(i.remote_unlock)), ("Starts at login", on(i.launch_at_login))])
}

fn draw(a: &App, k: &Kit, now: i64, near: bool) -> Res<cairo::ImageSurface> {
    let p = &k.p;
    let h = a.height();
    let surf = x::new_surface(W as u16, h as u16);
    let cr = &cairo::Context::new(&surf)?;
    k.frame(cr, W, h);
    let will = a.will();
    let left = |cr, keys: &[(&str, &str)]| k.foot(cr, W, h, &will.0, if will.1 { p.accent } else { k.quiet }, keys);
    match (&a.view, a.pc()) {
        (View::Waking(w), Some(pc)) => {
            k.head(cr, W, G_REMOTE, p.accent, "Remote", if w.failed { "It didn’t answer" } else { "Its screen opens as soon as it’s up" }, "");
            let secs = w.since.elapsed().as_secs().min(WAIT);
            let hot = |i| a.hover == Hit::Btn(i);
            if w.failed {
                k.hero(cr, W, TOP, glyph(pc), p.peach, Some(1.0), &format!("{} didn’t wake", pc.name()), &format!("{WAIT} s"), "It may still be starting: try again", true);
                k.btn(cr, Kit::hero_btn(W, TOP, 0, 2), "Back", BtnKind::Plain, hot(0), false);
                k.btn(cr, Kit::hero_btn(W, TOP, 1, 2), "Try again", BtnKind::Main, hot(1), false);
                k.caption(cr, EDGE, TOP + HERO + 20.0, "What to check");
                for (i, t) in CHECKS.iter().enumerate() {
                    k.f.draw_clipped(cr, t, EDGE, TOP + HERO + 44.0 + i as f64 * 22.0, W - EDGE * 2.0, p.subtext1);
                }
                k.foot(cr, W, h, "", p.accent, &[("⏎", "try again"), ("Esc", "back"), ("?", "all keys")]);
            } else {
                k.hero(cr, W, TOP, glyph(pc), p.accent, Some(secs as f64 / WAIT as f64), &format!("Waking {}", pc.name()), &format!("{secs} s"), &format!("The wake signal repeats for {WAIT} s"), true);
                k.btn(cr, Kit::hero_btn(W, TOP, 0, 1), "Stop", BtnKind::Plain, hot(0), false);
                k.foot(cr, W, h, &format!("{} s left", WAIT - secs), p.accent, &[("Esc", "stop"), ("?", "all keys")]);
            }
        }
        (View::Details, Some(pc)) => {
            let (word, _) = state(k, pc);
            let kind = match pc.info.as_ref().map(|i| i.device_type.as_str()) {
                Some("laptop") => " laptop",
                Some("desktop") => " desktop",
                _ => "",
            };
            let version = pc.info.as_ref().map(|i| i.update.current.as_str()).filter(|v| !v.is_empty()).map(|v| format!(" · TailRemote {v}")).unwrap_or_default();
            k.head(cr, W, glyph(pc), p.accent, pc.name(), &format!("{}{kind}{version}", pc.system()), word);
            let lines = details(pc, near);
            if lines.is_none() {
                k.empty(cr, W, EMPTY + 16.0, glyph(pc), "Nothing known yet", "Start TailRemote on it, then press r");
            }
            for (i, (what, how)) in lines.iter().flatten().enumerate() {
                let cy = TOP + (i as f64 + 0.5) * ROW1;
                k.f.draw(cr, what, EDGE, cy, k.quiet);
                k.right(cr, how, W - EDGE, cy, p.text);
            }
            left(cr, &[if will.1 { ("⏎", "do it") } else { ("r", "look again") }, ("Esc", "back"), ("?", "all keys")]);
        }
        (_, None) => {
            k.head(cr, W, G_REMOTE, p.accent, "Remote", "Your other PCs", "");
            let (title, why, button) = match &a.off {
                Some(Tail::Missing) => ("Tailscale isn’t installed", "It connects this laptop to your other PCs", "Open Packages"),
                Some(Tail::NoService) => ("Tailscale isn’t running", "Start it with: sudo systemctl enable --now tailscaled", "Look again"),
                Some(_) => ("Tailscale is off", "Turn it on with: sudo tailscale up", "Look again"),
                None => ("No other PCs yet", "Set up Tailscale and TailRemote on one first", "Look again"),
            };
            k.empty(cr, W, EMPTY, G_REMOTE, title, why);
            k.btn(cr, Kit::empty_btn(W, EMPTY), button, BtnKind::Main, a.hover == Hit::Empty, false);
            k.foot(cr, W, h, button, p.accent, &[("⏎", "do it"), ("?", "all keys")]);
        }
        (View::List, Some(_)) => {
            let ready = a.pcs.iter().filter(|p| p.is == Is::Ready).count();
            let right = if a.pcs.iter().any(|p| p.is == Is::Checking) { "checking…".into() } else { format!("{ready} ready") };
            k.head(cr, W, G_REMOTE, p.accent, "Remote", "Your other PCs", &right);
            for (row, (i, pc)) in a.pcs.iter().enumerate().skip(a.top).take(ROWS).enumerate() {
                let y = TOP + row as f64 * ROW;
                let s = RowState::of(i == a.sel, a.hover == Hit::Row(i));
                let bg = k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
                let cy = y + ROW / 2.0;
                let (word, c) = state(k, pc);
                k.circle(cr, (EDGE + 16.0, cy, 16.0), glyph(pc), if pc.is == Is::Ready { p.blue } else { k.quiet }, bg);
                let rw = k.right(cr, word, W - EDGE, cy, c.unwrap_or(k.quiet_on(s)));
                k.two(cr, 64.0, cy, W - EDGE - rw - 64.0 - 12.0, pc.name(), &sub(pc, now), s);
            }
            k.scroll(cr, W, TOP, ROWS as f64 * ROW, a.top, ROWS, a.pcs.len());
            left(cr, &[("o", "details"), ("r", "look again"), ("?", "all keys")]);
        }
    }
    Ok(surf)
}

enum Msg {
    X(Event),
    Asked(String, Option<Status>),
    Woke(String, Option<Status>),
}

/// Ask every PC that's on, all at once.
fn ask_all(a: &App, tx: &Sender<Msg>) {
    for p in a.pcs.iter().filter(|p| p.is == Is::Checking) {
        let (host, tx) = (p.host.clone(), tx.clone());
        std::thread::spawn(move || {
            let s = pcs::ask(&host, 4);
            let _ = tx.send(Msg::Asked(host, s));
        });
    }
}

/// Send the wake signal until the PC answers, its time is over, or `stop`.
fn wake_up(host: String, lan: Vec<Lan>, stop: Arc<AtomicBool>, tx: Sender<Msg>) {
    let end = Instant::now() + Duration::from_secs(WAIT);
    let mut s = None;
    while s.is_none() && Instant::now() < end && !stop.load(Ordering::Relaxed) {
        pcs::wake(&lan);
        s = pcs::ask(&host, 3);
        if s.is_none() {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    if !stop.load(Ordering::Relaxed) {
        let _ = tx.send(Msg::Woke(host, s));
    }
}

/// Close the popup that's open. True: there was one.
fn close_open() -> bool {
    let f = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join("dusk-remote.pid");
    if let Some(pid) = std::fs::read_to_string(&f).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
        let ours = std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-remote");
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
    let mut a = App::new(pcs::find());
    let xc = Arc::new(Xc::connect()?);
    let mon = xc.primary_monitor();
    let mut h = a.height();
    let rect = Rect { x: mon.x + ((mon.w as f64 - W) / 2.0) as i16, y: mon.y + (mon.h / 5) as i16, w: W as u16, h: h as u16 };
    let (win, gc) = xc.popup(rect, "dusk remote")?;
    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel();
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
    ask_all(&a, &tx);
    let mut open = None;
    loop {
        if a.height() != h {
            h = a.height();
            xc.conn.configure_window(win, &ConfigureWindowAux::new().height(h as u32))?;
            // the rounded-corner mask was made for the old size
            let _ = xc.round_corners(win, W as u16, h as u16, 12);
        }
        let near = matches!(a.view, View::Details) && a.pc().is_some_and(|p| pcs::near(p.lan()));
        xc.put_surface(win, gc, &draw(&a, &k, chrono::Local::now().timestamp(), near)?, 0, 0)?;
        xc.conn.flush()?;

        // the seconds count while a PC wakes; else nothing runs until something happens
        let every = if matches!(&a.view, View::Waking(w) if !w.failed) { Duration::from_secs(1) } else { Duration::from_secs(3600) };
        let flow = match rx.recv_timeout(every) {
            Ok(Msg::X(e)) => match k.event(&xc, &keymap, e) {
                Some(Event::KeyPress(e)) => {
                    let (c, ctrl) = keymap.lookup(e.detail, e.state);
                    a.key(c, ctrl)
                }
                Some(Event::MotionNotify(e)) => {
                    a.hover = a.hit(e.event_x as f64, e.event_y as f64);
                    Flow::Stay
                }
                Some(Event::ButtonPress(e)) => {
                    let (px, py) = (e.event_x as f64, e.event_y as f64);
                    if (0.0..W).contains(&px) && (0.0..h).contains(&py) {
                        a.click(e.detail, px, py)
                    } else if e.detail == 1 {
                        Flow::Close
                    } else {
                        Flow::Stay
                    }
                }
                _ => Flow::Stay,
            },
            Ok(Msg::Asked(host, s)) => a.answer(&host, s),
            Ok(Msg::Woke(host, s)) => a.woke(&host, s),
            Err(RecvTimeoutError::Timeout) => Flow::Stay,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match flow {
            Flow::Stay => {}
            Flow::Close => break,
            Flow::Help => k.open_help(&xc, win, "Remote", KEYS)?,
            Flow::Packages => {
                sys::spawn("dusk-pick packages");
                break;
            }
            Flow::Look => {
                a.found(pcs::find());
                ask_all(&a, &tx);
            }
            Flow::Open(host) => {
                open = Some(host);
                break;
            }
            Flow::Wake(host, lan) => {
                let stop = Arc::new(AtomicBool::new(false));
                a.view = View::Waking(Waking { host: host.clone(), since: Instant::now(), stop: stop.clone(), failed: false });
                let tx = tx.clone();
                std::thread::spawn(move || wake_up(host, lan, stop, tx));
            }
        }
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if let Some(host) = open {
        pcs::open(&host);
    }
    Ok(())
}

fn list() {
    let mut a = App::new(pcs::find());
    if let Some(t) = &a.off {
        let how = match t {
            Tail::Missing => "not installed",
            Tail::NoService => "not running",
            _ => "off",
        };
        return println!("Tailscale is {how}");
    }
    let (tx, rx) = channel();
    ask_all(&a, &tx);
    drop(tx);
    for m in rx {
        if let Msg::Asked(host, s) = m {
            a.answer(&host, s);
        }
    }
    for p in &a.pcs {
        println!("{} ({:?})", p.name(), p.is);
        for (what, how) in details(p, pcs::near(p.lan())).iter().flatten() {
            println!("  {what:<16} {how}");
        }
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        None => {
            if let Err(e) = popup() {
                eprintln!("dusk-remote: {e}");
                sys::run_ok("notify-send", &["-a", "Remote", "-h", dusk_core::volume::ERROR_HINT, "Remote", &e.to_string()]);
                std::process::exit(1);
            }
        }
        Some("list") => list(),
        Some("--version" | "-V") => println!("dusk-remote {}", env!("CARGO_PKG_VERSION")),
        _ => println!("dusk-remote [list | --version]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcs::tests::{pc, status};

    fn app() -> App {
        let mut attic = pc("attic", Is::Off, Some(status("Attic")));
        attic.seen = Some(1_000_000 - 2 * 3600);
        App::new(Tail::On(vec![pc("studio", Is::Checking, Some(status("Studio"))), pc("server", Is::Silent, None), attic, pc("new", Is::Off, None)]))
    }

    fn waking(a: &mut App, secs: u64, failed: bool) {
        a.view = View::Waking(Waking { host: a.pcs[a.sel].host.clone(), since: Instant::now() - Duration::from_secs(secs), stop: Default::default(), failed });
    }

    #[test]
    fn enter_opens_or_wakes() {
        let mut a = app();
        let host = a.pcs[0].host.clone();
        // too early: it opens when the answer comes
        assert_eq!(a.key(Key::Enter, false), Flow::Stay);
        a.pcs[0].is = Is::Ready;
        a.wanted = false;
        assert_eq!(a.key(Key::Enter, false), Flow::Open(host.clone()));
        // nothing is known about these two: there's nothing to send
        assert_eq!(a.key(Key::Char('2'), false), Flow::Stay);
        assert_eq!(a.key(Key::Char('4'), false), Flow::Stay);
        assert_eq!(a.key(Key::Char('3'), false), Flow::Wake(a.pcs[2].host.clone(), a.pcs[2].lan().to_vec()));
        assert_eq!(a.key(Key::Char('9'), false), Flow::Stay);
        assert_eq!(a.sel, 2);
    }

    #[test]
    fn a_late_answer() {
        let mut a = app();
        let host = a.pcs[0].host.clone();
        a.key(Key::Enter, false);
        // it doesn't answer, but was here before: it only just fell asleep
        assert!(matches!(a.answer(&host, None), Flow::Wake(..)));
        a.pcs[0].is = Is::Checking;
        a.key(Key::Enter, false);
        a.key(Key::Char('j'), false);
        assert_eq!(a.answer(&host, None), Flow::Stay, "you moved on");
    }

    #[test]
    fn waking_ends() {
        let mut a = app();
        a.go(2);
        let host = a.pcs[2].host.clone();
        waking(&mut a, 90, false);
        assert_eq!(a.woke(&host, None), Flow::Stay);
        assert!(matches!(&a.view, View::Waking(w) if w.failed));
        assert!(matches!(a.key(Key::Enter, false), Flow::Wake(..)), "again");
        waking(&mut a, 5, false);
        let View::Waking(w) = &a.view else { panic!() };
        let stop = w.stop.clone();
        assert_eq!(a.key(Key::Enter, false), Flow::Stay);
        assert_eq!(a.key(Key::Escape, false), Flow::Stay);
        assert!(stop.load(Ordering::Relaxed) && matches!(a.view, View::List));
        assert_eq!(a.woke(&host, None), Flow::Stay, "after you stopped it");
        waking(&mut a, 5, false);
        assert_eq!(a.woke(&host, Some(status("Attic"))), Flow::Open(host));
        a.stop();
        assert_eq!(a.key(Key::Escape, false), Flow::Close);
    }

    #[test]
    fn the_mouse_finds_things() {
        let mut a = app();
        assert_eq!((a.hit(100.0, TOP + ROW * 1.5), a.hit(100.0, TOP + ROW * 4.5), a.hit(100.0, 30.0)), (Hit::Row(1), Hit::No, Hit::No));
        assert!(matches!(a.click(1, 100.0, TOP + ROW * 2.5), Flow::Wake(..)));
        a.click(3, 100.0, TOP + ROW * 2.5);
        assert!(matches!(a.view, View::Details));
        waking(&mut a, 90, true);
        let r = Kit::hero_btn(W, TOP, 1, 2);
        assert!(matches!(a.click(1, r.0 + 5.0, r.1 + 5.0), Flow::Wake(..)));
        let r = Kit::hero_btn(W, TOP, 0, 2);
        a.click(1, r.0 + 5.0, r.1 + 5.0);
        assert!(matches!(a.view, View::List));
        let r = Kit::empty_btn(W, EMPTY);
        for (t, f) in [(Tail::Missing, Flow::Packages), (Tail::NoService, Flow::Look), (Tail::Off, Flow::Look), (Tail::On(vec![]), Flow::Look)] {
            assert_eq!(App::new(t).click(1, r.0 + 5.0, r.1 + 5.0), f);
        }
    }

    #[test]
    fn many_pcs_scroll() {
        let mut a = App::new(Tail::On((0..12).map(|i| pc(&format!("pc{i}"), Is::Off, None)).collect()));
        a.key(Key::Char('G'), false);
        assert_eq!((a.sel, a.top), (11, 5));
        a.key(Key::Char('g'), false);
        assert_eq!((a.sel, a.top), (0, 0));
    }

    #[test]
    fn how_long_ago() {
        assert_eq!([30, 300, 7200, 90_000, 400_000].map(ago), ["just now", "5 min ago", "2 h ago", "yesterday", "4 days ago"]);
    }

    /// DUSK_REMOTE_PNG=dir cargo test -p dusk-remote pictures
    #[test]
    fn pictures() {
        let Some(out) = std::env::var_os("DUSK_REMOTE_PNG").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&out).unwrap();
        for theme in ["manhattan", "mocha"] {
            let cfg = Config { theme: theme.into(), ..Config::load() };
            let k = Kit::new(&cfg);
            let save = |a: &App, near: bool, f: &str| draw(a, &k, 1_000_000, near).unwrap().write_to_png(&mut std::fs::File::create(out.join(format!("{theme}-{f}.png"))).unwrap()).unwrap();
            let mut a = app();
            save(&a, false, "1-checking");
            a.pcs[0].is = Is::Ready;
            a.hover = Hit::Row(1);
            save(&a, false, "2-list");
            a.go(2);
            a.hover = Hit::No;
            save(&a, false, "3-asleep");
            a.view = View::Details;
            save(&a, true, "4-details");
            a.go(1);
            save(&a, false, "5-details-unknown");
            a.go(2);
            waking(&mut a, 34, false);
            save(&a, false, "6-waking");
            waking(&mut a, 90, true);
            save(&a, false, "7-failed");
            save(&App::new(Tail::Missing), false, "8-missing");
            save(&App::new(Tail::On(vec![])), false, "9-none");
            save(&App::new(Tail::NoService), false, "14-no-service");
            save(&App::new(Tail::Off), false, "15-off");
            a = App::new(Tail::On(vec![pc("studio", Is::Ready, Some(status("Studio")))]));
            save(&a, false, "10-one");
            a = App::new(Tail::On(vec![pc("studio", Is::Off, Some(status("a-computer-with-quite-a-long-name")))]));
            save(&a, false, "12-long-name");
            // the "?" list is wider than the popup
            let s = x::new_surface(504, 314);
            k.draw_help(&cairo::Context::new(&s).unwrap(), 504.0, 314.0, "Remote", KEYS);
            s.write_to_png(&mut std::fs::File::create(out.join(format!("{theme}-13-keys.png"))).unwrap()).unwrap();
            a = App::new(Tail::On((0..9).map(|i| pc(&format!("a-computer-with-quite-a-long-name-{i}"), Is::Silent, None)).collect()));
            save(&a, false, "11-many");
        }
    }
}
