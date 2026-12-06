//! Handing a secret over without leaving it lying around.
//!
//! - [`serve`]: own the clipboard with it for a while, marked with
//!   `x-kde-passwordManagerHint: secret` (so dusk-clip and other clipboard histories skip it),
//!   then clear it. Runs as its own little process (`dusk-pick clipserve`, the secret on stdin,
//!   never on the command line), so the popup can close straight away.
//! - [`type_text`]: type it into the focused window with XTEST, like a keyboard would.

use dusk_core::x::x11rb;
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::*;
use dusk_core::x::x11rb::protocol::xtest::ConnectionExt as _;
use dusk_core::x::x11rb::wrapper::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{Res, Xc};
use std::io::Read;
use std::time::{Duration, Instant};

/// How long a copied secret stays on the clipboard.
pub const CLEAR_AFTER: u64 = 30;

/// Start the clipboard holder for `secret` (it reads it from a pipe).
pub fn copy(secret: &str) -> bool {
    use std::io::Write;
    let exe = std::env::current_exe().unwrap_or_else(|_| "dusk-pick".into());
    let Ok(mut child) = std::process::Command::new(exe).arg("clipserve").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() else {
        return false;
    };
    let ok = child.stdin.take().is_some_and(|mut i| i.write_all(secret.as_bytes()).is_ok());
    ok
}

fn atom(xc: &Xc, name: &str) -> Res<Atom> {
    Ok(xc.conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

/// `dusk-pick clipserve`: read the secret from stdin, own CLIPBOARD with it for
/// [`CLEAR_AFTER`] seconds (or until something else is copied), then clear it.
pub fn serve() -> Res<()> {
    let mut secret = String::new();
    std::io::stdin().read_to_string(&mut secret)?;
    if secret.is_empty() {
        return Ok(());
    }
    let xc = Xc::connect()?;
    let win = xc.conn.generate_id()?;
    xc.conn.create_window(0, win, xc.root, -10, -10, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
    let (clipboard, targets, utf8, text, plain, hint) = (atom(&xc, "CLIPBOARD")?, atom(&xc, "TARGETS")?, atom(&xc, "UTF8_STRING")?, atom(&xc, "TEXT")?, atom(&xc, "text/plain;charset=utf-8")?, atom(&xc, "x-kde-passwordManagerHint")?);
    xc.conn.set_selection_owner(win, clipboard, x11rb::CURRENT_TIME)?;
    xc.conn.flush()?;
    if xc.conn.get_selection_owner(clipboard)?.reply()?.owner != win {
        return Err("couldn't take the clipboard".into());
    }
    let deadline = Instant::now() + Duration::from_secs(CLEAR_AFTER);
    while Instant::now() < deadline {
        let Some(ev) = xc.conn.poll_for_event()? else {
            std::thread::sleep(Duration::from_millis(40));
            continue;
        };
        match ev {
            // something else was copied: our job is done
            Event::SelectionClear(_) => {
                secret.clear();
                return Ok(());
            }
            Event::SelectionRequest(e) => {
                let prop = if e.property == x11rb::NONE { e.target } else { e.property };
                let answered = if e.target == targets {
                    xc.conn.change_property32(PropMode::REPLACE, e.requestor, prop, AtomEnum::ATOM, &[targets, utf8, AtomEnum::STRING.into(), text, plain, hint])?;
                    true
                } else if e.target == hint {
                    xc.conn.change_property8(PropMode::REPLACE, e.requestor, prop, e.target, b"secret")?;
                    true
                } else if [utf8, text, plain, AtomEnum::STRING.into()].contains(&e.target) {
                    xc.conn.change_property8(PropMode::REPLACE, e.requestor, prop, e.target, secret.as_bytes())?;
                    true
                } else {
                    false
                };
                let ev = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: e.time,
                    requestor: e.requestor,
                    selection: e.selection,
                    target: e.target,
                    property: if answered { prop } else { x11rb::NONE },
                };
                xc.conn.send_event(false, e.requestor, EventMask::NO_EVENT, ev)?;
                xc.conn.flush()?;
            }
            _ => {}
        }
    }
    // time's up: empty the clipboard (if it's still ours)
    if xc.conn.get_selection_owner(clipboard)?.reply()?.owner == win {
        xc.conn.set_selection_owner(x11rb::NONE, clipboard, x11rb::CURRENT_TIME)?;
        xc.conn.flush()?;
    }
    secret.clear();
    Ok(())
}

/// The keysym for a character (Latin-1 directly, the rest as Unicode keysyms).
fn keysym(c: char) -> u32 {
    match c {
        '\t' => 0xff09,
        '\n' => 0xff0d,
        c if (c as u32) < 0x100 => c as u32,
        c => 0x0100_0000 | c as u32,
    }
}

/// Type `text` into whatever has the keyboard focus. Every character must be on the keyboard
/// layout (unshifted or with Shift); if one isn't, nothing is typed and this returns false.
pub fn type_text(xc: &Xc, text: &str) -> Res<bool> {
    let setup = xc.conn.setup();
    let (min, max) = (setup.min_keycode, setup.max_keycode);
    let map = xc.conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
    let per = map.keysyms_per_keycode as usize;
    let find = |sym: u32| -> Option<(u8, bool)> {
        for level in 0..2 {
            for (i, chunk) in map.keysyms.chunks(per).enumerate() {
                if chunk.get(level) == Some(&sym) {
                    return Some((min + i as u8, level == 1));
                }
            }
        }
        None
    };
    let shift = find(0xffe1).map(|(k, _)| k).ok_or("no Shift key")?;
    // everything first: never type half a password
    let keys: Vec<(u8, bool)> = match text.chars().map(|c| find(keysym(c))).collect::<Option<Vec<_>>>() {
        Some(k) => k,
        None => return Ok(false),
    };
    let press = |code: u8, down: bool| -> Res<()> {
        xc.conn.xtest_fake_input(if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, code, 0, xc.root, 0, 0, 0)?;
        Ok(())
    };
    for (code, shifted) in keys {
        if shifted {
            press(shift, true)?;
        }
        press(code, true)?;
        press(code, false)?;
        if shifted {
            press(shift, false)?;
        }
        xc.conn.flush()?;
        std::thread::sleep(Duration::from_millis(6));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysyms() {
        assert_eq!(keysym('a'), 0x61);
        assert_eq!(keysym('\t'), 0xff09);
        assert_eq!(keysym('é'), 0xe9);
        assert_eq!(keysym('€'), 0x0100_20ac);
    }
}
