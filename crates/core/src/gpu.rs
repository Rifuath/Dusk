//! The NVIDIA card of a hybrid laptop: off for good, or on. Quick settings, Dusk Settings and
//! `dusk gpu` all go through the root helper `gpu-helper.sh` (see it for what off does).
//!
//! The Intel GPU always drives the screen. With the card on, apps use it only through
//! `prime-run`, and it sleeps (RTD3) when idle; off, nothing can wake it. Turning it off
//! finishes when you log out (your X server holds the driver); after turning it on, log out
//! and back in for `prime-run` to see it.

use crate::root::{Err, Helper};
use std::path::Path;

pub const HELPER: Helper = Helper { name: "gpu", src: include_str!("gpu-helper.sh"), purpose: "Dusk turn the NVIDIA card on and off" };
/// Written by the helper while the card is off (so: off, or off after you log out).
pub const OFF_RULE: &str = "/etc/udev/rules.d/00-dusk-nvidia-off.rules";

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// No NVIDIA card, and we didn't turn one off.
    None,
    /// On; `sleeping` = runtime-suspended right now.
    On { sleeping: bool },
    /// Off, but the card is still there until you log out.
    OffPending,
    Off,
}

impl State {
    pub fn label(&self) -> &'static str {
        match self {
            State::None => "no NVIDIA card",
            State::On { sleeping: true } => "on — asleep (wakes for prime-run)",
            State::On { sleeping: false } => "on — awake",
            State::OffPending => "off after you log out",
            State::Off => "off",
        }
    }

    /// Short, for a quick settings tile.
    pub fn short(&self) -> &'static str {
        match self {
            State::None => "None",
            State::On { sleeping: true } => "On · asleep",
            State::On { sleeping: false } => "On · in use",
            State::OffPending => "Off at logout",
            State::Off => "Off · Intel only",
        }
    }

    pub fn is_off(&self) -> bool {
        matches!(self, State::Off | State::OffPending)
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default().trim().to_lowercase()
}

/// The NVIDIA GPU (VGA or 3D controller) in sysfs, if it's on the bus.
fn nvidia_gpu() -> Option<std::path::PathBuf> {
    std::fs::read_dir("/sys/bus/pci/devices").ok()?.flatten().map(|e| e.path()).find(|p| {
        let c = read(&p.join("class"));
        read(&p.join("vendor")) == "0x10de" && (c.starts_with("0x0300") || c.starts_with("0x0302"))
    })
}

/// Cheap (a few sysfs reads; doesn't wake the card).
pub fn state() -> State {
    match (Path::new(OFF_RULE).exists(), nvidia_gpu()) {
        (true, Some(_)) => State::OffPending,
        (true, None) => State::Off,
        (false, Some(p)) => State::On { sleeping: read(&p.join("power/runtime_status")) == "suspended" },
        (false, None) => State::None,
    }
}

/// Turn the card on or off. `password` = the user's, when sudo asked (installs the helper
/// first). Ok(what happened). Takes ~30 s (it rebuilds the boot image).
pub fn set(on: bool, password: Option<&str>) -> Result<String, Err> {
    if let Some(pw) = password {
        HELPER.install(pw)?;
    }
    HELPER.run(&[if on { "on" } else { "off" }], "").map(|s| s.lines().last().unwrap_or("").trim().to_string())
}
