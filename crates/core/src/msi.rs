//! MSI laptops: performance mode (eco / comfort / sport / turbo), fans, Cooler Boost,
//! temperatures and the battery charge limit, through the msi-ec driver
//! (`/sys/devices/platform/msi-ec`). The kernel's own copy only knows some laptops; the AUR's
//! `msi-ec-dkms-git` (upstream) knows many more. Changes go through a small root helper
//! (see `msi-helper.sh`) that sudo lets run without a password once it's installed.

use crate::root::{Err, Helper};
use std::path::Path;

pub const HELPER: Helper = Helper { name: "msi", src: include_str!("msi-helper.sh"), purpose: "Dusk set the MSI fan and performance modes" };

const EC: &str = "/sys/devices/platform/msi-ec";

/// The AUR package with the driver.
pub const DRIVER_PKG: &str = "msi-ec-dkms-git";

fn read(p: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Made by MSI (Micro-Star)?
pub fn is_msi() -> bool {
    read("/sys/class/dmi/id/sys_vendor").is_some_and(|v| v.contains("Micro-Star") || v.contains("MSI"))
}

/// The laptop's name ("GF63 Thin 9SCXR").
pub fn model() -> String {
    read("/sys/class/dmi/id/product_name").unwrap_or_default()
}

pub fn driver_loaded() -> bool {
    Path::new(EC).is_dir()
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct State {
    /// "eco", "comfort", "sport", "turbo"
    pub mode: String,
    pub modes: Vec<String>,
    /// "auto", "silent", "basic", "advanced"
    pub fan: String,
    pub fans: Vec<String>,
    pub boost: bool,
    /// °C and fan %, from the embedded controller.
    pub cpu_temp: Option<u32>,
    pub cpu_fan: Option<u32>,
    pub gpu_temp: Option<u32>,
    pub gpu_fan: Option<u32>,
    /// Stop charging at this percent (None: not supported).
    pub limit: Option<u32>,
}

fn words(p: &str) -> Vec<String> {
    read(p).map(|s| s.split_whitespace().map(String::from).collect()).unwrap_or_default()
}

/// The battery's charge limit file, if the driver offers one.
fn limit_file() -> Option<std::path::PathBuf> {
    std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|e| e.path().join("charge_control_end_threshold")).find(|p| p.exists())
}

/// Everything at once (None without the driver).
pub fn state() -> Option<State> {
    if !driver_loaded() {
        return None;
    }
    let num = |p: &str| read(format!("{EC}/{p}")).and_then(|s| s.parse::<u32>().ok());
    Some(State {
        mode: read(format!("{EC}/shift_mode")).unwrap_or_default(),
        modes: words(&format!("{EC}/available_shift_modes")),
        fan: read(format!("{EC}/fan_mode")).unwrap_or_default(),
        fans: words(&format!("{EC}/available_fan_modes")).into_iter().filter(|f| f != "advanced").collect(),
        boost: read(format!("{EC}/cooler_boost")).as_deref() == Some("on"),
        cpu_temp: num("cpu/realtime_temperature").or_else(cpu_temp),
        cpu_fan: num("cpu/realtime_fan_speed"),
        gpu_temp: num("gpu/realtime_temperature").filter(|t| *t > 0),
        gpu_fan: num("gpu/realtime_fan_speed"),
        limit: limit_file().and_then(read).and_then(|s| s.parse().ok()),
    })
}

/// The CPU package temperature from the kernel's sensors (works without msi-ec).
pub fn cpu_temp() -> Option<u32> {
    for e in std::fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
        if read(e.path().join("name")).as_deref() == Some("coretemp") {
            return read(e.path().join("temp1_input")).and_then(|s| s.parse::<u32>().ok()).map(|m| m / 1000);
        }
    }
    None
}

/// Change a setting through the root helper. `what` is mode / fan / boost / limit / reload.
/// The first time, sudo needs the user's password (`password`), which installs the helper.
pub fn set(what: &str, value: &str, password: Option<&str>) -> Result<String, Err> {
    if let Some(pw) = password {
        HELPER.install(pw)?;
    }
    let mut args = vec![what];
    if !value.is_empty() {
        args.push(value);
    }
    HELPER.run(&args, "").map(|s| s.lines().last().unwrap_or("").trim().to_string())
}

/// What a mode is like, for the page.
pub fn describe_mode(m: &str) -> &'static str {
    match m {
        "eco" => "Coolest, quietest",
        "comfort" => "Balanced",
        "sport" => "Faster, warmer",
        "turbo" => "Full power, loud",
        _ => "",
    }
}

pub fn describe_fan(f: &str) -> &'static str {
    match f {
        "auto" => "Laptop decides",
        "silent" => "Quieter, warmer",
        "basic" => "Steady",
        _ => "",
    }
}

/// After a restart the laptop starts with no mode set (msi-ec says "unspecified"): it runs
/// MSI's built-in default. Dusk remembers the performance and fan modes you pick and sets them
/// again at login (`~/.config/dusk/msi`, two lines: mode, fan).
fn remembered_file() -> std::path::PathBuf {
    crate::Config::path().with_file_name("msi")
}

/// Remember a mode you picked ("mode" or "fan"); the automatic Eco on battery doesn't count.
pub fn remember(what: &str, value: &str) {
    let (mut mode, mut fan) = remembered();
    match what {
        "mode" => mode = Some(value.to_string()),
        "fan" => fan = Some(value.to_string()),
        _ => return,
    }
    let _ = std::fs::write(remembered_file(), format!("{}\n{}\n", mode.unwrap_or_default(), fan.unwrap_or_default()));
}

/// (mode, fan) you picked last, if any.
pub fn remembered() -> (Option<String>, Option<String>) {
    let text = std::fs::read_to_string(remembered_file()).unwrap_or_default();
    let mut l = text.lines().map(|s| s.trim().to_string());
    let ok = |v: Option<String>, list: &[&str]| v.filter(|v| list.contains(&v.as_str()));
    (ok(l.next(), &["eco", "comfort", "sport", "turbo"]), ok(l.next(), &["auto", "silent", "basic"]))
}

/// At login: set the modes you picked again if the laptop forgot them (after a restart).
/// Needs the helper (set up by the first change in Fans & power); quietly does nothing before.
pub fn restore() {
    let Some(s) = state() else { return };
    let (mode, fan) = remembered();
    if let Some(m) = mode {
        if !s.modes.contains(&s.mode) && s.modes.contains(&m) {
            let _ = set("mode", &m, None);
        }
    }
    if let Some(f) = fan {
        if s.fan != f && s.fans.contains(&f) && !s.fans.contains(&s.fan) {
            let _ = set("fan", &f, None);
        }
    }
}

/// The mode's name for showing; "Default" when none is set (after a restart).
pub fn mode_label(m: &str) -> String {
    if ["eco", "comfort", "sport", "turbo"].contains(&m) {
        title(m)
    } else {
        "Default".into()
    }
}

pub fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn helper_refuses_junk() {
        let src = super::HELPER.src;
        // every argument is checked against a fixed list or range before use
        assert!(src.contains("eco | comfort | sport | turbo) ;;"));
        assert!(src.contains("auto | silent | basic) ;;"));
        assert!(src.contains("*[!0-9]*) die"));
        assert_eq!(super::title("eco"), "Eco");
    }
}
