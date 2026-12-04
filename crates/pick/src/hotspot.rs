//! Portable hotspot that shares the Wi-Fi connection, plus reading the connected network's
//! password to share it as a QR code.
//!
//! The laptop stays on its Wi-Fi network: a second, virtual interface (`dusk-ap`) on the same
//! card runs the access point, and NetworkManager's "shared" mode hands out addresses (with
//! dnsmasq) and NATs to the uplink. The card can run only one channel, so the hotspot follows
//! the channel of the network it's on.
//!
//! Creating the interface needs root, once per boot: `sudo iw`. The first time, sudo wants the
//! password typed in the quick settings panel (no polkit agent needed); with it we also install
//! a sudoers rule allowing just that `iw` command, so it never asks again. Stopping the hotspot
//! doesn't remove the interface, only tells NetworkManager to leave it alone.

use dusk_core::sys::{nmcli_fields, output};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

pub const IFACE: &str = "dusk-ap";
pub const CON: &str = "dusk-hotspot";
pub const SUDOERS: &str = "/etc/sudoers.d/dusk-hotspot";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hotspot {
    pub ssid: String,
    pub password: String,
    pub on: bool,
}

pub enum StartErr {
    /// sudo wants the user's password to create the interface.
    NeedPassword,
    Msg(String),
}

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

pub fn have_dnsmasq() -> bool {
    let path = std::env::var("PATH").unwrap_or_default();
    let found = path.split(':').chain(["/usr/bin", "/usr/sbin", "/sbin"]).any(|d| Path::new(d).join("dnsmasq").exists());
    found
}

fn iface_exists() -> bool {
    Path::new("/sys/class/net").join(IFACE).exists()
}

fn profile_exists() -> bool {
    output("nmcli", &["-t", "-f", "NAME", "connection", "show"]).lines().any(|l| nmcli_fields(l).first().map(String::as_str) == Some(CON))
}

pub fn is_on() -> bool {
    output("nmcli", &["-t", "-f", "NAME", "connection", "show", "--active"]).lines().any(|l| nmcli_fields(l).first().map(String::as_str) == Some(CON))
}

/// Current settings and state; creates the profile (with a fresh password) the first time.
pub fn read() -> Hotspot {
    if !profile_exists() {
        let _ = create();
    }
    let s = output("nmcli", &["-s", "-g", "802-11-wireless.ssid,802-11-wireless-security.psk", "connection", "show", CON]);
    let mut l = s.lines();
    Hotspot { ssid: unescape_g(l.next().unwrap_or("")), password: unescape_g(l.next().unwrap_or("")), on: is_on() }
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

/// Run `sudo ARGS`; `password` None = don't ask (`-n`), else feed it on stdin.
/// Ok(()) or Err(lower-cased stderr).
fn sudo(args: &[&str], password: Option<&str>) -> Result<(), String> {
    let mut a = vec![];
    match password {
        Some(_) => a.extend(["-S", "-p", ""]),
        None => a.push("-n"),
    }
    a.extend_from_slice(args);
    let mut child = Command::new("sudo")
        .args(&a)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("sudo: {e}"))?;
    if let Some(mut i) = child.stdin.take() {
        if let Some(pw) = password {
            let _ = writeln!(i, "{pw}");
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).to_lowercase())
    }
}

/// The sudoers rule letting `user` create the hotspot interface without a password.
pub fn sudoers_rule(user: &str) -> Option<String> {
    let ok = !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) && !user.starts_with('-');
    ok.then(|| {
        format!(
            "# Written by Dusk: lets the quick settings hotspot create its interface without a password.\n\
             {user} ALL=(root) NOPASSWD: /usr/bin/iw dev * interface add {IFACE} type __ap addr *\n"
        )
    })
}

/// Install the sudoers rule (checked by visudo first, so a bad file can't break sudo).
fn install_rule(password: &str) {
    let user = std::env::var("USER").unwrap_or_default();
    let Some(rule) = sudoers_rule(&user) else { return };
    let tmp = std::env::temp_dir().join(format!("dusk-sudoers-{}", std::process::id()));
    if std::fs::write(&tmp, rule).is_err() {
        return;
    }
    // sudo skips dotted names in sudoers.d, so the file only counts once visudo approves it
    let script = format!(
        "t=/etc/sudoers.d/.dusk-hotspot.tmp; install -m 0440 -o root -g root \"$1\" $t && visudo -cqf $t && mv $t {SUDOERS} || {{ rm -f $t; exit 1; }}"
    );
    let _ = sudo(&["sh", "-c", &script, "sh", tmp.to_str().unwrap_or_default()], Some(password));
    let _ = std::fs::remove_file(&tmp);
}

/// Create the virtual interface as root. `password` None = try without asking (the sudoers
/// rule, or sudo still remembering the password).
fn add_iface(card: &str, mac: &str, password: Option<&str>) -> Result<(), StartErr> {
    let r = sudo(&["/usr/bin/iw", "dev", card, "interface", "add", IFACE, "type", "__ap", "addr", mac], password);
    let err = match r {
        Ok(()) => {
            if let Some(pw) = password {
                install_rule(pw);
            }
            return Ok(());
        }
        Err(e) => e,
    };
    if err.contains("locked") || err.contains("failed login") {
        Err(StartErr::Msg("Too many wrong tries: sudo is locked for ~10 minutes".into()))
    } else if password.is_none() && err.contains("password") {
        Err(StartErr::NeedPassword)
    } else if err.contains("incorrect password") || err.contains("sorry, try again") {
        Err(StartErr::Msg("Wrong password (3 wrong tries lock sudo for 10 min)".into()))
    } else if err.contains("not in the sudoers") || err.contains("not allowed") {
        Err(StartErr::Msg("Your account can't use sudo".into()))
    } else {
        Err(StartErr::Msg(format!("Couldn't create the hotspot interface: {}", err.lines().next().unwrap_or("").trim())))
    }
}

/// Turn the hotspot on. Blocks for a few seconds.
pub fn start(password: Option<&str>) -> Result<(), StartErr> {
    if !have_dnsmasq() {
        return Err(StartErr::Msg("Needs dnsmasq: sudo pacman -S dnsmasq".into()));
    }
    let card = wifi_dev().ok_or_else(|| StartErr::Msg("No Wi-Fi card".into()))?;
    if output("nmcli", &["radio", "wifi"]).trim() != "enabled" {
        let _ = run("nmcli", &["radio", "wifi", "on"]);
    }
    let addr = std::fs::read_to_string(format!("/sys/class/net/{card}/address")).unwrap_or_default();
    let mac = ap_mac(&addr).ok_or_else(|| StartErr::Msg("Can't read the Wi-Fi card's address".into()))?;
    if !profile_exists() {
        create().map_err(StartErr::Msg)?;
    }
    if !iface_exists() {
        add_iface(&card, &mac, password)?;
        // NetworkManager needs a moment to notice the new interface
        for _ in 0..30 {
            if output("nmcli", &["-t", "-f", "DEVICE", "device"]).lines().any(|l| l == IFACE) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    // one radio, one channel: the hotspot has to sit on the uplink's
    let info = output("iw", &["dev", &card, "info"]);
    let (ch, freq) = channel_of(&info).unwrap_or((6, 2437));
    let band = if freq < 3000 { "bg" } else { "a" };
    let ch = ch.to_string();
    run("nmcli", &["device", "set", IFACE, "managed", "yes"]).map_err(StartErr::Msg)?;
    run("nmcli", &["connection", "modify", CON, "802-11-wireless.band", band, "802-11-wireless.channel", &ch, "802-11-wireless.cloned-mac-address", &mac])
        .map_err(StartErr::Msg)?;
    run("nmcli", &["--wait", "25", "connection", "up", CON, "ifname", IFACE]).map(|_| ()).map_err(|e| {
        let _ = run("nmcli", &["device", "set", IFACE, "managed", "no"]);
        StartErr::Msg(if freq >= 5000 { format!("{e} (5 GHz channel {ch} may not allow a hotspot)") } else { e })
    })
}

pub fn stop() -> Result<(), String> {
    let r = run("nmcli", &["connection", "down", CON]).map(|_| ());
    // keep NetworkManager from joining networks on the leftover interface
    if iface_exists() {
        let _ = run("nmcli", &["device", "set", IFACE, "managed", "no"]);
    }
    r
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
