//! Settings → Displays: each connected monitor on or off, its resolution, refresh rate, place
//! and the main one, plus one scale for the session. Saved in `[displays]` and set with
//! `dusk display` (dusk_core::display). A changed monitor setup asks to be kept: unless you
//! press Keep within KEEP_SECS, it goes back (the screen may be black or out of range).

use super::ui::{Ui, R};
use super::{right, row, section, title, App};
use dusk_core::config::OutputConfig;
use dusk_core::display::{parse, Monitor};

pub(super) const KEEP_SECS: u64 = 15;
const SCALES: [u16; 6] = [0, 100, 125, 150, 175, 200];

/// The monitors connected now (read when the page first shows; Detect reads them again).
fn monitors(app: &mut App) -> &[Monitor] {
    if app.monitors.is_none() {
        let q = dusk_core::sys::output("xrandr", &["--query"]);
        app.monitors = Some(parse(&q).into_iter().filter(|m| m.connected).collect());
    }
    app.monitors.as_deref().unwrap_or_default()
}

pub(super) fn page(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Displays", "Monitors, resolution and scale; a new setup asks to be kept");
    if let Some((left, _)) = app.displays_keep.as_ref().map(|(t, o)| (KEEP_SECS.saturating_sub(t.elapsed().as_secs()), o)) {
        let cy = row(ui, area, &mut y, "Keep these display settings?", &format!("Going back in {left} s"));
        if ui.button("dispkeep", R::new(right(area) - 80.0, cy - 16.0, 80.0, 32.0), "Keep", true) {
            app.displays_keep = None;
            app.status = ("Display settings kept ✓".into(), false);
        }
        if ui.button("dispback", R::new(right(area) - 80.0 - 8.0 - 96.0, cy - 16.0, 96.0, 32.0), "Go back", false) {
            app.displays_revert = true;
        }
        y += 12.0;
    }
    let cy = row(ui, area, &mut y, "Scale", "Text and apps; apps opened after Apply follow it");
    let mut si = SCALES.iter().position(|&s| s == app.cfg.displays.scale).unwrap_or(0) as f64;
    if ui.stepper("dispscale", right(area), cy, &mut si, 0.0, (SCALES.len() - 1) as f64, 1.0, &|v| match SCALES[v as usize] {
        0 => "as is".to_string(),
        s => format!("{s} %"),
    }) {
        app.cfg.displays.scale = SCALES[si as usize];
    }
    let cy = row(ui, area, &mut y, "Monitors", "Plugged one in? Look again");
    if ui.button("dispdetect", R::new(right(area) - 96.0, cy - 16.0, 96.0, 32.0), "Detect", false) {
        app.monitors = None;
    }
    let mons = monitors(app).to_vec();
    if mons.is_empty() {
        row(ui, area, &mut y, "No monitors found", "xrandr didn't answer");
        return;
    }
    for (i, m) in mons.iter().enumerate() {
        y += 12.0;
        // the saved entry, or one that keeps the monitor as it is now
        let saved = app.cfg.displays.outputs.iter().position(|o| o.name == m.name);
        let mut o = saved.map(|i| app.cfg.displays.outputs[i].clone()).unwrap_or_else(|| OutputConfig { name: m.name.clone(), on: m.active, primary: m.primary, ..Default::default() });
        let before = format!("{o:?}");
        section(ui, area, &mut y, &format!("{}{}", m.name, if m.primary { " · main" } else { "" }));
        let k = |s: &str| format!("disp{i}{s}");
        let cy = row(ui, area, &mut y, "On", "Off: no picture on it");
        ui.toggle(&k("on"), right(area), cy, &mut o.on);
        if o.on {
            // 0 = its preferred mode, then each mode best first
            let cy = row(ui, area, &mut y, "Resolution", &m.preferred.as_ref().map(|p| format!("Best: {p}")).unwrap_or_default());
            let mut mi = m.modes.iter().position(|(md, _)| *md == o.mode).map_or(0, |i| i + 1) as f64;
            let names: Vec<String> = m.modes.iter().map(|(md, _)| md.clone()).collect();
            if ui.stepper(&k("mode"), right(area), cy, &mut mi, 0.0, names.len() as f64, 1.0, &|v| if v == 0.0 { "Best".to_string() } else { names[v as usize - 1].clone() }) {
                o.mode = if mi == 0.0 { String::new() } else { names[mi as usize - 1].clone() };
                o.rate.clear();
            }
            // "Best" resolution: the rates of the one it prefers
            let shown = if o.mode.is_empty() { m.preferred.clone().unwrap_or_default() } else { o.mode.clone() };
            let rates: Vec<String> = m.modes.iter().find(|(md, _)| *md == shown).map(|(_, r)| r.clone()).unwrap_or_default();
            if !rates.is_empty() {
                let cy = row(ui, area, &mut y, "Refresh rate", "");
                let mut ri = rates.iter().position(|r| *r == o.rate).map_or(0, |i| i + 1) as f64;
                if ui.stepper(&k("rate"), right(area), cy, &mut ri, 0.0, rates.len() as f64, 1.0, &|v| if v == 0.0 { "Best".to_string() } else { format!("{} Hz", rates[v as usize - 1]) }) {
                    o.rate = if ri == 0.0 { String::new() } else { rates[ri as usize - 1].clone() };
                    // xrandr takes a rate only with a mode
                    if !o.rate.is_empty() && o.mode.is_empty() {
                        o.mode = shown.clone();
                    }
                }
            }
            // shortcut: placed against one other monitor (the first other one), enough for two or three; a drag-to-arrange canvas if four ever matter
            if let Some(other) = mons.iter().find(|n| n.name != m.name).map(|n| n.name.clone()) {
                let cy = row(ui, area, &mut y, "Place", &format!("Next to {other}"));
                let opts: Vec<(String, &str)> = vec![(String::new(), "Auto"), (format!("left-of {other}"), "Left"), (format!("right-of {other}"), "Right"), (format!("above {other}"), "Above"), (format!("same-as {other}"), "Mirror")];
                let o2: Vec<(&str, &str)> = opts.iter().map(|(v, l)| (v.as_str(), *l)).collect();
                ui.segmented(&k("place"), right(area), cy, &mut o.place, &o2);
                let cy = row(ui, area, &mut y, "Main monitor", "Apps that ask for the main screen open here");
                ui.toggle(&k("main"), right(area), cy, &mut o.primary);
            }
        }
        if format!("{o:?}") != before {
            if o.primary {
                app.cfg.displays.outputs.iter_mut().for_each(|x| x.primary = false);
            }
            match saved {
                Some(i) => app.cfg.displays.outputs[i] = o,
                None => app.cfg.displays.outputs.push(o),
            }
        }
    }
}
