//! dusk-osd — the small popup that shows volume / brightness while you press the keys.
//!
//!   dusk-osd volume up|down|mute
//!   dusk-osd mic mute
//!   dusk-osd brightness up|down
//!   dusk-osd keyboard CODE   the keyboard language just switched to (shown, not changed)
//!   dusk-osd caps         Caps Lock just changed (shown, read from X; i3 runs it on release)
//!   dusk-osd dim          fade the screen out until killed (xss-lock's notifier before locking)
//!
//! Volume goes up to 200 %, stopping once at 100 % with a warning, and beeps at the new level
//! (`dusk_core::volume`). Each call changes the value (wpctl / brightnessctl), then shows it: a small card at the
//! bottom centre with an icon, a bar (the 100 % mark is always there for volume) and the percent. Holding a key doesn't stack popups —
//! later calls hand their value to the one already on screen over a unix socket, and it hides
//! itself 1.5 s after the last press. Nothing runs between key presses.

use dusk_core::ui::{self, Kit};
use dusk_core::x::{self, fill_rounded, Res, Xc};
use dusk_core::{sys, volume, Config, Palette, Rgb};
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
    let state = match what {
        "keyboard" if !how.is_empty() => Some(State::keyboard(how)),
        "caps" => Xc::connect().ok().map(|xc| State { kind: Kind::Caps, pct: 0, muted: !xc.caps_lock(), held: false, code: String::new() }),
        _ => change(what, how),
    };
    let Some(state) = state else {
        eprintln!("usage: dusk-osd volume up|down|mute · mic mute · brightness up|down · keyboard CODE · caps");
        std::process::exit(2);
    };
    let cfg = Config::load();
    if !cfg.panels.osd {
        return;
    }
    if let Err(e) = show(state, &cfg) {
        eprintln!("dusk-osd: {e}");
    }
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

/// Apply the key press, then read back the value to show. None for bad arguments or when
/// the device isn't there (no backlight in a VM, no PipeWire).
fn change(what: &str, how: &str) -> Option<State> {
    const SINK: &str = "@DEFAULT_AUDIO_SINK@";
    const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";
    match (what, how) {
        ("volume", "up" | "down") => {
            return volume::step(how == "up", volume::STEP).map(|s| match s {
                volume::Step::Level(pct, muted) => State { kind: Kind::Volume, pct, muted, held: false, code: String::new() },
                volume::Step::Held(pct, muted) => State { kind: Kind::Volume, pct, muted, held: true, code: String::new() },
            });
        }
        ("volume", "mute") => {
            sys::run_ok("wpctl", &["set-mute", SINK, "toggle"]);
        }
        ("mic", "mute") => {
            sys::run_ok("wpctl", &["set-mute", SOURCE, "toggle"]);
        }
        ("brightness", "up") => {
            sys::run_ok("brightnessctl", &["-q", "set", "5%+"]);
            volume::click();
        }
        // never all the way to black: a 0 backlight looks like a dead screen
        ("brightness", "down") => {
            sys::run_ok("brightnessctl", &["-q", "--min-value=1", "set", "5%-"]);
            volume::click();
        }
        _ => return None,
    }
    match what {
        "volume" => parse_wpctl(&sys::output("wpctl", &["get-volume", SINK])).map(|(pct, muted)| State { kind: Kind::Volume, pct, muted, held: false, code: String::new() }),
        "mic" => parse_wpctl(&sys::output("wpctl", &["get-volume", SOURCE])).map(|(pct, muted)| State { kind: Kind::Mic, pct, muted, held: false, code: String::new() }),
        _ => parse_brightnessctl(&sys::output("brightnessctl", &["-m"])).map(|pct| State { kind: Kind::Brightness, pct, muted: false, held: false, code: String::new() }),
    }
}

/// "Volume: 0.45" / "Volume: 0.45 [MUTED]" → (45, muted)
fn parse_wpctl(s: &str) -> Option<(u8, bool)> {
    let v: f64 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.0).round().clamp(0.0, 255.0) as u8, s.contains("[MUTED]")))
}

/// "intel_backlight,backlight,1200,50%,2400" → 50
fn parse_brightnessctl(s: &str) -> Option<u8> {
    let line = s.lines().next()?;
    line.split(',').nth(3)?.trim().trim_end_matches('%').parse().ok()
}

fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) => PathBuf::from(d).join("dusk-osd.sock"),
        None => std::env::temp_dir().join(format!("dusk-osd-{}.sock", std::env::var("USER").unwrap_or_default())),
    }
}

/// Hand the value to a popup that's already up, or become the popup.
fn show(first: State, cfg: &Config) -> Res<()> {
    let path = socket_path();
    let msg = first.encode();
    let client = UnixDatagram::unbound()?;
    if client.send_to(msg.as_bytes(), &path).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&path); // stale, from a popup that was killed
    let mut server = match UnixDatagram::bind(&path) {
        Ok(s) => s,
        // another key press won the race to become the popup: hand it our value instead
        Err(_) => {
            let _ = client.send_to(msg.as_bytes(), &path);
            return Ok(());
        }
    };

    let ui = Ui { k: Kit::new(cfg), layouts: cfg.keyboard.layouts.clone() };
    let xc = Xc::connect()?;
    let mon = xc.primary_monitor();
    let (wx, wy) = (mon.x + (mon.w as i16 - W as i16) / 2, mon.y + mon.h as i16 - H as i16 - BOTTOM);
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(
        xc.depth,
        win,
        xc.root,
        wx,
        wy,
        W,
        H,
        0,
        WindowClass::INPUT_OUTPUT,
        xc.visual,
        &CreateWindowAux::new().override_redirect(1).background_pixel(0).event_mask(EventMask::EXPOSURE),
    )?;
    xc.set_title(win, "dusk-osd", "dusk-osd")?;
    let _ = xc.round_corners(win, W, H, 12);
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
    draw(&xc, win, gc, &ui, &st)?;
    let mut buf = [0u8; 64];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let got = if left.is_zero() {
            None
        } else {
            server.set_read_timeout(Some(left))?;
            server.recv(&mut buf).ok()
        };
        let got = match got {
            Some(n) => Some(n),
            None => {
                // time's up. Stop taking new presses, but catch one that slipped in meanwhile.
                let _ = std::fs::remove_file(&path);
                server.set_nonblocking(true)?;
                match server.recv(&mut buf) {
                    Ok(n) => match UnixDatagram::bind(&path) {
                        Ok(s) => {
                            server = s;
                            Some(n)
                        }
                        Err(_) => break,
                    },
                    Err(_) => break,
                }
            }
        };
        if let Some(s) = got.and_then(|n| State::decode(std::str::from_utf8(&buf[..n]).unwrap_or(""))) {
            st = s;
            deadline = Instant::now() + SHOW_FOR;
            // stay above anything that opened meanwhile (fullscreen video, a picker)
            xc.conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
            draw(&xc, win, gc, &ui, &st)?;
        }
        while let Some(e) = xc.conn.poll_for_event()? {
            if matches!(e, Event::Expose(_)) {
                draw(&xc, win, gc, &ui, &st)?;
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

fn glyph(st: &State) -> &'static str {
    match st.kind {
        Kind::Keyboard => "\u{f030c}",
        Kind::Caps if st.muted => "\u{f033f}",
        Kind::Caps => "\u{f033e}",
        Kind::Volume if st.muted || st.pct == 0 => "\u{f0581}",
        Kind::Volume if st.pct <= 33 => "\u{f057f}",
        Kind::Volume if st.pct <= 66 => "\u{f0580}",
        Kind::Volume => "\u{f057e}",
        Kind::Mic if st.muted => "\u{f036d}",
        Kind::Mic => "\u{f036c}",
        Kind::Brightness if st.pct <= 33 => "\u{f00de}",
        Kind::Brightness if st.pct <= 66 => "\u{f00df}",
        Kind::Brightness => "\u{f00e0}",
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

fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &Ui, st: &State) -> Res<()> {
    let surf = render(ui, st)?;
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// The bar, and where 100 % is on it: the last third is for going louder than that.
const BAR: (f64, f64) = (58.0, 160.0);
const SAFE_AT: f64 = 2.0 / 3.0;

/// How much of the volume's bar `pct` fills (0–1).
fn filled(pct: u8) -> f64 {
    let (pct, safe, max) = (pct as f64, volume::SAFE as f64, volume::MAX as f64);
    if pct <= safe {
        pct / safe * SAFE_AT
    } else {
        (SAFE_AT + (pct - safe) / (max - safe) * (1.0 - SAFE_AT)).min(1.0)
    }
}

fn render(ui: &Ui, st: &State) -> Res<cairo::ImageSurface> {
    let k = &ui.k;
    let p = &k.p;
    let (w, h) = (W as f64, H as f64);
    let surf = x::new_surface(W, H);
    let cr = cairo::Context::new(&surf)?;
    x::panel_bg(&cr, w, h, p.base, p.base);
    k.edge(&cr, 0.0, 0.0, w, h, ui::RADIUS, p.surface1, 1.5);
    let c = colour(p, st);
    let cy = h / 2.0;
    k.circle(&cr, (28.0, cy, 18.0), glyph(st), c, p.base);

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
        let v = if vol { filled(st.pct) } else { st.pct.min(100) as f64 / 100.0 };
        if v > 0.0 {
            fill_rounded(&cr, x0, y, (bw * v).max(bh), bh, 4.0, if st.muted { p.overlay0 } else { c });
        }
        if vol {
            let over = st.pct > volume::SAFE;
            if over && !st.muted {
                fill_rounded(&cr, x0, y, bw * SAFE_AT, bh, 4.0, p.accent);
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
    fn wpctl() {
        assert_eq!(parse_wpctl("Volume: 0.45\n"), Some((45, false)));
        assert_eq!(parse_wpctl("Volume: 0.30 [MUTED]\n"), Some((30, true)));
        assert_eq!(parse_wpctl("Volume: 1.20"), Some((120, false)));
        assert_eq!(parse_wpctl(""), None);
    }

    #[test]
    fn brightnessctl() {
        assert_eq!(parse_brightnessctl("intel_backlight,backlight,1200,50%,2400\n"), Some(50));
        assert_eq!(parse_brightnessctl(""), None);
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
        assert_eq!(filled(0), 0.0);
        assert!((filled(100) - SAFE_AT).abs() < 1e-9);
        assert!((filled(200) - 1.0).abs() < 1e-9);
        assert!(filled(50) < filled(100) && filled(100) < filled(120));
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
            render(&ui, &st).unwrap().write_to_png(&mut std::fs::File::create(format!("{out}/osd-{n}.png")).unwrap()).unwrap();
        }
    }
}
