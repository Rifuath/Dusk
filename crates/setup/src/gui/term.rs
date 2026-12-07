//! Settings → Terminal: kitty's see-through background, the shell in it (zsh with Dusk's prompt,
//! fzf, suggestions, colours, vim keys), and where the dropdown terminal (mod+`) sits.
//! What it writes: templates/kitty.conf and templates/dusk.zsh (see render.rs).

use super::ui::{Ui, R};
use super::{right, row, section, title, App};
use dusk_core::theme::Rgb;
use dusk_core::updates::has;

const SUGGEST: &str = "/usr/share/zsh/plugins/zsh-autosuggestions/zsh-autosuggestions.zsh";
const HIGHLIGHT: &str = "/usr/share/zsh/plugins/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh";

/// Packages the chosen settings need that aren't installed.
fn missing(app: &App) -> Vec<String> {
    let t = &app.cfg.term;
    let mut m: Vec<&str> = vec![];
    if t.shell != "zsh" {
        return vec![];
    }
    if !has("zsh") {
        m.push("zsh");
    }
    if t.fzf && !has("fzf") {
        m.push("fzf");
    }
    if t.fzf && !has("fd") {
        m.push("fd");
    }
    if t.suggest && !std::path::Path::new(SUGGEST).exists() {
        m.push("zsh-autosuggestions");
    }
    if t.highlight && !std::path::Path::new(HIGHLIGHT).exists() {
        m.push("zsh-syntax-highlighting");
    }
    m.into_iter().map(String::from).collect()
}

pub(super) fn page(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Terminal", "kitty and the shell in it — light: no clock, no framework");
    let card = R::new(area.x - 14.0, y + 2.0, area.w + 28.0, 104.0);
    preview(ui, app, card);
    y = card.y + card.h + 16.0;

    section(ui, area, &mut y, "Kitty");
    let desc = if app.cfg.i3.compositor { "Below 100% the wallpaper shows through" } else { "Needs the compositor (Appearance page)" };
    let cy = row(ui, area, &mut y, "Background opacity", desc);
    let mut o = app.cfg.term.opacity.clamp(0.5, 1.0);
    let sr = R::new(right(area) - 260.0, cy - 6.0, 200.0, 12.0);
    if ui.slider("termopacity", sr, &mut o, 0.5, 1.0, 0.02) {
        app.cfg.term.opacity = (o * 100.0).round() / 100.0;
    }
    ui.text_right(&ui.f.bold, &format!("{:.0}%", app.cfg.term.opacity.clamp(0.5, 1.0) * 100.0), right(area), cy, ui.p.text);
    y += 8.0;

    section(ui, area, &mut y, "Shell");
    let cy = row(ui, area, &mut y, "Shell", "zsh with Dusk's prompt and tools · bash as it is");
    ui.segmented("termshell", right(area), cy, &mut app.cfg.term.shell, &[("zsh", "zsh"), ("bash", "bash")]);
    let need = missing(app);
    if !need.is_empty() {
        let busy = dusk_pkg::busy().is_some_and(|j| j.kind == "install" && j.pkgs.iter().any(|p| need.contains(p)));
        let desc = if busy { "Installing in the background (mod+i); Apply when it's done".to_string() } else { format!("Not installed yet: {}", need.join(", ")) };
        let cy = row(ui, area, &mut y, "Install what's missing", &desc);
        if busy {
            ui.text_right(&ui.f.body, "Installing…", right(area), cy, ui.p.overlay1);
        } else if ui.button("terminstall", R::new(right(area) - 96.0, cy - 14.0, 96.0, 28.0), "Install", true) {
            app.status = match dusk_pkg::submit(dusk_pkg::Job::new("install", need, false)) {
                Ok(()) => ("Installing in the background (mod+i shows it); Apply when it's done".into(), false),
                Err(e) => (format!("Couldn't start the install: {e}"), true),
            };
        }
    }
    if app.cfg.term.shell == "zsh" {
        let cy = row(ui, area, &mut y, "Dusk prompt", "Folder and git status as plain coloured text");
        ui.toggle("termprompt", right(area), cy, &mut app.cfg.term.prompt);
        if app.cfg.term.prompt {
            let cy = row(ui, area, &mut y, "Layout", "Two lines: the command always starts at the left");
            ui.segmented("termlayout", right(area), cy, &mut app.cfg.term.layout, &[("two", "Two lines"), ("one", "One line")]);
        }
        let cy = row(ui, area, &mut y, "Fuzzy finder", "Ctrl+R history · Ctrl+T files · Alt+C folders · Ctrl+Shift+F the scrollback");
        ui.toggle("termfzf", right(area), cy, &mut app.cfg.term.fzf);
        let cy = row(ui, area, &mut y, "Suggestions", "Earlier commands in grey as you type; → takes one");
        ui.toggle("termsuggest", right(area), cy, &mut app.cfg.term.suggest);
        let cy = row(ui, area, &mut y, "Colours while typing", "Commands in green, red when there's no such command");
        ui.toggle("termhl", right(area), cy, &mut app.cfg.term.highlight);
        let cy = row(ui, area, &mut y, "Vim keys", "Esc for normal mode on the command line; the arrow points back");
        ui.toggle("termvim", right(area), cy, &mut app.cfg.term.vim);
    }
    y += 8.0;

    section(ui, area, &mut y, "Dropdown terminal");
    let cy = row(ui, area, &mut y, "Side", "mod+` shows and hides it: full height at a side, or across the top");
    ui.segmented("dropside", right(area), cy, &mut app.cfg.term.drop_side, &[("left", "Left"), ("top", "Top"), ("right", "Right")]);
    let what = if app.cfg.term.drop_side == "top" { "Of the screen's height" } else { "Of the screen's width" };
    let cy = row(ui, area, &mut y, "Size", what);
    let mut s = app.cfg.term.drop_size as f64;
    if ui.stepper("dropsize", right(area), cy, &mut s, 20.0, 80.0, 2.0, &|v| format!("{v} %")) {
        app.cfg.term.drop_size = s as u8;
    }
}

/// A rounded rectangle path.
fn rounded(cr: &cairo::Context, r: R, rad: f64) {
    use std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(r.x + r.w - rad, r.y + rad, rad, -PI / 2.0, 0.0);
    cr.arc(r.x + r.w - rad, r.y + r.h - rad, rad, 0.0, PI / 2.0);
    cr.arc(r.x + rad, r.y + r.h - rad, rad, PI / 2.0, PI);
    cr.arc(r.x + rad, r.y + rad, rad, PI, 1.5 * PI);
    cr.close_path();
}

/// How the terminal will look: colour bands stand in for the wallpaper, under the background
/// at the chosen opacity, and a prompt as the settings make it.
fn preview(ui: &mut Ui, app: &App, r: R) {
    let p = ui.p;
    let t = &app.cfg.term;
    let cr = ui.cr;
    let _ = cr.save();
    rounded(cr, r, 12.0);
    cr.clip();
    let bands = [p.accent, p.blue, p.mauve, p.teal, p.peach, p.pink];
    let bw = r.w / bands.len() as f64;
    for (i, c) in bands.iter().enumerate() {
        let (cr_, cg, cb) = c.mix(p.crust, 0.35).f();
        cr.set_source_rgb(cr_, cg, cb);
        cr.rectangle(r.x + i as f64 * bw, r.y, bw + 1.0, r.h);
        let _ = cr.fill();
    }
    let (br, bg, bb) = p.base.f();
    cr.set_source_rgba(br, bg, bb, t.opacity.clamp(0.5, 1.0));
    let _ = cr.paint();
    let _ = cr.restore();
    ui.stroke(r, 12.0, p.surface1, 1.0);

    let a = p.ansi;
    let zsh = t.shell == "zsh";
    let dusk = zsh && t.prompt;
    let x0 = r.x + 18.0;
    let (l1, l2, l3) = (r.y + 24.0, r.y + 48.0, r.y + 80.0);
    let mut runs: Vec<(String, Rgb, bool)> = vec![];
    let mut second: Vec<(String, Rgb, bool)> = vec![];
    if dusk {
        runs.push(("~/Dev/rust/Dusk".into(), p.accent, true));
        runs.push(("  \u{e0a0} main".into(), a[5], false));
        runs.push((" ⇡1".into(), a[6], false));
        runs.push((" +2".into(), a[2], false));
        runs.push((" !1".into(), a[3], false));
        runs.push((" ?3".into(), a[4], false));
        let cmd = if t.layout == "one" { &mut runs } else { &mut second };
        cmd.push((if t.layout == "one" { " ❯ " } else { "❯ " }.into(), p.accent, false));
    } else {
        let user = std::env::var("USER").unwrap_or_else(|_| "you".into());
        runs.push((if zsh { format!("{user}@arch Dusk % ") } else { format!("[{user}@arch Dusk]$ ") }, p.text, false));
    }
    let cmd = if dusk && t.layout != "one" { &mut second } else { &mut runs };
    let hl = zsh && t.highlight;
    cmd.push(("cargo".into(), if hl { a[2] } else { p.text }, false));
    cmd.push((" build".into(), p.text, false));
    if zsh && t.suggest {
        cmd.push((" --release".into(), p.overlay0, false));
    }
    for (line, cy) in [(&runs, l1), (&second, l2)] {
        let mut x = x0;
        for (s, c, bold) in line.iter() {
            let f = if *bold { &ui.f.bold } else { &ui.f.body };
            x += ui.text(f, s, x, cy, *c);
        }
    }
    let hint = if zsh && t.fzf { "Ctrl+R history  ·  Ctrl+T files  ·  Alt+C folders  ·  Ctrl+Shift+F scrollback" } else { "" };
    if !hint.is_empty() {
        ui.text(&ui.f.small, hint, x0, l3, p.overlay1);
    }
}
