//! The actual install steps. Every change to the system goes through `sudo` explicitly,
//! is printed first, and respects --dry-run.

use crate::detect::{detect, Hw};
use crate::Opts;
use dusk_core::config::{config_dir, home};
use dusk_core::Palette;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

type Res = Result<(), Box<dyn std::error::Error>>;

const T_I3: &str = include_str!("../../../templates/i3.conf");
const T_KITTY: &str = include_str!("../../../templates/kitty.conf");
const T_XINITRC: &str = include_str!("../../../templates/xinitrc");
const T_GREETD: &str = include_str!("../../../templates/greetd.toml");
const T_DUSK: &str = include_str!("../../../templates/dusk.toml");

const NVIDIA_PM: &str = "# dusk: let the NVIDIA GPU power off completely when idle (RTD3)\noptions nvidia NVreg_DynamicPowerManagement=0x02\n";
const NVIDIA_UDEV: &str = r#"# dusk: runtime power management for the NVIDIA GPU
ACTION=="bind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030000", TEST=="power/control", ATTR{power/control}="auto"
ACTION=="bind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030200", TEST=="power/control", ATTR{power/control}="auto"
ACTION=="unbind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030000", TEST=="power/control", ATTR{power/control}="on"
ACTION=="unbind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030200", TEST=="power/control", ATTR{power/control}="on"
"#;

const BINARIES: [&str; 5] = ["dusk", "dusk-bar", "dusk-pick", "dusk-wall", "dusk-greet"];

pub struct Ctx<'a> {
    o: &'a Opts,
    hw: &'a Hw,
    pal: Palette,
    modkey: &'static str,
}

fn step(title: &str) {
    println!("\n\x1b[1;35m==>\x1b[0;1m {title}\x1b[0m");
}
fn info(s: &str) {
    println!("    {s}");
}

impl<'a> Ctx<'a> {
    pub fn new(o: &'a Opts, hw: &'a Hw) -> Result<Ctx<'a>, Box<dyn std::error::Error>> {
        if !(0.0..=0.9).contains(&o.darken) {
            return Err("--darken must be between 0.0 and 0.9".into());
        }
        let modkey = match o.modkey.as_deref() {
            Some("alt") => "Mod1",
            Some("super") | Some("win") => "Mod4",
            Some(other) => return Err(format!("--mod must be super or alt, not {other}").into()),
            // In a VM the host OS usually swallows the Super key.
            None if hw.is_vm() => "Mod1",
            None => "Mod4",
        };
        Ok(Ctx { o, hw, pal: Palette::mocha(o.darken), modkey })
    }

    fn confirm(&self, q: &str) -> bool {
        if self.o.yes || self.o.dry_run {
            return true;
        }
        print!("    {q} [Y/n] ");
        let _ = io::stdout().flush();
        let mut s = String::new();
        let _ = io::stdin().read_line(&mut s);
        let s = s.trim().to_lowercase();
        s.is_empty() || s == "y" || s == "yes"
    }

    fn run(&self, prog: &str, args: &[&str]) -> Res {
        println!("    \x1b[2m$ {prog} {}\x1b[0m", args.join(" "));
        if self.o.dry_run {
            return Ok(());
        }
        let st = Command::new(prog).args(args).status()?;
        if !st.success() {
            return Err(format!("`{prog} {}` failed", args.join(" ")).into());
        }
        Ok(())
    }

    fn sudo(&self, args: &[&str]) -> Res {
        self.run("sudo", args)
    }

    /// Write a file owned by root via `sudo install`.
    fn write_root(&self, path: &str, content: &str, mode: &str) -> Res {
        info(&format!("write {path}"));
        if self.o.dry_run {
            return Ok(());
        }
        let tmp = std::env::temp_dir().join(format!("dusk-{}", std::process::id()));
        std::fs::write(&tmp, content)?;
        let r = self.sudo(&["install", "-Dm", mode, tmp.to_str().unwrap(), path]);
        let _ = std::fs::remove_file(&tmp);
        r
    }

    /// Write a user file; keeps a timestamped backup if it existed and differs.
    fn write_user(&self, path: &Path, content: &str) -> Res {
        let old = std::fs::read_to_string(path).ok();
        if old.as_deref() == Some(content) {
            info(&format!("unchanged {}", path.display()));
            return Ok(());
        }
        if old.is_some() {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let bak = PathBuf::from(format!("{}.bak-{stamp}", path.display()));
            info(&format!("backup {} → {}", path.display(), bak.display()));
            if !self.o.dry_run {
                std::fs::copy(path, &bak)?;
            }
        }
        info(&format!("write {}", path.display()));
        if self.o.dry_run {
            return Ok(());
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, content)?;
        Ok(())
    }

    fn render(&self, t: &str) -> String {
        let font = format!("{} 9", self.o.font);
        let vm = if self.hw.is_virtualbox() {
            "exec --no-startup-id VBoxClient-all".to_string()
        } else {
            String::new()
        };
        let wall = match &self.o.wallpaper {
            Some(w) => format!("path = \"{}\"", absolute(w)),
            None => "# path = \"~/Pictures/wallpaper.gif\"".into(),
        };
        self.pal
            .render(t)
            .replace("{{mod}}", self.modkey)
            .replace("{{terminal}}", &self.o.terminal)
            .replace("{{font_family}}", &self.o.font)
            .replace("{{font}}", &font)
            .replace("{{darken}}", &format!("{:.2}", self.o.darken))
            .replace("{{vm_lines}}", &vm)
            .replace("{{wallpaper_line}}", &wall)
    }

    pub fn write_user_configs(&self) -> Res {
        step("Writing your configs");
        let cfg = config_dir();
        self.write_user(&cfg.join("i3/config"), &self.render(T_I3))?;
        self.write_user(&cfg.join("kitty/kitty.conf"), &self.render(T_KITTY))?;
        let xinitrc = home().join(".xinitrc");
        self.write_user(&xinitrc, T_XINITRC)?;
        let dusk = cfg.join("dusk/config.toml");
        if dusk.exists() && self.o.wallpaper.is_none() && (self.o.darken - 0.30).abs() < 1e-9 {
            info(&format!("keeping your {} (delete it to regenerate)", dusk.display()));
        } else {
            self.write_user(&dusk, &self.render(T_DUSK))?;
        }
        if let Some(w) = &self.o.wallpaper {
            if !Path::new(&absolute(w)).exists() {
                info(&format!("\x1b[33mnote:\x1b[0m wallpaper {w} does not exist yet"));
            }
        }
        Ok(())
    }

    fn packages(&self) -> Vec<&'static str> {
        let mut p = vec![
            // X + i3
            "xorg-server", "xorg-xinit", "xorg-xsetroot", "xorg-xset", "xorg-xrdb", "i3-wm", "i3lock", "xss-lock",
            // terminal, fonts
            "kitty", "ttf-jetbrains-mono-nerd", "noto-fonts", "noto-fonts-emoji",
            // runtime for bar/pickers
            "networkmanager", "pipewire", "pipewire-pulse", "wireplumber", "libpulse", "brightnessctl", "xclip",
            // libraries the binaries link against
            "cairo", "pango",
        ];
        if !self.o.no_greeter {
            p.push("greetd");
        }
        if self.hw.bluetooth {
            p.extend(["bluez", "bluez-utils"]);
        }
        if self.hw.battery {
            p.push("tlp");
        }
        if self.hw.is_virtualbox() {
            p.push("virtualbox-guest-utils");
        }
        if self.want_nvidia() && !self.hw.nvidia_legacy {
            p.extend(["nvidia-open", "nvidia-utils", "nvidia-prime"]);
        }
        p
    }

    fn want_nvidia(&self) -> bool {
        match self.o.nvidia.as_str() {
            "yes" => true,
            "no" => false,
            _ => self.hw.nvidia.is_some() && !self.hw.is_vm(),
        }
    }

    fn install_packages(&self) -> Res {
        step("Installing packages");
        let p = self.packages();
        info(&p.join(" "));
        if self.hw.battery && self.hw.missing_tools.contains(&"tlp") {
            info("tlp will replace power-profiles-daemon if it is installed");
        }
        let mut args = vec!["pacman", "-S", "--needed"];
        if self.o.yes {
            args.push("--noconfirm");
        }
        args.extend(p.iter().copied());
        self.sudo(&args)
    }

    fn install_binaries(&self) -> Res {
        step("Installing dusk binaries to /usr/local/bin");
        let here = std::env::current_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
        for b in BINARIES {
            let src = here.join(b);
            if !src.exists() {
                return Err(format!("{} not found — run `cargo build --release` first and start dusk from target/release", src.display()).into());
            }
            self.sudo(&["install", "-Dm755", src.to_str().unwrap(), &format!("/usr/local/bin/{b}")])?;
        }
        Ok(())
    }

    pub fn setup_greeter(&self) -> Res {
        step("Login screen (greetd + dusk-greet)");
        if let Some(dm) = &self.hw.display_manager {
            if dm != "greetd" {
                info(&format!("current login manager: {dm} — it will be disabled (not removed)"));
                if !self.confirm(&format!("Switch from {dm} to the dusk login screen?")) {
                    info("skipped");
                    return Ok(());
                }
                self.sudo(&["systemctl", "disable", &format!("{dm}.service")])?;
            }
        }
        self.write_root("/etc/greetd/config.toml", T_GREETD, "644")?;
        self.write_root("/etc/dusk/config.toml", &self.render(T_DUSK), "644")?;
        self.sudo(&["install", "-d", "-m", "755", "-o", "greeter", "-g", "greeter", "/var/cache/dusk-greet"])?;
        self.sudo(&["systemctl", "enable", "greetd.service"])?;
        info("takes effect on next boot (or: sudo systemctl restart greetd)");
        Ok(())
    }

    fn setup_services(&self) -> Res {
        step("Services");
        self.sudo(&["systemctl", "enable", "NetworkManager.service"])?;
        if self.hw.bluetooth {
            self.sudo(&["systemctl", "enable", "bluetooth.service"])?;
        }
        if self.hw.battery {
            // tlp conflicts with power-profiles-daemon; mask that one if present.
            let _ = Command::new("systemctl").args(["is-enabled", "power-profiles-daemon"]).output();
            self.sudo(&["systemctl", "enable", "tlp.service"])?;
        }
        if self.hw.is_virtualbox() {
            self.sudo(&["systemctl", "enable", "vboxservice.service"])?;
        }
        Ok(())
    }

    fn setup_nvidia(&self) -> Res {
        if !self.want_nvidia() {
            return Ok(());
        }
        step("NVIDIA power saving");
        if self.hw.nvidia_legacy {
            info("\x1b[33mThis GPU is Pascal or older.\x1b[0m The current nvidia driver dropped it.");
            info("Install `nvidia-580xx-dkms` from the AUR yourself; skipping driver setup.");
            return Ok(());
        }
        if !self.hw.battery {
            info("no battery found (desktop) — the NVIDIA card drives the screen, so it is left on");
            return Ok(());
        }
        self.write_root("/etc/modprobe.d/nvidia-pm.conf", NVIDIA_PM, "644")?;
        self.write_root("/etc/udev/rules.d/80-nvidia-pm.rules", NVIDIA_UDEV, "644")?;
        info("Run games/apps on the NVIDIA GPU with:  prime-run <app>");
        Ok(())
    }
}

pub fn install(o: &Opts) -> Res {
    let hw = detect();
    if !hw.arch && !o.dry_run {
        return Err("this installer only supports Arch Linux (use --dry-run to look around)".into());
    }
    if nix_is_root() && !o.dry_run {
        return Err("run as your normal user; dusk uses sudo when it needs root".into());
    }
    step("Detected");
    hw.report();
    let ctx = Ctx::new(o, &hw)?;
    info(&format!("modifier key: {}", if ctx.modkey == "Mod1" { "Alt" } else { "Super" }));
    if !ctx.confirm("Continue?") {
        return Ok(());
    }
    if !o.no_packages {
        ctx.install_packages()?;
    }
    ctx.install_binaries()?;
    ctx.write_user_configs()?;
    ctx.setup_services()?;
    ctx.setup_nvidia()?;
    if !o.no_greeter {
        ctx.setup_greeter()?;
    }
    step("Done");
    info("Reboot to see the new login screen, or if you're already in i3 press mod+Shift+r.");
    Ok(())
}

fn nix_is_root() -> bool {
    dusk_core::sys::output("id", &["-u"]).trim() == "0"
}

fn absolute(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        return home().join(rest).display().to_string();
    }
    std::fs::canonicalize(p).map(|x| x.display().to_string()).unwrap_or_else(|_| p.to_string())
}
