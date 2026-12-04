//! Look at the machine before touching it.

use dusk_core::sys::output;
use std::path::Path;

pub struct Hw {
    pub arch: bool,
    pub virt: String,
    pub nvidia: Option<String>,
    pub nvidia_legacy: bool,
    pub battery: bool,
    pub bluetooth: bool,
    pub display_manager: Option<String>,
    pub missing_tools: Vec<&'static str>,
}

impl Hw {
    #[cfg(test)]
    pub fn empty() -> Hw {
        Hw { arch: true, virt: "none".into(), nvidia: None, nvidia_legacy: false, battery: false, bluetooth: false, display_manager: None, missing_tools: vec![] }
    }

    pub fn is_vm(&self) -> bool {
        !self.virt.is_empty() && self.virt != "none"
    }
    pub fn is_virtualbox(&self) -> bool {
        self.virt == "oracle"
    }

    pub fn report(&self) {
        let yn = |b: bool| if b { "\x1b[32myes\x1b[0m" } else { "no" };
        println!("Arch Linux        {}", yn(self.arch));
        println!("Virtual machine   {}", if self.is_vm() { self.virt.as_str() } else { "no" });
        match &self.nvidia {
            Some(n) => println!("NVIDIA GPU        {n}{}", if self.nvidia_legacy { "  (GTX 10xx or older: needs nvidia-580xx-dkms from the AUR)" } else { "" }),
            None => println!("NVIDIA GPU        no"),
        }
        println!("Battery (laptop)  {}", yn(self.battery));
        println!("Bluetooth         {}", yn(self.bluetooth));
        println!("Login manager     {}", self.display_manager.as_deref().unwrap_or("none"));
        if self.missing_tools.is_empty() {
            println!("Runtime tools     all present");
        } else {
            println!("Missing tools     {}", self.missing_tools.join(", "));
        }
        for b in ["dusk-bar", "dusk-pick", "dusk-wall", "dusk-greet", "dusk-lock", "dusk-notify", "dusk-osd", "dusk-clip"] {
            let p = format!("/usr/local/bin/{b}");
            println!("{b:<17} {}", if Path::new(&p).exists() { "installed" } else { "not installed" });
        }
    }
}

fn has(cmd: &str) -> bool {
    !output("sh", &["-c", &format!("command -v {cmd}")]).is_empty()
}

pub fn detect() -> Hw {
    let lspci = output("lspci", &[]);
    let nvidia = lspci
        .lines()
        .find(|l| l.contains("NVIDIA") && (l.contains("VGA") || l.contains("3D")))
        .map(|l| l.split(": ").nth(1).unwrap_or(l).to_string());
    // Pascal and older (GTX 10xx/9xx/7xx, MX1xx/2xx/3xx) are not supported by the 590+ driver.
    let nvidia_legacy = nvidia.as_ref().map(|n| {
        let n = n.to_uppercase();
        ["GP1", "GM1", "GM2", "GK1", "GTX 10", "GTX 9", "GTX 7", "MX1", "MX2", "MX3"].iter().any(|k| n.contains(k))
    }).unwrap_or(false);
    let dm = std::fs::read_link("/etc/systemd/system/display-manager.service")
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()));
    let bluetooth = std::fs::read_dir("/sys/class/bluetooth").map(|mut d| d.next().is_some()).unwrap_or(false);
    let mut missing = vec![];
    for t in ["i3", "kitty", "startx", "nmcli", "wpctl", "pactl", "xsetroot", "xclip", "i3lock", "xss-lock", "brightnessctl", "xinput", "dusk-lock"] {
        if !has(t) {
            missing.push(t);
        }
    }
    Hw {
        arch: Path::new("/etc/arch-release").exists(),
        virt: output("systemd-detect-virt", &[]).trim().to_string(),
        nvidia,
        nvidia_legacy,
        battery: dusk_core::sys::battery().is_some(),
        bluetooth,
        display_manager: dm,
        missing_tools: missing,
    }
}
