//! `dusk` — one command to turn a fresh Arch install into the dusk i3 desktop.
//!
//!   dusk install        packages + binaries + configs + login screen (asks before big changes)
//!   dusk configs        only (re)write your user configs (i3, kitty, xinitrc, dusk)
//!   dusk greeter        only set up the login screen (greetd + dusk-greet)
//!   dusk doctor         show what was detected and what's missing
//!   dusk palette        print the colours in use

mod detect;
mod steps;

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "dusk", version, about = "Set up the dusk i3 desktop (Catppuccin Mocha, low power)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Install everything on this machine
    Install(Opts),
    /// Only write user configs (i3, kitty, ~/.xinitrc, ~/.config/dusk)
    Configs(Opts),
    /// Only set up the login screen (greetd + dusk-greet)
    Greeter(Opts),
    /// Show detected hardware and missing pieces
    Doctor,
    /// Print the palette (with the darkening applied)
    Palette {
        #[arg(long, default_value_t = 0.30)]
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
    /// Modifier key: super or alt (default: alt in a VM, super otherwise)
    #[arg(long = "mod")]
    pub modkey: Option<String>,
    /// NVIDIA setup: auto, yes, no
    #[arg(long, default_value = "auto")]
    pub nvidia: String,
    /// Background darkening, 0.0 – 0.9 (0.3 = 30% darker than Mocha)
    #[arg(long, default_value_t = 0.30)]
    pub darken: f64,
    /// Wallpaper: a .gif (animated) or .png/.jpg
    #[arg(long)]
    pub wallpaper: Option<String>,
    /// Terminal command
    #[arg(long, default_value = "kitty")]
    pub terminal: String,
    /// Font family (must be installed)
    #[arg(long, default_value = "JetBrainsMono Nerd Font")]
    pub font: String,
}

fn main() {
    let cli = Cli::parse();
    let res = match cli.cmd {
        Cmd::Install(o) => steps::install(&o),
        Cmd::Configs(o) => {
            let hw = detect::detect();
            steps::Ctx::new(&o, &hw).and_then(|c| c.write_user_configs())
        }
        Cmd::Greeter(o) => {
            let hw = detect::detect();
            steps::Ctx::new(&o, &hw).and_then(|c| c.setup_greeter())
        }
        Cmd::Doctor => {
            detect::detect().report();
            Ok(())
        }
        Cmd::Palette { darken } => {
            for (n, c) in dusk_core::Palette::mocha(darken).named() {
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
