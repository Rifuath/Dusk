//! Music in the list of background apps (mod+t) for as long as the player runs: what the
//! player's service runs is this, with mpv under it. Enter there opens the popup, x x quits.

use crate::mpv::{Mpv, Res};
use dusk_core::sys;
use serde_json::json;
use std::collections::HashMap;
use std::process::Command;
use zbus::blocking::{connection::Builder, fdo::DBusProxy, Connection};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const QUIT: i32 = 1;

struct Icon;

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Icon {
    fn activate(&self, _x: i32, _y: i32) {
        let Ok(exe) = std::env::current_exe() else { return };
        // a service of its own: in the player's, the popup would end with the player
        sys::run_ok("systemd-run", &["--user", "--collect", "--quiet", &exe.to_string_lossy()]);
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "Music"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "Music"
    }
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        "multimedia-audio-player"
    }
    /// The logo itself, so it shows with any icon theme (and nothing installed).
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        [22, 32, 64].into_iter().filter_map(pixmap).collect()
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        ObjectPath::from_static_str_unchecked(MENU).into()
    }
}

struct Menu;

type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    fn get_layout(&self, _parent: i32, _depth: i32, _names: Vec<String>) -> zbus::fdo::Result<(u32, Layout)> {
        let label = HashMap::from([("label".to_string(), Value::from("Quit Music"))]);
        let quit = Value::from((QUIT, label, Vec::<Value>::new()));
        let quit = OwnedValue::try_from(quit).map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
        Ok((1, (0, HashMap::new(), vec![quit])))
    }
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
    fn event(&self, id: i32, what: &str, _data: Value<'_>, _time: u32) {
        if let Some(mut m) = Mpv::running().filter(|_| id == QUIT && what == "clicked") {
            let _ = m.ask(json!(["quit"]));
        }
    }
}

fn serve() -> zbus::Result<Connection> {
    // our own socket: see sys::bus_socket
    let b = match sys::bus_socket(false) {
        Ok(s) => Builder::async_io_unix_stream(s),
        Err(_) => Builder::session()?,
    };
    b.serve_at(ITEM, Icon)?.serve_at(MENU, Menu)?.build()
}

/// Register with the bar, now and each time it starts again.
fn show() -> zbus::Result<()> {
    let conn = serve()?;
    let me = conn.unique_name().map(|n| n.to_string()).unwrap_or_default();
    let register = || drop(conn.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some(WATCHER), "RegisterStatusNotifierItem", &me));
    let bus = DBusProxy::new(&conn)?;
    let changes = bus.receive_name_owner_changed_with_args(&[(0, WATCHER)])?;
    register();
    for c in changes {
        if c.args().is_ok_and(|a| a.new_owner().is_some()) {
            register();
        }
    }
    Ok(())
}

/// Run mpv with these arguments, until it ends.
pub fn player(args: impl Iterator<Item = String>) -> Res<()> {
    let mut mpv = Command::new("/usr/bin/mpv").args(args).spawn().map_err(|e| format!("Couldn't start mpv: {e}"))?;
    std::thread::spawn(|| {
        // (the music plays without it too)
        if let Err(e) = show() {
            eprintln!("dusk-music: background apps: {e}");
        }
    });
    let end = mpv.wait().map_err(|e| e.to_string())?;
    if end.success() { Ok(()) } else { Err(format!("The player stopped: {end}")) }
}

/// The logo at `size` px as the tray wants it: ARGB in big-endian order, not premultiplied.
fn pixmap(size: u32) -> Option<(i32, i32, Vec<u8>)> {
    let mut s = dusk_core::icons::load_svg(crate::LOGO.as_bytes(), size)?;
    let stride = s.stride() as usize;
    let d = s.data().ok()?;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size as usize {
        for x in 0..size as usize {
            let [b, g, r, a] = <[u8; 4]>::try_from(&d[y * stride + x * 4..][..4]).ok()?; // cairo: BGRA in memory (little endian)
            let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
            out.extend([a, un(r), un(g), un(b)]);
        }
    }
    Some((size as i32, size as i32, out))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_logo_as_a_tray_icon() {
        let (w, h, d) = super::pixmap(32).unwrap();
        assert_eq!((w, h, d.len()), (32, 32, 32 * 32 * 4));
        assert!(d.chunks(4).any(|p| p[0] == 255) && d.chunks(4).any(|p| p[0] == 0), "solid ink and a clear background");
    }
    /// What the bar and mod+t read of it (needs a session bus).
    #[test]
    fn the_background_apps_can_read_it() {
        let Ok(conn) = super::serve() else { return };
        let me = conn.unique_name().unwrap().to_string();
        let reader = dusk_tray::zbus::blocking::Connection::session().unwrap();
        let it = dusk_tray::read(&reader, &me, super::ITEM, 32).unwrap();
        assert!(it.shown() && !it.is_menu && it.title == "Music" && it.icon.is_some());
        assert_eq!(dusk_tray::quit_entry(&dusk_tray::menu(&reader, &it).unwrap()), Some(super::QUIT));
    }
}

