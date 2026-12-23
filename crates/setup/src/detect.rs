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
    /// It boots with GRUB (the boot menu theme is only for those).
    pub grub: bool,
}

impl Hw {
    #[cfg(test)]
    pub fn empty() -> Hw {
        Hw { arch: true, virt: "none".into(), nvidia: None, nvidia_legacy: false, battery: false, bluetooth: false, display_manager: None, missing_tools: vec![], grub: false }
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
        println!("Boot menu (GRUB)  {}", yn(self.grub));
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
        for b in ["dusk-bar", "dusk-pick", "dusk-notes", "dusk-music", "dusk-remote", "dusk-wall", "dusk-greet", "dusk-lock", "dusk-notify", "dusk-osd", "dusk-clip", "dusk-send", "dusk-auth", "dusk-pinentry", "dusk-pkg"] {
            let p = format!("/usr/local/bin/{b}");
            println!("{b:<17} {}", if Path::new(&p).exists() { "installed" } else { "not installed" });
        }
    }
}

/// Is `cmd` an executable on $PATH? Looked up in-process: spawning `sh -c "command -v …"`
/// for each tool cost ~10 ms apiece and made Dusk Settings slow to open.
pub(crate) fn has(cmd: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    std::env::split_paths(&path).any(|d| std::fs::metadata(d.join(cmd)).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false))
}

/// First NVIDIA display controller, named like lspci would ("NVIDIA Corporation GA107M [...]").
/// Reads sysfs + pci.ids instead of running lspci: lspci reads every device's config space,
/// which wakes a runtime-suspended dGPU (≈2 s stall and wasted power on hybrid laptops).
fn nvidia_gpu() -> Option<String> {
    let read = |p: &Path| std::fs::read_to_string(p).ok().map(|s| s.trim().trim_start_matches("0x").to_lowercase());
    let dev = std::fs::read_dir("/sys/bus/pci/devices").ok()?.flatten().find_map(|d| {
        let p = d.path();
        // class 0x0300xx = VGA, 0x0302xx = 3D controller
        let class = read(&p.join("class"))?;
        (read(&p.join("vendor"))? == "10de" && (class.starts_with("0300") || class.starts_with("0302")))
            .then(|| read(&p.join("device")))
            .flatten()
    })?;
    let name = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"]
        .iter()
        .find_map(|f| std::fs::read_to_string(f).ok())
        .and_then(|ids| {
            let mut in_nvidia = false;
            for l in ids.lines() {
                if !l.starts_with('\t') && !l.starts_with('#') && !l.is_empty() {
                    if in_nvidia {
                        break;
                    }
                    in_nvidia = l.starts_with("10de ");
                } else if in_nvidia {
                    if let Some(rest) = l.strip_prefix('\t').and_then(|r| r.strip_prefix(&dev)) {
                        if rest.starts_with(' ') {
                            return Some(rest.trim().to_string());
                        }
                    }
                }
            }
            None
        });
    Some(format!("NVIDIA Corporation {}", name.unwrap_or_else(|| format!("device {dev}"))))
}

pub fn detect() -> Hw {
    let nvidia = nvidia_gpu();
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
        grub: crate::grub::uses_grub(),
    }
}
