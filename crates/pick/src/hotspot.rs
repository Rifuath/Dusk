//! Portable hotspot that shares the Wi-Fi connection, plus reading the connected network's
//! password to share it as a QR code.
//!
//! The laptop stays on its Wi-Fi network: a second, virtual interface (`dusk-ap`) on the same
//! card runs the access point with hostapd, dnsmasq hands out addresses and nftables NATs the
//! clients to the uplink. The card can run only one channel, so the hotspot follows the
//! channel of the network it's on. NetworkManager can't run it: its wpa_supplicant puts the
//! interface in station mode first, and cards allowing one station interface (Intel) refuse.
//!
//! All that needs root, so a small helper script (`hotspot-helper.sh`, built into this
//! binary) is installed as root with a sudoers rule allowing just it. The first time, sudo
//! wants the password typed in the quick settings panel (no polkit agent needed); after that
//! it never asks again, unless a newer Dusk ships a changed helper.
//!
//! While it's on, its devices can be paused one by one (no internet, still connected), it can
//! be locked (hostapd takes only the devices that were on it), and all of them together can
//! have a data limit (an nftables quota), counted from when it was turned on.
//!
//! The name and password live in the NetworkManager profile `dusk-hotspot` (never activated).
use dusk_core::sys::{nmcli_fields, output};
use dusk_core::root::Helper;
use dusk_core::Config;
use std::path::Path;
use std::process::{Command, Stdio};

pub const IFACE: &str = "dusk-ap";
pub const CON: &str = "dusk-hotspot";
const HELPER: Helper = Helper { name: "hotspot", src: include_str!("hotspot-helper.sh"), purpose: "the quick settings hotspot start and stop" };
/// Where the helper keeps hostapd's pid while the hotspot runs.
const HOSTAPD_PID: &str = "/run/dusk-hotspot/hostapd.pid";
const RUN: &str = "/run/dusk-hotspot";
pub const MB: u64 = 1_000_000;
/// The most a limit can be: 100 TB.
const MAX_MB: u64 = 100_000_000;

/// A device that's on the hotspot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub mac: String,
    /// What it calls itself, or something to tell it by.
    pub name: String,
    /// Down and up, since it joined.
    pub bytes: u64,
    pub paused: bool,
}

/// How a running hotspot is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub devices: Vec<Device>,
    pub locked: bool,
    /// What went through since it was turned on (None: not known).
    pub used: Option<u64>,
    /// The data limit has stopped something.
    pub reached: bool,
}

/// The connected devices from `iw dev dusk-ap station dump`: (address, bytes down and up).
/// One that's still trying the password isn't connected yet.
fn stations(dump: &str) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64, bool)> = vec![];
    for l in dump.lines() {
        let mut w = l.split_whitespace();
        match (w.next(), w.next(), w.next()) {
            (Some("Station"), Some(mac), _) => v.push((mac.to_string(), 0, false)),
            (Some("rx" | "tx"), Some("bytes:"), Some(n)) => {
                if let Some(s) = v.last_mut() {
                    s.1 += n.parse::<u64>().unwrap_or(0);
                }
            }
            (Some("authorized:"), Some("yes"), _) => {
                if let Some(s) = v.last_mut() {
                    s.2 = true;
                }
            }
            _ => {}
        }
    }
    v.into_iter().filter(|s| s.2).map(|s| (s.0, s.1)).collect()
}

/// A device's name from dnsmasq's leases ("expiry mac ip name id").
fn name_of(leases: &str, mac: &str) -> String {
    let f = leases.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|f| f.get(1) == Some(&mac));
    match f.as_ref().and_then(|f| f.get(3)) {
        Some(n) if *n != "*" => n.to_string(),
        _ => format!("Device {}", mac.get(mac.len().saturating_sub(5)..).unwrap_or(mac)),
    }
}

/// Who's connected (no root needed).
pub fn devices() -> Vec<Device> {
    let read = |f: &str| std::fs::read_to_string(format!("{RUN}/{f}")).unwrap_or_default();
    let (leases, paused) = (read("leases"), read("paused"));
    let mut v: Vec<Device> = stations(&output("iw", &["dev", IFACE, "station", "dump"]))
        .into_iter()
        .map(|(mac, bytes)| Device { name: name_of(&leases, &mac), paused: paused.lines().any(|l| l == mac), bytes, mac })
        .collect();
    v.sort_by_key(|d| (d.name.to_lowercase(), d.mac.clone()));
    v
}

/// ("used N", "over N") from the helper: bytes, and whether the limit refused anything.
fn parse_status(s: &str) -> (Option<u64>, bool) {
    let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)?.trim().parse::<u64>().ok());
    (get("used "), get("over ").is_some_and(|n| n > 0))
}

pub fn live() -> Live {
    if !is_on() {
        return Live::default();
    }
    let (used, reached) = HELPER.run(&["status"], "").map(|s| parse_status(&s)).unwrap_or_default();
    Live { devices: devices(), locked: Path::new(RUN).join("locked").exists(), used, reached }
}

/// No internet for this device (it stays connected), or internet again.
pub fn pause(mac: &str, on: bool) -> Result<(), StartErr> {
    HELPER.run(&[if on { "pause" } else { "resume" }, mac], "").map(|_| ())
}

/// Nobody new can join; the devices on it now stay, and may leave and come back.
pub fn lock(on: bool) -> Result<(), StartErr> {
    HELPER.run(&[if on { "lock" } else { "unlock" }], "").map(|_| ())
}

pub fn limit_mb() -> u64 {
    Config::load().hotspot.data_limit_mb.min(MAX_MB)
}

/// Keep the limit (0: none) and, when the hotspot is on, use it right away.
pub fn set_limit(mb: u64) -> Result<(), StartErr> {
    let mut cfg = Config::load();
    cfg.hotspot.data_limit_mb = mb.min(MAX_MB);
    cfg.save().map_err(|e| StartErr::Msg(e.to_string()))?;
    if is_on() {
        HELPER.run(&["limit", &(limit_mb() * MB).to_string()], "")?;
    }
    Ok(())
}

/// "5", "1.5 GB", "500mb", "2 tb" in MB; nothing, 0 or "unlimited" is 0: no limit.
pub fn parse_limit(s: &str) -> Option<u64> {
    let s = s.trim().to_lowercase().replace(',', ".");
    if s.is_empty() || s == "unlimited" || s == "off" || s == "none" {
        return Some(0);
    }
    let cut = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    let n: f64 = s[..cut].parse().ok()?;
    let mb = n * match s[cut..].trim() {
        "" | "g" | "gb" => 1000.0,
        "m" | "mb" => 1.0,
        "t" | "tb" => 1_000_000.0,
        _ => return None,
    };
    // something too small to mean isn't "no limit"
    (mb == 0.0 || (1.0..=MAX_MB as f64).contains(&mb)).then_some(mb.round() as u64)
}

/// "Unlimited", "500 MB", "1.5 GB".
pub fn limit_label(mb: u64) -> String {
    match mb {
        0 => "Unlimited".into(),
        1..=999 => format!("{mb} MB"),
        1000..=999_999 => format!("{} GB", (mb as f64 / 10.0).round() / 100.0),
        _ => format!("{} TB", (mb as f64 / 10_000.0).round() / 100.0),
    }
}

/// The slider's stops in MB; after the last comes "Unlimited".
const STOPS: [u64; 13] = [100, 250, 500, 1000, 2000, 3000, 5000, 10_000, 15_000, 20_000, 30_000, 50_000, 100_000];

/// Where a limit is on the slider, 0 to 1 (one between two stops is between them).
pub fn limit_pos(mb: u64) -> f64 {
    let n = STOPS.len() as f64;
    if mb == 0 {
        return 1.0;
    }
    match STOPS.iter().position(|&s| s >= mb) {
        Some(0) => 0.0,
        Some(i) => (i as f64 - (STOPS[i] - mb) as f64 / (STOPS[i] - STOPS[i - 1]) as f64) / n,
        // more than the slider goes to: just before "Unlimited"
        None => (n - 0.5) / n,
    }
}

/// The stop nearest to a place on the slider.
pub fn limit_at(pos: f64) -> u64 {
    let i = (pos.clamp(0.0, 1.0) * STOPS.len() as f64).round() as usize;
    STOPS.get(i).copied().unwrap_or(0)
}

/// The next stop up or down; `fine` goes by 100 MB below 1 GB and by 1 GB above.
pub fn limit_step(mb: u64, up: bool, fine: bool) -> u64 {
    let last = STOPS[STOPS.len() - 1];
    match (mb, up) {
        (0, true) => 0,
        (0, false) => last,
        _ if fine => {
            let by = if mb < 1000 || (mb == 1000 && !up) { 100 } else { 1000 };
            if up { (mb / by + 1) * by } else { (mb.div_ceil(by) - 1).max(1) * by }.min(MAX_MB)
        }
        (_, true) => STOPS.iter().copied().find(|&s| s > mb).unwrap_or(0),
        (_, false) => STOPS.iter().copied().rev().find(|&s| s < mb).unwrap_or(STOPS[0].min(mb)),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hotspot {
    pub ssid: String,
    pub password: String,
    pub on: bool,
    /// The Wi-Fi network is on a channel where this card may not run a hotspot.
    pub blocked: Option<Blocked>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Blocked {
    pub channel: u32,
    /// A 5 GHz channel the router could use instead.
    pub instead: Option<u32>,
}

impl Blocked {
    fn message(&self) -> String {
        let or = self.instead.map(|c| format!(", or set the router's 5 GHz to channel {c}")).unwrap_or_default();
        format!("Your Wi-Fi is on channel {}, which doesn't allow a hotspot here. Join a 2.4 GHz network{or}", self.channel)
    }
}

pub use dusk_core::root::Err as StartErr;

/// Run a program; Ok(stdout) on success, Err(first line of stderr, or stdout) otherwise.
fn run(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(prog).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{prog}: {e}"))?;
    let so = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() {
        return Ok(so);
    }
    let se = String::from_utf8_lossy(&out.stderr);
    let msg = se.lines().chain(so.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("failed").to_string();
    Err(msg.trim_start_matches("Error: ").to_string())
}

/// The real Wi-Fi card (not our virtual interface).
pub fn wifi_dev() -> Option<String> {
    output("nmcli", &["-t", "-f", "DEVICE,TYPE", "device"]).lines().find_map(|l| {
        let f = nmcli_fields(l);
        (f.get(1).map(String::as_str) == Some("wifi") && f[0] != IFACE).then(|| f[0].clone())
    })
}

fn have(prog: &str) -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    let found = path.split(':').chain(["/usr/bin", "/usr/sbin", "/sbin"]).any(|d| Path::new(d).join(prog).exists());
    found
}

pub fn have_dnsmasq() -> bool {
    have("dnsmasq")
}

pub fn have_hostapd() -> bool {
    have("hostapd")
}

fn profile_exists() -> bool {
    output("nmcli", &["-t", "-f", "NAME", "connection", "show"]).lines().any(|l| nmcli_fields(l).first().map(String::as_str) == Some(CON))
}

/// hostapd (started by the helper) is running.
pub fn is_on() -> bool {
    let pid = std::fs::read_to_string(HOSTAPD_PID).unwrap_or_default();
    let pid = pid.trim();
    !pid.is_empty() && std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "hostapd")
}

/// Current settings and state; creates the profile (with a fresh password) the first time.
pub fn read() -> Hotspot {
    if !profile_exists() {
        let _ = create();
    }
    let s = output("nmcli", &["-s", "-g", "802-11-wireless.ssid,802-11-wireless-security.psk", "connection", "show", CON]);
    let mut l = s.lines();
    Hotspot { ssid: unescape_g(l.next().unwrap_or("")), password: unescape_g(l.next().unwrap_or("")), on: is_on(), blocked: wifi_dev().and_then(|c| blocked(&c)) }
}

/// `nmcli -g` escapes ':' and '\' in values.
fn unescape_g(s: &str) -> String {
    nmcli_fields(s).join(":")
}

fn create() -> Result<(), String> {
    let ssid = default_ssid();
    let pw = random_password();
    run(
        "nmcli",
        &[
            "connection", "add", "type", "wifi", "ifname", IFACE, "con-name", CON, "autoconnect", "no", "ssid", &ssid,
            "802-11-wireless.mode", "ap", "802-11-wireless.band", "bg",
            "ipv4.method", "shared", "ipv6.method", "disabled",
            "wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.proto", "rsn", "wifi-sec.pairwise", "ccmp", "wifi-sec.group", "ccmp",
            "wifi-sec.psk", &pw,
        ],
    )
    .map(|_| ())
}

fn default_ssid() -> String {
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    let host = host.trim();
    format!("{}-hotspot", if host.is_empty() { "dusk" } else { host })
}

/// 10 easy-to-read characters (no 0/o, 1/l).
pub fn random_password() -> String {
    const A: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut b = [0u8; 10];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut f, &mut b);
    }
    b.iter().map(|x| A[*x as usize % A.len()] as char).collect()
}

pub fn set_ssid(ssid: &str) -> Result<(), String> {
    let ssid = ssid.trim();
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("The name must be 1–32 characters".into());
    }
    run("nmcli", &["connection", "modify", CON, "802-11-wireless.ssid", ssid]).map(|_| ())
}

pub fn set_password(pw: &str) -> Result<(), String> {
    if !(8..=63).contains(&pw.len()) {
        return Err("The password must be 8–63 characters".into());
    }
    run("nmcli", &["connection", "modify", CON, "wifi-sec.psk", pw]).map(|_| ())
}

/// Channel and frequency the card is on now ("channel 13 (2472 MHz)" in `iw dev X info`).
fn channel_of(info: &str) -> Option<(u32, u32)> {
    let l = info.lines().map(str::trim).find(|l| l.starts_with("channel "))?;
    let mut w = l.split_whitespace();
    w.next();
    let ch = w.next()?.parse().ok()?;
    let freq = w.next()?.trim_start_matches('(').parse().ok()?;
    Some((ch, freq))
}

/// Channels in `iw phy X info` ("* 5180.0 MHz [36] (22.0 dBm) (no IR)"): (number, MHz, whether
/// an access point may start there). Which ones may depends on the country the card sees.
fn channels(info: &str) -> Vec<(u32, u32, bool)> {
    let one = |l: &str| {
        let (mhz, rest) = l.trim().strip_prefix("* ")?.split_once(" MHz [")?;
        let (ch, flags) = rest.split_once(']')?;
        let ok = !["no IR", "radar", "disabled"].iter().any(|w| flags.contains(w));
        Some((ch.parse().ok()?, mhz.parse::<f64>().ok()? as u32, ok))
    };
    info.lines().filter_map(one).collect()
}

/// Can't a hotspot run on the channel `card` is connected on? (One radio, one channel.)
fn blocked(card: &str) -> Option<Blocked> {
    let (channel, freq) = channel_of(&output("iw", &["dev", card, "info"]))?;
    let phy = std::fs::read_to_string(format!("/sys/class/net/{card}/phy80211/name")).ok()?;
    blocked_on(&channels(&output("iw", &["phy", phy.trim(), "info"])), channel, freq)
}

fn blocked_on(all: &[(u32, u32, bool)], channel: u32, freq: u32) -> Option<Blocked> {
    all.iter().find(|c| c.1 == freq && !c.2)?;
    Some(Blocked { channel, instead: all.iter().find(|c| (5000..5900).contains(&c.1) && c.2).map(|c| c.0) })
}

/// A MAC for the access point: the card's, marked locally administered (two interfaces on
/// one card can't share an address).
fn ap_mac(card: &str) -> Option<String> {
    let mut b: Vec<u8> = card.trim().split(':').map(|h| u8::from_str_radix(h, 16).ok()).collect::<Option<_>>()?;
    if b.len() != 6 {
        return None;
    }
    let orig = b.clone();
    b[0] = (b[0] | 0x02) & !0x01;
    if b == orig {
        b[5] ^= 0x01;
    }
    Some(b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":"))
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

/// Turn the hotspot on. `password` is the user's, for sudo, when it asked (installs the
/// helper). Blocks for a few seconds.
pub fn start(password: Option<&str>) -> Result<(), StartErr> {
    start_from(password, 0)
}

/// Off and on again, with what was used and who was paused kept (a new name or password, or a
/// newer helper). Everyone has to join again, so it isn't locked any more.
pub fn restart(password: Option<&str>) -> Result<(), StartErr> {
    if let Some(pw) = password {
        HELPER.install(pw)?;
    }
    let was = live();
    start_from(None, was.used.unwrap_or(0))?;
    for d in was.devices.iter().filter(|d| d.paused) {
        let _ = pause(&d.mac, true);
    }
    Ok(())
}

/// [`start`], with `used` bytes of the data limit gone already.
fn start_from(password: Option<&str>, used: u64) -> Result<(), StartErr> {
    if !have_hostapd() {
        return Err(StartErr::Msg("Needs hostapd: sudo pacman -S hostapd".into()));
    }
    if !have_dnsmasq() {
        return Err(StartErr::Msg("Needs dnsmasq: sudo pacman -S dnsmasq".into()));
    }
    let card = wifi_dev().ok_or_else(|| StartErr::Msg("No Wi-Fi card".into()))?;
    if output("nmcli", &["radio", "wifi"]).trim() != "enabled" {
        let _ = run("nmcli", &["radio", "wifi", "on"]);
    }
    let addr = std::fs::read_to_string(format!("/sys/class/net/{card}/address")).unwrap_or_default();
    let mac = ap_mac(&addr).ok_or_else(|| StartErr::Msg("Can't read the Wi-Fi card's address".into()))?;
    let hs = read();
    if hs.ssid.is_empty() || hs.password.len() < 8 {
        return Err(StartErr::Msg("Set the hotspot's name and password first".into()));
    }
    if let Some(b) = blocked(&card) {
        return Err(StartErr::Msg(b.message()));
    }
    if let Some(pw) = password {
        HELPER.install(pw)?;
    }
    // one radio, one channel: the hotspot has to sit on the uplink's
    let info = output("iw", &["dev", &card, "info"]);
    let (ch, freq) = channel_of(&info).unwrap_or((6, 2437));
    let input = format!("{}\n{}\n", hex(&hs.ssid), hs.password);
    HELPER.run(&["start", &card, &ch.to_string(), &mac, &(limit_mb() * MB).to_string(), &used.to_string()], &input).map(|_| ()).map_err(|e| match e {
        StartErr::Msg(m) if freq >= 5000 => StartErr::Msg(format!("{m} (5 GHz channel {ch} may not allow a hotspot)")),
        e => e,
    })
}

/// Turn it off. Asks for the password only when Dusk was updated while it was on.
pub fn stop(password: Option<&str>) -> Result<(), StartErr> {
    if !Path::new(&HELPER.path()).exists() {
        return Ok(());
    }
    if let Some(pw) = password {
        HELPER.install(pw)?;
    }
    HELPER.run(&["stop"], "").map(|_| ())
}

/// The network the Wi-Fi card is connected to: (ssid, password; None = open network).
pub fn current_network() -> Result<(String, Option<String>), String> {
    let card = wifi_dev().ok_or("No Wi-Fi card")?;
    let name = output("nmcli", &["-g", "GENERAL.CONNECTION", "device", "show", &card]);
    let name = name.trim();
    if name.is_empty() || name == "--" {
        return Err("Not connected to a network".into());
    }
    let s = output("nmcli", &["-s", "-g", "802-11-wireless.ssid,802-11-wireless-security.key-mgmt,802-11-wireless-security.psk", "connection", "show", name]);
    let mut l = s.lines();
    let ssid = unescape_g(l.next().unwrap_or(""));
    let mgmt = l.next().unwrap_or("").trim().to_string();
    let psk = unescape_g(l.next().unwrap_or(""));
    if ssid.is_empty() {
        return Err("Not connected to a network".into());
    }
    match mgmt.as_str() {
        "" | "none" | "owe" => Ok((ssid, None)),
        "wpa-psk" | "sae" if !psk.is_empty() => Ok((ssid, Some(psk))),
        "wpa-psk" | "sae" => Err("The password isn't saved on this computer".into()),
        _ => Err("Can't share an enterprise (802.1X) network".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_parse() {
        let info = "Interface wlo1\n\tssid Redmi\n\ttype managed\n\tchannel 13 (2472 MHz), width: 20 MHz, center1: 2472 MHz\n";
        assert_eq!(channel_of(info), Some((13, 2472)));
        assert_eq!(channel_of("Interface wlo1\n\ttype managed\n"), None);
    }

    #[test]
    fn channels_that_allow_a_hotspot() {
        let info = "\t\t\t* 2412.0 MHz [1] (22.0 dBm)\n\t\t\t* 5180.0 MHz [36] (22.0 dBm) (no IR)\n\t\t\t* 5260.0 MHz [52] (22.0 dBm) (no IR, radar detection)\n\t\t\t* 5340.0 MHz [68] (disabled)\n\t\t\t* 5745.0 MHz [149] (22.0 dBm)\n\t\t * AP\n";
        let all = channels(info);
        assert_eq!(all.iter().map(|c| (c.0, c.2)).collect::<Vec<_>>(), [(1, true), (36, false), (52, false), (68, false), (149, true)]);
        assert_eq!(blocked_on(&all, 36, 5180), Some(Blocked { channel: 36, instead: Some(149) }));
        assert_eq!(blocked_on(&all, 1, 2412), None);
        assert_eq!(blocked_on(&all, 149, 5745), None);
        // a channel iw doesn't list: let hostapd decide
        assert_eq!(blocked_on(&all, 13, 2472), None);
    }

    #[test]
    fn devices_are_read() {
        let dump = "Station aa:bb:cc:dd:ee:01 (on dusk-ap)\n\trx bytes:\t1000\n\ttx bytes:\t500\n\tauthorized:\tyes\nStation aa:bb:cc:dd:ee:02 (on dusk-ap)\n\trx bytes:\t9\n\tauthorized:\tno\n";
        assert_eq!(stations(dump), [("aa:bb:cc:dd:ee:01".to_string(), 1500)]);
        let leases = "1 aa:bb:cc:dd:ee:01 192.168.73.10 Pixel-8 *\n1 aa:bb:cc:dd:ee:03 192.168.73.11 * *\n";
        assert_eq!(name_of(leases, "aa:bb:cc:dd:ee:01"), "Pixel-8");
        assert_eq!(name_of(leases, "aa:bb:cc:dd:ee:03"), "Device ee:03");
        assert_eq!(name_of("", "aa:bb:cc:dd:ee:04"), "Device ee:04");
        assert_eq!(parse_status("used 1234\nover 7\n"), (Some(1234), true));
        assert_eq!(parse_status("used 1234\nover \n"), (Some(1234), false));
        assert_eq!(parse_status("used \nover \n"), (None, false));
    }

    #[test]
    fn limits_are_typed_and_shown() {
        for (s, mb) in [("5", 5000), ("1.5 GB", 1500), ("1,5gb", 1500), ("500 mb", 500), ("2tb", 2_000_000), ("", 0), ("0", 0), ("Unlimited", 0)] {
            assert_eq!(parse_limit(s), Some(mb), "{s}");
        }
        for s in ["lots", "5 kb", "0.0001", "-3", "1.2.3", "999 tb"] {
            assert_eq!(parse_limit(s), None, "{s}");
        }
        assert_eq!([0, 500, 1000, 1500, 100_000, 2_000_000].map(limit_label), ["Unlimited", "500 MB", "1 GB", "1.5 GB", "100 GB", "2 TB"]);
    }

    #[test]
    fn the_slider_goes_both_ways() {
        for s in STOPS.into_iter().chain([0]) {
            assert_eq!(limit_at(limit_pos(s)), s);
        }
        assert!(limit_pos(1500) > limit_pos(1000) && limit_pos(1500) < limit_pos(2000));
        assert!(limit_pos(MAX_MB) < 1.0);
        assert_eq!((limit_step(0, false, false), limit_step(100_000, true, false), limit_step(0, true, false)), (100_000, 0, 0));
        assert_eq!((limit_step(1500, true, false), limit_step(1500, false, false), limit_step(100, false, false)), (2000, 1000, 100));
        assert_eq!((limit_step(1000, false, true), limit_step(1000, true, true), limit_step(5500, false, true), limit_step(100, false, true)), (900, 2000, 5000, 100));
    }

    #[test]
    fn mac_is_local_and_different() {
        assert_eq!(ap_mac("40:ec:99:c3:ab:ef\n").as_deref(), Some("42:ec:99:c3:ab:ef"));
        // already locally administered (a randomised address): flip the last bit instead
        assert_eq!(ap_mac("42:00:00:00:00:10").as_deref(), Some("42:00:00:00:00:11"));
        assert_eq!(ap_mac("nonsense"), None);
    }

    #[test]
    fn passwords_are_valid() {
        let p = random_password();
        assert_eq!(p.len(), 10);
        assert!(p.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
