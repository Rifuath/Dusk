//! Default apps page: which app opens what, in groups. A choice is saved as soon as it's made
//! (in `~/.config/mimeapps.list`, which every app reads), so there's nothing to apply.

use super::ui::{self, Ui, R};
use super::{right, row, section, title, App};
use dusk_core::icons;
use dusk_core::mime::{self, Handlers, Kind, KINDS};
use dusk_core::ui::G_CHECK;
use std::collections::HashMap;

const ICON: u32 = 18;
const LINE: f64 = 32.0;

#[derive(Default)]
pub struct State {
    /// None until it has been read.
    handlers: Option<Handlers>,
    /// The kind whose list is open.
    open: Option<usize>,
    /// The list shows every app, not just those that say they can open the kind.
    all: bool,
    /// The list just opened: bring it into view.
    show: bool,
    icons: HashMap<String, Option<cairo::ImageSurface>>,
}

impl State {
    /// Close the open list and give back the button it belongs to; None when there's none.
    pub fn close(&mut self) -> Option<ui::Id> {
        self.all = false;
        self.open.take().map(|i| ui::id(&key(i)))
    }
}

/// Read what's installed and chosen again (the page was just opened).
pub fn refresh(app: &mut App) {
    app.defapps.close();
    app.queue.push(|| {
        let h = Handlers::load();
        Box::new(move |app: &mut App| {
            app.defapps.handlers = Some(h);
            app.defapps.icons.clear();
        })
    });
}

/// The app's icon centred on (cx, cy), or a plain one.
fn icon(ui: &Ui, st: &mut State, theme: &str, a: &mime::App, cx: f64, cy: f64) {
    let s = st.icons.entry(a.icon.clone()).or_insert_with(|| icons::lookup(&a.icon, ICON, theme).and_then(|p| icons::load(&p, ICON)));
    let half = ICON as f64 / 2.0;
    match s {
        Some(s) => {
            let _ = ui.cr.set_source_surface(&*s, (cx - half).round(), (cy - half).round());
            let _ = ui.cr.paint();
        }
        None => ui.f.k.i.draw_centered(ui.cr, if a.terminal { "\u{f018d}" } else { "\u{f003b}" }, cx, cy, ui.p.subtext0),
    }
}

pub fn page(ui: &mut Ui, app: &mut App, area: R) {
    let mut y = title(ui, area, "Default apps", "What opens when you click a file or a link. Saved as you choose");
    // taken out while it's drawn: choosing changes both it and the status
    let mut st = std::mem::take(&mut app.defapps);
    let theme = app.cfg.gtk.icon_theme.clone();
    let mut picked = None;
    for (i, k) in KINDS.iter().enumerate() {
        if i == 0 || KINDS[i - 1].group != k.group {
            if i > 0 {
                y += 16.0;
            }
            section(ui, area, &mut y, k.group);
        }
        if let Some(p) = kind_row(ui, &mut st, &theme, area, &mut y, i, k) {
            picked = Some((i, p));
        }
    }
    if let Some((i, id)) = picked {
        choose(ui, app, &mut st, i, id);
    }
    app.defapps = st;
}

fn choose(ui: &mut Ui, app: &mut App, st: &mut State, i: usize, id: Option<String>) {
    let k = &KINDS[i];
    let Some(h) = st.handlers.as_mut() else { return };
    app.status = match h.choose(k, id.as_deref()) {
        Ok(()) => {
            let now = h.current(k).map(|a| a.name.as_str());
            let t = match (id, now) {
                (Some(_), Some(a)) => format!("{}: opens in {a} now", k.name),
                (_, Some(a)) => format!("{}: automatic, {a} for now", k.name),
                (_, None) => format!("{}: automatic, no app for now", k.name),
            };
            (t, false)
        }
        Err(e) => (format!("Couldn't save the choice: {e}"), true),
    };
    st.close();
    if ui.st.kbd.is_some() {
        ui.st.kbd = Some(ui::id(&key(i)));
        ui.st.reveal = true;
    }
    ui.again = true;
}

fn key(i: usize) -> String {
    format!("defapp{i}")
}

/// One kind: its name, and a button with its app that opens the list. Returns what was chosen in
/// the list (None inside: automatic).
fn kind_row(ui: &mut Ui, st: &mut State, theme: &str, area: R, y: &mut f64, i: usize, k: &Kind) -> Option<Option<String>> {
    let p = ui.p;
    let top = *y;
    let handlers = st.handlers.take();
    let current = handlers.as_ref().and_then(|h| h.current(k));
    let strays = handlers.as_ref().map(|h| h.strays(k)).unwrap_or_default();
    let desc = match &strays[..] {
        [] => k.desc.to_string(),
        [a] => format!("Some types open in {}", a.name),
        [a, b] => format!("Some types open in {} and {}", a.name, b.name),
        [a, rest @ ..] => format!("Some types open in {} and {} others", a.name, rest.len()),
    };
    let cy = row(ui, area, y, k.name, &desc);
    let br = R::new(right(area) - 260.0, cy - 16.0, 260.0, 32.0);
    let (hov, pressed) = ui.press(&key(i), br);
    let open = st.open == Some(i);
    ui.rect(br, 8.0, if hov || open { p.surface1 } else { p.base });
    match current {
        Some(a) => {
            icon(ui, st, theme, a, br.x + 20.0, cy);
            ui.f.body.draw_clipped(ui.cr, &a.name, br.x + 38.0, cy, br.w - 70.0, p.text);
        }
        None => {
            let t = if handlers.is_some() { "No app yet" } else { "…" };
            ui.f.body.draw_clipped(ui.cr, t, br.x + 12.0, cy, br.w - 44.0, if hov || open { p.subtext0 } else { p.overlay2 });
        }
    }
    ui.f.k.i.draw_centered(ui.cr, if open { "\u{f0143}" } else { "\u{f0140}" }, br.x + br.w - 16.0, cy, p.subtext0);
    if pressed && handlers.is_some() {
        st.all = false;
        st.open = (!open).then_some(i);
        st.show = !open;
        ui.again = true;
    }
    let mut picked = None;
    // (the search index only wants the rows)
    if let (true, true, Some(h)) = (open && !pressed, ui.index.is_none(), &handlers) {
        picked = list(ui, st, h, theme, area, y, i, k);
        if std::mem::take(&mut st.show) {
            if ui.st.kbd == Some(ui::id(&key(i))) {
                // start on what's used now
                ui.st.kbd = Some(ui::id(&match current {
                    Some(a) if h.is_own(k) => format!("{}/{}", key(i), a.id),
                    _ => format!("{}/auto", key(i)),
                }));
            } else {
                ui.st.kbd = None;
            }
            ui.kbd_r = Some(R::new(area.x, top, area.w, (*y - top).min(area.h - 24.0)));
            ui.st.reveal = true;
            ui.again = true;
        }
    }
    st.handlers = handlers;
    picked
}

/// The apps to choose from, under the row.
#[allow(clippy::too_many_arguments)]
fn list(ui: &mut Ui, st: &mut State, h: &Handlers, theme: &str, area: R, y: &mut f64, i: usize, k: &Kind) -> Option<Option<String>> {
    let p = ui.p;
    let own = h.is_own(k);
    let current = h.current(k).map(|a| a.id.as_str());
    let chosen = |a: &mime::App| own && current == Some(a.id.as_str());
    let (suited, other): (Vec<&mime::App>, Vec<&mime::App>) =
        h.apps.iter().filter(|a| chosen(a) || (a.shown && (a.takes_files || a.suits(k)))).partition(|a| a.suits(k) || chosen(a));
    let more = !st.all && !other.is_empty();
    let shown: Vec<&mime::App> = suited.into_iter().chain(other.into_iter().filter(|_| st.all)).collect();
    let n = 1 + shown.len() + more as usize;
    let lr = R::new(area.x - 12.0, *y + 8.0, area.w + 24.0, n as f64 * LINE + 10.0);
    ui.rect(lr, 8.0, ui.f.k.card);
    *y = lr.y + lr.h + 8.0;

    let mut picked = None;
    let mut ry = lr.y + 6.0;
    // one line: its hit area, tick and fill; returns (middle, quiet colour, pressed)
    let mut line = |ui: &mut Ui, id: &str, on: bool| {
        let r = R::new(lr.x + 6.0, ry, lr.w - 12.0, LINE - 2.0);
        ry += LINE;
        let (hov, pressed) = ui.press(&format!("{}/{id}", key(i)), r);
        if on || hov {
            ui.rect(r, 6.0, if on { p.surface0 } else { p.surface0.mix(ui.f.k.card, 0.5) });
        }
        let cy = r.y + r.h / 2.0;
        if on {
            ui.f.k.i.draw_centered(ui.cr, G_CHECK, r.x + 16.0, cy, p.accent);
        }
        (cy, if on { p.subtext0 } else { p.overlay2 }, pressed)
    };
    let (x_icon, x_text, x_right) = (lr.x + 46.0, lr.x + 64.0, lr.x + lr.w - 18.0);
    let (cy, quiet, pressed) = line(ui, "auto", !own);
    ui.f.k.i.draw_centered(ui.cr, "\u{f0068}", x_icon, cy, p.subtext0);
    ui.text(if own { &ui.f.body } else { &ui.f.bold }, "Automatic", x_text, cy, p.text);
    ui.text_right(&ui.f.small, "whichever app the system finds first", x_right, cy, quiet);
    if pressed {
        picked = Some(None);
    }
    for a in shown {
        let on = chosen(a);
        let (cy, quiet, pressed) = line(ui, &a.id, on);
        icon(ui, st, theme, a, x_icon, cy);
        (if on { &ui.f.bold } else { &ui.f.body }).draw_clipped(ui.cr, &a.name, x_text, cy, x_right - x_text - 170.0, p.text);
        if a.terminal {
            ui.text_right(&ui.f.small, "runs in a terminal", x_right, cy, quiet);
        }
        if pressed {
            picked = Some(Some(a.id.clone()));
        }
    }
    if more {
        let (cy, quiet, pressed) = line(ui, "more", false);
        ui.f.k.i.draw_centered(ui.cr, "\u{f01d8}", x_icon, cy, p.subtext0);
        ui.text(&ui.f.body, "Other apps…", x_text, cy, p.text);
        ui.text_right(&ui.f.small, "they don't say they can open this", x_right, cy, quiet);
        if pressed {
            st.all = true;
            st.show = true;
            ui.again = true;
            if ui.st.kbd.is_some() {
                ui.st.kbd = Some(ui::id(&key(i)));
            }
        }
    }
    picked
}

#[cfg(test)]
impl State {
    pub fn load_now(&mut self) {
        self.handlers = Some(Handlers::load());
    }
    pub fn open(&mut self, kind: &str, all: bool) {
        self.open = KINDS.iter().position(|k| k.name == kind);
        self.all = all;
        self.show = true;
    }
}
