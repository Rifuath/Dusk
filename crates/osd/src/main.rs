//! dusk-osd — the small popup that shows volume / brightness while you press the keys.
//!
//!   dusk-osd volume up|down|mute
//!   dusk-osd mic mute
//!   dusk-osd brightness up|down
//!   dusk-osd media play-pause|next|previous   the player the bar shows (no popup)
//!   dusk-osd keyboard CODE   the keyboard language just switched to (shown, not changed)
//!   dusk-osd caps         Caps Lock just changed (shown, read from X; i3 runs it on release)
//!   dusk-osd dim          fade the screen out until killed (xss-lock's notifier before locking)
//!
//! Volume goes up to 200 %, stopping once at 100 % with a warning, and beeps at the new level
//! (`dusk_core::volume`). The first call changes the value, then shows it: a small card at the
//! bottom centre with an icon, a bar (the 100 % mark is always there for volume) and the percent.
//! Holding a key doesn't stack popups: later calls only pass the press on, over a unix socket, to
//! the one on screen, which makes the change over the connections it has open. It hides itself
//! 1.5 s after the last press. Nothing runs between key presses.

use dusk_core::ui::{self, Glide, Kit, FRAME};
use dusk_core::x::{self, fill_rounded, Res, Xc};
use dusk_core::{light, pulse, sys, volume, Config, Palette, Rgb};
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;

const W: u16 = 300;
const H: u16 = 52;
/// Gap between the popup and the bottom of the screen.
const BOTTOM: i16 = 96;
const SHOW_FOR: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Volume,
    Mic,
    Brightness,
    Keyboard,
    /// Caps Lock: on when `muted` is false.
    Caps,
}

#[derive(Clone, Debug, PartialEq)]
struct State {
    kind: Kind,
    pct: u8,
    muted: bool,
    /// Volume stopped at 100 %: press again to go above.
    held: bool,
    /// Keyboard: the layout code ("mv").
    code: String,
}

impl State {
    fn encode(&self) -> String {
        let k = match self.kind {
            Kind::Volume => "volume",
            Kind::Mic => "mic",
            Kind::Brightness => "brightness",
            Kind::Caps => "caps",
            Kind::Keyboard => return format!("keyboard {}", self.code),
        };
        format!("{k} {} {} {}", self.pct, self.muted as u8, self.held as u8)
    }

    fn decode(s: &str) -> Option<State> {
        let mut it = s.split_whitespace();
        let kind = match it.next()? {
            "volume" => Kind::Volume,
            "mic" => Kind::Mic,
            "brightness" => Kind::Brightness,
            "caps" => Kind::Caps,
            "keyboard" => return Some(State::keyboard(it.next()?)),
            _ => return None,
        };
        let pct = it.next()?.parse().ok()?;
        let muted = it.next()? == "1";
        let held = it.next() == Some("1");
        Some(State { kind, pct, muted, held, code: String::new() })
    }

    fn keyboard(code: &str) -> State {
        State { kind: Kind::Keyboard, pct: 0, muted: false, held: false, code: code.to_string() }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("dim") {
        dim();
        return;
    }
    let (what, how) = (args.first().map(String::as_str).unwrap_or(""), args.get(1).map(String::as_str).unwrap_or(""));
    if let ("media", "play-pause" | "next" | "previous") = (what, how) {
        sys::run_ok("playerctl", &["-p", &sys::player(), how]);
        return;
    }
    // the popup is up already: it has everything open, so it makes the change
    if known(what, how) && tell(&format!("do {what} {how}")) {
        return;
    }
    // where the bar starts from: it glides to the new value
    let before = match what {
        "volume" => pulse::level(false),
        "brightness" => light::get().map(|v| (v, false)),
        _ => None,
    };
    let state = match what {
        "keyboard" if !how.is_empty() => Some(State::keyboard(how)),
        "caps" => Xc::connect().ok().map(|xc| State { kind: Kind::Caps, pct: 0, muted: !xc.caps_lock(), held: false, code: String::new() }),
        _ => change(what, how),
    };
    let Some(state) = state else {
        eprintln!("usage: dusk-osd volume up|down|mute · mic mute · brightness up|down · media play-pause|next|previous · keyboard CODE · caps");
        std::process::exit(2);
    };
    let cfg = Config::load();
    if cfg.panels.osd {
        if let Err(e) = show(state, before, &cfg) {
            eprintln!("dusk-osd: {e}");
        }
    }
    light::finish();
    pulse::finish();
}

/// Fade the screen to 35 % over ~1.5 s, then wait. xss-lock kills us (SIGTERM) when you
/// touch something or when the lock screen starts; either way the normal colours come back.
fn dim() {
    use dusk_core::gamma;
    let cfg = Config::load();
    // SAFETY: plain signal-mask setup before any other thread exists.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    let temp = gamma::current_temp(&cfg.night);
    let wait = |ms: i64| -> bool {
        let ts = libc::timespec { tv_sec: ms / 1000, tv_nsec: (ms % 1000) * 1_000_000 };
        // SAFETY: waits for one of the blocked signals, at most `ms`.
        unsafe { libc::sigtimedwait(&set, std::ptr::null_mut(), &ts) > 0 }
    };
    let mut killed = false;
    for i in 1..=15 {
        let _ = gamma::set(temp, 1.0 - 0.65 * i as f64 / 15.0);
        if wait(100) {
            killed = true;
            break;
        }
    }
    if !killed {
        let mut sig = 0;
        // SAFETY: blocks until one of the signals above arrives.
        unsafe { libc::sigwait(&set, &mut sig) };
    }
    let _ = gamma::set(gamma::current_temp(&cfg.night), 1.0);
}

/// Is this a key press `change` knows?
fn known(what: &str, how: &str) -> bool {
    matches!((what, how), ("volume", "up" | "down" | "mute") | ("mic", "mute") | ("brightness", "up" | "down"))
}

/// Apply the key press, then read back the value to show. None for bad arguments or when
/// the device isn't there (no backlight in a VM, no PipeWire).
fn change(what: &str, how: &str) -> Option<State> {
    let state = |kind, (pct, muted), held| State { kind, pct, muted, held, code: String::new() };
    match (what, how) {
        ("volume", "up" | "down") => volume::step(how == "up", volume::STEP).map(|s| match s {
            volume::Step::Level(pct, muted) => state(Kind::Volume, (pct, muted), false),
            volume::Step::Held(pct, muted) => state(Kind::Volume, (pct, muted), true),
        }),
        ("volume", "mute") => {
            volume::toggle_mute(false);
            volume::get().map(|v| state(Kind::Volume, v, false))
        }
        ("mic", "mute") => {
            volume::toggle_mute(true);
            sys::mic().map(|v| state(Kind::Mic, v, false))
        }
        ("brightness", "up" | "down") => {
            // (never all the way to black: see `light`)
            let to = (light::goal()? + if how == "up" { 5.0 } else { -5.0 }).clamp(0.0, 100.0);
            light::fade(to);
            volume::click(to);
            Some(state(Kind::Brightness, (to.round() as u8, false), false))
        }
        _ => None,
    }
}

/// What a message to the popup asks to show: a key press ("do volume up"), which it does
/// first, or a value to show as it is.
fn incoming(msg: &str) -> Option<State> {
    match msg.strip_prefix("do ") {
        Some(press) => press.split_once(' ').and_then(|(what, how)| change(what, how)),
        None => State::decode(msg),
    }
}

fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) => PathBuf::from(d).join("dusk-osd.sock"),
        None => std::env::temp_dir().join(format!("dusk-osd-{}.sock", std::env::var("USER").unwrap_or_default())),
    }
}

/// Send `msg` to the popup that's on screen; false when there's none.
fn tell(msg: &str) -> bool {
    UnixDatagram::unbound().and_then(|s| s.send_to(msg.as_bytes(), socket_path())).is_ok()
}

/// Hand the value to a popup that's already up, or become the popup.
fn show(first: State, before: Option<(f64, bool)>, cfg: &Config) -> Res<()> {
    let path = socket_path();
    let msg = first.encode();
    if tell(&msg) {
        return Ok(());
    }
    let _ = std::fs::remove_file(&path); // stale, from a popup that was killed
    let mut server = match UnixDatagram::bind(&path) {
        Ok(s) => s,
        // another key press won the race to become the popup: hand it our value instead
        Err(_) => {
            tell(&msg);
            return Ok(());
        }
    };

    x::comfort(cfg);
    let ui = Ui { k: Kit::new(cfg), layouts: cfg.keyboard.layouts.clone() };
    let xc = Xc::connect()?;
    let mon = xc.primary_monitor();
    let (wx, wy) = (mon.x + (mon.w as i16 - W as i16) / 2, mon.y + mon.h as i16 - H as i16 - BOTTOM);
    let win = xc.conn.generate_id()?;
    let px = |v: f64| x::px(v) as i16;
    let (w_px, h_px) = (px(W as f64) as u16, px(H as f64) as u16);
    xc.conn.create_window(
        xc.depth,
        win,
        xc.root,
        px(wx as f64),
        px(wy as f64),
        w_px,
        h_px,
        0,
        WindowClass::INPUT_OUTPUT,
        xc.visual,
        &CreateWindowAux::new().override_redirect(1).background_pixel(0).event_mask(EventMask::EXPOSURE),
    )?;
    xc.set_title(win, "dusk-osd", "dusk-osd")?;
    let _ = xc.round_corners(win, w_px, h_px, px(12.0) as u16);
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
    xc.conn.map_window(win)?;
    xc.conn.flush()?;
    // draw once the window is really on screen
    while let Ok(e) = xc.conn.wait_for_event() {
        if matches!(e, Event::Expose(_)) {
            break;
        }
    }

    let mut st = first;
    let mut deadline = Instant::now() + SHOW_FOR;
    let (pct, muted) = before.unwrap_or((st.pct as f64, st.muted));
    let mut look = Look { at: Glide::at(pct), mute: Glide::at(muted as u8 as f64) };
    look.go(&st);
    draw(&xc, win, gc, &ui, &st, &look)?;
    let mut buf = [0u8; 64];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let mut got = vec![];
        if !left.is_zero() {
            let gliding = look.at.moving() || look.mute.moving();
            server.set_read_timeout(Some(if gliding { FRAME.min(left) } else { left }))?;
            got.extend(server.recv(&mut buf).ok().map(|n| text(&buf[..n])));
            if gliding && got.is_empty() {
                draw(&xc, win, gc, &ui, &st, &look)?;
                continue;
            }
        }
        if got.is_empty() {
            // time's up. Stop taking new presses, but do the ones that slipped in meanwhile.
            let _ = std::fs::remove_file(&path);
            server.set_nonblocking(true)?;
            while let Ok(n) = server.recv(&mut buf) {
                got.push(text(&buf[..n]));
            }
            if got.is_empty() {
                break;
            }
            server = match UnixDatagram::bind(&path) {
                Ok(s) => s,
                // a newer popup is up already: it shows them
                Err(_) => {
                    got.iter().for_each(|m| {
                        tell(m);
                    });
                    break;
                }
            };
        }
        if let Some(s) = got.iter().filter_map(|m| incoming(m)).last() {
            // the same bar glides on; another one starts where it is
            if s.kind == st.kind {
                look.go(&s);
            } else {
                look = Look::at(&s);
            }
            st = s;
            deadline = Instant::now() + SHOW_FOR;
            // stay above anything that opened meanwhile (fullscreen video, a picker)
            xc.conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
            draw(&xc, win, gc, &ui, &st, &look)?;
        }
        while let Some(e) = xc.conn.poll_for_event()? {
            if matches!(e, Event::Expose(_)) {
                draw(&xc, win, gc, &ui, &st, &look)?;
            }
        }
    }
    xc.conn.destroy_window(win)?;
    xc.conn.flush()?;
    Ok(())
}

struct Ui {
    k: Kit,
    /// your keyboard languages, in order (the chips)
    layouts: Vec<String>,
}

/// Where the bar and the icon are, on their way to a `State`.
struct Look {
    at: Glide,
    /// 0 to 1: the line across the speaker.
    mute: Glide,
}

impl Look {
    fn at(st: &State) -> Look {
        Look { at: Glide::at(st.pct as f64), mute: Glide::at(st.muted as u8 as f64) }
    }

    fn go(&mut self, st: &State) {
        self.at.go(st.pct as f64);
        self.mute.go(st.muted as u8 as f64);
    }
}

/// The icons that don't move (the speaker and the sun are drawn).
fn glyph(st: &State) -> &'static str {
    match st.kind {
        Kind::Volume | Kind::Brightness => "",
        Kind::Keyboard => "\u{f030c}",
        Kind::Caps if st.muted => "\u{f033f}",
        Kind::Caps => "\u{f033e}",
        Kind::Mic if st.muted => "\u{f036d}",
        Kind::Mic => "\u{f036c}",
    }
}

fn colour(p: &Palette, st: &State) -> Rgb {
    match st.kind {
        Kind::Keyboard => p.accent,
        Kind::Caps if st.muted => p.overlay2,
        Kind::Caps => p.peach,
        Kind::Mic if st.muted => p.red,
        _ if st.muted => p.overlay2,
        Kind::Volume if st.held || st.pct > volume::SAFE => p.peach,
        Kind::Volume => p.accent,
        Kind::Mic => p.mauve,
        Kind::Brightness => p.yellow,
    }
}

fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &Ui, st: &State, look: &Look) -> Res<()> {
    let surf = render(ui, st, (look.at.now(), look.mute.now()))?;
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// The bar, and where 100 % is on it: the last third is for going louder than that.
const BAR: (f64, f64) = (58.0, 160.0);
const SAFE_AT: f64 = 2.0 / 3.0;

/// How much of the volume's bar `pct` fills (0–1).
fn filled(pct: f64) -> f64 {
    let (safe, max) = (volume::SAFE as f64, volume::MAX as f64);
    if pct <= safe {
        pct / safe * SAFE_AT
    } else {
        (SAFE_AT + (pct - safe) / (max - safe) * (1.0 - SAFE_AT)).min(1.0)
    }
}

/// `at`, `mute`: how far its bar and the speaker's line are, on their way to `st`.
fn render(ui: &Ui, st: &State, (at, mute): (f64, f64)) -> Res<cairo::ImageSurface> {
    let k = &ui.k;
    let p = &k.p;
    let (w, h) = (W as f64, H as f64);
    let surf = x::new_surface(W, H);
    let cr = cairo::Context::new(&surf)?;
    x::panel_bg(&cr, w, h, p.base, p.base);
    k.edge(&cr, 0.0, 0.0, w, h, ui::RADIUS, p.surface1, 1.5);
    let c = colour(p, st);
    let cy = h / 2.0;
    match st.kind {
        Kind::Volume | Kind::Brightness => {
            let bg = k.disc(&cr, (28.0, cy, 18.0), c, p.base);
            match st.kind {
                Kind::Volume => ui::speaker(&cr, (28.0, cy, 9.0), at, mute, c, bg),
                _ => ui::sun(&cr, (28.0, cy, 10.0), at, c),
            }
        }
        _ => k.circle(&cr, (28.0, cy, 18.0), glyph(st), c, p.base),
    }

    if st.kind == Kind::Keyboard {
        keyboard(&cr, ui, st, w, cy);
    } else if st.kind == Kind::Caps {
        caps(&cr, k, !st.muted, c, w, cy);
    } else if st.held {
        // stopped at 100 %: say so instead of the bar
        k.t.draw(&cr, "Press again for over 100 %", BAR.0, cy, c);
    } else {
        let vol = st.kind == Kind::Volume;
        let (x0, bw) = BAR;
        let (y, bh) = (cy - 4.0, 8.0);
        fill_rounded(&cr, x0, y, bw, bh, 4.0, p.surface1);
        let v = if vol { filled(at) } else { at.min(100.0) / 100.0 };
        if v > 0.0 {
            fill_rounded(&cr, x0, y, (bw * v).max(bh), bh, 4.0, if st.muted { p.overlay0 } else { c });
        }
        if vol {
            let over = st.pct > volume::SAFE;
            if over && !st.muted {
                fill_rounded(&cr, x0, y, bw * v.min(SAFE_AT), bh, 4.0, p.accent);
            }
            fill_rounded(&cr, x0 + bw * SAFE_AT - 1.0, cy - 7.0, 2.0, 14.0, 1.0, if over { p.text } else { p.overlay2 });
        }
        // one size of number, in one place
        let label = if st.muted { "Muted".to_string() } else { format!("{} %", st.pct) };
        let (tw, _) = k.t.measure(&cr, &label);
        k.t.draw(&cr, &label, w - 16.0 - tw, cy, if st.muted { k.quiet } else if vol && st.pct > volume::SAFE { p.peach } else { p.text });
    }
    drop(cr);
    Ok(surf)
}

/// The Caps Lock toast's body: its name, then an On / Off chip shaped like the language chips.
fn caps(cr: &cairo::Context, k: &Kit, on: bool, c: Rgb, w: f64, cy: f64) {
    let cw = 44.0;
    let x0 = w - 12.0 - cw - 4.0;
    fill_rounded(cr, x0, cy - 16.0, cw + 4.0, 32.0, 8.0, k.card);
    fill_rounded(cr, x0 + 2.0, cy - 14.0, cw, 28.0, 6.0, k.p.surface1);
    k.centred(cr, &k.b, if on { "On" } else { "Off" }, x0 + 2.0 + cw / 2.0, cy, if on { c } else { k.p.subtext0 });
    k.t.draw(cr, "Caps Lock", BAR.0, cy, k.p.text);
}

/// The keyboard toast's body: the language's name, then your languages as one control with the
/// one now in use lit (where you are in the round).
fn keyboard(cr: &cairo::Context, ui: &Ui, st: &State, w: f64, cy: f64) {
    let k = &ui.k;
    let mut codes: Vec<&str> = ui.layouts.iter().map(String::as_str).collect();
    // more than fit: just the one in use
    if !codes.contains(&st.code.as_str()) || codes.len() > 4 {
        codes = vec![st.code.as_str()];
    }
    let cw = 36.0;
    let total = cw * codes.len() as f64 + 4.0;
    let x0 = w - 12.0 - total;
    fill_rounded(cr, x0, cy - 16.0, total, 32.0, 8.0, k.card);
    for (i, c) in codes.iter().enumerate() {
        let cx = x0 + 2.0 + cw * i as f64;
        let on = *c == st.code;
        if on {
            fill_rounded(cr, cx, cy - 14.0, cw, 28.0, 6.0, k.p.surface1);
        }
        k.centred(cr, if on { &k.b } else { &k.f }, &dusk_core::keyboard::label(c), cx + cw / 2.0, cy, if on { k.p.text } else { k.p.subtext0 });
    }
    k.t.draw_clipped(cr, &dusk_core::keyboard::name(&st.code), BAR.0, cy, x0 - 10.0 - BAR.0, k.p.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_presses() {
        assert!(known("volume", "up") && known("mic", "mute") && known("brightness", "down"));
        assert!(!known("brightness", "mute") && !known("mic", "up") && !known("", ""));
        // a value is only shown; a press it doesn't know does nothing
        assert_eq!(incoming("volume 45 0 0").map(|s| s.pct), Some(45));
        assert_eq!(incoming("do nonsense now"), None);
    }

    #[test]
    fn message_roundtrip() {
        let s = State { kind: Kind::Mic, pct: 7, muted: true, held: false, code: String::new() };
        assert_eq!(State::decode(&s.encode()), Some(s));
        let s = State { kind: Kind::Volume, pct: 100, muted: false, held: true, code: String::new() };
        assert_eq!(State::decode(&s.encode()), Some(s));
        assert_eq!(State::decode("nonsense"), None);
        assert_eq!(State::decode(&State::keyboard("mv").encode()), Some(State::keyboard("mv")));
    }

    #[test]
    fn the_mark_stays_put() {
        assert_eq!(filled(0.0), 0.0);
        assert!((filled(100.0) - SAFE_AT).abs() < 1e-9);
        assert!((filled(200.0) - 1.0).abs() < 1e-9);
        assert!(filled(50.0) < filled(100.0) && filled(100.0) < filled(120.0));
    }

    /// Every step of the moving icons, in both themes: their size, and large.
    /// DUSK_OSD_PNG=dir cargo test -p dusk-osd icon_steps
    #[test]
    fn icon_steps() {
        let Ok(out) = std::env::var("DUSK_OSD_PNG") else { return };
        for theme in ["manhattan", "mocha"] {
            let ui = Ui { k: Kit::new(&Config { theme: theme.into(), ..Config::load() }), layouts: vec![] };
            let p = &ui.k.p;
            let sheet = x::new_surface(1000, 640);
            let cr = cairo::Context::new(&sheet).unwrap();
            x::set(&cr, p.crust);
            cr.paint().unwrap();
            let steps = [0.0, 5.0, 10.0, 25.0, 40.0, 50.0, 60.0, 75.0, 90.0, 100.0];
            for (i, v) in steps.into_iter().enumerate() {
                let x = 50.0 + 100.0 * i as f64;
                let bg = ui.k.disc(&cr, (x, 60.0, 42.0), p.accent, p.base);
                ui::speaker(&cr, (x, 60.0, 21.0), v, 0.0, p.accent, bg);
                let bg = ui.k.disc(&cr, (x, 160.0, 42.0), p.overlay2, p.base);
                ui::speaker(&cr, (x, 160.0, 21.0), 75.0, i as f64 / 9.0, p.overlay2, bg);
                ui.k.disc(&cr, (x, 260.0, 42.0), p.yellow, p.base);
                ui::sun(&cr, (x, 260.0, 23.0), v, p.yellow);
            }
            for (i, v) in [0u8, 25, 50, 75, 100, 130].into_iter().enumerate() {
                for (j, (kind, muted)) in [(Kind::Volume, false), (Kind::Brightness, false), (Kind::Volume, true)].into_iter().enumerate() {
                    let st = State { kind, pct: if j == 1 { v.min(100) } else { v }, muted, held: false, code: String::new() };
                    let card = render(&ui, &st, (st.pct as f64, muted as u8 as f64)).unwrap();
                    cr.set_source_surface(&card, 20.0 + 330.0 * j as f64, 316.0 + 54.0 * i as f64).unwrap();
                    cr.paint().unwrap();
                }
            }
            drop(cr);
            sheet.write_to_png(&mut std::fs::File::create(format!("{out}/steps-{theme}.png")).unwrap()).unwrap();
        }
    }

    /// DUSK_OSD_PNG=dir cargo test -p dusk-osd pictures
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_OSD_PNG") else { return };
        let ui = Ui { k: Kit::new(&Config::load()), layouts: vec!["us".into(), "mv".into(), "ara".into()] };
        let s = |kind, pct, muted, held| State { kind, pct, muted, held, code: String::new() };
        let all = [
            ("volume", s(Kind::Volume, 50, false, false)),
            ("loud", s(Kind::Volume, 120, false, false)),
            ("held", s(Kind::Volume, 100, false, true)),
            ("muted", s(Kind::Volume, 50, true, false)),
            ("light", s(Kind::Brightness, 75, false, false)),
            ("mic", s(Kind::Mic, 60, false, false)),
            ("keyboard", State::keyboard("mv")),
        ];
        for (n, st) in all {
            render(&ui, &st, (st.pct as f64, st.muted as u8 as f64)).unwrap().write_to_png(&mut std::fs::File::create(format!("{out}/osd-{n}.png")).unwrap()).unwrap();
        }
    }
}
