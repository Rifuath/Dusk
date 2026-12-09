//! The boot menu: a GRUB theme in Catppuccin Mocha, laid out like Catppuccin's own GRUB
//! theme. A plain Mocha background, a round logo in the middle (the Arch logo in a ring of
//! Catppuccin colours), the entries under it with a soft lit row, and "Booting in 5 seconds".
//! The text is GRUB's own Unifont: GRUB draws fonts without smoothing, so a font made for the
//! screen came out thin and faint; Unifont is made as pixels.
//!
//! Only on machines that boot with GRUB (`uses_grub`). `dusk grub on` makes it and turns it
//! on, `dusk grub off` brings back the menu from before. The theme lives in
//! /boot/grub/themes/dusk, /etc/default/grub gets GRUB_THEME (a backup is kept), then
//! grub-mkconfig.

use dusk_core::x::Font;
use dusk_core::{Config, Palette, Rgb};
use std::path::Path;
use std::process::Command;

type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub const THEME_DIR: &str = "/boot/grub/themes/dusk";

/// GRUB's Unifont, from the grub package (the same font Catppuccin's theme ships).
const UNIFONT: &str = "/usr/share/grub/unicode.pf2";
const LOGO: i32 = 100;
const MENU_W: i32 = 480;
const ITEM_H: i32 = 36;
const ICON: i32 = 32;

/// Does this machine boot with GRUB? On EFI the firmware says which loader it started (GRUB's
/// package installs /etc/default/grub even where systemd-boot does the booting); without EFI,
/// /boot/grub and grub-mkconfig are there and systemd-boot's /boot/loader isn't.
pub fn uses_grub() -> bool {
    if !has("grub-mkconfig") {
        return false;
    }
    if Path::new("/sys/firmware/efi").exists() {
        if let Ok(o) = Command::new("efibootmgr").output() {
            if let Some(g) = efi_current_is_grub(&String::from_utf8_lossy(&o.stdout)) {
                return g;
            }
        }
    }
    Path::new("/boot/grub").exists() && !Path::new("/boot/loader/loader.conf").exists()
}

fn has(prog: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

/// From `efibootmgr`: is the entry the firmware booted (BootCurrent) GRUB? None when it
/// doesn't say.
pub fn efi_current_is_grub(out: &str) -> Option<bool> {
    let cur = out.lines().find_map(|l| l.strip_prefix("BootCurrent:"))?.trim().to_string();
    let entry = out.lines().find(|l| l.starts_with(&format!("Boot{cur}")))?;
    Some(entry.to_lowercase().contains("grub"))
}

/// /etc/default/grub with our theme set (and a console-only output turned off, or GRUB
/// can't show a theme). Everything else is kept as it was.
pub fn default_grub(old: &str, theme: &str) -> String {
    let mut out = vec![];
    let mut set = false;
    for l in old.lines() {
        let t = l.trim_start();
        if t.starts_with("GRUB_THEME=") || t.starts_with("#GRUB_THEME=") {
            if !set {
                out.push(format!("GRUB_THEME=\"{theme}\""));
                set = true;
            }
            continue;
        }
        if t.starts_with("GRUB_TERMINAL_OUTPUT=") && t.contains("console") {
            out.push(format!("#{t}   # off: a theme needs the graphical menu (dusk)"));
            continue;
        }
        out.push(l.to_string());
    }
    if !set {
        out.push(String::new());
        out.push("# the boot menu's look (dusk)".into());
        out.push(format!("GRUB_THEME=\"{theme}\""));
    }
    // GRUB 2.16 lists every firmware boot entry as "… (EFI BootNext)", GRUB itself included;
    // Windows gets one clean entry instead (WINDOWS_SCRIPT)
    if !old.lines().any(|l| l.trim_start().starts_with("GRUB_DISABLE_BOOTNEXT=")) {
        out.push(BOOTNEXT_OFF.into());
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// /etc/default/grub without the lines `default_grub` added or changed.
pub fn without_theme(cur: &str) -> String {
    let mut out = vec![];
    for l in cur.lines() {
        if l.starts_with("GRUB_THEME=") && l.contains(THEME_DIR) || l == "# the boot menu's look (dusk)" || l == BOOTNEXT_OFF {
            continue;
        }
        if let Some(rest) = l.strip_prefix('#').filter(|r| r.starts_with("GRUB_TERMINAL_OUTPUT=") && l.contains("(dusk)")) {
            out.push(rest.split("   #").next().unwrap_or(rest).to_string());
            continue;
        }
        out.push(l.to_string());
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n") + "\n"
}

const BOOTNEXT_OFF: &str = "GRUB_DISABLE_BOOTNEXT=true   # no \"(EFI BootNext)\" entries (dusk)";

/// Where Dusk's Windows entry goes (a grub-mkconfig script of its own; GRUB's are left alone).
pub const WINDOWS_SCRIPT: &str = "/etc/grub.d/35_dusk_windows";

/// Does the firmware know a Windows Boot Manager? (from `efibootmgr`)
pub fn has_windows(efibootmgr: &str) -> bool {
    efibootmgr.lines().any(|l| l.starts_with("Boot") && l.contains("Windows Boot Manager"))
}

/// One "Windows" entry that starts Windows' own boot manager, wherever its EFI partition is.
pub fn windows_script() -> String {
    r#"#!/bin/sh
# generated by `dusk grub on`: one entry for Windows (`dusk grub off` removes it)
cat <<'EOF'
menuentry 'Windows' --class windows --class os {
	insmod part_gpt
	insmod fat
	insmod chain
	search --no-floppy --file --set=root /EFI/Microsoft/Boot/bootmgfw.efi
	chainloader /EFI/Microsoft/Boot/bootmgfw.efi
}
EOF
"#
    .to_string()
}

fn css(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

fn argb(w: i32, h: i32) -> Res<cairo::ImageSurface> {
    Ok(cairo::ImageSurface::create(cairo::Format::ARgb32, w.max(1), h.max(1))?)
}

fn png(s: &cairo::ImageSurface, p: &Path) -> Res {
    s.write_to_png(&mut std::fs::File::create(p)?)?;
    Ok(())
}

/// The boot menu's background: Dusk's own dark base (the desktop's, with Manhattan at 0.6).
const BG: u32 = 0x0d0f12;

/// The palette the boot menu uses: Catppuccin Mocha, on Dusk's darker background.
pub fn palette() -> Palette {
    let mut p = Palette::theme("mocha", 0.0);
    p.base = Rgb::hex(BG);
    p
}

/// Plain Mocha base, the size of the screen.
fn background(p: &Palette, (w, h): (u32, u32), out: &Path) -> Res {
    let s = argb(w as i32, h as i32)?;
    let cr = cairo::Context::new(&s)?;
    dusk_core::x::set(&cr, p.base);
    cr.paint()?;
    drop(cr);
    png(&s, out)
}

/// The logo: the Arch logo on its own, in Mocha's blue.
fn logo(cfg: &Config, p: &Palette, out: &Path) -> Res {
    let s = argb(LOGO, LOGO)?;
    {
        let cr = cairo::Context::new(&s)?;
        let c = LOGO as f64 / 2.0;
        let family = cfg.font_parts().0;
        Font::new(&format!("{family} 60")).draw_centered(&cr, "\u{f303}", c, c, p.blue);
    }
    png(&s, out)
}

/// The lit row, as Catppuccin's: a 36 px surface0 bar (select_c.png, stretched), its ends
/// slightly rounded (select_w.png, select_e.png).
fn select(p: &Palette, dir: &Path) -> Res {
    let (r, h) = (6.0, ITEM_H);
    let full = argb(24, h)?;
    {
        let cr = cairo::Context::new(&full)?;
        dusk_core::x::fill_rounded(&cr, 0.0, 0.0, 24.0, h as f64, r, p.surface0);
    }
    for (name, x, w) in [("w", 0, 6), ("c", 6, 12), ("e", 18, 6)] {
        let piece = argb(w, h)?;
        let cr = cairo::Context::new(&piece)?;
        cr.set_source_surface(&full, -x as f64, 0.0)?;
        cr.paint()?;
        drop(cr);
        png(&piece, &dir.join(format!("select_{name}.png")))?;
    }
    Ok(())
}

/// The entries' icons by GRUB class: the logo alone, in Mocha's text colour.
fn icons(cfg: &Config, p: &Palette, dir: &Path) -> Res {
    let family = cfg.font_parts().0;
    let f = Font::new(&format!("{family} 15"));
    let set: [(&[&str], &str); 6] = [
        (&["arch", "archlinux"], "\u{f303}"),
        (&["windows", "windows10", "windows11"], "\u{f17a}"),
        (&["gnu-linux", "linux", "gnu", "os", "ubuntu", "debian", "fedora", "manjaro", "endeavouros"], "\u{f17c}"),
        (&["efi", "uefi", "uefi-firmware", "settings"], "\u{f0493}"),
        (&["memtest", "memtest86"], "\u{f035b}"),
        (&["shutdown", "restart", "reboot", "poweroff"], "\u{f0425}"),
    ];
    std::fs::create_dir_all(dir)?;
    for (classes, glyph) in set {
        let s = argb(ICON, ICON)?;
        {
            let cr = cairo::Context::new(&s)?;
            f.draw_centered(&cr, glyph, ICON as f64 / 2.0, ICON as f64 / 2.0, p.text);
        }
        for cl in classes {
            png(&s, &dir.join(format!("{cl}.png")))?;
        }
    }
    Ok(())
}

/// theme.txt, laid out like Catppuccin's: the logo in the middle, the menu from 60 %, the
/// countdown at 82 %.
pub fn theme_txt(p: &Palette) -> String {
    let (l2, m2) = (LOGO / 2, MENU_W / 2);
    format!(
        r#"# generated by `dusk`: the boot menu in Catppuccin Mocha (dusk grub on)
title-text: ""
desktop-image: "background.png"
desktop-color: "{base}"
terminal-font: "Unifont Regular 16"
terminal-left: "0"
terminal-top: "0"
terminal-width: "100%"
terminal-height: "100%"
terminal-border: "0"

+ image {{
    left = 50%-{l2}
    top = 50%-{l2}
    file = "logo.png"
}}

+ boot_menu {{
    left = 50%-{m2}
    top = 60%
    width = {MENU_W}
    height = 30%
    item_font = "Unifont Regular 16"
    item_color = "{text}"
    selected_item_color = "{text}"
    icon_width = {ICON}
    icon_height = {ICON}
    item_icon_space = 20
    item_height = {ITEM_H}
    item_padding = 5
    item_spacing = 10
    selected_item_pixmap_style = "select_*.png"
    scrollbar = false
}}

+ label {{
    top = 82%
    left = 35%
    width = 30%
    align = "center"
    id = "__timeout__"
    text = "Booting in %d seconds"
    color = "{text}"
    font = "Unifont Regular 16"
}}
"#,
        base = css(p.base),
        text = css(p.text),
    )
}

/// Make the whole theme in `dir` (as you, no root): the pictures, the font, theme.txt.
pub fn build(cfg: &Config, dir: &Path, screen: (u32, u32)) -> Res {
    let p = palette();
    std::fs::create_dir_all(dir)?;
    background(&p, screen, &dir.join("background.png"))?;
    logo(cfg, &p, &dir.join("logo.png"))?;
    select(&p, dir)?;
    icons(cfg, &p, &dir.join("icons"))?;
    std::fs::copy(UNIFONT, dir.join("font.pf2")).map_err(|e| format!("no {UNIFONT} (the grub package has it): {e}"))?;
    std::fs::write(dir.join("theme.txt"), theme_txt(&p))?;
    Ok(())
}

/// What the menu will look like (for checking the pictures, not GRUB's own drawing).
#[cfg(test)]
fn preview(_cfg: &Config, dir: &Path, (w, h): (u32, u32), entries: &[(&str, &str)], out: &Path) -> Res {
    let p = palette();
    let s = argb(w as i32, h as i32)?;
    let cr = cairo::Context::new(&s)?;
    let load = |n: &str| -> Res<cairo::ImageSurface> { Ok(cairo::ImageSurface::create_from_png(&mut std::fs::File::open(dir.join(n))?)?) };
    cr.set_source_surface(&load("background.png")?, 0.0, 0.0)?;
    cr.paint()?;
    let (cx, fw, fh) = (w as f64 / 2.0, w as f64, h as f64);
    cr.set_source_surface(&load("logo.png")?, cx - LOGO as f64 / 2.0, fh / 2.0 - LOGO as f64 / 2.0)?;
    cr.paint()?;
    let f = Font::new("Unifont 12");
    let (mx, mut y) = (cx - MENU_W as f64 / 2.0, fh * 0.60);
    for (i, (label, class)) in entries.iter().enumerate() {
        if i == 0 {
            dusk_core::x::fill_rounded(&cr, mx, y, MENU_W as f64, ITEM_H as f64, 6.0, p.surface0);
        }
        if let Ok(ic) = load(&format!("icons/{class}.png")) {
            cr.set_source_surface(&ic, mx + 5.0, y + (ITEM_H - ICON) as f64 / 2.0)?;
            cr.paint()?;
        }
        f.draw(&cr, label, mx + 5.0 + ICON as f64 + 20.0, y + ITEM_H as f64 / 2.0, p.text);
        y += (ITEM_H + 10) as f64;
    }
    let _ = fw;
    f.draw_centered(&cr, "Booting in 5 seconds", cx, fh * 0.82 + 8.0, p.text);
    drop(cr);
    png(&s, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_grub_from_the_firmware() {
        let grub = "BootCurrent: 0001\nTimeout: 0 seconds\nBootOrder: 0001,0000\nBoot0000* Windows Boot Manager\tHD(1,GPT,…)/\\EFI\\MICROSOFT\\BOOT\\BOOTMGFW.EFI\nBoot0001* GRUB\tHD(5,GPT,…)/\\EFI\\GRUB\\grubx64.efi\n";
        assert_eq!(efi_current_is_grub(grub), Some(true));
        let sdboot = "BootCurrent: 0003\nBoot0003* Linux Boot Manager\tHD(1,GPT,…)/\\EFI\\systemd\\systemd-bootx64.efi\n";
        assert_eq!(efi_current_is_grub(sdboot), Some(false));
        assert_eq!(efi_current_is_grub("nothing"), None);
    }

    #[test]
    fn sets_the_theme_and_keeps_the_rest() {
        let old = "GRUB_DEFAULT=0\nGRUB_TIMEOUT=5\n#GRUB_THEME=\"/path/to/gfxtheme\"\nGRUB_TERMINAL_OUTPUT=console\nGRUB_GFXMODE=auto\n";
        let new = default_grub(old, "/boot/grub/themes/dusk/theme.txt");
        assert!(new.contains("GRUB_THEME=\"/boot/grub/themes/dusk/theme.txt\""));
        assert!(new.contains("GRUB_TIMEOUT=5") && new.contains("GRUB_GFXMODE=auto"));
        assert!(new.contains("#GRUB_TERMINAL_OUTPUT=console"), "a console-only menu can't show a theme");
        assert_eq!(new.matches("GRUB_THEME=").count(), 1);
        // again: nothing changes
        assert_eq!(default_grub(&new, "/boot/grub/themes/dusk/theme.txt"), new);
        // no GRUB_THEME line at all: added at the end
        let added = default_grub("GRUB_DEFAULT=0\n", "/t.txt");
        assert!(added.contains("\nGRUB_THEME=\"/t.txt\"\n"));
    }

    #[test]
    fn bootnext_entries_off_and_windows_kept() {
        let new = default_grub("GRUB_DEFAULT=0\n", "/t.txt");
        assert!(new.contains("GRUB_DISABLE_BOOTNEXT=true"));
        // you set it yourself: left as you have it
        let mine = default_grub("GRUB_DISABLE_BOOTNEXT=false\n", "/t.txt");
        assert_eq!(mine.matches("GRUB_DISABLE_BOOTNEXT").count(), 1);
        let efi = "BootCurrent: 0001\nBoot0000* Windows Boot Manager\tHD(1,GPT)\nBoot0001* GRUB\tHD(5,GPT)\n";
        assert!(has_windows(efi) && !has_windows("Boot0001* GRUB\n"));
        let w = windows_script();
        assert!(w.starts_with("#!/bin/sh") && w.contains("chainloader /EFI/Microsoft/Boot/bootmgfw.efi") && w.contains("--class windows"));
    }

    #[test]
    fn off_undoes_on() {
        let old = "GRUB_DEFAULT=0\nGRUB_TERMINAL_OUTPUT=console\nGRUB_GFXMODE=auto\n";
        let on = default_grub(old, &format!("{THEME_DIR}/theme.txt"));
        assert_eq!(without_theme(&on), old);
    }

    #[test]
    fn theme_file_is_whole() {
        let t = theme_txt(&palette());
        assert!(t.contains("+ boot_menu {") && t.contains("selected_item_pixmap_style = \"select_*.png\"") && t.contains("id = \"__timeout__\""));
        assert!(t.contains("top = 50%-") || t.contains("top = 50%+"));
        assert!(t.contains("Unifont Regular 16") && t.contains("top = 60%"));
        assert!(t.contains("desktop-color: \"#0d0f12\""));
        // nothing drawn over the menu: the logo (to 50 % + LOGO/2) ends above where the menu
        // starts (60 %) on any screen from 600 px tall
        assert!(LOGO / 2 < 600 / 10);
        assert!(!t.contains("{{") && !t.contains("}}"));
    }

    /// DUSK_GRUB_PNG=dir cargo test -p dusk-setup grub::tests::pictures (also makes the fonts)
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_GRUB_PNG") else { return };
        let out = std::path::PathBuf::from(out);
        let cfg = Config::load();
        let dir = out.join("theme");
        build(&cfg, &dir, (1920, 1080)).unwrap();
        preview(&cfg, &dir, (1920, 1080), &[("Arch Linux", "arch"), ("Advanced options for Arch Linux", "arch"), ("UEFI Firmware Settings", "efi"), ("Windows", "windows")], &out.join("preview.png")).unwrap();
    }
}
