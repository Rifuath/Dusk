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
// Nothing overlaps: the header above the menu, the menu in its own box (GRUB's
// menu_pixmap_style, drawn behind the entries), the countdown and the keys under it. An
// image drawn over the menu hides it: GRUB paints its own menu first.
const BOX_W: i32 = 760;
/// the menu box's corner pieces: GRUB pads the entries by their size
const BOX_PAD: i32 = 18;
const HEAD: i32 = 60;
const KEYS_H: i32 = 30;
const ITEM_H: i32 = 52;
const ITEMS: i32 = 6;
const ITEM_GAP: i32 = 8;
const ICON: i32 = 34;

fn box_h() -> i32 {
    ITEM_H * ITEMS + ITEM_GAP * (ITEMS - 1) + BOX_PAD * 2
}

/// top of each part, from the middle of the screen
fn layout() -> (i32, i32, i32, i32) {
    let total = HEAD + 18 + box_h() + 14 + 24 + 10 + KEYS_H;
    let head = -total / 2;
    let menu = head + HEAD + 18;
    let count = menu + box_h() + 14;
    let keys = count + 24 + 10;
    (head, menu, count, keys)
}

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

/// /etc/default/grub without the lines `default_grub` added or changed.
pub fn without_theme(cur: &str) -> String {
    let mut out = vec![];
    for l in cur.lines() {
        if l.starts_with("GRUB_THEME=") && l.contains(THEME_DIR) || l == "# the boot menu's look (dusk)" {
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
    let k = 0.74;
    let mut out_img = image::RgbImage::new(w, h);
    for (x, y, px) in back.enumerate_pixels() {
        let mix = |a: u8, b: u8| (a as f64 * (1.0 - k) + b as f64 * k).round() as u8;
        out_img.put_pixel(x, y, image::Rgb([mix(px[0], p.crust.0), mix(px[1], p.crust.1), mix(px[2], p.crust.2)]));
    }
    out_img.save(out)?;
    Ok(())
}

/// Above the menu: a soft circle with the Arch logo, "Dusk", the machine's name. Transparent
/// around it (it sits on the wallpaper).
fn header(cfg: &Config, p: &Palette, out: &Path) -> Res {
    let s = argb(BOX_W, HEAD)?;
    {
        let cr = cairo::Context::new(&s)?;
        let family = cfg.font_parts().0;
        let font = Font::new(&format!("{family} 13"));
        let bold = Font::new(&format!("{family} Bold 17"));
        let logo = Font::new(&format!("{family} 24"));
        let (cx, cy, r) = (28.0, HEAD as f64 / 2.0, 27.0);
        dusk_core::x::set(&cr, p.accent);
        cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        logo.draw_centered(&cr, "\u{f303}", cx, cy, p.crust);
        bold.draw(&cr, "Dusk", cx + r + 16.0, cy - 11.0, p.text);
        let host = hostname();
        let sub = if host.is_empty() { "Choose what to start".to_string() } else { format!("{host} · choose what to start") };
        font.draw(&cr, &sub, cx + r + 16.0, cy + 13.0, p.subtext0);
    }
    png(&s, out)
}

/// Under the menu: the keys, as chips.
fn keys(cfg: &Config, p: &Palette, out: &Path) -> Res {
    let s = argb(BOX_W, KEYS_H)?;
    {
        let cr = cairo::Context::new(&s)?;
        let family = cfg.font_parts().0;
        let small = Font::new(&format!("{family} 11.5"));
        let keys = [("↑ ↓", "choose"), ("⏎", "start"), ("e", "edit"), ("c", "console")];
        let ky = KEYS_H as f64 / 2.0;
        let widths: Vec<f64> = keys.iter().map(|(k, d)| small.measure(&cr, k).0 + 14.0 + 8.0 + small.measure(&cr, d).0).collect();
        let total: f64 = widths.iter().sum::<f64>() + 22.0 * (keys.len() - 1) as f64;
        let mut x = (BOX_W as f64 - total) / 2.0;
        for ((k, d), kw) in keys.iter().zip(&widths) {
            let chip = small.measure(&cr, k).0 + 14.0;
            dusk_core::x::fill_rounded(&cr, x, ky - 12.0, chip, 24.0, 6.0, p.surface1);
            small.draw_centered(&cr, k, x + chip / 2.0, ky, p.text);
            small.draw(&cr, d, x + chip + 8.0, ky, p.subtext0);
            x += kw + 22.0;
        }
    }
    png(&s, out)
}

/// A rounded box cut into GRUB's nine pieces (prefix_nw.png … prefix_c.png).
fn nine(fill: Rgb, edge: Option<Rgb>, accent_mark: Option<Rgb>, r: i32, corner: i32, dir: &Path, prefix: &str) -> Res {
    let size = corner * 2 + 4;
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
            // in the left edge's middle piece, so stretching makes it a bar
            dusk_core::x::fill_rounded(&cr, 6.0, corner as f64, 3.0, 4.0, 1.5, a);
        }
    }
    let r = corner;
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

/// theme.txt: the wallpaper, the header, the menu in its box, the countdown, the keys.
pub fn theme_txt(p: &Palette) -> String {
    let (head, menu, count, keys) = layout();
    let w2 = BOX_W / 2;
    format!(
        r#"# generated by `dusk`: the boot menu in Catppuccin Mocha (dusk grub)
title-text: ""
desktop-image: "background.png"
desktop-image-scale-method: "stretch"
desktop-color: "{crust}"
terminal-font: "Dusk Regular 17"
terminal-left: "0"
terminal-top: "0"
terminal-width: "100%"
terminal-height: "100%"
terminal-border: "0"

+ image {{
    left = 50%-{w2}
    top = 50%{head:+}
    width = {BOX_W}
    height = {HEAD}
    file = "header.png"
}}

+ boot_menu {{
    left = 50%-{w2}
    top = 50%{menu:+}
    width = {BOX_W}
    height = {box_h}
    menu_pixmap_style = "menu_*.png"
    item_font = "Dusk Regular 22"
    selected_item_font = "Dusk Bold 22"
    item_color = "{subtext1}"
    selected_item_color = "{text}"
    item_height = {ITEM_H}
    item_padding = 12
    item_spacing = {ITEM_GAP}
    icon_width = {ICON}
    icon_height = {ICON}
    item_icon_space = 16
    selected_item_pixmap_style = "select_*.png"
    scrollbar = false
}}

+ label {{
    id = "__timeout__"
    left = 50%-{w2}
    top = 50%{count:+}
    width = {BOX_W}
    height = 24
    align = "center"
    font = "Dusk Regular 17"
    color = "{subtext0}"
    text = "Starting the lit one in %d s"
}}

+ image {{
    left = 50%-{w2}
    top = 50%{keys:+}
    width = {BOX_W}
    height = {KEYS_H}
    file = "keys.png"
}}
"#,
        crust = css(p.crust),
        box_h = box_h(),
        subtext1 = css(p.subtext1),
        subtext0 = css(p.subtext0),
        text = css(p.text),
    )
}

/// Make the whole theme in `dir` (as you, no root): the pictures, the fonts, theme.txt.
pub fn build(cfg: &Config, dir: &Path, screen: (u32, u32)) -> Res {
    let p = palette();
    std::fs::create_dir_all(dir)?;
    background(cfg, &p, screen, &dir.join("background.png"))?;
    header(cfg, &p, &dir.join("header.png"))?;
    keys(cfg, &p, &dir.join("keys.png"))?;
    // solid (no see-through): GRUB redraws it on every key, blending is slow there
    nine(p.base, Some(p.lavender.mix(p.base, 0.35)), None, 16, BOX_PAD, dir, "menu")?;
    nine(p.surface0, Some(p.accent.mix(p.base, 0.45)), Some(p.accent), 12, 12, dir, "select")?;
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
    let (head, menu, count, keys) = layout();
    let (mid, x0) = (h as f64 / 2.0, w as f64 / 2.0 - BOX_W as f64 / 2.0);
    cr.set_source_surface(&load("header.png")?, x0, mid + head as f64)?;
    cr.paint()?;
    // the box, as GRUB draws it: the box fills the component
    let by = mid + menu as f64;
    dusk_core::x::fill_rounded(&cr, x0, by, BOX_W as f64, box_h() as f64, 16.0, p.base);
    dusk_core::x::set(&cr, p.lavender.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    rounded(&cr, x0 + 0.75, by + 0.75, BOX_W as f64 - 1.5, box_h() as f64 - 1.5, 15.25);
    cr.stroke()?;
    let family = cfg.font_parts().0;
    let f = Font::new(&format!("{family} 16"));
    let fb = Font::new(&format!("{family} Bold 16"));
    let small = Font::new(&format!("{family} 12.5"));
    let mx = x0 + BOX_PAD as f64;
    let mw = (BOX_W - BOX_PAD * 2) as f64;
    let mut y = by + BOX_PAD as f64;
    for (i, (label, class)) in entries.iter().enumerate() {
        let lit = i == 0;
        if lit {
            dusk_core::x::fill_rounded(&cr, mx, y, mw, ITEM_H as f64, 12.0, p.surface0);
            dusk_core::x::set(&cr, p.accent.mix(p.base, 0.45));
            cr.set_line_width(1.5);
            rounded(&cr, mx + 0.75, y + 0.75, mw - 1.5, ITEM_H as f64 - 1.5, 11.25);
            cr.stroke()?;
            dusk_core::x::fill_rounded(&cr, mx + 6.0, y + 12.0, 3.0, ITEM_H as f64 - 24.0, 1.5, p.accent);
        }
        if let Ok(ic) = load(&format!("icons/{class}.png")) {
            cr.set_source_surface(&ic, mx + 12.0, y + (ITEM_H - ICON) as f64 / 2.0)?;
            cr.paint()?;
        }
        (if lit { &fb } else { &f }).draw(&cr, label, mx + 12.0 + ICON as f64 + 16.0, y + ITEM_H as f64 / 2.0, if lit { p.text } else { p.subtext1 });
        y += (ITEM_H + ITEM_GAP) as f64;
    }
    small.draw_centered(&cr, "Starting the lit one in 4 s", w as f64 / 2.0, mid + count as f64 + 12.0, p.subtext0);
    cr.set_source_surface(&load("keys.png")?, x0, mid + keys as f64)?;
    cr.paint()?;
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
        assert!(t.contains("menu_pixmap_style = \"menu_*.png\""));
        // nothing drawn over the menu: images come only above and below it
        let (head, menu, count, keys) = layout();
        assert!(head + HEAD <= menu && menu + box_h() <= count && count + 24 <= keys);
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
        preview(&cfg, &dir, (1920, 1080), &[("Arch Linux", "arch"), ("Advanced options for Arch Linux", "arch"), ("UEFI Firmware Settings", "efi"), ("Windows Boot Manager (EFI BootNext)", "windows"), ("GRUB (EFI BootNext)", "efi")], &out.join("preview.png")).unwrap();
    }
}
