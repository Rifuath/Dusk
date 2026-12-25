//! Cheap system readers (sysfs/procfs) and process helpers. No polling loops live here.

use std::fs;
use std::process::{Command, Stdio};

/// Run a shell command fully detached (the intermediate `sh` exits immediately,
/// so no zombies are left behind).
/// The D-Bus session (or system) bus socket, opened here for zbus
/// (`Builder::async_io_unix_stream`). When zbus opens it itself it does so on a thread of the
/// `blocking` pool, and that thread then stays for good, waking twice a second (blocking 1.7):
/// in the bar, notifications and the password agent, all day.
pub fn bus_socket(system: bool) -> std::io::Result<std::os::unix::net::UnixStream> {
    use std::os::unix::net::UnixStream;
    let var = if system { "DBUS_SYSTEM_BUS_ADDRESS" } else { "DBUS_SESSION_BUS_ADDRESS" };
    let fallback = if system {
        "unix:path=/run/dbus/system_bus_socket".to_string()
    } else {
        format!("unix:path={}/bus", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", unsafe { libc::getuid() })))
    };
    let addr = std::env::var(var).ok().filter(|a| !a.is_empty()).unwrap_or(fallback);
    let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("no unix socket in {addr}"));
    for a in addr.split(';') {
        let Some(kv) = a.strip_prefix("unix:") else { continue };
        for (k, v) in kv.split(',').filter_map(|p| p.split_once('=')) {
            let v = unescape_bus(v);
            let r = match k {
                "path" => UnixStream::connect(&v),
                "abstract" => {
                    use std::os::linux::net::SocketAddrExt;
                    std::os::unix::net::SocketAddr::from_abstract_name(v.as_bytes()).and_then(|sa| UnixStream::connect_addr(&sa))
                }
                _ => continue,
            };
            match r {
                Ok(s) => {
                    s.set_nonblocking(true)?;
                    return Ok(s);
                }
                Err(e) => last = e,
            }
        }
    }
    Err(last)
}

/// D-Bus addresses escape bytes as %xx.
fn unescape_bus(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(x) = u8::from_str_radix(&v[i + 1..i + 3], 16) {
                out.push(x);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn spawn(cmd: &str) {
    let _ = Command::new("sh")
        .arg("-c")
        .arg(format!("setsid -f {cmd} >/dev/null 2>&1 &"))
        .stdin(Stdio::null())
        .status();
}

/// A long-running helper (`playerctl --follow`, `pactl subscribe`) gets SIGTERM when we die,
/// instead of running on under init after a restart. The kernel ties this to the *thread*
/// that spawns it: spawn from a thread that lives as long as the process.
pub fn dies_with_parent(cmd: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: prctl is async-signal-safe; it runs in the child before exec.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        })
    }
}

/// Run a program and return trimmed stdout ("" on failure).
pub fn output(prog: &str, args: &[&str]) -> String {
    Command::new(prog)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
        .unwrap_or_default()
}

/// `output`, asked in the background: several at once take as long as the slowest.
pub fn ask(prog: &'static str, args: &'static [&'static str]) -> impl FnOnce() -> String {
    let t = std::thread::spawn(move || output(prog, args));
    move || t.join().unwrap_or_default()
}

/// Run a program, return whether it exited 0.
pub fn run_ok(prog: &str, args: &[&str]) -> bool {
    Command::new(prog)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

pub fn battery() -> Option<Battery> {
    let dir = fs::read_dir("/sys/class/power_supply").ok()?;
    for e in dir.flatten() {
        let p = e.path();
        if fs::read_to_string(p.join("type")).ok()?.trim() != "Battery" {
            continue;
        }
        let cap = fs::read_to_string(p.join("capacity")).ok()?.trim().parse().ok()?;
        let status = fs::read_to_string(p.join("status")).unwrap_or_default();
        let s = status.trim();
        // plugged in counts too: the battery's own status lags a moment behind the charger,
        // and says "Not charging" when a charge limit holds it
        return Some(Battery { percent: cap, charging: s == "Charging" || s == "Full" || plugged_in() });
    }
    None
}

/// What the battery gives right now, in watts (None: plugged in, or there's none).
pub fn battery_watts() -> Option<f64> {
    if plugged_in() {
        return None;
    }
    fs::read_dir("/sys/class/power_supply").ok()?.flatten().find_map(|e| {
        let num = |f: &str| fs::read_to_string(e.path().join(f)).ok()?.trim().parse::<f64>().ok();
        // in µW, or as µA and µV; some drivers count down with a minus
        let w = num("power_now").map(|w| w / 1e6).or_else(|| Some(num("current_now")? * num("voltage_now")? / 1e12))?.abs();
        (w > 0.1).then_some(w)
    })
}

/// A charger (mains or USB power) is connected.
pub fn plugged_in() -> bool {
    let Ok(dir) = fs::read_dir("/sys/class/power_supply") else { return false };
    dir.flatten().any(|e| {
        let p = e.path();
        matches!(fs::read_to_string(p.join("type")).unwrap_or_default().trim(), "Mains" | "USB") && fs::read_to_string(p.join("online")).unwrap_or_default().trim() == "1"
    })
}

/// True only when a battery exists and no AC adapter reports online.
pub fn on_battery() -> bool {
    let Ok(dir) = fs::read_dir("/sys/class/power_supply") else { return false };
    let mut has_bat = false;
    for e in dir.flatten() {
        let p = e.path();
        let t = fs::read_to_string(p.join("type")).unwrap_or_default();
        match t.trim() {
            "Mains" | "USB" => {
                if fs::read_to_string(p.join("online")).unwrap_or_default().trim() == "1" {
                    return false;
                }
            }
            "Battery" => has_bat = true,
            _ => {}
        }
    }
    has_bat
}

/// (idle, total) jiffies from /proc/stat, for cpu % between two samples.
pub fn cpu_sample() -> (u64, u64) {
    let s = fs::read_to_string("/proc/stat").unwrap_or_default();
    let line = s.lines().next().unwrap_or("");
    let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
    (idle, v.iter().sum())
}

/// Used memory percent from /proc/meminfo.
pub fn mem_percent() -> u8 {
    let s = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| -> f64 {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0)
    };
    let total = get("MemTotal:");
    if total == 0.0 {
        return 0;
    }
    (((total - get("MemAvailable:")) / total) * 100.0).round() as u8
}

/// Split one line of `nmcli -t` output (fields separated by ':' with '\:' escapes).
pub fn nmcli_fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for ch in line.chars() {
        if esc {
            out.last_mut().unwrap().push(ch);
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == ':' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(ch);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct WifiStatus {
    pub enabled: bool,
    pub ssid: Option<String>,
    pub signal: u8,
    pub wired: bool,
}

/// The connection now, from three `nmcli` calls at once.
pub fn wifi_status() -> WifiStatus {
    let radio = ask("nmcli", &["-t", "radio", "wifi"]);
    let devices = ask("nmcli", &["-t", "-f", "TYPE,STATE", "device"]);
    let list = output("nmcli", &["-t", "-f", "ACTIVE,SSID,SIGNAL", "device", "wifi", "list", "--rescan", "no"]);
    let radio = radio();
    let mut st = WifiStatus { enabled: radio.trim() == "enabled", ssid: None, signal: 0, wired: false };
    for l in devices().lines() {
        let f = nmcli_fields(l);
        if f.first().map(|s| s == "ethernet").unwrap_or(false) && f.get(1).map(|s| s == "connected").unwrap_or(false) {
            st.wired = true;
        }
    }
    for l in list.lines() {
        let f = nmcli_fields(l);
        if f.first().map(|s| s == "yes").unwrap_or(false) {
            st.ssid = f.get(1).cloned();
            st.signal = f.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        }
    }
    st
}

/// Default speaker: (percent, muted).
pub fn volume() -> Option<(u8, bool)> {
    level(false)
}

/// Default microphone: (percent, muted).
pub fn mic() -> Option<(u8, bool)> {
    level(true)
}

fn level(mic: bool) -> Option<(u8, bool)> {
    match crate::pulse::level(mic) {
        Some((v, muted)) => Some((v.round().min(255.0) as u8, muted)),
        None => parse_wpctl(&output("wpctl", &["get-volume", if mic { "@DEFAULT_AUDIO_SOURCE@" } else { "@DEFAULT_AUDIO_SINK@" }])),
    }
}

/// "Volume: 0.45" / "Volume: 0.45 [MUTED]" → (45, muted)
fn parse_wpctl(s: &str) -> Option<(u8, bool)> {
    let v: f64 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.0).round().clamp(0.0, 255.0) as u8, s.contains("[MUTED]")))
}

/// Bluetooth: (powered, connected device name).
pub fn bluetooth() -> Option<(bool, Option<String>)> {
    let show = output("bluetoothctl", &["show"]);
    if show.is_empty() {
        return None;
    }
    let powered = show.lines().any(|l| l.trim() == "Powered: yes");
    let mut name = None;
    if powered {
        let con = output("bluetoothctl", &["devices", "Connected"]);
        name = con.lines().next().map(|l| l.splitn(3, ' ').nth(2).unwrap_or("").to_string());
    }
    Some((powered, name))
}

/// A Bluetooth device's battery (earbuds, headphones, mice…) as BlueZ reports it, by MAC.
pub fn bt_battery(mac: &str) -> Option<u8> {
    parse_bt_battery(&output("bluetoothctl", &["info", mac]))
}

/// The first connected device's battery.
pub fn bt_connected_battery() -> Option<u8> {
    let con = output("bluetoothctl", &["devices", "Connected"]);
    let mac = con.lines().next()?.split_whitespace().nth(1)?;
    bt_battery(mac)
}

/// "Battery Percentage: 0x07 (7)" in `bluetoothctl info`.
pub fn parse_bt_battery(info: &str) -> Option<u8> {
    let l = info.lines().find_map(|l| l.trim().strip_prefix("Battery Percentage:"))?;
    l.split('(').nth(1)?.trim_end_matches(')').trim().parse().ok()
}

/// Make this the only running copy of `name` (kills an older one). Used so that
/// i3's `exec_always` on reload/restart swaps in a fresh process instead of stacking them.
pub fn replace_previous_instance(name: &str) {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let pidfile = std::path::Path::new(&dir).join(format!("{name}.pid"));
    if let Ok(s) = fs::read_to_string(&pidfile) {
        if let Ok(pid) = s.trim().parse::<u32>() {
            let comm = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim() == name && pid != std::process::id() {
                let _ = Command::new("kill").arg(pid.to_string()).status();
                // give it a moment to release its dock slot / pixmaps
                for _ in 0..20 {
                    if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
    }
    let _ = fs::write(&pidfile, std::process::id().to_string());
}

/// (used GiB, total GiB) from /proc/meminfo.
pub fn mem_gib() -> (f64, f64) {
    let s = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| -> f64 { s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(0.0) };
    let total = get("MemTotal:") / 1048576.0;
    (total - get("MemAvailable:") / 1048576.0, total)
}

/// (free bytes, total bytes) of the filesystem holding `path`.
pub fn disk_space(path: &str) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path).ok()?;
    // SAFETY: statvfs fills the zeroed struct; we only read it on success.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return None;
        }
        let bs = st.f_frsize as u64;
        Some((st.f_bavail as u64 * bs, st.f_blocks as u64 * bs))
    }
}

/// Backlight brightness in percent (laptops), None on machines without one.
pub fn brightness() -> Option<u8> {
    crate::light::get().map(|v| v.round() as u8)
}

/// Short human size: 9.2G, 512M. Powers of 1000, like Storage and file managers, so the
/// bar's "free" is the same number they show.
pub fn human(bytes: f64) -> String {
    let g = bytes / 1e9;
    if g >= 100.0 {
        format!("{:.0}G", g)
    } else if g >= 1.0 {
        format!("{:.1}G", g)
    } else {
        format!("{:.0}M", bytes / 1e6)
    }
}

pub fn cache_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| crate::config::home().join(".cache")).join("dusk")
}

// ---------------------------------------------------------------- shared toggles
// Used by the bar and the quick settings panel, so both agree on the state.

pub fn caffeine_file() -> std::path::PathBuf {
    cache_dir().join("caffeine")
}

/// The lock screen is up.
pub fn locked() -> bool {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| matches!(c.trim(), "dusk-lock" | "i3lock"))
    })
}

/// X screensaver timers for an idle lock after `idle_minutes`: (saver, cycle, dpms) seconds.
/// With dimming, the screensaver starts 10 s early (xss-lock runs `dusk-osd dim` then) and
/// the lock follows one cycle later; any input in between cancels both.
pub fn idle_timers(idle_minutes: u32, dim: bool) -> (u64, u64, u64) {
    let idle = idle_minutes as u64 * 60;
    if idle == 0 {
        return (0, 0, 0);
    }
    let dpms = idle + 300;
    if dim {
        (idle.saturating_sub(10).max(20), 10, dpms)
    } else {
        (idle, idle, dpms)
    }
}

/// Keep the screen awake: no screensaver → no auto-lock, no DPMS blanking.
pub fn set_caffeine(on: bool, cfg: &crate::Config) {
    let f = caffeine_file();
    if on {
        let _ = fs::create_dir_all(cache_dir());
        let _ = fs::write(&f, "");
        spawn("xset s off -dpms");
        spawn("notify-send -t 2500 'Caffeine on' 'The screen will stay awake'");
    } else {
        let _ = fs::remove_file(&f);
        let (s, c, dpms) = idle_timers(cfg.lock.idle_minutes, cfg.power.dim_before_lock);
        spawn(&format!("xset s {s} {c} +dpms dpms {dpms} {dpms} {dpms}"));
        spawn("notify-send -t 2500 'Caffeine off' 'Normal screen timeout'");
    }
}

/// Do-not-disturb flag file (dusk-notify only shows critical notifications while it exists).
pub fn dnd_file() -> std::path::PathBuf {
    cache_dir().join("dnd")
}

/// The player the bar shows ("firefox.instance_1_42"), kept by the bar.
pub fn player_file() -> std::path::PathBuf {
    cache_dir().join("player")
}

/// For `playerctl -p`: the player the bar shows, or any when it's gone. Without it playerctl
/// takes the first by name, playing or not.
pub fn player() -> String {
    format!("{},%any", fs::read_to_string(player_file()).unwrap_or_default().trim())
}

/// Ask dusk-bar to re-read Wi-Fi, Bluetooth, brightness and keep-awake right now
/// (it handles SIGUSR1) instead of at its next slow tick.
pub fn poke_bar() {
    // started, not waited for: looking through every program takes it 30 ms
    if let Ok(mut c) = Command::new("pkill").args(["-USR1", "-x", "dusk-bar"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        std::thread::spawn(move || c.wait());
    }
}

/// Album art from an MPRIS artUrl, as a file: file:// as it is; http(s) and data: (mpv puts
/// the cover in the URL itself) written into the cache once.
pub fn cover_file(url: &str) -> Option<std::path::PathBuf> {
    if let Some(p) = url.strip_prefix("file://") {
        return Some(std::path::PathBuf::from(percent_decode(p)));
    }
    if !url.starts_with("http") && !url.starts_with("data:") {
        return None;
    }
    let dir = cache_dir().join("covers");
    let _ = fs::create_dir_all(&dir);
    let name = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        url.hash(&mut h);
        format!("{:016x}", h.finish())
    };
    let p = dir.join(name);
    if p.exists() {
        return Some(p);
    }
    if url.starts_with("http") {
        return run_ok("curl", &["-sfL", "--max-time", "4", "-o", p.to_str()?, url]).then_some(p);
    }
    let (_, data) = url.split_once(";base64,")?;
    fs::write(&p, base64(data)?).ok()?;
    Some(p)
}

/// Standard base64 (padding and line breaks allowed); None on anything else.
fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wpctl() {
        assert_eq!(super::parse_wpctl("Volume: 0.45\n"), Some((45, false)));
        assert_eq!(super::parse_wpctl("Volume: 0.30 [MUTED]\n"), Some((30, true)));
        assert_eq!(super::parse_wpctl("Volume: 1.20"), Some((120, false)));
        assert_eq!(super::parse_wpctl(""), None);
    }

    #[test]
    fn covers_in_the_url() {
        assert_eq!(base64("aGk=").unwrap(), b"hi");
        assert_eq!(base64("SGVsbG8sIHdvcmxk").unwrap(), b"Hello, world");
        assert!(base64("a*b").is_none());
        assert_eq!(percent_decode("/a%20b.jpg"), "/a b.jpg");
    }

    #[test]
    fn bt_battery_line() {
        assert_eq!(parse_bt_battery("\tName: Buds\n\tBattery Percentage: 0x07 (7)\n"), Some(7));
        assert_eq!(parse_bt_battery("\tName: Mouse\n"), None);
    }

    #[test]
    fn bus_addresses() {
        assert_eq!(unescape_bus("/run/user/1000/my%20bus"), "/run/user/1000/my bus");
        assert_eq!(unescape_bus("/a%2"), "/a%2");
    }
    #[test]
    fn nmcli_escapes() {
        assert_eq!(nmcli_fields(r"yes:My\:Net:70"), vec!["yes", "My:Net", "70"]);
        assert_eq!(nmcli_fields("::"), vec!["", "", ""]);
    }
}


/// Width of the console framebuffer in pixels.
pub fn screen_width() -> Option<u32> {
    let s = fs::read_to_string("/sys/class/graphics/fb0/virtual_size").ok()?;
    s.trim().split(',').next()?.parse().ok()
}

/// A Terminus console font (terminus-font) for a screen this wide: about 190 columns on
/// 1080p, so the login screen and boot messages look like text, not a poster.
pub fn console_font(width: Option<u32>) -> &'static str {
    match width {
        Some(w) if w >= 3600 => "ter-v32b",
        Some(w) if w >= 2400 => "ter-v24b",
        Some(w) if w >= 1800 => "ter-v18b",
        Some(w) if w >= 1300 => "ter-v14b",
        _ => "ter-v16b",
    }
}

#[cfg(test)]
mod console_font_tests {
    #[test]
    fn fonts_by_width() {
        assert_eq!(super::console_font(Some(1920)), "ter-v18b");
        assert_eq!(super::console_font(Some(2560)), "ter-v24b");
        assert_eq!(super::console_font(None), "ter-v16b");
    }
}

// ---------------------------------------------------------------- prompts that need the keyboard

fn prompts_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into()))
}

/// While this lives, a prompt that needs the keyboard (a password, a job's question) is open:
/// other Dusk popups let go of the keyboard and pointer until it's gone.
pub struct PromptOpen(std::path::PathBuf);

impl Drop for PromptOpen {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Say a prompt is open (call before showing it).
pub fn prompt_open() -> PromptOpen {
    let p = prompts_dir().join(format!("dusk-prompt-{}", std::process::id()));
    let _ = fs::write(&p, "");
    PromptOpen(p)
}

/// Is any prompt open (one whose process is still alive)?
pub fn prompt_waiting() -> bool {
    let Ok(rd) = fs::read_dir(prompts_dir()) else { return false };
    rd.flatten().any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix("dusk-prompt-").and_then(|p| p.parse::<u32>().ok()) else { return false };
        let alive = std::path::Path::new(&format!("/proc/{pid}")).exists();
        if !alive {
            // left behind by a crash
            let _ = fs::remove_file(e.path());
        }
        alive
    })
}
