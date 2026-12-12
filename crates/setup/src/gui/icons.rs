//! Icons page: pick, download and apply icon themes and cursors.
//!
//! Downloads go to ~/.local/share/icons (no password needed). Sources are the themes'
//! own GitHub repositories (shallow `git clone`) or release archives.

use dusk_core::ui::BtnKind;
use super::job::Job;
use super::ui::{self, Ui, R};
use super::{right, row, section, title, App, Msg};
use dusk_core::icons::{self, ThemeInfo};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Icons,
    Cursor,
}

pub enum Source {
    /// Copy these theme folders out of the repository.
    Repo { url: &'static str, dirs: &'static [&'static str] },
    /// Run the repository's install script with `-d <icons dir>` plus args.
    Script { url: &'static str, args: &'static [&'static str] },
    /// A release archive containing the theme folder.
    Archive { url: &'static str },
}

pub struct Entry {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub kind: Kind,
    /// Theme folders this provides; the first one is applied after install.
    pub provides: &'static [&'static str],
    pub source: Source,
}

pub const CATALOG: &[Entry] = &[
    Entry {
        id: "papirus",
        name: "Papirus",
        desc: "Flat and colourful, covers almost every app",
        kind: Kind::Icons,
        provides: &["Papirus-Dark", "Papirus", "Papirus-Light"],
        source: Source::Repo { url: "https://github.com/PapirusDevelopmentTeam/papirus-icon-theme", dirs: &["Papirus", "Papirus-Dark", "Papirus-Light"] },
    },
    Entry {
        id: "tela",
        name: "Tela",
        desc: "Rounded, soft colours",
        kind: Kind::Icons,
        provides: &["Tela-dark", "Tela", "Tela-light"],
        source: Source::Script { url: "https://github.com/vinceliuice/Tela-icon-theme", args: &[] },
    },
    Entry {
        id: "tela-pink",
        name: "Tela Pink",
        desc: "Tela with pink folders (matches Manhattan)",
        kind: Kind::Icons,
        provides: &["Tela-pink-dark", "Tela-pink", "Tela-pink-light"],
        source: Source::Script { url: "https://github.com/vinceliuice/Tela-icon-theme", args: &["pink"] },
    },
    Entry {
        id: "colloid",
        name: "Colloid",
        desc: "Clean and modern",
        kind: Kind::Icons,
        provides: &["Colloid-Dark", "Colloid", "Colloid-Light"],
        source: Source::Script { url: "https://github.com/vinceliuice/Colloid-icon-theme", args: &[] },
    },
    Entry {
        id: "qogir",
        name: "Qogir",
        desc: "Flat, slightly rounded",
        kind: Kind::Icons,
        provides: &["Qogir-Dark", "Qogir", "Qogir-Light"],
        source: Source::Script { url: "https://github.com/vinceliuice/Qogir-icon-theme", args: &[] },
    },
    Entry {
        id: "fluent",
        name: "Fluent",
        desc: "Windows 11-style icons",
        kind: Kind::Icons,
        provides: &["Fluent-dark", "Fluent", "Fluent-light"],
        source: Source::Script { url: "https://github.com/vinceliuice/Fluent-icon-theme", args: &[] },
    },
    Entry {
        id: "whitesur",
        name: "WhiteSur",
        desc: "macOS Big Sur-style icons",
        kind: Kind::Icons,
        provides: &["WhiteSur-dark", "WhiteSur", "WhiteSur-light"],
        source: Source::Script { url: "https://github.com/vinceliuice/WhiteSur-icon-theme", args: &[] },
    },
    Entry {
        id: "kora",
        name: "Kora",
        desc: "Gradient icons with depth",
        kind: Kind::Icons,
        provides: &["kora", "kora-pgrey", "kora-light"],
        source: Source::Repo { url: "https://github.com/bikass/kora", dirs: &["kora", "kora-pgrey", "kora-light", "kora-light-panel"] },
    },
    Entry {
        id: "luv",
        name: "Luv",
        desc: "Nitrux's flat icons (like Luv-Folders)",
        kind: Kind::Icons,
        provides: &["Luv"],
        source: Source::Repo { url: "https://github.com/Nitrux/luv-icon-theme", dirs: &["Luv"] },
    },
    Entry {
        id: "bibata-classic",
        name: "Bibata Modern Classic",
        desc: "Black cursor, rounded",
        kind: Kind::Cursor,
        provides: &["Bibata-Modern-Classic"],
        source: Source::Archive { url: "https://github.com/ful1e5/Bibata_Cursor/releases/latest/download/Bibata-Modern-Classic.tar.xz" },
    },
    Entry {
        id: "bibata-ice",
        name: "Bibata Modern Ice",
        desc: "White cursor, rounded",
        kind: Kind::Cursor,
        provides: &["Bibata-Modern-Ice"],
        source: Source::Archive { url: "https://github.com/ful1e5/Bibata_Cursor/releases/latest/download/Bibata-Modern-Ice.tar.xz" },
    },
    Entry {
        id: "bibata-amber",
        name: "Bibata Modern Amber",
        desc: "Amber cursor, rounded",
        kind: Kind::Cursor,
        provides: &["Bibata-Modern-Amber"],
        source: Source::Archive { url: "https://github.com/ful1e5/Bibata_Cursor/releases/latest/download/Bibata-Modern-Amber.tar.xz" },
    },
];

/// Sample icons shown on each theme card.
const SAMPLES: [&[&str]; 6] = [
    &["folder", "inode-directory"],
    &["firefox", "web-browser", "internet-web-browser"],
    &["utilities-terminal", "kitty", "terminal"],
    &["text-editor", "accessories-text-editor"],
    &["multimedia-audio-player", "audio-x-generic"],
    &["preferences-system", "applications-system"],
];

pub fn icons_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/share")).join("icons")
}

/// Folders we may delete: only themes the user installed (never /usr/share/icons).
fn user_owned(p: &Path) -> bool {
    let home_icons = dusk_core::config::home().join(".icons");
    p.starts_with(icons_dir()) || p.starts_with(&home_icons)
}

/// Delete a user-installed theme folder. Returns a status line.
fn delete_theme(t: &ThemeInfo) -> Result<String, String> {
    if !user_owned(&t.path) {
        return Err(format!("{} is a system theme — remove its package with pacman", t.name));
    }
    std::fs::remove_dir_all(&t.path).map_err(|e| format!("{}: {e}", t.path.display()))?;
    Ok(format!("Deleted {} ✓", t.name))
}

#[derive(Default)]
pub struct IconState {
    pub installed: Vec<ThemeInfo>,
    pub previews: HashMap<String, Vec<Option<cairo::ImageSurface>>>,
    pub job: Option<&'static str>,
    /// Pause / cancel handle of the running install.
    pub ctl: Job,
    /// Theme id waiting for a second click to confirm deletion.
    pub confirm_delete: Option<String>,
    pub last_line: String,
    pub scroll: f64,
    pub loaded: bool,
}

impl IconState {
    pub fn refresh(&mut self) {
        let skip = ["hicolor", "default", "locolor", "HighContrast", "LoginIcons", "Humanity", "Humanity-Dark", "ubuntu-mono-dark", "ubuntu-mono-light"];
        self.installed = icons::installed().into_iter().filter(|t| !skip.contains(&t.id.as_str())).collect();
        self.loaded = true;
    }

    fn preview(&mut self, id: &str) -> &Vec<Option<cairo::ImageSurface>> {
        self.previews.entry(id.to_string()).or_insert_with(|| {
            SAMPLES.iter().map(|names| names.iter().find_map(|n| icons::lookup(n, 32, id)).and_then(|p| icons::load(&p, 28))).collect()
        })
    }
}

pub fn page(ui: &mut Ui, app: &mut App, area: R, tx: &Sender<Msg>) {
    if !app.icons.loaded {
        app.icons.refresh();
    }
    // scrolling
    if ui.inp.wheel != 0 && area.contains(ui.inp.mouse) {
        app.icons.scroll = (app.icons.scroll + ui.inp.wheel as f64 * 40.0).max(0.0);
        ui.inp.wheel = 0;
    }
    ui.cr.save().ok();
    ui.cr.rectangle(area.x - 16.0, area.y, area.w + 32.0, area.h);
    ui.cr.clip();
    let top = area.y - app.icons.scroll;
    let mut y = title(ui, R { y: top, ..area }, "Apps & icons", "Colours, icon themes and cursors for apps like Thunar and Firefox");

    let cy = row(ui, area, &mut y, "Dusk colours in other apps", "Thunar, file pickers and more follow your theme. Reopen them to see it");
    ui.toggle("gtkcolors", right(area), cy, &mut app.cfg.gtk.dusk_colors);
    y += 12.0;

    let cur_icons = if app.cfg.gtk.icon_theme.is_empty() { icons::current_theme() } else { app.cfg.gtk.icon_theme.clone() };
    let cur_cursor = if app.cfg.gtk.cursor_theme.is_empty() { icons::current_cursor() } else { app.cfg.gtk.cursor_theme.clone() };

    // ---- installed icon themes as cards
    section(ui, area, &mut y, "Icon themes");
    let wide = R::new(area.x - 12.0, area.y, area.w + 24.0, area.h);
    let themes: Vec<ThemeInfo> = app.icons.installed.iter().filter(|t| t.has_icons).cloned().collect();
    let cols = ((wide.w + 10.0) / 190.0).floor().max(1.0) as usize;
    let cw = (wide.w - 10.0 * (cols as f64 - 1.0)) / cols as f64;
    let ch = 70.0;
    for (i, t) in themes.iter().enumerate() {
        let r = R::new(wide.x + (i % cols) as f64 * (cw + 10.0), y + (i / cols) as f64 * (ch + 10.0), cw, ch);
        let sel = t.id == cur_icons;
        // Delete controls take the click before the card does (only for themes the user
        // installed, and never the one in use).
        let deletable = !sel && user_owned(&t.path);
        let asking = deletable && app.icons.confirm_delete.as_deref() == Some(t.id.as_str());
        let (yes_r, no_r) = (R::new(r.x + 12.0, r.y + 34.0, 70.0, 26.0), R::new(r.x + 90.0, r.y + 34.0, 70.0, 26.0));
        let x_r = R::new(r.x + r.w - 28.0, r.y + 6.0, 22.0, 22.0);
        if asking {
            let (yh, yes) = ui.hit(ui::id(&format!("del-yes/{}", t.id)), yes_r);
            let (nh, no) = ui.hit(ui::id(&format!("del-no/{}", t.id)), no_r);
            let _ = ui.hit(ui::id(&format!("theme/{}", t.id)), r); // swallow clicks on the card
            ui.rect(r, 8.0, ui.f.k.card);
            ui.f.k.edge(ui.cr, r.x, r.y, r.w, r.h, 8.0, ui.p.red, 1.5);
            ui.f.bold.draw_clipped(ui.cr, &format!("Delete {}?", t.name), r.x + 12.0, r.y + 18.0, r.w - 24.0, ui.p.red);
            ui.rect(yes_r, 6.0, if yh { ui.p.red } else { ui.p.surface2 });
            ui.text(&ui.f.bold, "Delete", yes_r.x + 12.0, yes_r.y + 13.0, if yh { ui.p.crust } else { ui.p.text });
            ui.rect(no_r, 6.0, if nh { ui.p.surface2 } else { ui.p.surface0 });
            ui.text(&ui.f.body, "Keep", no_r.x + 18.0, no_r.y + 13.0, ui.p.text);
            if yes {
                app.status = match delete_theme(t) {
                    Ok(m) => (m, false),
                    Err(e) => (e, true),
                };
                app.icons.confirm_delete = None;
                app.icons.previews.remove(&t.id);
                app.icons.refresh();
            } else if no {
                app.icons.confirm_delete = None;
            }
            continue;
        }
        let (xh, x_clicked) = if deletable { ui.hit(ui::id(&format!("del/{}", t.id)), x_r) } else { (false, false) };
        let (hov, clicked) = ui.press(&format!("theme/{}", t.id), r);
        ui.rect(r, 8.0, if hov || xh { ui.p.surface0 } else { ui.f.k.card });
        if sel {
            ui.f.k.edge(ui.cr, r.x, r.y, r.w, r.h, 8.0, ui.p.accent, 2.0);
        }
        ui.f.bold.draw_clipped(ui.cr, &t.name, r.x + 12.0, r.y + 16.0, r.w - 40.0, ui.p.text);
        if sel {
            ui.f.body.draw_centered(ui.cr, dusk_core::ui::G_CHECK, r.x + r.w - 18.0, r.y + 16.0, ui.p.accent);
        }
        let prev = app.icons.preview(&t.id).clone();
        for (k, s) in prev.iter().enumerate() {
            let ix = r.x + 12.0 + k as f64 * 30.0;
            if ix + 28.0 > r.x + r.w - 6.0 {
                break;
            }
            if let Some(s) = s {
                let _ = ui.cr.set_source_surface(s, ix, r.y + 32.0);
                let _ = ui.cr.paint();
            } else {
                ui.rect(R::new(ix + 4.0, r.y + 36.0, 20.0, 20.0), 5.0, ui.p.surface1);
            }
        }
        if deletable && (hov || xh) {
            ui.rect(x_r, 6.0, if xh { ui.p.red } else { ui.p.surface2 });
            let xw = ui.measure(&ui.f.bold, "×");
            ui.text(&ui.f.bold, "×", x_r.x + (x_r.w - xw) / 2.0, x_r.y + 11.0, if xh { ui.p.crust } else { ui.p.text });
        }
        if x_clicked {
            app.icons.confirm_delete = Some(t.id.clone());
        } else if clicked {
            app.cfg.gtk.icon_theme = t.id.clone();
            super::apply(app);
        }
    }
    y += (themes.len().div_ceil(cols)) as f64 * (ch + 10.0) + 8.0;

    // ---- cursors
    section(ui, area, &mut y, "Cursor");
    let cursors: Vec<String> = app.icons.installed.iter().filter(|t| t.is_cursor).map(|t| t.id.clone()).collect();
    let mut cx = area.x;
    for c in cursors.iter().chain(std::iter::once(&"Adwaita".to_string()).filter(|a| !cursors.contains(a))) {
        let w = ui.measure(&ui.f.body, c) + 26.0;
        if cx + w > right(area) {
            cx = area.x;
            y += 36.0;
        }
        let r = R::new(cx, y, w, 28.0);
        let (hov, clicked) = ui.press(&format!("cursor/{c}"), r);
        let sel = *c == cur_cursor;
        ui.rect(r, 14.0, if sel { ui.p.accent.mix(ui.p.base, 0.8) } else if hov { ui.p.surface0 } else { ui.f.k.card });
        if sel {
            ui.f.k.edge(ui.cr, r.x, r.y, r.w, r.h, 14.0, ui.p.accent, 1.5);
        }
        ui.text(&ui.f.body, c, r.x + 13.0, r.y + 14.0, if sel { ui.p.text } else { ui.p.subtext0 });
        if clicked {
            app.cfg.gtk.cursor_theme = c.clone();
            super::apply(app);
        }
        cx += w + 8.0;
    }
    y += 38.0;
    let cy = row(ui, area, &mut y, "Cursor size", "");
    let mut size = app.cfg.gtk.cursor_size as f64;
    if ui.stepper("cursize", right(area), cy, &mut size, 16.0, 64.0, 8.0, &|v| format!("{v} px")) {
        app.cfg.gtk.cursor_size = size as u32;
    }
    y += 12.0;

    // ---- catalog
    section(ui, area, &mut y, "Get more");
    for e in CATALOG {
        let installed = e.provides.iter().any(|p| app.icons.installed.iter().any(|t| t.id == *p));
        let r = R::new(area.x - 12.0, y, area.w + 24.0, 44.0);
        ui.flush_row();
        let lit = ui.row_card(r);
        ui.index_row(e.name, e.desc, r);
        let glyph = if e.kind == Kind::Cursor { "\u{f01bf}" } else { "\u{f02e9}" };
        ui.text(&ui.f.icon, glyph, r.x + 12.0, r.y + 22.0, if e.kind == Kind::Cursor { ui.p.peach } else { ui.p.sky });
        ui.row_text(e.name, e.desc, r.x + 40.0, r.y + 22.0, right(area), (r.y, r.y + r.h), lit);
        let br = R::new(right(area) - 100.0, r.y + 6.0, 100.0, 32.0);
        if app.icons.job == Some(e.id) {
            let paused = app.icons.ctl.paused();
            let cancel_r = R::new(right(area) - 80.0, r.y + 6.0, 80.0, 32.0);
            let pause_r = R::new(cancel_r.x - 8.0 - 80.0, r.y + 6.0, 80.0, 32.0);
            if ui.button(&format!("pause/{}", e.id), pause_r, if paused { "Resume" } else { "Pause" }, false) {
                let now = app.icons.ctl.toggle_pause();
                app.status = (if now { format!("{} paused", e.name) } else { format!("Installing {}…", e.name) }, false);
            }
            if ui.button(&format!("cancel/{}", e.id), cancel_r, "Cancel", false) {
                app.icons.ctl.cancel();
                app.status = (format!("Cancelling {}…", e.name), false);
            }
            let t = if paused { "paused" } else { "installing…" };
            ui.text_right(&ui.f.small, t, pause_r.x - 10.0, r.y + 22.0, ui.p.yellow);
        } else if installed {
            let first = e.provides.iter().find(|p| app.icons.installed.iter().any(|t| t.id == **p)).copied().unwrap_or(e.provides[0]);
            let in_use = first == cur_icons || first == cur_cursor || e.provides.contains(&cur_icons.as_str());
            // themes of this entry that the user installed (so we may delete them)
            let mine: Vec<ThemeInfo> = app.icons.installed.iter().filter(|t| e.provides.contains(&t.id.as_str()) && user_owned(&t.path)).cloned().collect();
            let rr = R::new(br.x - 8.0 - 90.0, br.y, 90.0, 32.0);
            if !in_use && !mine.is_empty() {
                let asking = app.icons.confirm_delete.as_deref() == Some(e.id);
                if ui.button_as(&format!("rm/{}", e.id), rr, if asking { "Again" } else { "Remove" }, if asking { BtnKind::Danger } else { BtnKind::Plain }) {
                    if asking {
                        let errs: Vec<String> = mine.iter().filter_map(|t| delete_theme(t).err()).collect();
                        app.status = if errs.is_empty() { (format!("Removed {} ✓", e.name), false) } else { (errs.join("; "), true) };
                        app.icons.confirm_delete = None;
                        app.icons.refresh();
                        app.icons.previews.clear();
                    } else {
                        app.status = (format!("Press Again to remove {}. You can install it again", e.name), true);
                        app.icons.confirm_delete = Some(e.id.to_string());
                    }
                }
            }
            if in_use {
                ui.text_right(&ui.f.small, "in use", right(area), r.y + 22.0, ui.p.green);
            } else if ui.button(&format!("use/{}", e.id), br, "Use", false) {
                if e.kind == Kind::Cursor {
                    app.cfg.gtk.cursor_theme = first.into();
                } else {
                    app.cfg.gtk.icon_theme = first.into();
                }
                super::apply(app);
            }
        } else if ui.button(&format!("get/{}", e.id), br, "Install", false) && app.icons.job.is_none() {
            start_install(app, e, tx.clone());
        }
        y += 44.0;
    }
    ui.flush_row();
    y += 8.0;
    if !app.icons.last_line.is_empty() {
        ui.f.small.draw_clipped(ui.cr, &app.icons.last_line, area.x, y + 10.0, area.w, ui.p.overlay2);
        y += 24.0;
    }
    ui.cr.restore().ok();
    // the keyboard focus moved off screen: scroll to it (and draw again)
    if ui.st.reveal {
        if let Some(k) = ui.kbd_r {
            let (lo, hi) = (area.y + 8.0, area.y + area.h - 8.0);
            let d = if k.y < lo {
                k.y - lo
            } else if k.y + k.h > hi {
                (k.y + k.h - hi).min(k.y - lo)
            } else {
                0.0
            };
            if d.abs() > 0.5 {
                app.icons.scroll = (app.icons.scroll + d).max(0.0);
                ui.again = true;
            }
        }
    }
    // clamp scroll to content
    let content = y - top;
    let max = (content - area.h + 20.0).max(0.0);
    if app.icons.scroll > max {
        app.icons.scroll = max;
    }
}

fn start_install(app: &mut App, e: &'static Entry, tx: Sender<Msg>) {
    let ctl = Job::default();
    app.icons.ctl = ctl.clone();
    app.icons.job = Some(e.id);
    app.icons.last_line = format!("Downloading {}…", e.name);
    app.status = (format!("Installing {}…", e.name), false);
    std::thread::spawn(move || {
        let r = install(e, &tx, &ctl);
        let _ = tx.send(Msg::IconDone(e.id, r));
    });
}

fn run_logged(cmd: &mut std::process::Command, tx: &Sender<Msg>, ctl: &Job) -> Result<(), String> {
    use std::io::BufRead;
    let mut child = ctl.spawn(cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).stdin(std::process::Stdio::null()))?;
    let err = child.stderr.take();
    let tx2 = tx.clone();
    let t = std::thread::spawn(move || {
        if let Some(e) = err {
            for l in std::io::BufReader::new(e).lines().map_while(Result::ok) {
                let _ = tx2.send(Msg::IconLog(l));
            }
        }
    });
    if let Some(o) = child.stdout.take() {
        for l in std::io::BufReader::new(o).lines().map_while(Result::ok) {
            let _ = tx.send(Msg::IconLog(l));
        }
    }
    let st = child.wait().map_err(|e| e.to_string());
    ctl.done();
    let _ = t.join();
    match st {
        Ok(st) if st.success() && !ctl.cancelled() => Ok(()),
        Ok(_) => Err(ctl.err("command failed")),
        Err(e) => Err(ctl.err(e)),
    }
}

fn install(e: &Entry, tx: &Sender<Msg>, ctl: &Job) -> Result<(), String> {
    let dest = icons_dir();
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    // folders that were already there before (so a cancel/failure only removes what we added)
    let before: Vec<&str> = e.provides.iter().copied().filter(|d| dest.join(d).exists()).collect();
    let work = std::env::temp_dir().join(format!("dusk-icons-{}-{}", e.id, std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let r = (|| -> Result<(), String> {
        match &e.source {
            Source::Repo { url, dirs } => {
                let src = work.join("src");
                run_logged(std::process::Command::new("git").args(["clone", "--depth", "1", "--progress", url, src.to_str().unwrap()]), tx, ctl)?;
                let mut copied = 0;
                for d in *dirs {
                    if let Some(found) = find_dir(&src, d, 2) {
                        let _ = tx.send(Msg::IconLog(format!("installing {d}")));
                        let target = dest.join(d);
                        let _ = std::fs::remove_dir_all(&target);
                        run_logged(std::process::Command::new("cp").args(["-a", found.to_str().unwrap(), target.to_str().unwrap()]), tx, ctl)?;
                        copied += 1;
                    }
                }
                if copied == 0 {
                    return Err("theme folders not found in the download".into());
                }
                Ok(())
            }
            Source::Script { url, args } => {
                let src = work.join("src");
                run_logged(std::process::Command::new("git").args(["clone", "--depth", "1", "--progress", url, src.to_str().unwrap()]), tx, ctl)?;
                let mut a = vec!["install.sh".to_string(), "-d".into(), dest.display().to_string()];
                a.extend(args.iter().map(|s| s.to_string()));
                run_logged(std::process::Command::new("bash").args(&a).current_dir(&src), tx, ctl)
            }
            Source::Archive { url } => {
                let file = work.join("download.tar");
                run_logged(std::process::Command::new("curl").args(["-fL", "--retry", "2", "-o", file.to_str().unwrap(), url]), tx, ctl)?;
                run_logged(std::process::Command::new("tar").args(["-xf", file.to_str().unwrap(), "-C", dest.to_str().unwrap()]), tx, ctl)
            }
        }
    })();
    let _ = std::fs::remove_dir_all(&work);
    if r.is_err() {
        // don't leave half-copied themes behind
        for d in e.provides.iter().filter(|d| !before.contains(d)) {
            let _ = std::fs::remove_dir_all(dest.join(d));
        }
    }
    r.map_err(|m| ctl.err(m))
}

/// Find a directory named `name` holding an index.theme, up to `depth` levels down.
fn find_dir(root: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let direct = root.join(name);
    if direct.join("index.theme").exists() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    for e in std::fs::read_dir(root).ok()?.flatten() {
        if e.path().is_dir() {
            if let Some(f) = find_dir(&e.path(), name, depth - 1) {
                return Some(f);
            }
        }
    }
    None
}
