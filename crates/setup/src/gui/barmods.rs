//! Top bar → Modules: the bar as three columns (Left, Centre, Right) plus a tray of modules
//! that aren't on it. Drag a module to move it (or into the tray to take it off); click one in
//! the tray to add it. Keyboard: h / l move the focused module one place along the bar (across
//! the sections), Enter takes it off or puts it back.

use super::ui::{self, Act, Ui, R};
use super::{App, MODULES};

const CH: f64 = 34.0;
const CHIP_H: f64 = 30.0;
const GAP: f64 = 12.0;

/// A module being dragged: its name and where the press started.
#[derive(Clone)]
pub struct Drag {
    pub module: String,
    pub from: (f64, f64),
}

fn short(m: &str) -> &str {
    match m {
        "logo" => "Logo",
        "launchers" => "Launchers",
        "context" => "Contexts",
        "caffeine" => "Keep awake",
        "media" => "Media",
        "workspaces" => "Workspaces",
        "windows" => "Windows",
        "mode" => "i3 mode",
        "cpu" => "CPU",
        "mem" => "Memory",
        "disk" => "Disk",
        "drives" => "USB drives",
        "tray" => "Tray",
        "updates" => "Updates",
        "packages" => "Installing",
        "theme" => "Settings",
        "keyboard" => "Keyboard",
        "volume" => "Volume",
        "brightness" => "Brightness",
        "battery" => "Battery",
        "bluetooth" => "Bluetooth",
        "wifi" => "Wi-Fi",
        "nakaiy" => "Nakaiy",
        "clock" => "Clock",
        "screenshot" => "Screenshot",
        "eyedropper" => "Eyedropper",
        "quick" => "Quick settings",
        "status" => "Status pill",
        "power" => "Power",
        _ => m,
    }
}

/// In the calm style some modules are drawn inside a shared pill: say which.
fn folded(m: &str) -> Option<&'static str> {
    match m {
        "volume" | "brightness" | "battery" | "bluetooth" | "wifi" | "quick" => Some("status"),
        "cpu" | "mem" | "disk" => Some("system"),
        _ => None,
    }
}

fn sections(app: &App) -> [Vec<String>; 3] {
    [app.cfg.bar.left.clone(), app.cfg.bar.center.clone(), app.cfg.bar.right.clone()]
}

fn set_sections(app: &mut App, s: [Vec<String>; 3]) {
    let [l, c, r] = s;
    app.cfg.bar.left = l;
    app.cfg.bar.center = c;
    app.cfg.bar.right = r;
}

/// Take `m` off the bar (wherever it is).
fn remove(s: &mut [Vec<String>; 3], m: &str) {
    for v in s.iter_mut() {
        v.retain(|x| x != m);
    }
}

/// Move `m` one place along the whole bar (left → centre → right), `by` = −1 or +1. At the
/// end of a section it crosses into the next one.
pub fn shift(s: &mut [Vec<String>; 3], m: &str, by: i32) {
    let Some((si, i)) = s.iter().enumerate().find_map(|(si, v)| v.iter().position(|x| x == m).map(|i| (si, i))) else { return };
    if by < 0 {
        if i > 0 {
            s[si].swap(i, i - 1);
        } else if si > 0 {
            let it = s[si].remove(i);
            s[si - 1].push(it);
        }
    } else if i + 1 < s[si].len() {
        s[si].swap(i, i + 1);
    } else if si < 2 {
        let it = s[si].remove(i);
        s[si + 1].insert(0, it);
    }
}

/// Draw the arranger from `y`; returns the y below it.
pub fn arrange(ui: &mut Ui, app: &mut App, area: R, mut y: f64) -> f64 {
    let p = ui.p;
    // both styles fold the status and system modules into shared pills
    let calm = true;
    ui.f.k.sb.draw(ui.cr, "What is on it", area.x, y + 10.0, p.overlay2);
    ui.text_right(&ui.f.small, "drag them, or h l to move, Enter for on and off", area.x + area.w, y + 10.0, p.overlay2);
    y += 26.0;

    let mut secs = sections(app);
    let dragging = app.mod_drag.clone();
    let area = R::new(area.x - 12.0, area.y, area.w + 24.0, area.h);
    let colw = (area.w - GAP * 2.0) / 3.0;
    let longest = secs.iter().map(|v| v.len()).max().unwrap_or(0).max(1);
    let col_h = 30.0 + longest as f64 * CH + 10.0 + if dragging.is_some() { CH } else { 0.0 };
    let names = ["Left", "Centre", "Right"];
    let mut changed = false;
    let mut cols = [R::default(); 3];
    let mut chips: Vec<(String, R)> = vec![];

    for (si, name) in names.iter().enumerate() {
        let c = R::new(area.x + si as f64 * (colw + GAP), y, colw, col_h);
        cols[si] = c;
        ui.rect(c, 8.0, ui.f.k.card);
        ui.text(&ui.f.k.sb, name, c.x + 12.0, c.y + 16.0, p.subtext0);
        ui.text_right(&ui.f.small, &secs[si].len().to_string(), c.x + c.w - 12.0, c.y + 16.0, p.overlay2);
        for (i, m) in secs[si].clone().iter().enumerate() {
            let r = R::new(c.x + 8.0, c.y + 30.0 + i as f64 * CH, c.w - 16.0, CHIP_H);
            chips.push((m.clone(), r));
            ui.index_row(short(m), "Bar module", r);
            let k = ui::id(&format!("mod/{m}"));
            let lifted = dragging.as_ref().is_some_and(|d| &d.module == m);
            let (hov, clicked) = ui.hit(k, r);
            let act = ui.focusable(k, r);
            // a small × to take it off the bar
            let xr = R::new(r.x + r.w - 24.0, r.y + 5.0, 20.0, 20.0);
            let (xhov, xclick) = if hov && dragging.is_none() { ui.hit(ui::id(&format!("modx/{m}")), xr) } else { (false, false) };
            if lifted {
                // the gap it left
                ui.stroke(r, 8.0, p.surface1, 1.0);
            } else {
                ui.rect(r, 8.0, if hov && dragging.is_none() { p.surface1 } else { p.surface0 });
                ui.f.body.draw_clipped(ui.cr, short(m), r.x + 10.0, r.y + CHIP_H / 2.0, r.w - 60.0, p.text);
                if hov && dragging.is_none() {
                    if xhov {
                        ui.rect(xr, 10.0, p.surface2);
                    }
                    ui.text(&ui.f.small, "\u{f0156}", xr.x + 5.0, xr.y + 10.0, if xhov { p.text } else { p.overlay2 });
                } else if let Some(f) = folded(m).filter(|_| calm) {
                    ui.text_right(&ui.f.small, f, r.x + r.w - 10.0, r.y + CHIP_H / 2.0, p.overlay2);
                }
            }
            if xclick {
                remove(&mut secs, m);
                changed = true;
            } else if clicked {
                app.mod_drag = Some(Drag { module: m.clone(), from: ui.inp.mouse });
            }
            match act {
                Some(Act::Dec) => {
                    shift(&mut secs, m, -1);
                    changed = true;
                    ui.st.reveal = true;
                }
                Some(Act::Inc) => {
                    shift(&mut secs, m, 1);
                    changed = true;
                    ui.st.reveal = true;
                }
                Some(Act::Activate) => {
                    remove(&mut secs, m);
                    changed = true;
                }
                None => {}
            }
        }
    }
    y += col_h + 14.0;

    // the tray: modules that aren't on the bar
    let used: Vec<String> = secs.iter().flatten().cloned().collect();
    let off: Vec<&str> = MODULES.iter().map(|(k, _)| *k).filter(|m| !used.iter().any(|u| u == m)).collect();
    ui.text(&ui.f.k.sb, "Not on the bar", area.x + 12.0, y + 10.0, p.overlay2);
    y += 22.0;
    let tray_top = y;
    let mut x = area.x;
    let mut rows = 1.0;
    let mut tray_chips: Vec<(String, R)> = vec![];
    for m in &off {
        let w = ui.measure(&ui.f.body, short(m)) + 34.0;
        if x + w > area.x + area.w {
            x = area.x;
            rows += 1.0;
        }
        tray_chips.push((m.to_string(), R::new(x, tray_top + (rows - 1.0) * CH, w, CHIP_H)));
        x += w + 6.0;
    }
    let tray = R::new(area.x - 6.0, tray_top - 6.0, area.w + 12.0, rows * CH + 8.0);
    let over_tray = dragging.as_ref().is_some_and(|d| used.contains(&d.module)) && tray.contains(ui.inp.mouse);
    if over_tray {
        ui.stroke(tray, 10.0, p.accent, 1.5);
    }
    if off.is_empty() {
        ui.text(&ui.f.small, "Everything is on the bar. Drag one here to take it off", area.x, tray_top + CHIP_H / 2.0, p.overlay2);
    }
    for (m, r) in &tray_chips {
        let k = ui::id(&format!("mod/{m}"));
        ui.index_row(short(m), "Bar module", *r);
        let lifted = dragging.as_ref().is_some_and(|d| &d.module == m);
        let (hov, clicked) = ui.hit(k, *r);
        let act = ui.focusable(k, *r);
        if lifted {
            ui.stroke(*r, 8.0, p.surface1, 1.0);
        } else {
            ui.stroke(*r, 8.0, if hov { p.overlay2 } else { p.surface1 }, 1.0);
            ui.text(&ui.f.body, "+", r.x + 10.0, r.y + CHIP_H / 2.0, p.overlay2);
            ui.text(&ui.f.body, short(m), r.x + 24.0, r.y + CHIP_H / 2.0, if hov { p.text } else { p.subtext0 });
        }
        if clicked {
            app.mod_drag = Some(Drag { module: m.clone(), from: ui.inp.mouse });
        }
        if act == Some(Act::Activate) {
            secs[2].push(m.clone());
            changed = true;
        }
    }
    y = tray.y + tray.h + 8.0;

    // dragging: where would it land?
    if let Some(d) = &dragging {
        let mouse = ui.inp.mouse;
        let moved = (mouse.0 - d.from.0).abs() + (mouse.1 - d.from.1).abs() > 4.0;
        // the column under the pointer (or the nearest one), and the place in it
        let target = if over_tray {
            None
        } else {
            let si = (0..3).min_by(|&a, &b| {
                let da = (mouse.0 - (cols[a].x + cols[a].w / 2.0)).abs();
                let db = (mouse.0 - (cols[b].x + cols[b].w / 2.0)).abs();
                da.total_cmp(&db)
            });
            si.filter(|_| mouse.1 >= cols[0].y - 20.0 && mouse.1 <= cols[0].y + col_h + 20.0).map(|si| {
                let others: Vec<&String> = secs[si].iter().filter(|x| **x != d.module).collect();
                let at = (((mouse.1 - cols[si].y - 30.0) / CH).round().max(0.0) as usize).min(others.len());
                (si, at)
            })
        };
        if ui.inp.down {
            if moved {
                if let Some((si, at)) = target {
                    let c = cols[si];
                    ui.rect(R::new(c.x + 8.0, c.y + 30.0 + at as f64 * CH - 3.0, c.w - 16.0, 2.0), 1.0, p.accent);
                }
                // the module itself, under the pointer
                let w = ui.measure(&ui.f.body, short(&d.module)) + 24.0;
                let r = R::new(mouse.0 - w / 2.0, mouse.1 - CHIP_H / 2.0, w, CHIP_H);
                ui.rect(r, 8.0, p.surface1);
                ui.f.k.edge(ui.cr, r.x, r.y, r.w, r.h, 8.0, p.accent, 1.5);
                ui.text(&ui.f.body, short(&d.module), r.x + 12.0, r.y + CHIP_H / 2.0, p.text);
            }
        } else {
            // released
            app.mod_drag = None;
            let on_bar = used.contains(&d.module);
            if !moved {
                // a click: a module in the tray goes on the right; one on the bar takes focus
                if !on_bar {
                    secs[2].push(d.module.clone());
                    changed = true;
                } else {
                    ui.st.kbd = Some(ui::id(&format!("mod/{}", d.module)));
                }
            } else if over_tray {
                remove(&mut secs, &d.module);
                changed = true;
            } else if let Some((si, at)) = target {
                remove(&mut secs, &d.module);
                secs[si].insert(at.min(secs[si].len()), d.module.clone());
                changed = true;
            }
            ui.again = true;
        }
    }
    let _ = chips;
    if changed {
        set_sections(app, secs);
        ui.changed = true;
        ui.again = true;
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(l: &[&str], c: &[&str], r: &[&str]) -> [Vec<String>; 3] {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect();
        [v(l), v(c), v(r)]
    }

    #[test]
    fn shifting_crosses_sections() {
        let mut b = s(&["logo", "media"], &["workspaces"], &["clock"]);
        shift(&mut b, "media", 1);
        assert_eq!(b, s(&["logo"], &["media", "workspaces"], &["clock"]));
        shift(&mut b, "media", -1);
        assert_eq!(b, s(&["logo", "media"], &["workspaces"], &["clock"]));
        shift(&mut b, "logo", -1); // already first
        assert_eq!(b[0][0], "logo");
        shift(&mut b, "clock", 1); // already last
        assert_eq!(b[2], vec!["clock".to_string()]);
    }
}
