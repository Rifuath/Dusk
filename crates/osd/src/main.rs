//! dusk-osd — the small popup that shows volume / brightness while you press the keys.
//!
//!   dusk-osd volume up|down|mute
//!   dusk-osd mic mute
//!   dusk-osd brightness up|down
//!   dusk-osd keyboard CODE   the keyboard language just switched to (shown, not changed)
//!   dusk-osd dim          fade the screen out until killed (xss-lock's notifier before locking)
//!
//! Volume goes up to 200 %, stopping once at 100 % with a warning, and beeps at the new level
//! (`dusk_core::volume`). Each call changes the value (wpctl / brightnessctl), then shows it: a rounded pill at the
//! bottom centre with an icon, a bar and the percent. Holding a key doesn't stack popups —
//! later calls hand their value to the one already on screen over a unix socket, and it hides
//! itself 1.5 s after the last press. Nothing runs between key presses.

use dusk_core::x::{self, Font, Res, Xc};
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
    let state = if what == "keyboard" && !how.is_empty() { Some(State::keyboard(how)) } else { change(what, how) };
    let Some(state) = state else {
        eprintln!("usage: dusk-osd volume up|down|mute · mic mute · brightness up|down · keyboard CODE");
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

    let pal = cfg.palette();
    let (family, _) = cfg.font_parts();
    let ui = Ui {
        pal,
        num: Font::new(&format!("{family} Bold 11")),
        icon: Font::new(&format!("{family} 15")),
        small: Font::new(&format!("{family} Bold 8.5")),
        layouts: cfg.keyboard.layouts.clone(),
    };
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
    pal: Palette,
    num: Font,
    icon: Font,
    small: Font,
    /// your keyboard languages, in order (the chips)
    layouts: Vec<String>,
}

fn glyph(st: &State) -> &'static str {
    match st.kind {
        Kind::Keyboard => "\u{f030c}",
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
        Kind::Mic if st.muted => p.red,
        _ if st.muted => p.overlay1,
        Kind::Volume if st.held || st.pct > volume::SAFE => p.peach,
        Kind::Volume => p.accent,
        Kind::Mic => p.mauve,
        Kind::Brightness => p.yellow,
    }
}

fn draw(xc: &Xc, win: Window, gc: Gcontext, ui: &Ui, st: &State) -> Res<()> {
    let p = &ui.pal;
    let (w, h) = (W as f64, H as f64);
    let surf = x::new_surface(W, H);
    {
        let cr = cairo::Context::new(&surf)?;
        x::panel_bg(&cr, w, h, p.base, p.surface1);
        let c = colour(p, st);

        // icon cell
        let cell = 36.0;
        let (ix, iy) = (8.0, (h - cell) / 2.0);
        x::fill_rounded(&cr, ix, iy, cell, cell, 9.0, p.surface0);
        ui.icon.draw_centered(&cr, glyph(st), ix + cell / 2.0, iy + cell / 2.0, c);

        let bx = ix + cell + 14.0;
        if st.kind == Kind::Keyboard {
            keyboard(&cr, ui, st, bx, w, h);
        } else if st.held {
            // stopped at 100 %: say so instead of the bar
            ui.num.draw(&cr, "Over 100% · press again", bx, h / 2.0, c);
        } else {
            // bar; above 100 % it shows 0–200 %, with a notch at 100 and the boost in peach
            let label = if st.muted { "mute".to_string() } else { format!("{}%", st.pct) };
            let label_w = 46.0;
            let bh = 8.0;
            let bw = w - bx - label_w - 10.0;
            let by = (h - bh) / 2.0;
            let boost = st.kind == Kind::Volume && st.pct > volume::SAFE;
            let full = if boost { volume::MAX } else { 100 } as f64;
            x::fill_rounded(&cr, bx, by, bw, bh, bh / 2.0, p.surface0);
            let fill = bw * (st.pct as f64 / full).min(1.0);
            if fill >= 1.0 {
                x::fill_rounded(&cr, bx, by, fill.max(bh), bh, bh / 2.0, if st.muted { p.overlay0 } else { c });
            }
            if boost {
                let safe = bw * volume::SAFE as f64 / full;
                if !st.muted {
                    x::fill_rounded(&cr, bx, by, safe, bh, bh / 2.0, p.accent);
                }
                x::fill_rounded(&cr, bx + safe - 1.0, by - 3.0, 2.0, bh + 6.0, 1.0, p.text);
            }

            // percent, right-aligned
            let (tw, _) = ui.num.measure(&cr, &label);
            ui.num.draw(&cr, &label, w - 14.0 - tw, h / 2.0, if st.muted { p.overlay1 } else if boost { p.peach } else { p.text });
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// The keyboard toast's body: the language's name, then your languages as chips with the
/// one now in use lit (where you are in the round).
fn keyboard(cr: &cairo::Context, ui: &Ui, st: &State, bx: f64, w: f64, h: f64) {
    let p = &ui.pal;
    let mut chips: Vec<&str> = ui.layouts.iter().map(String::as_str).collect();
    if !chips.contains(&st.code.as_str()) {
        chips = vec![st.code.as_str()];
    }
    // more than fit: just the one in use
    if chips.len() > 4 {
        chips = vec![st.code.as_str()];
    }
    let (ch, gap, pad) = (22.0, 5.0, 8.0);
    let widths: Vec<f64> = chips.iter().map(|c| ui.small.measure(cr, &dusk_core::keyboard::label(c)).0 + pad * 2.0).collect();
    let total: f64 = widths.iter().sum::<f64>() + gap * (chips.len().saturating_sub(1)) as f64;
    let mut cx = w - 12.0 - total;
    for (c, cw) in chips.iter().zip(&widths) {
        let on = *c == st.code;
        let (bg, fg) = if on { (p.accent, p.crust) } else { (p.surface0, p.overlay1) };
        x::fill_rounded(cr, cx, (h - ch) / 2.0, *cw, ch, 7.0, bg);
        ui.small.draw_centered(cr, &dusk_core::keyboard::label(c), cx + cw / 2.0, h / 2.0, fg);
        cx += cw + gap;
    }
    let name = dusk_core::keyboard::name(&st.code);
    ui.num.draw_clipped(cr, &name, bx, h / 2.0, w - 12.0 - total - 10.0 - bx, p.text);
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

    /// DUSK_OSD_PNG=out.png cargo test -p dusk-osd keyboard_picture
    #[test]
    fn keyboard_picture() {
        let Ok(out) = std::env::var("DUSK_OSD_PNG") else { return };
        let cfg = Config::load();
        let (family, _) = cfg.font_parts();
        let ui = Ui {
            pal: cfg.palette(),
            num: Font::new(&format!("{family} Bold 11")),
            icon: Font::new(&format!("{family} 15")),
            small: Font::new(&format!("{family} Bold 8.5")),
            layouts: vec!["us".into(), "mv".into(), "ara".into()],
        };
        let st = State::keyboard("mv");
        let surf = x::new_surface(W, H);
        {
            let cr = cairo::Context::new(&surf).unwrap();
            let p = &ui.pal;
            x::panel_bg(&cr, W as f64, H as f64, p.base, p.surface1);
            let cell = 36.0;
            let (ix, iy) = (8.0, (H as f64 - cell) / 2.0);
            x::fill_rounded(&cr, ix, iy, cell, cell, 9.0, p.surface0);
            ui.icon.draw_centered(&cr, glyph(&st), ix + cell / 2.0, iy + cell / 2.0, colour(p, &st));
            keyboard(&cr, &ui, &st, ix + cell + 14.0, W as f64, H as f64);
        }
        surf.write_to_png(&mut std::fs::File::create(out).unwrap()).unwrap();
    }
}
