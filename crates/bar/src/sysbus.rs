//! Wi-Fi, wired and Bluetooth state straight from NetworkManager and BlueZ on the system bus:
//! a few messages on one connection the bar keeps, instead of starting `nmcli` three times and
//! `bluetoothctl` twice for each look (~90 ms of CPU every time, every 20 s, all day).

use dusk_core::sys::WifiStatus;
use std::collections::HashMap;
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const DEV: &str = "org.freedesktop.NetworkManager.Device";
const ACTIVATED: u32 = 100;

pub struct SysBus {
    conn: Connection,
}

impl SysBus {
    pub fn connect() -> Option<SysBus> {
        // our own socket: see dusk_core::sys::bus_socket
        let s = dusk_core::sys::bus_socket(true).ok()?;
        let conn = zbus::blocking::connection::Builder::async_io_unix_stream(s).build().ok()?;
        Some(SysBus { conn })
    }

    /// One property (org.freedesktop.DBus.Properties.Get).
    fn get<T: TryFrom<OwnedValue>>(&self, dest: &str, path: &str, iface: &str, name: &str) -> Option<T> {
        let m = self.conn.call_method(Some(dest), path, Some("org.freedesktop.DBus.Properties"), "Get", &(iface, name)).ok()?;
        let v: OwnedValue = m.body().deserialize().ok()?;
        T::try_from(v).ok()
    }

    /// Like `sys::wifi_status` (nmcli). None when NetworkManager doesn't answer.
    pub fn wifi(&self) -> Option<WifiStatus> {
        let enabled: bool = self.get(NM, NM_PATH, NM, "WirelessEnabled")?;
        let devices: Vec<OwnedObjectPath> = self.get(NM, NM_PATH, NM, "Devices")?;
        let mut st = WifiStatus { enabled, ssid: None, signal: 0, wired: false };
        for d in &devices {
            let (Some(kind), Some(state)) = (self.get::<u32>(NM, d, DEV, "DeviceType"), self.get::<u32>(NM, d, DEV, "State")) else { continue };
            match kind {
                1 if state == ACTIVATED => st.wired = true,
                2 if state == ACTIVATED => {
                    let Some(ap) = self.get::<OwnedObjectPath>(NM, d, "org.freedesktop.NetworkManager.Device.Wireless", "ActiveAccessPoint") else { continue };
                    if ap.as_str() == "/" {
                        continue;
                    }
                    let ap_iface = "org.freedesktop.NetworkManager.AccessPoint";
                    if let Some(ssid) = self.get::<Vec<u8>>(NM, &ap, ap_iface, "Ssid") {
                        st.ssid = Some(String::from_utf8_lossy(&ssid).into_owned());
                        st.signal = self.get::<u8>(NM, &ap, ap_iface, "Strength").unwrap_or(0);
                    }
                }
                _ => {}
            }
        }
        Some(st)
    }

    /// Like `sys::bluetooth` (bluetoothctl): (powered, a connected device's name); None
    /// without a Bluetooth adapter (or BlueZ).
    /// (powered, the first connected device's name, its battery if it reports one)
    pub fn bluetooth(&self) -> Option<(bool, Option<String>, Option<u8>)> {
        let m = self.conn.call_method(Some("org.bluez"), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &()).ok()?;
        let objs: HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>> = m.body().deserialize().ok()?;
        let flag = |p: &HashMap<String, OwnedValue>, k: &str| p.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
        let text = |p: &HashMap<String, OwnedValue>, k: &str| p.get(k).and_then(|v| v.try_clone().ok()).and_then(|v| String::try_from(v).ok());
        let mut adapters = objs.values().filter_map(|i| i.get("org.bluez.Adapter1")).peekable();
        adapters.peek()?;
        let powered = adapters.any(|a| flag(a, "Powered"));
        // the same order bluetoothctl lists them in (by path)
        let mut devs: Vec<_> = objs.iter().filter_map(|(p, i)| i.get("org.bluez.Device1").map(|d| (p.as_str(), d))).filter(|(_, d)| flag(d, "Connected")).collect();
        devs.sort_by_key(|(p, _)| *p);
        let first = devs.first().filter(|_| powered);
        let name = first.and_then(|(_, d)| text(d, "Alias").or_else(|| text(d, "Name")));
        let battery = first.and_then(|(p, _)| objs.iter().find(|(o, _)| o.as_str() == *p)?.1.get("org.bluez.Battery1")?.get("Percentage").and_then(|v| u8::try_from(v).ok()));
        Some((powered, name, battery))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run on a real machine: `cargo test -p dusk-bar same_as_the_tools -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn same_as_the_tools() {
        let b = SysBus::connect().expect("system bus");
        let (w, t) = (b.wifi().expect("NetworkManager"), dusk_core::sys::wifi_status());
        println!("bus  {w:?}\ntool {t:?}");
        assert_eq!((w.enabled, &w.ssid, w.wired), (t.enabled, &t.ssid, t.wired));
        assert!((w.signal as i32 - t.signal as i32).abs() <= 5);
        let (bb, bt) = (b.bluetooth(), dusk_core::sys::bluetooth());
        println!("bus  {bb:?}\ntool {bt:?}");
        assert_eq!(bb.map(|b| (b.0, b.1)), bt);
        let n = 200;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            let _ = (b.wifi(), b.bluetooth());
        }
        println!("one look over D-Bus: {:.2} ms", t0.elapsed().as_secs_f64() * 1e3 / n as f64);
    }
}
