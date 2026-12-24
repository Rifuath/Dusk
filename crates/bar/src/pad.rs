//! Looks after touchpads and mice (the main bar only).
//!
//! - One that's added gets your settings: one you plug in, and your own touchpad after a system
//!   update, which makes X add every device again with the driver's defaults.
//! - While you type, the touchpad stays off until `typing_wait` after your last letter. The
//!   driver gives it back after 0.5 s, soon enough for a resting palm to click in a pause, and
//!   has no setting for it. So the bar holds the pad itself (an X grab: nobody else gets its
//!   events). X lets go of it if the bar stops.
//! - Three-finger swipes: left and right change the workspace, up opens the window switcher.

use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xinput::{self, ConnectionExt as _, GrabMode22, GrabOwner, GrabType, HierarchyMask, ModifierMask, XIEventMask};
use dusk_core::x::x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, GrabStatus, KeyButMask};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::x11rb::rust_connection::RustConnection;
use dusk_core::x::x11rb::{CURRENT_TIME, NONE};
use dusk_core::x::{Res, Xc};
use dusk_core::{input, sys, Config};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

/// Every device, and every master device (one event per key, not one per keyboard as well), in
/// XInput's numbering.
const ALL: u16 = 0;
const ALL_MASTER: u16 = 1;
/// The driver's own wait after a letter, in seconds: no need to hold the pad for that.
const DRIVER_WAIT: f64 = 0.5;
/// How far a swipe goes before it does something: about 15 mm on the pad (the driver counts
/// 10.5 a millimetre, whatever the pointer speed).
const SWIPE: f64 = 160.0;

pub fn spawn() {
    std::thread::spawn(|| {
        if let Err(e) = watch() {
            eprintln!("dusk-bar: touchpads and mice aren't watched: {e}");
        }
    });
}

fn watch() -> Res<()> {
    let tp = Config::load().touchpad;
    let wait = tp.typing_wait.clamp(DRIVER_WAIT, 2.0);
    let holds = tp.disable_while_typing && wait > DRIVER_WAIT;
    let wait = Duration::from_millis((wait * 1000.0) as u64);

    let xc = Xc::connect()?;
    // (from 2.1 on, keys also arrive while a popup has the keyboard; swipes came with 2.4)
    xc.conn.xinput_xi_query_version(2, 4)?.reply()?;
    let mut masks = vec![xinput::EventMask { deviceid: ALL, mask: vec![XIEventMask::HIERARCHY] }];
    if holds {
        masks.push(xinput::EventMask { deviceid: ALL_MASTER, mask: vec![XIEventMask::RAW_KEY_PRESS] });
    }
    xc.conn.xinput_xi_select_events(xc.root, &masks)?.check()?;
    if tp.swipes {
        if let Err(e) = take_swipes(&xc) {
            eprintln!("dusk-bar: no touchpad swipes: {e}");
        }
    }

    let mut pads = if holds { input::built_in_touchpads() } else { vec![] };
    let mut typing = Typing::default();
    let mut held = false;
    let mut swipe = Swipe::default();
    loop {
        let Some(event) = next(&xc.conn, typing.until)? else {
            typing.until = None;
            if std::mem::take(&mut held) {
                let_go(&xc, &pads)?;
            }
            continue;
        };
        match event {
            Event::XinputHierarchy(e) if e.flags.contains(HierarchyMask::SLAVE_ADDED) => {
                // an update adds them one after the other: once, when they're all there
                std::thread::sleep(Duration::from_millis(300));
                while xc.conn.poll_for_event()?.is_some() {}
                if std::mem::take(&mut held) {
                    let_go(&xc, &pads)?;
                }
                let cfg = Config::load();
                input::apply(&cfg.touchpad, &cfg.mouse);
                if holds {
                    pads = input::built_in_touchpads();
                }
            }
            Event::XinputRawKeyPress(e) if is_letter(e.detail) => {
                let down = xc.conn.query_pointer(xc.root)?.reply()?.mask;
                let shortcut = KeyButMask::CONTROL | KeyButMask::MOD1 | KeyButMask::MOD4;
                let button = KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3;
                // (dragging with a letter pressed is no palm)
                if !down.intersects(shortcut) && typing.letter(Instant::now(), wait) && !held && !down.intersects(button) {
                    held = hold(&xc, &pads)?;
                }
            }
            Event::XinputGestureSwipeBegin(_) => swipe = Swipe::default(),
            Event::XinputGestureSwipeUpdate(e) => {
                let px = |v: i32| v as f64 / 65536.0;
                match swipe.moved(px(e.delta_unaccel_x), px(e.delta_unaccel_y)) {
                    Some(_) if sys::locked() => {}
                    Some(Way::Left) => crate::i3_cmd("workspace next_on_output"),
                    Some(Way::Right) => crate::i3_cmd("workspace prev_on_output"),
                    Some(Way::Up) => sys::spawn("dusk-pick windows --mode stay"),
                    Some(Way::Down) | None => {}
                }
            }
            _ => {}
        }
    }
}

/// A key you write with: letters, digits, signs, Space, Enter and Backspace, by their place on
/// the keyboard. Not Esc, Tab, arrows, F-keys or the modifiers (the driver's own rule).
fn is_letter(keycode: u32) -> bool {
    matches!(keycode.saturating_sub(8), 2..=14 | 16..=28 | 30..=41 | 43..=53 | 57)
}

/// Whether you're typing, and until when the pad stays off.
#[derive(Default)]
struct Typing {
    last: Option<Instant>,
    until: Option<Instant>,
}

impl Typing {
    /// A letter was typed. One alone may be an app's shortcut; from the second on it's typing,
    /// and the answer is true.
    fn letter(&mut self, now: Instant, wait: Duration) -> bool {
        let typing = self.last.is_some_and(|l| now.saturating_duration_since(l) < wait);
        self.last = Some(now);
        if typing {
            self.until = Some(now + wait);
        }
        typing
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// One swipe, from the fingers' first move until they lift.
#[derive(Default)]
struct Swipe {
    x: f64,
    y: f64,
    done: bool,
}

impl Swipe {
    /// The fingers moved. Says which way once, as soon as they've gone far enough.
    fn moved(&mut self, dx: f64, dy: f64) -> Option<Way> {
        self.x += dx;
        self.y += dy;
        if self.done || self.x.abs().max(self.y.abs()) < SWIPE {
            return None;
        }
        self.done = true;
        Some(match (self.x.abs() > self.y.abs(), self.x < 0.0, self.y < 0.0) {
            (true, true, _) => Way::Left,
            (true, false, _) => Way::Right,
            (false, _, true) => Way::Up,
            (false, _, false) => Way::Down,
        })
    }
}

/// Have swipes (three fingers or more) come here, whatever window is under the pointer.
fn take_swipes(xc: &Xc) -> Res<()> {
    let mut mask = [0u32; 2];
    for ev in [xinput::GESTURE_SWIPE_BEGIN_EVENT, xinput::GESTURE_SWIPE_UPDATE_EVENT, xinput::GESTURE_SWIPE_END_EVENT] {
        mask[ev as usize / 32] |= 1 << (ev % 32);
    }
    let any = [ModifierMask::ANY.into()];
    let r = xc.conn.xinput_xi_passive_grab_device(CURRENT_TIME, xc.root, NONE, 0, ALL_MASTER, GrabType::GESTURE_SWIPE_BEGIN, GrabMode22::ASYNC, GrabMode::ASYNC, GrabOwner::NO_OWNER, &mask, &any)?.reply()?;
    // (what's listed is what failed)
    if r.modifiers.is_empty() { Ok(()) } else { Err("another program has them".into()) }
}

/// Take the pads: X takes a grabbed device off the pointer until it's let go. True if one was.
fn hold(xc: &Xc, pads: &[u16]) -> Res<bool> {
    let mut held = false;
    for &id in pads {
        let c = xc.conn.xinput_xi_grab_device(xc.root, CURRENT_TIME, NONE, id, GrabMode::ASYNC, GrabMode::ASYNC, GrabOwner::NO_OWNER, &[0])?;
        // (a pad that just went, or is someone else's, stays as it is)
        held |= c.reply().is_ok_and(|r| r.status == GrabStatus::SUCCESS);
    }
    Ok(held)
}

fn let_go(xc: &Xc, pads: &[u16]) -> Res<()> {
    for &id in pads {
        xc.conn.xinput_xi_ungrab_device(CURRENT_TIME, id)?;
    }
    xc.conn.flush()?;
    Ok(())
}

/// The next event, or None when `until` comes first.
fn next(conn: &RustConnection, until: Option<Instant>) -> Res<Option<Event>> {
    let Some(until) = until else { return Ok(Some(conn.wait_for_event()?)) };
    loop {
        if let Some(e) = conn.poll_for_event()? {
            return Ok(Some(e));
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let mut pfd = libc::pollfd { fd: conn.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd, for the length of the call. (Rounded up: 0 ms would spin.)
        unsafe { libc::poll(&mut pfd, 1, left.as_millis() as i32 + 1) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// X keycodes: q, 1, Space, Enter, Backspace, / and then what doesn't count.
    #[test]
    fn letters_count_shortcuts_and_arrows_dont() {
        for k in [24, 10, 65, 36, 22, 61] {
            assert!(is_letter(k), "{k}");
        }
        // Esc, Tab, Ctrl, both Shifts, Alt, Super, Caps Lock, F1, Up, Left
        for k in [0, 9, 23, 37, 50, 62, 64, 133, 66, 67, 111, 113] {
            assert!(!is_letter(k), "{k}");
        }
    }

    #[test]
    fn a_swipe_does_one_thing_the_way_it_went_most() {
        let swipe = |dx, dy| {
            let mut s = Swipe::default();
            (0..40).filter_map(|_| s.moved(dx, dy)).collect::<Vec<_>>()
        };
        assert_eq!(swipe(-20.0, 5.0), [Way::Left], "once, however far it goes");
        assert_eq!(swipe(20.0, -5.0), [Way::Right]);
        assert_eq!(swipe(3.0, -20.0), [Way::Up]);
        assert_eq!(swipe(3.0, 20.0), [Way::Down]);
        assert_eq!(swipe(1.0, 1.0), [], "a twitch does nothing");
    }

    #[test]
    fn typing_starts_with_the_second_letter_and_ends_after_the_wait() {
        let (t0, wait) = (Instant::now(), Duration::from_secs(1));
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut t = Typing::default();
        assert!(!t.letter(at(0), wait), "one letter may be a shortcut");
        assert_eq!(t.until, None);
        assert!(t.letter(at(200), wait));
        assert_eq!(t.until, Some(at(1200)));
        assert!(t.letter(at(1100), wait), "each letter starts the wait again");
        assert_eq!(t.until, Some(at(2100)));
        t.until = None;
        assert!(!t.letter(at(5000), wait), "after a break it starts over");
        assert_eq!(t.until, None);
    }
}
