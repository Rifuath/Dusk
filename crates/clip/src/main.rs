//! dusk-clip — remembers what you copy, for the clipboard history picker (`dusk-pick clip`).
//!
//! Sleeps until X says the clipboard changed (XFixes selection events — no polling), then
//! asks the new owner for the text or PNG and stores it in ~/.cache/dusk/clip (folder only
//! readable by you). Keeps the newest 50; copying the same thing again moves it to the top.
//! Password managers mark their copies (`x-kde-passwordManagerHint`) and those are skipped.

use dusk_core::sys;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

const KEEP: usize = 50;
const MAX_TEXT: usize = 1 << 20;
const MAX_IMAGE: usize = 16 << 20;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        UTF8_STRING,
        INCR,
        DUSK_CLIP: b"_DUSK_CLIP",
        PNG: b"image/png",
        PASSWORD_HINT: b"x-kde-passwordManagerHint",
    }
}

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn main() {
    sys::replace_previous_instance("dusk-clip");
    if let Err(e) = run() {
        eprintln!("dusk-clip: {e}");
        std::process::exit(1);
    }
}

fn dir() -> PathBuf {
    sys::cache_dir().join("clip")
}

fn run() -> Res<()> {
    let (conn, n) = x11rb::connect(None)?;
    let root = conn.setup().roots[n].root;
    let a = Atoms::new(&conn)?.reply()?;
    conn.xfixes_query_version(5, 0)?.reply()?;
    let win = conn.generate_id()?;
    conn.create_window(0, win, root, -10, -10, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE))?;
    conn.xfixes_select_selection_input(win, a.CLIPBOARD, xfixes::SelectionEventMask::SET_SELECTION_OWNER)?;
    conn.flush()?;
    std::fs::create_dir_all(dir())?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir(), std::fs::Permissions::from_mode(0o700));
    }

    loop {
        let e = conn.wait_for_event()?;
        let Event::XfixesSelectionNotify(e) = e else { continue };
        if e.owner == x11rb::NONE || e.owner == win {
            continue;
        }
        let Some(targets) = fetch(&conn, win, &a, a.TARGETS, 64 * 1024) else { continue };
        let atoms: Vec<Atom> = targets.as_chunks::<4>().0.iter().map(|c| u32::from_ne_bytes(*c)).collect();
        if atoms.contains(&a.PASSWORD_HINT) {
            continue;
        }
        if atoms.contains(&a.PNG) {
            if let Some(png) = fetch(&conn, win, &a, a.PNG, MAX_IMAGE) {
                save(&png, "png");
            }
        } else if atoms.contains(&a.UTF8_STRING) || atoms.contains(&u32::from(AtomEnum::STRING)) {
            let t = if atoms.contains(&a.UTF8_STRING) { a.UTF8_STRING } else { AtomEnum::STRING.into() };
            if let Some(text) = fetch(&conn, win, &a, t, MAX_TEXT) {
                if !String::from_utf8_lossy(&text).trim().is_empty() {
                    save(&text, "txt");
                }
            }
        }
    }
}

/// Wait (up to `secs`) for an event the predicate accepts; other events are dropped.
fn wait_for(conn: &RustConnection, secs: f64, mut f: impl FnMut(&Event) -> bool) -> Option<Event> {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        match conn.poll_for_event() {
            Ok(Some(e)) if f(&e) => return Some(e),
            Ok(Some(_)) => {}
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    }
    None
}

/// Ask the clipboard owner for `target`; handles the INCR protocol for big data.
fn fetch(conn: &RustConnection, win: Window, a: &Atoms, target: Atom, max: usize) -> Option<Vec<u8>> {
    conn.convert_selection(win, a.CLIPBOARD, target, a.DUSK_CLIP, x11rb::CURRENT_TIME).ok()?;
    conn.flush().ok()?;
    let ev = wait_for(conn, 1.0, |e| matches!(e, Event::SelectionNotify(s) if s.requestor == win))?;
    let Event::SelectionNotify(s) = ev else { return None };
    if s.property == x11rb::NONE {
        return None;
    }
    let r = conn.get_property(true, win, a.DUSK_CLIP, AtomEnum::ANY, 0, (max / 4 + 1) as u32).ok()?.reply().ok()?;
    if r.type_ != a.INCR {
        return (r.value.len() <= max).then_some(r.value);
    }
    // INCR: the owner sends chunks; each time we delete the property it writes the next one
    conn.flush().ok()?;
    let mut out = vec![];
    loop {
        wait_for(conn, 1.0, |e| matches!(e, Event::PropertyNotify(p) if p.window == win && p.atom == a.DUSK_CLIP && p.state == Property::NEW_VALUE))?;
        let r = conn.get_property(true, win, a.DUSK_CLIP, AtomEnum::ANY, 0, (max / 4 + 1) as u32).ok()?.reply().ok()?;
        conn.flush().ok()?;
        if r.value.is_empty() {
            return Some(out);
        }
        out.extend_from_slice(&r.value);
        if out.len() > max {
            return None;
        }
    }
}

fn entries() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir()).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.retain(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("txt") | Some("png")));
    v.sort();
    v
}

fn save(data: &[u8], ext: &str) {
    // the same thing again: drop the old copy, the new one goes on top
    for p in entries() {
        if p.extension().and_then(|e| e.to_str()) == Some(ext) && same(&p, data) {
            let _ = std::fs::remove_file(&p);
        }
    }
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir().join(format!("{ms:016}.{ext}"));
    let _ = write_private(&path, data);
    let all = entries();
    for old in all.iter().take(all.len().saturating_sub(KEEP)) {
        let _ = std::fs::remove_file(old);
    }
}

fn same(p: &Path, data: &[u8]) -> bool {
    std::fs::metadata(p).map(|m| m.len() as usize == data.len()).unwrap_or(false) && std::fs::read(p).map(|d| d == data).unwrap_or(false)
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?.write_all(data)
}
