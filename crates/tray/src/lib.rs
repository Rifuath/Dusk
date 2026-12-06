//! Tray apps: programs running in the background that publish a StatusNotifierItem on D-Bus
//! (libappindicator, ksni, Electron, Qt…). The bar hosts them (it owns
//! `org.kde.StatusNotifierWatcher`); this crate reads them, their icons and their menus
//! (com.canonical.dbusmenu), and opens or quits them. Used by the bar and the tray popup.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

pub use zbus;

pub const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";

/// Icon pixels ready for cairo: ARGB32 premultiplied, native order, stride `w * 4`.
#[derive(Clone, Debug, PartialEq)]
pub struct Pixels {
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
}

impl Pixels {
    pub fn surface(&self) -> Option<cairo::ImageSurface> {
        cairo::ImageSurface::create_for_data(self.data.clone(), cairo::Format::ARgb32, self.w, self.h, self.w * 4).ok()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The bus name it registered with, and its object path.
    pub bus: String,
    pub path: String,
    pub id: String,
    pub title: String,
    /// "Active", "Passive" (hidden) or "NeedsAttention".
    pub status: String,
    pub icon: Option<Pixels>,
    /// Only a menu (clicking it should show the menu, not "open" it).
    pub is_menu: bool,
    /// Its dbusmenu object, if it has one.
    pub menu: Option<String>,
}

impl Item {
    /// "bus/path", what the watcher lists.
    pub fn key(&self) -> String {
        format!("{}{}", self.bus, self.path)
    }

    pub fn shown(&self) -> bool {
        self.status != "Passive"
    }
}

/// One menu entry (and its submenu).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: i32,
    pub label: String,
    pub separator: bool,
    pub enabled: bool,
    pub visible: bool,
    /// "checkmark", "radio" or "".
    pub toggle: String,
    pub checked: bool,
    pub children: Vec<Entry>,
}

/// "bus/path" (what the watcher lists) → (bus, path).
pub fn split_key(k: &str) -> (String, String) {
    match k.find('/') {
        Some(i) => (k[..i].to_string(), k[i..].to_string()),
        None => (k.to_string(), "/StatusNotifierItem".to_string()),
    }
}

/// The apps registered with the watcher (the bar), as (bus, path).
pub fn registered(conn: &Connection) -> Vec<(String, String)> {
    let Ok(p) = zbus::blocking::fdo::PropertiesProxy::builder(conn).destination(WATCHER).and_then(|b| b.path("/StatusNotifierWatcher")).and_then(|b| b.build()) else { return vec![] };
    let Ok(iface) = zbus::names::InterfaceName::try_from(WATCHER) else { return vec![] };
    p.get(iface, "RegisteredStatusNotifierItems").ok().and_then(|v| Vec::<String>::try_from(v).ok()).unwrap_or_default().iter().map(|k| split_key(k)).collect()
}

fn props(conn: &Connection, bus: &str, path: &str) -> Option<HashMap<String, OwnedValue>> {
    let p = zbus::blocking::fdo::PropertiesProxy::builder(conn).destination(bus.to_string()).ok()?.path(path.to_string()).ok()?.build().ok()?;
    p.get_all(ITEM.try_into().ok()?).ok()
}

fn string(m: &HashMap<String, OwnedValue>, k: &str) -> String {
    m.get(k).and_then(|v| v.downcast_ref::<String>().ok()).unwrap_or_default()
}

/// Read an app's title, status, icon (`size` px; 0 = skip the icon) and menu.
pub fn read(conn: &Connection, bus: &str, path: &str, size: u32) -> Option<Item> {
    let m = props(conn, bus, path)?;
    let id = string(&m, "Id");
    let title = match string(&m, "Title") {
        t if !t.is_empty() => t,
        // no title, and an id that's no name ("30857-1"): the program's own name
        _ if id.is_empty() || !id.chars().any(|c| c.is_alphabetic()) => app_name(conn, bus).unwrap_or(id.clone()),
        _ => id.clone(),
    };
    let status = string(&m, "Status");
    let pick = |pix: &str, name: &str| -> Option<Pixels> {
        let pixmaps = m.get(pix).and_then(|v| v.try_clone().ok()).and_then(|v| Vec::<(i32, i32, Vec<u8>)>::try_from(v).ok()).unwrap_or_default();
        from_pixmaps(&pixmaps, size).or_else(|| from_name(&string(&m, name), &string(&m, "IconThemePath"), size))
    };
    let icon = if size == 0 {
        None
    } else if status == "NeedsAttention" {
        pick("AttentionIconPixmap", "AttentionIconName").or_else(|| pick("IconPixmap", "IconName"))
    } else {
        pick("IconPixmap", "IconName")
    };
    let is_menu = m.get("ItemIsMenu").and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false);
    let menu = m.get("Menu").and_then(|v| v.try_clone().ok()).and_then(|v| OwnedObjectPath::try_from(v).ok()).map(|p| p.to_string()).filter(|p| p != "/" && !p.is_empty());
    Some(Item { bus: bus.into(), path: path.into(), id, title, status, icon, is_menu, menu })
}

/// The name of the program behind a bus name: its desktop file's Name= ("Mister Download
/// Manager"), else the program's file name.
fn app_name(conn: &Connection, bus: &str) -> Option<String> {
    let dbus = zbus::blocking::fdo::DBusProxy::new(conn).ok()?;
    let pid = dbus.get_connection_unix_process_id(zbus::names::BusName::try_from(bus).ok()?).ok()?;
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let base = exe.file_name()?.to_string_lossy().into_owned();
    desktop_name(&base, &exe.to_string_lossy()).or(Some(base))
}

/// Name= of the desktop file whose Exec= runs this program.
fn desktop_name(base: &str, path: &str) -> Option<String> {
    let home = dusk_core::config::home();
    let dirs = [home.join(".local/share/applications"), std::path::PathBuf::from("/usr/share/applications")];
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for e in rd.flatten() {
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string());
            let exec = get("Exec=").unwrap_or_default();
            let prog = exec.split_whitespace().next().unwrap_or("").trim_matches('"');
            if prog == path || prog.rsplit('/').next() == Some(base) {
                return get("Name=");
            }
        }
    }
    None
}

/// Everything in the tray now.
pub fn all(conn: &Connection, size: u32) -> Vec<Item> {
    registered(conn).iter().filter_map(|(b, p)| read(conn, b, p, size)).collect()
}

/// The pixmap closest to `size` (bigger preferred), from the protocol's ARGB32 big-endian.
pub fn from_pixmaps(list: &[(i32, i32, Vec<u8>)], size: u32) -> Option<Pixels> {
    let s = size as i32;
    let (w, h, data) = list.iter().filter(|(w, h, d)| *w > 0 && *h > 0 && d.len() >= (*w * *h * 4) as usize).min_by_key(|(w, _, _)| if *w >= s { *w - s } else { 1000 + s - *w })?;
    let mut src = cairo::ImageSurface::create(cairo::Format::ARgb32, *w, *h).ok()?;
    let stride = src.stride() as usize;
    {
        let mut d = src.data().ok()?;
        for y in 0..*h as usize {
            for x in 0..*w as usize {
                let i = (y * *w as usize + x) * 4;
                let (a, r, g, b) = (data[i] as u32, data[i + 1] as u32, data[i + 2] as u32, data[i + 3] as u32);
                let pm = |c: u32| ((c * a + 127) / 255) as u8;
                let o = y * stride + x * 4;
                d[o] = pm(b);
                d[o + 1] = pm(g);
                d[o + 2] = pm(r);
                d[o + 3] = a as u8;
            }
        }
    }
    scaled(&src, size)
}

/// An icon by name: from the app's own folder first, else the icon theme.
fn from_name(name: &str, theme_path: &str, size: u32) -> Option<Pixels> {
    if name.is_empty() {
        return None;
    }
    let own = (!theme_path.is_empty()).then(|| {
        let base = std::path::Path::new(theme_path);
        ["png", "svg"].iter().map(|e| base.join(format!("{name}.{e}"))).find(|p| p.exists()).or_else(|| walk_find(base, name, 3))
    });
    let path = own.flatten().or_else(|| dusk_core::icons::lookup(name, size, &dusk_core::icons::current_theme()))?;
    let s = dusk_core::icons::load(&path, size)?;
    scaled(&s, size)
}

fn walk_find(dir: &std::path::Path, name: &str, depth: u32) -> Option<std::path::PathBuf> {
    if depth == 0 {
        return None;
    }
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = walk_find(&p, name, depth - 1) {
                return Some(f);
            }
        } else if p.file_stem().is_some_and(|s| s == name) && p.extension().is_some_and(|x| x == "png" || x == "svg") {
            return Some(p);
        }
    }
    None
}

/// A `size`×`size` copy of `src`, as bytes.
fn scaled(src: &cairo::ImageSurface, size: u32) -> Option<Pixels> {
    let mut out = cairo::ImageSurface::create(cairo::Format::ARgb32, size as i32, size as i32).ok()?;
    {
        let cr = cairo::Context::new(&out).ok()?;
        let s = (size as f64 / src.width() as f64).min(size as f64 / src.height() as f64);
        cr.translate((size as f64 - src.width() as f64 * s) / 2.0, (size as f64 - src.height() as f64 * s) / 2.0);
        cr.scale(s, s);
        cr.set_source_surface(src, 0.0, 0.0).ok()?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok()?;
    }
    out.flush();
    let stride = out.stride() as usize;
    let d = out.data().ok()?;
    let mut data = Vec::with_capacity(size as usize * size as usize * 4);
    for y in 0..size as usize {
        data.extend_from_slice(&d[y * stride..y * stride + size as usize * 4]);
    }
    Some(Pixels { w: size as i32, h: size as i32, data })
}

// ---------------------------------------------------------------- doing things

fn call(conn: &Connection, bus: &str, path: &str, iface: &str, method: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) -> zbus::Result<zbus::Message> {
    conn.call_method(Some(bus), path, Some(iface), method, body)
}

/// Open the app (its window). False when it can't be (it's only a menu, or has no Activate).
pub fn activate(conn: &Connection, it: &Item, x: i32, y: i32) -> bool {
    !it.is_menu && call(conn, &it.bus, &it.path, ITEM, "Activate", &(x, y)).is_ok()
}

pub fn secondary(conn: &Connection, it: &Item, x: i32, y: i32) {
    let _ = call(conn, &it.bus, &it.path, ITEM, "SecondaryActivate", &(x, y));
}

/// The app's own menu, drawn by itself (only for apps without a dbusmenu).
pub fn context_menu(conn: &Connection, it: &Item, x: i32, y: i32) {
    let _ = call(conn, &it.bus, &it.path, ITEM, "ContextMenu", &(x, y));
}

fn entry(id: i32, m: &HashMap<String, OwnedValue>, children: &[OwnedValue]) -> Entry {
    let s = |k: &str| m.get(k).and_then(|v| v.downcast_ref::<String>().ok());
    let b = |k: &str, d: bool| m.get(k).and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(d);
    let kids = children
        .iter()
        .filter_map(|c| {
            let v = c.try_clone().ok()?;
            let (id, m, ch) = <(i32, HashMap<String, OwnedValue>, Vec<OwnedValue>)>::try_from(v).ok()?;
            Some(entry(id, &m, &ch))
        })
        .collect();
    Entry {
        id,
        label: clean_label(&s("label").unwrap_or_default()),
        separator: s("type").as_deref() == Some("separator"),
        enabled: b("enabled", true),
        visible: b("visible", true),
        toggle: s("toggle-type").unwrap_or_default(),
        checked: m.get("toggle-state").and_then(|v| v.downcast_ref::<i32>().ok()) == Some(1),
        children: kids,
    }
}

/// "_Quit" → "Quit" ("__" is a real underscore).
pub fn clean_label(l: &str) -> String {
    l.replace("__", "\u{1}").replace('_', "").replace('\u{1}', "_")
}

/// The app's menu (None when it has no dbusmenu).
pub fn menu(conn: &Connection, it: &Item) -> Option<Entry> {
    let path = it.menu.as_deref()?;
    let _ = call(conn, &it.bus, path, MENU, "AboutToShow", &(0i32));
    let reply = call(conn, &it.bus, path, MENU, "GetLayout", &(0i32, -1i32, Vec::<String>::new())).ok()?;
    let (_rev, (id, props, kids)) = reply.body().deserialize::<(u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>))>().ok()?;
    Some(entry(id, &props, &kids))
}

/// Click a menu entry.
pub fn choose(conn: &Connection, it: &Item, id: i32) {
    let Some(path) = it.menu.as_deref() else { return };
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
    let _ = call(conn, &it.bus, path, MENU, "Event", &(id, "clicked", Value::from(0i32), ts));
}

/// The menu's Quit / Exit entry, if it has one.
pub fn quit_entry(m: &Entry) -> Option<i32> {
    let words = ["quit", "exit", "close"];
    let is_quit = |e: &Entry| {
        let l = e.label.to_lowercase();
        !e.separator && e.enabled && e.children.is_empty() && words.iter().any(|w| l == *w || l.starts_with(&format!("{w} ")))
    };
    // the top level first (that's where Quit lives), then submenus
    m.children.iter().find(|e| is_quit(e)).map(|e| e.id).or_else(|| m.children.iter().find_map(quit_entry))
}

/// The rows of a menu level: visible entries, no separators at the ends or twice in a row.
pub fn rows(e: &Entry) -> Vec<Entry> {
    let mut out: Vec<Entry> = vec![];
    for c in e.children.iter().filter(|c| c.visible) {
        if c.separator && out.last().is_none_or(|l| l.separator) {
            continue;
        }
        out.push(c.clone());
    }
    while out.last().is_some_and(|l| l.separator) {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: i32, label: &str) -> Entry {
        Entry { id, label: label.into(), enabled: true, visible: true, ..Default::default() }
    }

    #[test]
    fn pixmaps_pick_the_nearest_size() {
        let px = |n: i32| (n, n, vec![255u8; (n * n * 4) as usize]);
        let p = from_pixmaps(&[px(16), px(64), px(24)], 22).unwrap();
        assert_eq!((p.w, p.h, p.data.len()), (22, 22, 22 * 22 * 4));
        assert_eq!(&p.data[..4], &[255, 255, 255, 255]);
        assert!(from_pixmaps(&[], 22).is_none());
    }

    #[test]
    fn quit_is_found() {
        let m = Entry { children: vec![e(1, "Show ArtCraft Launcher"), e(8, "Quit ArtCraft Launcher")], ..Default::default() };
        assert_eq!(quit_entry(&m), Some(8));
        let m = Entry { children: vec![e(1, "Quiet mode"), e(2, "Exit")], ..Default::default() };
        assert_eq!(quit_entry(&m), Some(2));
        assert_eq!(quit_entry(&Entry::default()), None);
        assert_eq!(clean_label("_Quit"), "Quit");
        assert_eq!(split_key(":1.5/org/ayatana/NotificationItem/x"), (":1.5".into(), "/org/ayatana/NotificationItem/x".into()));
    }

    #[test]
    fn separators_are_tidied() {
        let sep = Entry { separator: true, visible: true, enabled: true, ..Default::default() };
        let root = Entry { children: vec![sep.clone(), e(1, "Show"), sep.clone(), sep.clone(), e(2, "Quit"), sep], ..Default::default() };
        assert_eq!(rows(&root).iter().map(|x| x.separator).collect::<Vec<_>>(), vec![false, true, false]);
    }
}
