//! The install steps. Every change to the system goes through `sudo` explicitly,
//! is printed first, and respects --dry-run.

use crate::detect::{detect, Hw};
use crate::render::{self, PAM_LOCK, T_GREETD};
use crate::Opts;
use dusk_core::config::home;
use dusk_core::Config;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

type Res = Result<(), Box<dyn std::error::Error>>;

const NVIDIA_PM: &str = "# dusk: let the NVIDIA GPU power off completely when idle (RTD3)\noptions nvidia NVreg_DynamicPowerManagement=0x02\n";
const NVIDIA_UDEV: &str = r#"# dusk: runtime power management for the NVIDIA GPU
ACTION=="bind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030000", TEST=="power/control", ATTR{power/control}="auto"
ACTION=="bind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030200", TEST=="power/control", ATTR{power/control}="auto"
ACTION=="unbind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030000", TEST=="power/control", ATTR{power/control}="on"
ACTION=="unbind", SUBSYSTEM=="pci", ATTR{vendor}=="0x10de", ATTR{class}=="0x030200", TEST=="power/control", ATTR{power/control}="on"
"#;

pub const BINARIES: [&str; 14] = ["dusk", "dusk-bar", "dusk-pick", "dusk-notes", "dusk-wall", "dusk-greet", "dusk-lock", "dusk-notify", "dusk-osd", "dusk-clip", "dusk-send", "dusk-auth", "dusk-pinentry", "dusk-pkg"];

pub struct Ctx<'a> {
    o: &'a Opts,
    hw: &'a Hw,
    pub cfg: Config,
}

fn step(title: &str) {
    println!("\n\x1b[1;35m==>\x1b[0;1m {title}\x1b[0m");
}
fn info(s: &str) {
    println!("    {s}");
}

impl<'a> Ctx<'a> {
    /// Start from the saved config; command-line flags override it (and get saved).
    pub fn new(o: &'a Opts, hw: &'a Hw) -> Result<Ctx<'a>, Box<dyn std::error::Error>> {
        let mut cfg = Config::load();
        if let Some(d) = o.darken {
            if !(0.0..=0.9).contains(&d) {
                return Err("--darken must be between 0.0 and 0.9".into());
            }
            cfg.darken = d;
        }
        if let Some(m) = &o.modkey {
            match m.as_str() {
                "alt" | "super" | "auto" => cfg.i3.modkey = m.clone(),
                "win" => cfg.i3.modkey = "super".into(),
                other => return Err(format!("--mod must be super, alt or auto, not {other}").into()),
            }
        }
        if let Some(w) = &o.wallpaper {
            cfg.wallpaper.path = Some(absolute(w).into());
        }
        if let Some(t) = &o.terminal {
            cfg.terminal = t.clone();
        }
        if let Some(f) = &o.font {
            let (_, size) = cfg.font_parts();
            cfg.set_font(f, size);
        }
        if let Some(a) = &o.accent {
            if !dusk_core::theme::ACCENTS.contains(&a.as_str()) {
                return Err(format!("--accent must be one of: {}", dusk_core::theme::ACCENTS.join(", ")).into());
            }
            cfg.accent = a.clone();
        }
        Ok(Ctx { o, hw, cfg })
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

    pub(crate) fn sudo(&self, args: &[&str]) -> Res {
        // Started from the Settings app: answer sudo through SUDO_ASKPASS.
        if std::env::var_os("SUDO_ASKPASS").is_some() && std::env::var_os("DUSK_ASKPASS").is_some() {
            let mut a = vec!["-A"];
            a.extend_from_slice(args);
            return self.run("sudo", &a);
        }
        self.run("sudo", args)
    }

    /// Write a file owned by root via `sudo install`.
    pub(crate) fn write_root(&self, path: &str, content: &str, mode: &str) -> Res {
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

    pub fn write_user_configs(&self) -> Res {
        step("Writing your configs");
        for line in render::write_user(&self.cfg, self.hw, self.o.dry_run)? {
            info(&line);
        }
        if let Some(w) = &self.cfg.wallpaper.path {
            if !w.exists() {
                info(&format!("\x1b[33mnote:\x1b[0m wallpaper {} does not exist yet", w.display()));
            }
        }
        Ok(())
    }

    fn packages(&self) -> Vec<&'static str> {
        let mut p = vec![
            // X + i3
            "xorg-server", "xorg-xinit", "xorg-xsetroot", "xorg-xset", "xorg-xrdb", "xorg-xinput", "xf86-input-libinput", "i3-wm", "i3lock", "xss-lock",
            // terminal, fonts
            "kitty", "ttf-jetbrains-mono-nerd", "noto-fonts", "noto-fonts-emoji",
            // the shell in it (Settings → Terminal)
            "zsh", "zsh-autosuggestions", "zsh-syntax-highlighting", "fzf", "fd",
            // runtime for bar/pickers
            "networkmanager", "dnsmasq", "hostapd", "iw", "pipewire", "pipewire-pulse", "wireplumber", "libpulse", "brightnessctl", "xclip", "udisks2", "rbw", "pacman-contrib",
            // vsync compositor, files, weather, notifications test tool
            "picom", "thunar", "gnome-themes-extra", "papirus-icon-theme", "dconf", "xdg-utils", "curl", "libnotify", "playerctl", "xsettingsd", "git", "btop", "unicode-emoji",
            // libraries the binaries link against
            "cairo", "pango", "pam",
        ];
        if !self.o.no_greeter {
            // terminus-font: a sharp console font for the login screen (see setup_greeter)
            p.extend(["greetd", "terminus-font"]);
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
        let mut args = vec!["pacman", "-S", "--needed"];
        if self.o.yes {
            args.push("--noconfirm");
        }
        args.extend(p.iter().copied());
        self.sudo(&args)
    }

    pub fn install_binaries(&self) -> Res {
        step("Installing dusk binaries to /usr/local/bin");
        let here = std::env::current_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
        for b in BINARIES {
            let src = here.join(b);
            if !src.exists() {
                return Err(format!("{} not found — run `cargo build --release` first and start dusk from target/release", src.display()).into());
            }
            let dst = format!("/usr/local/bin/{b}");
            if Path::new(&dst) == src.as_path() {
                continue; // already running the installed copy
            }
            self.sudo(&["install", "-Dm755", src.to_str().unwrap(), &dst])?;
        }
        Ok(())
    }

    pub fn setup_lock(&self) -> Res {
        step("Lock screen");
        self.write_root("/etc/pam.d/dusk-lock", PAM_LOCK, "644")?;
        // Packages popup: one password per install (yay runs pacman a few times)
        self.write_root("/etc/polkit-1/rules.d/49-dusk-pacman.rules", POLKIT_PACMAN, "644")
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
        self.update_greeter_theme()?;
        // The login screen is drawn on the text console: the stock 8x16 VGA font is tiny and
        // blocky on a big screen, so use Terminus at a size that suits it (from the next boot)
        let font = dusk_core::sys::console_font(dusk_core::sys::screen_width());
        let old = std::fs::read_to_string("/etc/vconsole.conf").unwrap_or_default();
        let new = with_console_font(&old, font);
        if new != old {
            info(&format!("console font: {font} (Terminus), from the next boot"));
            self.write_root("/etc/vconsole.conf", &new, "644")?;
        }
        self.sudo(&["install", "-d", "-m", "755", "-o", "greeter", "-g", "greeter", "/var/cache/dusk-greet"])?;
        self.sudo(&["systemctl", "enable", "greetd.service"])?;
        info("takes effect on next boot (or: sudo systemctl restart greetd)");
        Ok(())
    }

    /// The greeter runs as `greeter` and can't read your home, so it gets its own copies: your
    /// settings, your wallpaper (/etc/dusk/wallpaper) and your picture (/etc/dusk/faces/<you>).
    pub fn update_greeter_theme(&self) -> Res {
        self.write_root("/etc/dusk/config.toml", &self.cfg.to_toml(), "644")?;
        let home = dusk_core::config::home();
        match self.cfg.lock_wallpaper().filter(|w| w.is_file()) {
            Some(w) => self.sudo(&["install", "-D", "-m", "644", &w.to_string_lossy(), "/etc/dusk/wallpaper"])?,
            None => self.sudo(&["rm", "-f", "/etc/dusk/wallpaper"])?,
        }
        let user = std::env::var("USER").unwrap_or_default();
        if let Some(face) = [".face", ".face.icon"].iter().map(|f| home.join(f)).find(|f| f.is_file()).filter(|_| !user.is_empty() && !user.contains('/')) {
            self.sudo(&["install", "-D", "-m", "644", &face.to_string_lossy(), &format!("/etc/dusk/faces/{user}")])?;
        }
        // a folder of yours the greeter can read: from now on Settings keeps it up to date on
        // every Apply, no password needed
        if !user.is_empty() && !self.o.dry_run {
            let group = dusk_core::sys::output("id", &["-gn"]).trim().to_string();
            self.sudo(&["install", "-d", "-m", "755", "/var/lib/dusk"])?;
            self.sudo(&["install", "-d", "-m", "755", "-o", &user, "-g", &group, dusk_core::config::GREETER_DIR])?;
            if !dusk_core::config::sync_greeter(&self.cfg) {
                info("couldn't fill the login screen's folder; it uses /etc/dusk for now");
            }
        }
        Ok(())
    }

    /// yay, for the AUR: built from the AUR's yay-bin (prebuilt, no Go toolchain needed).
    fn install_yay(&self) -> Res {
        if crate::detect::has("yay") {
            return Ok(());
        }
        step("AUR helper (yay)");
        info("for software that isn't in the official repos; Dusk never installs from the AUR by itself");
        let dir = std::env::temp_dir().join(format!("dusk-yay-{}", std::process::id()));
        let d = dir.to_string_lossy().to_string();
        let _ = std::fs::remove_dir_all(&dir);
        self.run("git", &["clone", "--depth", "1", "https://aur.archlinux.org/yay-bin.git", &d])?;
        let mut args = vec!["-si", "--needed"];
        if self.o.yes {
            args.push("--noconfirm");
        }
        let r = if self.o.dry_run {
            self.run("makepkg", &args)
        } else {
            println!("    \x1b[2m$ (cd {d} && makepkg {})\x1b[0m", args.join(" "));
            let st = std::process::Command::new("makepkg").args(&args).current_dir(&dir).status()?;
            if st.success() { Ok(()) } else { Err("building yay failed".into()) }
        };
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    /// MSI laptops: the newer msi-ec driver (fans, performance modes, battery limit) from the
    /// AUR, when the kernel's own copy doesn't know this laptop.
    fn setup_msi(&self) -> Res {
        if !dusk_core::msi::is_msi() || dusk_core::msi::driver_loaded() {
            return Ok(());
        }
        step("MSI fan and performance control");
        info(&format!("{}: the kernel's msi-ec driver doesn't know this laptop; the AUR's {} does", dusk_core::msi::model(), dusk_core::msi::DRIVER_PKG));
        info("a third-party driver that talks to the laptop's embedded controller (the chip that runs the fans); Fans & power in quick settings uses it");
        if !crate::detect::has("yay") && !self.o.dry_run {
            info("skipped: yay isn't installed");
            return Ok(());
        }
        if !self.confirm("Install it?") {
            info("skipped (Fans & power can install it later)");
            return Ok(());
        }
        // DKMS builds it for each installed kernel, which needs that kernel's headers
        let kernels = dusk_core::sys::output("pacman", &["-Qq", "linux", "linux-lts", "linux-zen", "linux-hardened"]);
        let headers: Vec<String> = kernels.lines().map(|k| format!("{}-headers", k.trim())).collect();
        let mut args = vec!["-S", "--needed"];
        if self.o.yes {
            args.push("--noconfirm");
        }
        args.extend(headers.iter().map(String::as_str));
        args.push(dusk_core::msi::DRIVER_PKG);
        self.run("yay", &args)?;
        let _ = self.sudo(&["modprobe", "-r", "msi_ec"]);
        self.sudo(&["modprobe", "msi_ec"])?;
        if !self.o.dry_run && !dusk_core::msi::driver_loaded() {
            info("\x1b[33mthe driver didn't load\x1b[0m: see `journalctl -k | grep msi_ec`");
        }
        Ok(())
    }

    fn setup_services(&self) -> Res {
        step("Services");
        self.sudo(&["systemctl", "enable", "NetworkManager.service"])?;
        if self.hw.bluetooth {
            self.sudo(&["systemctl", "enable", "bluetooth.service"])?;
        }
        if self.hw.battery {
            self.sudo(&["systemctl", "enable", "tlp.service"])?;
        }
        if self.hw.is_virtualbox() {
            self.sudo(&["systemctl", "enable", "vboxservice.service"])?;
        }
        // LocalSend (dusk-send) talks on 53317, TCP and UDP; nothing listens there while it's off
        if crate::detect::has("ufw") {
            info("firewall (ufw): allow LocalSend on port 53317");
            self.sudo(&["ufw", "allow", "53317/tcp"])?;
            self.sudo(&["ufw", "allow", "53317/udp"])?;
        }
        if crate::detect::has("firewall-cmd") {
            info("firewall (firewalld): allow LocalSend on port 53317");
            self.sudo(&["firewall-cmd", "--permanent", "--add-port=53317/tcp", "--add-port=53317/udp"])?;
            let _ = self.sudo(&["firewall-cmd", "--reload"]);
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

/// After you type your password for pacman through pkexec (the Packages popup, or yay asked to
/// use pkexec), the same program may run pacman again for a few minutes without asking: one
/// install, one password. Only for pacman, only for someone at the computer in the wheel group.
const POLKIT_PACMAN: &str = r#"// Written by Dusk: one password per package install (see the Packages popup).
// The answer is kept for the program that asked (yay runs pacman several times) for a few
// minutes; any other program still asks.
polkit.addRule(function(action, subject) {
    if (action.id == "org.freedesktop.policykit.exec" &&
        action.lookup("program") == "/usr/bin/pacman" &&
        subject.local && subject.active && subject.isInGroup("wheel")) {
        return polkit.Result.AUTH_ADMIN_KEEP;
    }
});
"#;

pub fn install(o: &Opts) -> Res {
    let hw = detect();
    if !hw.arch && !o.dry_run {
        return Err("this installer only supports Arch Linux (use --dry-run to look around)".into());
    }
    if is_root() && !o.dry_run {
        return Err("run as your normal user; dusk uses sudo when it needs root".into());
    }
    step("Detected");
    hw.report();
    let ctx = Ctx::new(o, &hw)?;
    info(&format!("modifier key: {}", if render::modkey(&ctx.cfg, &hw) == "Mod1" { "Alt" } else { "Super" }));
    if !ctx.confirm("Continue?") {
        return Ok(());
    }
    if !o.no_packages {
        ctx.install_packages()?;
        ctx.install_yay()?;
        ctx.setup_msi()?;
    }
    ctx.install_binaries()?;
    ctx.write_user_configs()?;
    ctx.setup_lock()?;
    ctx.setup_services()?;
    ctx.setup_nvidia()?;
    if !o.no_greeter {
        ctx.setup_greeter()?;
    }
    step("Done");
    info("Reboot to see the new login screen, or if you're already in i3 press mod+Shift+r.");
    info("Open Dusk Settings any time with mod+comma (or run `dusk`).");
    Ok(())
}

pub fn is_root() -> bool {
    dusk_core::sys::output("id", &["-u"]).trim() == "0"
}

fn absolute(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        return home().join(rest).display().to_string();
    }
    std::fs::canonicalize(p).map(|x| x.display().to_string()).unwrap_or_else(|_| p.to_string())
}

/// /etc/vconsole.conf with FONT= set to `font` (the other lines kept).
fn with_console_font(old: &str, font: &str) -> String {
    let mut lines: Vec<String> = old.lines().filter(|l| !l.trim_start().starts_with("FONT=")).map(String::from).collect();
    lines.push(format!("FONT={font}"));
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod console_font_tests {
    use super::*;

    #[test]
    fn font_line_is_replaced() {
        let old = "# hi\nFONT=default8x16\nKEYMAP=us\n";
        assert_eq!(with_console_font(old, "ter-v24b"), "# hi\nKEYMAP=us\nFONT=ter-v24b\n");
        assert_eq!(with_console_font("", "ter-v16b"), "FONT=ter-v16b\n");
    }
}
