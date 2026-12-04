//! The LocalSend v2 protocol: what devices say about themselves, and the upload offer.
//! <https://github.com/localsend/protocol>

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::Ipv4Addr;

pub const PORT: u16 = 53317;
pub const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
pub const API: &str = "/api/localsend/v2";

/// A device announcing itself (multicast), registering, or offering files.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub alias: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub device_model: Option<String>,
    #[serde(default)]
    pub device_type: Option<String>,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub download: Option<bool>,
    /// true on the first multicast ("who's there?"), false on replies (v1 called it `announcement`).
    #[serde(default, alias = "announcement", skip_serializing_if = "Option::is_none")]
    pub announce: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileMeta {
    pub id: String,
    pub file_name: String,
    pub size: u64,
    #[serde(default)]
    pub file_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// For a text message: the text itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Prepare {
    pub info: Info,
    pub files: HashMap<String, FileMeta>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub session_id: String,
    /// file id → upload token
    pub files: HashMap<String, String>,
}

/// A device seen on the network (what the send popup lists).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Peer {
    pub alias: String,
    pub ip: String,
    pub port: u16,
    pub protocol: String,
    #[serde(default)]
    pub device_type: String,
    #[serde(default)]
    pub device_model: String,
    pub fingerprint: String,
    /// Unix seconds when last heard from.
    #[serde(default)]
    pub seen: u64,
}

impl Peer {
    pub fn from_info(i: &Info, ip: String) -> Peer {
        Peer {
            alias: i.alias.clone(),
            ip,
            port: i.port.unwrap_or(PORT),
            protocol: i.protocol.clone().unwrap_or_else(|| "https".into()),
            device_type: i.device_type.clone().unwrap_or_default(),
            device_model: i.device_model.clone().unwrap_or_default(),
            fingerprint: i.fingerprint.clone(),
            seen: now(),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}://{}:{}{API}/{path}", if self.protocol == "http" { "http" } else { "https" }, self.ip, self.port)
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Random hex (session ids, upload tokens, file ids).
pub fn random_hex(bytes: usize) -> String {
    use std::io::Read;
    let mut b = vec![0u8; bytes];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        for (i, x) in b.iter_mut().enumerate() {
            *x = (t >> ((i % 16) * 8)) as u8 ^ (std::process::id() as u8).wrapping_mul(i as u8 + 1);
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------------------------------------------------------------- peers seen by the service

fn peers_file() -> std::path::PathBuf {
    dusk_core::sys::cache_dir().join("localsend-peers.json")
}

/// Devices the service has heard from in the last `max_age` seconds.
pub fn load_peers(max_age: u64) -> Vec<Peer> {
    let v: Vec<Peer> = std::fs::read_to_string(peers_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let now = now();
    v.into_iter().filter(|p| now.saturating_sub(p.seen) <= max_age).collect()
}

pub fn record_peer(p: Peer) {
    let mut v = load_peers(3600);
    v.retain(|o| o.fingerprint != p.fingerprint && !(o.ip == p.ip && o.port == p.port));
    v.push(p);
    let _ = std::fs::create_dir_all(dusk_core::sys::cache_dir());
    let tmp = peers_file().with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_string(&v).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, peers_file());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_announcement() {
        let j = r#"{"alias":"Pixel","version":"2.1","deviceModel":"Google","deviceType":"mobile","fingerprint":"abc","port":53317,"protocol":"https","download":false,"announce":true}"#;
        let i: Info = serde_json::from_str(j).unwrap();
        assert_eq!(i.announce, Some(true));
        assert_eq!(i.device_type.as_deref(), Some("mobile"));
        let v1: Info = serde_json::from_str(r#"{"alias":"Old","fingerprint":"x","announcement":true}"#).unwrap();
        assert_eq!(v1.announce, Some(true));
        let p = Peer::from_info(&i, "192.168.1.5".into());
        assert_eq!(p.url("info"), "https://192.168.1.5:53317/api/localsend/v2/info");
    }

    #[test]
    fn parses_an_offer() {
        let j = r#"{"info":{"alias":"Pixel","version":"2.0","fingerprint":"f"},"files":{"a1":{"id":"a1","fileName":"IMG_1.jpg","size":1234,"fileType":"image/jpeg","sha256":null,"preview":null}}}"#;
        let p: Prepare = serde_json::from_str(j).unwrap();
        assert_eq!(p.files["a1"].file_name, "IMG_1.jpg");
        assert_eq!(random_hex(8).len(), 16);
    }
}
