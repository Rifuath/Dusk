//! Your PCs: Tailscale knows which there are, TailRemote on each says what it is, and what it
//! said last is kept to wake it when it's asleep.

use dusk_core::sys;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// shortcut: TailRemote's usual port, a PC set to another one shows as not answering; make it a setting when someone needs it.
const PORT: u16 = 7443;

/// What TailRemote says about a PC (`/api/status`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub device_type: String,
    #[serde(default)]
    pub remote_unlock: bool,
    #[serde(default)]
    pub launch_at_login: bool,
    // (always there: what tells TailRemote from something else on that port)
    pub displays: Vec<Screen>,
    #[serde(default)]
    pub lan: Vec<Lan>,
    #[serde(default)]
    pub update: Update,
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Screen {
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub refresh_rate: f64,
    pub primary: bool,
}

/// A network adapter of the PC: where a wake signal goes.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lan {
    pub mac: String,
    pub broadcast: String,
    pub subnet: String,
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Update {
    pub current: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Is {
    Checking,
    /// TailRemote answers.
    Ready,
    /// Tailscale says it's on, but TailRemote doesn't answer (or it only just fell asleep).
    Silent,
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pc {
    /// Its full name on Tailscale.
    pub host: String,
    os: String,
    pub is: Is,
    /// When it was last on, for one that's off.
    pub seen: Option<i64>,
    /// What it said now, or the last time it was on.
    pub info: Option<Status>,
}

impl Pc {
    pub fn name(&self) -> &str {
        self.info.as_ref().map(|i| i.name.trim()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.host.split('.').next().unwrap_or(&self.host))
    }

    pub fn system(&self) -> &str {
        match self.os.as_str() {
            "windows" => "Windows",
            "linux" => "Linux",
            _ => "macOS",
        }
    }

    pub fn lan(&self) -> &[Lan] {
        self.info.as_ref().map_or(&[], |i| &i.lan)
    }

    pub fn screen(&self) -> Option<&Screen> {
        let d = &self.info.as_ref()?.displays;
        d.iter().find(|s| s.primary).or(d.first())
    }
}

#[derive(Debug, PartialEq)]
pub enum Tail {
    Missing,
    /// Installed, but its service isn't running.
    NoService,
    /// Signed out, or turned off.
    Off,
    On(Vec<Pc>),
}

fn file() -> PathBuf {
    // (tests don't touch yours)
    #[cfg(test)]
    return std::env::temp_dir().join(format!("dusk-remote-{}/dusk/remote.json", std::process::id()));
    #[cfg(not(test))]
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/share")).join("dusk/remote.json")
}

/// Your other computers, those that are on first.
pub fn find() -> Tail {
    let known = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    match Command::new("tailscale").args(["status", "--json"]).stderr(Stdio::null()).output() {
        Ok(o) => parse(&o.stdout, known),
        Err(e) if e.kind() == ErrorKind::NotFound => Tail::Missing,
        Err(_) => Tail::Off,
    }
}

fn parse(json: &[u8], mut known: BTreeMap<String, Status>) -> Tail {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Net {
        backend_state: String,
        #[serde(rename = "Self")]
        me: Option<Node>,
        peer: Option<BTreeMap<String, Node>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Node {
        #[serde(rename = "UserID")]
        user: i64,
        #[serde(rename = "DNSName", default)]
        dns: String,
        #[serde(rename = "OS", default)]
        os: String,
        #[serde(default)]
        online: bool,
        #[serde(default)]
        last_seen: String,
    }
    // (without its service it writes nothing here, only an error)
    if json.is_empty() {
        return Tail::NoService;
    }
    let Ok(Net { backend_state, me: Some(me), peer }) = serde_json::from_slice::<Net>(json) else { return Tail::Off };
    if backend_state != "Running" {
        return Tail::Off;
    }
    let mut pcs: Vec<Pc> = peer
        .unwrap_or_default()
        .into_values()
        // your own computers: not your phone, nor what others share with you
        .filter(|n| n.user == me.user && matches!(n.os.as_str(), "windows" | "macOS" | "linux"))
        .filter_map(|n| {
            let host = n.dns.trim_end_matches('.').to_string();
            // (it goes into a web address)
            let plain = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || "-.".contains(c));
            let seen = chrono::DateTime::parse_from_rfc3339(&n.last_seen).ok().map(|t| t.timestamp()).filter(|t| !n.online && *t > 0);
            plain.then(|| Pc { info: known.remove(&host), host, os: n.os, is: if n.online { Is::Checking } else { Is::Off }, seen })
        })
        .collect();
    pcs.sort_by_key(|p| (p.is == Is::Off, p.name().to_lowercase()));
    Tail::On(pcs)
}

/// Keep what the PCs said. One that left your Tailscale is forgotten.
pub fn remember(pcs: &[Pc]) {
    let all: BTreeMap<&str, &Status> = pcs.iter().filter_map(|p| Some((p.host.as_str(), p.info.as_ref()?))).collect();
    let f = file();
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(f.parent().unwrap_or(&f))?;
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string(&all)?)?;
        std::fs::rename(tmp, &f)
    };
    if let Err(e) = write() {
        eprintln!("dusk-remote: couldn't save {}: {e}", f.display());
    }
}

/// Ask TailRemote on `host` what it is; None when it doesn't answer within `secs`.
pub fn ask(host: &str, secs: u32) -> Option<Status> {
    serde_json::from_str(&sys::output("curl", &["-sf", "--max-time", &secs.to_string(), "--max-filesize", "1000000", &format!("https://{host}:{PORT}/api/status")])).ok()
}

/// Its screen, in a window of its own (a browser's app mode), or else in your browser.
pub fn open(host: &str) {
    let url = format!("https://{host}:{PORT}/");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let browser = ["chromium", "google-chrome-stable", "brave", "microsoft-edge-stable"].into_iter().find(|b| std::env::split_paths(&path).any(|d| d.join(b).is_file()));
    let mut c = Command::new("setsid");
    match browser {
        Some(b) => c.args(["-f", b, &format!("--app={url}")]),
        None => c.args(["-f", "xdg-open", &url]),
    };
    let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// The wake signal: six bytes FF, then the adapter's address 16 times.
fn packet(mac: &str) -> Option<Vec<u8>> {
    let mac: Option<Vec<u8>> = mac.split([':', '-']).map(|b| u8::from_str_radix(b, 16).ok()).collect();
    let mac = mac.filter(|m| m.len() == 6)?;
    Some([vec![0xff; 6], mac.repeat(16)].concat())
}

/// Send it to every adapter; one that can't be reached doesn't stop the others.
pub fn wake(lan: &[Lan]) {
    let Ok(s) = UdpSocket::bind("0.0.0.0:0") else { return };
    let _ = s.set_broadcast(true);
    for l in lan {
        let to = l.broadcast.parse::<Ipv4Addr>().ok().filter(Ipv4Addr::is_private).unwrap_or(Ipv4Addr::BROADCAST);
        if let Some(p) = packet(&l.mac) {
            let _ = s.send_to(&p, (to, 9));
        }
    }
}

fn within(ip: Ipv4Addr, subnet: &str) -> bool {
    let Some((net, bits)) = subnet.split_once('/').and_then(|(n, b)| Some((n.parse::<Ipv4Addr>().ok()?, b.parse::<u32>().ok().filter(|b| (1..=32).contains(b))?))) else { return false };
    (u32::from(ip) ^ u32::from(net)) >> (32 - bits) == 0
}

/// Is this laptop on the PC's own network, where a wake signal can reach it?
pub fn near(lan: &[Lan]) -> bool {
    lan.iter().any(|l| {
        // the address this laptop would use to get there; nothing is sent
        let me = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
            s.set_broadcast(true)?;
            s.connect((l.subnet.split('/').next().unwrap_or_default(), 9))?;
            s.local_addr()
        });
        matches!(me.map(|a| a.ip()), Ok(IpAddr::V4(ip)) if within(ip, &l.subnet))
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn status(name: &str) -> Status {
        serde_json::from_str(&format!(
            r#"{{"name":"{name}","platform":"windows","deviceType":"laptop","remoteUnlock":true,"launchAtLogin":true,
                "displays":[{{"id":1,"pixelWidth":1920,"pixelHeight":1080,"refreshRate":60,"primary":false}},{{"id":2,"pixelWidth":2560,"pixelHeight":1440,"refreshRate":165,"primary":true}}],
                "lan":[{{"mac":"02:00:00:00:00:01","ip":"10.9.8.7","broadcast":"10.9.8.255","subnet":"10.9.8.0/24"}}],"update":{{"current":"2.4.0","state":"idle"}}}}"#
        ))
        .unwrap()
    }

    pub fn pc(host: &str, is: Is, info: Option<Status>) -> Pc {
        Pc { host: format!("{host}.tail.ts.net"), os: "windows".into(), is, seen: None, info }
    }

    #[test]
    fn your_own_computers() {
        let node = |dns: &str, os: &str, user: i64, on: bool| format!(r#""{dns}{os}":{{"UserID":{user},"DNSName":"{dns}","OS":"{os}","Online":{on},"LastSeen":"{}"}}"#, if on { "0001-01-01T00:00:00Z" } else { "2026-12-23T04:00:00Z" });
        let net = |state: &str, peers: &str| format!(r#"{{"BackendState":"{state}","Self":{{"UserID":1}},"Peer":{peers}}}"#);
        let peers = [node("zed.t.ts.net.", "windows", 1, true), node("attic.t.ts.net.", "linux", 1, false), node("phone.t.ts.net.", "android", 1, true), node("friend.t.ts.net.", "windows", 2, true), node("a b;c", "linux", 1, true), node("", "linux", 1, true)];
        let known = || BTreeMap::from([("attic.t.ts.net".to_string(), status("Attic"))]);
        let Tail::On(pcs) = parse(net("Running", &format!("{{{}}}", peers.join(","))).as_bytes(), known()) else { panic!() };
        assert_eq!(pcs.iter().map(|p| (p.name(), p.is, p.seen.is_some())).collect::<Vec<_>>(), [("zed", Is::Checking, false), ("Attic", Is::Off, true)]);
        assert_eq!(pcs[1].screen().map(|s| s.pixel_width), Some(2560), "the main screen");
        assert_eq!(parse(net("Running", "null").as_bytes(), known()), Tail::On(vec![]));
        assert_eq!(parse(net("Stopped", "{}").as_bytes(), known()), Tail::Off);
        assert_eq!(parse(net("NeedsLogin", "null").as_bytes(), known()), Tail::Off);
        assert_eq!(parse(b"{}", known()), Tail::Off);
        assert_eq!(parse(b"", known()), Tail::NoService);
    }

    #[test]
    fn only_tailremote_counts() {
        assert!(serde_json::from_str::<Status>(r#"{"name":"a router"}"#).is_err());
        let s = status("Box");
        assert_eq!(serde_json::from_str::<Status>(&serde_json::to_string(&s).unwrap()).unwrap(), s, "kept as it was");
    }

    #[test]
    fn wake_signal() {
        let p = packet("02:00:00:00:00:0A").unwrap();
        assert_eq!((p.len(), &p[..6], &p[6..12], &p[96..]), (102, &[0xff; 6][..], &[2, 0, 0, 0, 0, 10][..], &[2, 0, 0, 0, 0, 10][..]));
        assert_eq!(packet("02-00-00-00-00-0a"), Some(p));
        assert!(["", "02:00", "02:00:00:00:00:zz", "02:00:00:00:00:00:01"].iter().all(|m| packet(m).is_none()));
    }

    #[test]
    fn same_network() {
        let ip = Ipv4Addr::new(192, 168, 1, 20);
        assert!(within(ip, "192.168.1.0/24") && within(ip, "192.168.0.0/16"));
        assert!(["192.168.0.0/24", "", "192.168.1.0", "192.168.1.0/0", "192.168.1.0/40"].iter().all(|n| !within(ip, n)));
    }
}
