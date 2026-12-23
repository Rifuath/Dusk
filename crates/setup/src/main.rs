//! `dusk` — one command to turn a fresh Arch install into the dusk i3 desktop.
//!
//!   dusk                opens Dusk Settings (graphical)
//!   dusk install        packages + binaries + configs + login screen (asks before big changes)
//!   dusk configs        only (re)write your user configs (i3, kitty, xinitrc, dusk)
//!   dusk greeter        only set up the login screen (greetd + dusk-greet)
//!   dusk input         apply the touchpad/mouse settings now (i3 runs this at login)
//!   dusk display       apply the monitor settings now (i3 runs this at login)
//!   dusk doctor         show what was detected and what's missing
//!   dusk gpu [on|off]   turn the NVIDIA card of a hybrid laptop off or on (or show its state)
//!   dusk palette        print the colours in use

mod detect;
mod gpu;
mod grub;
mod gui;
mod mounts;
mod render;
mod steps;

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "dusk", version, about = "Set up the dusk i3 desktop (Catppuccin Mocha, low power)")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Open the Dusk Settings window (same as running `dusk` with no arguments)
    Settings,
    /// Install everything on this machine
    Install(Opts),
    /// Only write user configs (i3, kitty, ~/.xinitrc, ~/.config/dusk)
    Configs(Opts),
    /// Only set up the login screen (greetd + dusk-greet)
    Greeter(Opts),
    /// The boot menu's look (GRUB): `dusk grub on` makes it and turns it on (only where the
    /// machine boots with GRUB), `dusk grub off` brings back the menu you had before
    Grub {
        #[arg(value_parser = ["on", "off"])]
        action: String,
        #[command(flatten)]
        o: Opts,
    },
    /// Apply the touchpad and mouse settings to every connected pointer
    Input,
    /// Apply the monitor settings (Settings › Displays) now
    Display,
    /// Keyboard languages: show the one in use, `next` switches, `set <code>` picks one
    Kb {
        action: Option<String>,
        code: Option<String>,
    },
    /// Mount the other internal disks (never Windows, recovery or EFI); run as root at startup
    /// by dusk-mounts.service
    Mounts {
        /// Whose they are (owner of NTFS/FAT files, and whose Settings say on or off)
        #[arg(long)]
        user: String,
        /// Print what would be mounted, change nothing (it still looks inside NTFS partitions)
        #[arg(long)]
        dry_run: bool,
    },
    /// Show detected hardware and missing pieces
    Doctor,
    /// Turn the NVIDIA card off completely or back on (hybrid laptops), or show its state
    Gpu {
        #[arg(value_parser = ["on", "off", "status"])]
        action: Option<String>,
        #[command(flatten)]
        o: Opts,
    },
    /// Print the palette (with the darkening applied)
    Palette {
        #[arg(long, default_value = "manhattan")]
        theme: String,
        #[arg(long, default_value_t = 0.0)]
        darken: f64,
    },
}

#[derive(Args, Clone)]
pub struct Opts {
    /// Don't ask, answer yes to everything
    #[arg(short, long)]
    pub yes: bool,
    /// Print what would happen, change nothing
    #[arg(long)]
    pub dry_run: bool,
    /// Skip pacman
    #[arg(long)]
    pub no_packages: bool,
    /// Keep your current login manager
    #[arg(long)]
    pub no_greeter: bool,
    /// Also give the boot menu (GRUB) Dusk's look. Off by default: it isn't boot-tested yet
    #[arg(long)]
    pub grub: bool,
    /// Modifier key: super, alt or auto (auto = alt in a VM, super otherwise)
    #[arg(long = "mod")]
    pub modkey: Option<String>,
    /// NVIDIA setup: auto, yes, no
    #[arg(long, default_value = "auto")]
    pub nvidia: String,
    /// Remote, to open your other PCs' screens (it installs Tailscale): yes or no. Asked once, then remembered
    #[arg(long, value_parser = ["yes", "no"])]
    pub remote: Option<String>,
    /// Background darkening, 0.0 – 0.9 (0.3 = 30% darker than Mocha)
    #[arg(long)]
    pub darken: Option<f64>,
    /// Accent colour: mauve, blue, lavender, pink, peach, green, teal, …
    #[arg(long)]
    pub accent: Option<String>,
    /// Wallpaper: a .gif (animated) or .png/.jpg
    #[arg(long)]
    pub wallpaper: Option<String>,
    /// Terminal command
    #[arg(long)]
    pub terminal: Option<String>,
    /// Font family (must be installed)
    #[arg(long)]
    pub font: Option<String>,
}

fn main() {
    // sudo askpass mode: the Settings app points SUDO_ASKPASS at us and the password
    // sits in a 0600 file it deletes right after the job.
    if let Ok(f) = std::env::var("DUSK_ASKPASS") {
        if std::env::args().nth(1).map(|a| !a.starts_with('-') && !["install", "configs", "greeter", "input", "display", "kb", "grub", "doctor", "gpu", "palette", "settings", "mounts"].contains(&a.as_str())).unwrap_or(true) {
            print!("{}", std::fs::read_to_string(f).unwrap_or_default());
            return;
        }
    }
    let cli = Cli::parse();
    let Some(cmd) = cli.cmd else {
        if std::env::var_os("DISPLAY").is_none() {
            eprintln!("No graphical session found. Run `dusk --help` for the command-line tools.");
            std::process::exit(2);
        }
        if let Err(e) = gui::run() {
            eprintln!("dusk: {e}");
            std::process::exit(1);
        }
        return;
    };
    let res = match cmd {
        Cmd::Settings => gui::run(),
        Cmd::Install(o) => steps::install(&o),
        Cmd::Configs(o) => {
            let hw = detect::detect();
            steps::Ctx::new(&o, &hw).and_then(|c| c.write_user_configs())
        }
        Cmd::Grub { action, o } => {
            let hw = detect::detect();
            steps::Ctx::new(&o, &hw).and_then(|c| if action == "off" { c.grub_off() } else { c.setup_grub(true) })
        }
        Cmd::Greeter(o) => {
            let hw = detect::detect();
            steps::Ctx::new(&o, &hw).and_then(|c| c.setup_greeter())
        }
        Cmd::Input => {
            let cfg = dusk_core::Config::load();
            for l in dusk_core::input::apply(&cfg.touchpad, &cfg.mouse) {
                println!("{l}");
            }
            // keyboard: your first language at login
            if let Some(first) = cfg.keyboard.layouts.first() {
                if let Err(e) = dusk_core::keyboard::set(first) {
                    println!("{e}");
                }
            }
            Ok(())
        }
        Cmd::Mounts { user, dry_run } => mounts::run_all(&user, dry_run),
        Cmd::Display => {
            for l in dusk_core::display::apply(&dusk_core::Config::load().displays) {
                println!("{l}");
            }
            Ok(())
        }
        Cmd::Kb { action, code } => {
            let layouts = dusk_core::Config::load().keyboard.layouts;
            match action.as_deref().unwrap_or("show") {
                "next" => dusk_core::keyboard::next(&layouts).map(|c| println!("{} ({c})", dusk_core::keyboard::name(&c))).map_err(Into::into),
                "set" => match code {
                    Some(c) => dusk_core::keyboard::set(&c).map(|_| dusk_core::keyboard::toast(&c)).map_err(Into::into),
                    None => Err("dusk kb set <code>, like: dusk kb set ara".into()),
                },
                "list" => {
                    for (c, n) in dusk_core::keyboard::all() {
                        println!("{c:10} {n}");
                    }
                    Ok(())
                }
                _ => {
                    let c = dusk_core::keyboard::current();
                    println!("{} ({c}) · yours: {}", dusk_core::keyboard::name(&c), layouts.join(", "));
                    Ok(())
                }
            }
        }
        Cmd::Gpu { action, o } => match action.as_deref().unwrap_or("status") {
            "status" => {
                println!("NVIDIA GPU: {}", dusk_core::gpu::state().label());
                Ok(())
            }
            a => {
                let hw = detect::detect();
                steps::Ctx::new(&o, &hw).and_then(|c| gpu::set(&c, a == "on"))
            }
        },
        Cmd::Doctor => {
            detect::detect().report();
            Ok(())
        }
        Cmd::Palette { theme, darken } => {
            for (n, c) in dusk_core::Palette::theme(&theme, darken).named() {
                let (r, g, b) = (c.0, c.1, c.2);
                println!("\x1b[48;2;{r};{g};{b}m      \x1b[0m  {:<10} {}", n, c.to_hex());
            }
            Ok(())
        }
    };
    if let Err(e) = res {
        eprintln!("\x1b[31merror:\x1b[0m {e}");
        std::process::exit(1);
    }
}
