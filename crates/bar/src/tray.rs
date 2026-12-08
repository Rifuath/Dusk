//! The system tray host: apps running in the background (launchers, chat apps, Steam,
//! Nextcloud…) register here. The main bar owns `org.kde.StatusNotifierWatcher` (the
//! StatusNotifierItem protocol KDE, GNOME's AppIndicator extension and waybar use); the bar
//! shows one icon with how many there are, and `dusk-pick tray` lists them with their menus.

use crate::Msg;

use dusk_tray::WATCHER;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use zbus::blocking::Connection;
use zbus::object_server::SignalEmitter;

/// What the bar shows of an app: its name and whether it wants attention.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub title: String,
    pub status: String,
}

/// A registered item.
#[derive(Clone)]
struct Reg {
    /// Bus name it registered with (well-known or unique).
    bus: String,
    path: String,
    /// Its unique name (":1.28"), to match signals and disappearances.
    owner: String,
}

impl Reg {
    fn key(&self) -> String {
        format!("{}{}", self.bus, self.path)
    }
}

enum Ev {
    Changed,
    /// An item (by unique name) said its icon / title / status changed.
    Refresh(String),
    /// A bus name went away.
    Gone(String),
}

struct Watcher {
    items: Arc<Mutex<Vec<Reg>>>,
    ev: Sender<Ev>,
}

fn owner_of(conn: &Connection, bus: &str) -> String {
    if bus.starts_with(':') {
        return bus.to_string();
    }
    zbus::blocking::fdo::DBusProxy::new(conn)
        .ok()
        .and_then(|p| p.get_name_owner(bus.try_into().ok()?).ok())
        .map(|o| o.to_string())
        .unwrap_or_else(|| bus.to_string())
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(&self, service: &str, #[zbus(header)] hdr: zbus::message::Header<'_>, #[zbus(signal_emitter)] em: SignalEmitter<'_>) {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        // either a bus name (path is the default) or a path (the bus is the sender)
        let (bus, path) = if service.starts_with('/') { (sender.clone(), service.to_string()) } else { (service.to_string(), "/StatusNotifierItem".to_string()) };
        // no D-Bus calls in here (this runs on the thread that would deliver the reply):
        // a well-known name's owner is looked up by the tray thread
        let owner = if bus.starts_with(':') { bus.clone() } else { String::new() };
        let reg = Reg { bus, path, owner };
        let key = reg.key();
        {
            let mut items = self.items.lock().unwrap();
            items.retain(|r| r.key() != key);
            items.push(reg);
        }
        let _ = Watcher::status_notifier_item_registered(&em, &key).await;
        let _ = self.ev.send(Ev::Changed);
    }

    async fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    async fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().unwrap().iter().map(Reg::key).collect()
    }

    #[zbus(property)]
    async fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    async fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(em: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(em: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(em: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Start the tray host (main bar only).
pub fn spawn(tx: Sender<Msg>) {
    std::thread::spawn(move || {
        if let Err(e) = run(tx) {
            eprintln!("dusk-bar: tray: {e}");
        }
    });
}

fn run(tx: Sender<Msg>) -> zbus::Result<()> {
    let (ev_tx, ev) = channel::<Ev>();
    let items: Arc<Mutex<Vec<Reg>>> = Arc::default();
    // our own socket: see sys::bus_socket
    let conn = match dusk_core::sys::bus_socket(false) {
        Ok(s) => zbus::blocking::connection::Builder::async_io_unix_stream(s).build()?,
        Err(_) => Connection::session()?,
    };
    conn.object_server().at("/StatusNotifierWatcher", Watcher { items: items.clone(), ev: ev_tx.clone() })?;
    // another tray host (a second bar) may already be the watcher: then there's nothing to do
    conn.request_name(WATCHER)?;
    let _ = conn.request_name(format!("org.kde.StatusNotifierHost-{}", std::process::id()));
    {
        let iface = conn.object_server().interface::<_, Watcher>("/StatusNotifierWatcher")?;
        let _ = zbus::block_on(Watcher::status_notifier_host_registered(iface.signal_emitter()));
    }

    // item signals (new icon, title, status) and names going away
    for (rule, kind) in [
        ("type='signal',interface='org.kde.StatusNotifierItem'", 0),
        ("type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged'", 1),
    ] {
        let (conn, ev_tx) = (conn.clone(), ev_tx.clone());
        let rule = zbus::MatchRule::try_from(rule)?;
        std::thread::spawn(move || {
            let Ok(it) = zbus::blocking::MessageIterator::for_match_rule(rule, &conn, Some(64)) else { return };
            for m in it.flatten() {
                let e = if kind == 0 {
                    Ev::Refresh(m.header().sender().map(|s| s.to_string()).unwrap_or_default())
                } else {
                    match m.body().deserialize::<(String, String, String)>() {
                        Ok((name, _old, new)) if new.is_empty() => Ev::Gone(name),
                        _ => continue,
                    }
                };
                if ev_tx.send(e).is_err() {
                    break;
                }
            }
        });
    }

    let mut shown: Vec<Item> = vec![];
    let mut cache: HashMap<String, Item> = HashMap::new();
    let emitter = || conn.object_server().interface::<_, Watcher>("/StatusNotifierWatcher").ok();
    for e in ev {
        match e {
            Ev::Changed => {
                let unknown: Vec<String> = items.lock().unwrap().iter().filter(|r| r.owner.is_empty()).map(|r| r.bus.clone()).collect();
                for bus in unknown {
                    let o = owner_of(&conn, &bus);
                    for r in items.lock().unwrap().iter_mut().filter(|r| r.bus == bus) {
                        r.owner = o.clone();
                    }
                }
            }
            Ev::Refresh(owner) => {
                for r in items.lock().unwrap().iter().filter(|r| r.owner == owner) {
                    cache.remove(&r.key());
                }
            }
            Ev::Gone(name) => {
                let gone: Vec<String> = items.lock().unwrap().iter().filter(|r| r.owner == name || r.bus == name).map(Reg::key).collect();
                if gone.is_empty() {
                    continue;
                }
                items.lock().unwrap().retain(|r| !gone.contains(&r.key()));
                if let Some(i) = emitter() {
                    for k in &gone {
                        cache.remove(k);
                        let _ = zbus::block_on(Watcher::status_notifier_item_unregistered(i.signal_emitter(), k));
                    }
                }
            }
        }
        // (re)read what changed; send the list when it differs
        let regs = items.lock().unwrap().clone();
        let mut now = vec![];
        for r in &regs {
            let it = match cache.get(&r.key()) {
                Some(i) => i.clone(),
                None => match dusk_tray::read(&conn, &r.bus, &r.path, 0).map(|i| Item { title: i.title, status: i.status }) {
                    Some(i) => {
                        cache.insert(r.key(), i.clone());
                        i
                    }
                    None => continue,
                },
            };
            now.push(it);
        }
        if now != shown {
            shown = now.clone();
            if tx.send(Msg::Tray(now)).is_err() {
                break;
            }
        }
    }
    Ok(())
}
