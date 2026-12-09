//! The boot menu: a GRUB theme in Catppuccin Mocha, drawn here (no downloads). Your wallpaper,
//! darker and soft, a Dusk panel in the middle with the entries (an icon each: Arch, Windows,
//! other Linux, firmware settings), the countdown under them and the keys at the bottom.
//!
//! Only on machines that boot with GRUB (`uses_grub`): the installer skips it elsewhere.
//! `dusk grub` (re)applies it. The theme lives in /boot/grub/themes/dusk, /etc/default/grub
//! gets GRUB_THEME (a backup is kept), then grub-mkconfig.

use dusk_core::x::Font;
use dusk_core::{Config, Palette, Rgb};
use std::path::{Path, PathBuf};
use std::process::Command;

type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub const THEME_DIR: &str = "/boot/grub/themes/dusk";

// the panel: fixed pixels, centred on any screen
const PANEL_W: i32 = 820;
const PANEL_H: i32 = 560;
const HEAD: i32 = 92;
const MENU_INSET: i32 = 28;
const ITEM_H: i32 = 52;
const ITEMS: i32 = 6;
const ICON: i32 = 34;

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
    let mut s = out.join("\n");
    s.push('\n');
    s
}

fn css(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

fn argb(w: i32, h: i32) -> Res<cairo::ImageSurface> {
    Ok(cairo::ImageSurface::create(cairo::Format::ARgb32, w.max(1), h.max(1))?)
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    dusk_core::x::rounded(cr, x, y, w, h, r);
}

fn png(s: &cairo::ImageSurface, p: &Path) -> Res {
    s.write_to_png(&mut std::fs::File::create(p)?)?;
    Ok(())
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
}

/// The palette the boot menu uses: Catppuccin Mocha, as designed (no darkening).
pub fn palette() -> Palette {
    Palette::theme("mocha", 0.0)
}

/// The wallpaper, softened and darkened; plain Mocha crust without one.
fn background(cfg: &Config, p: &Palette, (w, h): (u32, u32), out: &Path) -> Res {
    let src = cfg.lock_wallpaper().or_else(|| Some(PathBuf::from("/etc/dusk/wallpaper")).filter(|p| p.exists()));
    let img = src.and_then(|s| image::ImageReader::open(s).ok()?.with_guessed_format().ok()?.decode().ok());
    let Some(img) = img else {
        let s = argb(w as i32, h as i32)?;
        let cr = cairo::Context::new(&s)?;
        dusk_core::x::set(&cr, p.crust);
        cr.paint()?;
        drop(cr);
        return png(&s, out);
    };
    // cover the screen, then soften: shrink a lot and grow back (cheap, smooth blur)
    let img = img.resize_to_fill(w, h, image::imageops::FilterType::Triangle);
    let small = image::imageops::resize(&img.to_rgb8(), w / 6, h / 6, image::imageops::FilterType::Triangle);
    let soft = image::imageops::blur(&small, 4.0);
    let back = image::imageops::resize(&soft, w, h, image::imageops::FilterType::Triangle);
    // darken toward crust, like the lock screen
    let k = 0.58;
    let mut out_img = image::RgbImage::new(w, h);
    for (x, y, px) in back.enumerate_pixels() {
        let mix = |a: u8, b: u8| (a as f64 * (1.0 - k) + b as f64 * k).round() as u8;
        out_img.put_pixel(x, y, image::Rgb([mix(px[0], p.crust.0), mix(px[1], p.crust.1), mix(px[2], p.crust.2)]));
    }
    out_img.save(out)?;
    Ok(())
}

/// The panel behind the menu: base, the outline, the header (a soft circle with the Arch logo,
/// "Dusk", the machine's name), a line, and the keys at the bottom.
fn panel(cfg: &Config, p: &Palette, out: &Path) -> Res {
    let (w, h) = (PANEL_W as f64, PANEL_H as f64);
    let s = argb(PANEL_W, PANEL_H)?;
    {
        let cr = cairo::Context::new(&s)?;
        let family = cfg.font_parts().0;
        let font = Font::new(&format!("{family} 13"));
        let bold = Font::new(&format!("{family} Bold 17"));
        let small = Font::new(&format!("{family} 11.5"));
        let logo = Font::new(&format!("{family} 24"));
        // a little transparent: the wallpaper shows through at the edges of things
        rounded(&cr, 0.0, 0.0, w, h, 18.0);
        cr.set_source_rgba(p.base.0 as f64 / 255.0, p.base.1 as f64 / 255.0, p.base.2 as f64 / 255.0, 0.94);
        cr.fill()?;
        dusk_core::x::set(&cr, p.lavender.mix(p.base, 0.35));
        cr.set_line_width(2.0);
        rounded(&cr, 1.0, 1.0, w - 2.0, h - 2.0, 17.0);
        cr.stroke()?;
        // header
        let (cx, cy, r) = (MENU_INSET as f64 + 26.0, HEAD as f64 / 2.0 + 6.0, 26.0);
        dusk_core::x::set(&cr, p.accent.mix(p.base, 0.8));
        cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        logo.draw_centered(&cr, "\u{f303}", cx, cy, p.accent);
        bold.draw(&cr, "Dusk", cx + r + 16.0, cy - 11.0, p.text);
        let host = hostname();
        let sub = if host.is_empty() { "Choose what to start".to_string() } else { format!("{host} · choose what to start") };
        font.draw(&cr, &sub, cx + r + 16.0, cy + 13.0, p.overlay1);
        // line under the header
        dusk_core::x::set(&cr, p.surface0);
        cr.rectangle(MENU_INSET as f64, HEAD as f64 + 8.0, w - MENU_INSET as f64 * 2.0, 1.0);
        cr.fill()?;
        // keys, as chips
        let keys = [("↑ ↓", "choose"), ("⏎", "start"), ("e", "edit"), ("c", "console")];
        let ky = h - 30.0;
        let widths: Vec<f64> = keys.iter().map(|(k, d)| small.measure(&cr, k).0 + 14.0 + 8.0 + small.measure(&cr, d).0).collect();
        let total: f64 = widths.iter().sum::<f64>() + 22.0 * (keys.len() - 1) as f64;
        let mut x = (w - total) / 2.0;
        for ((k, d), kw) in keys.iter().zip(&widths) {
            let chip = small.measure(&cr, k).0 + 14.0;
            dusk_core::x::fill_rounded(&cr, x, ky - 12.0, chip, 24.0, 6.0, p.surface0);
            small.draw_centered(&cr, k, x + chip / 2.0, ky, p.subtext1);
            small.draw(&cr, d, x + chip + 8.0, ky, p.overlay1);
            x += kw + 22.0;
        }
    }
    png(&s, out)
}

/// A rounded box cut into GRUB's nine pieces (prefix_nw.png … prefix_c.png).
fn nine(fill: Rgb, edge: Option<Rgb>, accent_mark: Option<Rgb>, r: i32, dir: &Path, prefix: &str) -> Res {
    let size = r * 2 + 4;
    let full = argb(size, size)?;
    {
        let cr = cairo::Context::new(&full)?;
        rounded(&cr, 0.0, 0.0, size as f64, size as f64, r as f64);
        dusk_core::x::set(&cr, fill);
        cr.fill()?;
        if let Some(e) = edge {
            rounded(&cr, 0.75, 0.75, size as f64 - 1.5, size as f64 - 1.5, r as f64 - 0.75);
            dusk_core::x::set(&cr, e);
            cr.set_line_width(1.5);
            cr.stroke()?;
        }
        // the accent mark on the left, like the launcher's lit row
        if let Some(a) = accent_mark {
            dusk_core::x::fill_rounded(&cr, 6.0, r as f64 - 2.0, 3.0, 8.0, 1.5, a);
        }
    }
    let m = size - 2 * r;
    let parts = [("nw", 0, 0, r, r), ("n", r, 0, m, r), ("ne", r + m, 0, r, r), ("w", 0, r, r, m), ("c", r, r, m, m), ("e", r + m, r, r, m), ("sw", 0, r + m, r, r), ("s", r, r + m, m, r), ("se", r + m, r + m, r, r)];
    for (name, x, y, w, h) in parts {
        let piece = argb(w, h)?;
        let cr = cairo::Context::new(&piece)?;
        cr.set_source_surface(&full, -x as f64, -y as f64)?;
        cr.paint()?;
        drop(cr);
        png(&piece, &dir.join(format!("{prefix}_{name}.png")))?;
    }
    Ok(())
}

/// The entries' icons by GRUB class: a soft circle with the logo, like Dusk's rows.
fn icons(cfg: &Config, p: &Palette, dir: &Path) -> Res {
    let family = cfg.font_parts().0;
    let f = Font::new(&format!("{family} 15"));
    let set: [(&[&str], &str, Rgb); 6] = [
        (&["arch", "archlinux"], "\u{f303}", p.sky),
        (&["windows", "windows10", "windows11"], "\u{f17a}", p.blue),
        (&["gnu-linux", "linux", "gnu", "os", "ubuntu", "debian", "fedora", "manjaro", "endeavouros"], "\u{f17c}", p.green),
        (&["efi", "uefi", "uefi-firmware", "settings"], "\u{f0493}", p.peach),
        (&["memtest", "memtest86"], "\u{f035b}", p.yellow),
        (&["shutdown", "restart", "reboot", "poweroff"], "\u{f0425}", p.red),
    ];
    std::fs::create_dir_all(dir)?;
    for (classes, glyph, c) in set {
        let s = argb(ICON, ICON)?;
        {
            let cr = cairo::Context::new(&s)?;
            let r = ICON as f64 / 2.0;
            dusk_core::x::set(&cr, c.mix(p.base, 0.78));
            cr.arc(r, r, r, 0.0, std::f64::consts::TAU);
            cr.fill()?;
            f.draw_centered(&cr, glyph, r, r, c);
        }
        for cl in classes {
            png(&s, &dir.join(format!("{cl}.png")))?;
        }
    }
    Ok(())
}

/// GRUB fonts (.pf2) from the Nerd Font's TTFs: what the menu needs (Latin, arrows, dots).
fn fonts(cfg: &Config, dir: &Path) -> Res {
    let family = cfg.font_parts().0;
    let file = |style: &str| -> Option<String> {
        let o = Command::new("fc-match").args([&format!("{family}:style={style}"), "-f", "%{file}"]).output().ok()?;
        Some(String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|f| !f.is_empty())
    };
    let regular = file("Regular").ok_or("fc-match found no font")?;
    let bold = file("Bold").unwrap_or_else(|| regular.clone());
    // every range FROM-TO, even one character (grub-mkfont refuses a lone one)
    let ranges = "0x20-0x7E,0xA0-0x24F,0x2010-0x2027,0x2190-0x2193,0x23CE-0x23CE,0x25B2-0x25BC";
    for (ttf, name, size, out) in [(&regular, "Dusk Regular 22", "22", "dusk-regular-22.pf2"), (&bold, "Dusk Bold 22", "22", "dusk-bold-22.pf2"), (&regular, "Dusk Regular 17", "17", "dusk-regular-17.pf2")] {
        // it warns about font features it skips; nothing to act on
        let o = Command::new("grub-mkfont").args(["-s", size, "-n", name, "-r", ranges, "-o"]).arg(dir.join(out)).arg(ttf).output()?;
        if !o.status.success() {
            return Err(format!("grub-mkfont couldn't make {out}: {}", String::from_utf8_lossy(&o.stderr).trim()).into());
        }
    }
    Ok(())
}

/// theme.txt: the background, the panel, the menu inside it, the countdown under it.
pub fn theme_txt(p: &Palette) -> String {
    let (pw, ph) = (PANEL_W, PANEL_H);
    let menu_w = pw - MENU_INSET * 2;
    let menu_h = ITEM_H * ITEMS + 8 * (ITEMS - 1);
    let menu_top = -ph / 2 + HEAD + 26;
    let count_top = menu_top + menu_h + 14;
    format!(
        r#"# generated by `dusk`: the boot menu in Catppuccin Mocha (dusk grub)
title-text: ""
desktop-image: "background.png"
desktop-image-scale-method: "crop"
desktop-color: "{crust}"
terminal-font: "Dusk Regular 17"
terminal-left: "0"
terminal-top: "0"
terminal-width: "100%"
terminal-height: "100%"
terminal-border: "0"

+ image {{
    left = 50%-{hw}
    top = 50%-{hh}
    width = {pw}
    height = {ph}
    file = "panel.png"
}}

+ boot_menu {{
    left = 50%-{mw2}
    top = 50%{menu_top:+}
    width = {menu_w}
    height = {menu_h}
    item_font = "Dusk Regular 22"
    selected_item_font = "Dusk Bold 22"
    item_color = "{subtext1}"
    selected_item_color = "{text}"
    item_height = {ITEM_H}
    item_padding = 14
    item_spacing = 8
    icon_width = {ICON}
    icon_height = {ICON}
    item_icon_space = 16
    selected_item_pixmap_style = "select_*.png"
    scrollbar = false
}}

+ label {{
    id = "__timeout__"
    left = 50%-{mw2}
    top = 50%{count_top:+}
    width = {menu_w}
    height = 24
    align = "center"
    font = "Dusk Regular 17"
    color = "{overlay1}"
    text = "Starting the lit one in %d s"
}}
"#,
        crust = css(p.crust),
        hw = pw / 2,
        hh = ph / 2,
        mw2 = menu_w / 2,
        subtext1 = css(p.subtext1),
        text = css(p.text),
        overlay1 = css(p.overlay1),
    )
}

/// Make the whole theme in `dir` (as you, no root): the pictures, the fonts, theme.txt.
pub fn build(cfg: &Config, dir: &Path, screen: (u32, u32)) -> Res {
    let p = palette();
    std::fs::create_dir_all(dir)?;
    background(cfg, &p, screen, &dir.join("background.png"))?;
    panel(cfg, &p, &dir.join("panel.png"))?;
    nine(p.surface0, Some(p.accent.mix(p.base, 0.45)), Some(p.accent), 12, dir, "select")?;
    icons(cfg, &p, &dir.join("icons"))?;
    fonts(cfg, dir)?;
    std::fs::write(dir.join("theme.txt"), theme_txt(&p))?;
    Ok(())
}

/// What the menu will look like (for checking the pictures, not GRUB's own drawing).
#[cfg(test)]
fn preview(cfg: &Config, dir: &Path, (w, h): (u32, u32), entries: &[(&str, &str)], out: &Path) -> Res {
    let p = palette();
    let s = argb(w as i32, h as i32)?;
    let cr = cairo::Context::new(&s)?;
    let load = |n: &str| -> Res<cairo::ImageSurface> { Ok(cairo::ImageSurface::create_from_png(&mut std::fs::File::open(dir.join(n))?)?) };
    cr.set_source_surface(&load("background.png")?, 0.0, 0.0)?;
    cr.paint()?;
    let (px, py) = (w as f64 / 2.0 - PANEL_W as f64 / 2.0, h as f64 / 2.0 - PANEL_H as f64 / 2.0);
    cr.set_source_surface(&load("panel.png")?, px, py)?;
    cr.paint()?;
    let family = cfg.font_parts().0;
    let f = Font::new(&format!("{family} 16"));
    let fb = Font::new(&format!("{family} Bold 16"));
    let small = Font::new(&format!("{family} 12.5"));
    let mx = px + MENU_INSET as f64;
    let mw = (PANEL_W - MENU_INSET * 2) as f64;
    let mut y = h as f64 / 2.0 - PANEL_H as f64 / 2.0 + HEAD as f64 + 26.0;
    for (i, (label, class)) in entries.iter().enumerate() {
        let lit = i == 0;
        if lit {
            dusk_core::x::fill_rounded(&cr, mx, y, mw, ITEM_H as f64, 12.0, p.surface0);
            dusk_core::x::set(&cr, p.accent.mix(p.base, 0.45));
            cr.set_line_width(1.5);
            rounded(&cr, mx + 0.75, y + 0.75, mw - 1.5, ITEM_H as f64 - 1.5, 11.25);
            cr.stroke()?;
            dusk_core::x::fill_rounded(&cr, mx + 6.0, y + 10.0, 3.0, ITEM_H as f64 - 20.0, 1.5, p.accent);
        }
        if let Ok(ic) = load(&format!("icons/{class}.png")) {
            cr.set_source_surface(&ic, mx + 14.0, y + (ITEM_H - ICON) as f64 / 2.0)?;
            cr.paint()?;
        }
        (if lit { &fb } else { &f }).draw(&cr, label, mx + 14.0 + ICON as f64 + 16.0, y + ITEM_H as f64 / 2.0, if lit { p.text } else { p.subtext1 });
        y += (ITEM_H + 8) as f64;
    }
    let menu_h = (ITEM_H * ITEMS + 8 * (ITEMS - 1)) as f64;
    let cy = h as f64 / 2.0 - PANEL_H as f64 / 2.0 + HEAD as f64 + 26.0 + menu_h + 14.0 + 12.0;
    small.draw_centered(&cr, "Starting the lit one in 4 s", w as f64 / 2.0, cy, p.overlay1);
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
        assert!(added.ends_with("GRUB_THEME=\"/t.txt\"\n"));
    }

    #[test]
    fn theme_file_is_whole() {
        let t = theme_txt(&palette());
        assert!(t.contains("+ boot_menu {") && t.contains("selected_item_pixmap_style = \"select_*.png\"") && t.contains("id = \"__timeout__\""));
        assert!(t.contains("top = 50%-") || t.contains("top = 50%+"));
        assert!(!t.contains("{{") && !t.contains("}}"));
    }

    /// DUSK_GRUB_PNG=dir cargo test -p dusk-setup grub::tests::pictures (also makes the fonts)
    #[test]
    fn pictures() {
        let Ok(out) = std::env::var("DUSK_GRUB_PNG") else { return };
        let out = PathBuf::from(out);
        let cfg = Config::load();
        let dir = out.join("theme");
        build(&cfg, &dir, (1920, 1080)).unwrap();
        preview(&cfg, &dir, (1920, 1080), &[("Arch Linux", "arch"), ("Advanced options for Arch Linux", "arch"), ("Windows Boot Manager", "windows"), ("UEFI Firmware Settings", "efi")], &out.join("preview.png")).unwrap();
    }
}
