//! The bar says what things are: rest the pointer on one for a moment and a small label names it,
//! its key, and what the wheel and the right button do.

use super::*;
use dusk_core::calendars::{hijri, HIJRI_MONTHS};
use dusk_core::ui::Kit;
use std::time::Instant;

const EDGE: f64 = 12.0;
const MAX_W: f64 = 420.0;

/// What a label says. `cmd`: what the key for it runs in the i3 config.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Say {
    pub title: String,
    pub cmd: String,
    pub sub: String,
}

fn say(title: impl Into<String>, cmd: &str, sub: impl Into<String>) -> Option<Say> {
    Some(Say { title: title.into(), cmd: cmd.into(), sub: sub.into() })
}

pub struct Label {
    kit: Kit,
    /// How long the pointer rests before it comes. None: there are no labels.
    wait: Option<Duration>,
    /// NONE before the first one.
    win: Window,
    gc: Gcontext,
    /// When to show what's under the pointer.
    pub due: Option<Instant>,
    /// What it shows now, with its key.
    shown: Option<(Say, String)>,
}

impl Label {
    pub fn new(cfg: &Config) -> Label {
        let wait = match cfg.comfort.labels.as_str() {
            "off" => None,
            "now" => Some(Duration::ZERO),
            _ => Some(Duration::from_millis(500)),
        };
        Label { kit: Kit::new(cfg), wait, win: x11rb::NONE, gc: 0, due: None, shown: None }
    }

    /// Its picture, as wide as what it says.
    fn picture(&self, what: &Say, key: &str) -> Res<cairo::ImageSurface> {
        let k = &self.kit;
        let cr = cairo::Context::new(x::new_surface(1, 1))?;
        let kw = if key.is_empty() { 0.0 } else { 14.0 + k.key_w(&cr, key) };
        let w = (EDGE * 2.0 + (k.b.measure(&cr, &what.title).0 + kw).max(k.s.measure(&cr, &what.sub).0)).ceil().min(MAX_W);
        let h = if what.sub.is_empty() { 32.0 } else { 52.0 };
        let surf = x::new_surface(w as u16, h as u16);
        let cr = cairo::Context::new(&surf)?;
        x::set(&cr, k.p.base);
        cr.paint()?;
        k.edge(&cr, 0.0, 0.0, w, h, 8.0, k.p.surface1, 1.0);
        let cy = if what.sub.is_empty() { 16.0 } else { 17.0 };
        k.b.draw_clipped(&cr, &what.title, EDGE, cy, w - EDGE * 2.0 - kw, k.p.text);
        if !key.is_empty() {
            k.key(&cr, w - EDGE - kw + 14.0, cy, key);
        }
        k.s.draw_clipped(&cr, &what.sub, EDGE, 36.0, w - EDGE * 2.0, k.quiet);
        Ok(surf)
    }
}

impl Bar {
    /// The pointer is on something else now (`on`), or off the bar.
    pub fn label_later(&mut self, on: bool) {
        self.hide_label();
        self.label.due = self.label.wait.filter(|_| on).map(|w| Instant::now() + w);
    }

    pub fn hide_label(&mut self) {
        self.label.due = None;
        if self.label.shown.take().is_some() {
            let _ = self.xc.conn.unmap_window(self.label.win);
            let _ = self.xc.conn.flush();
        }
    }

    /// Something changed: a label that's showing says so (the volume while you turn the wheel).
    pub fn follow_label(&mut self, st: &State) -> Res<()> {
        if self.label.shown.is_some() {
            self.show_label(st)?;
        }
        Ok(())
    }

    /// Say what's under the pointer, now.
    pub fn show_label(&mut self, st: &State) -> Res<()> {
        self.label.due = None;
        let hit = self.hover_hit.and_then(|(a, _)| self.hits.iter().find(|h| (h.x0 - a).abs() < 0.5));
        let Some((what, middle)) = hit.and_then(|h| Some((self.what(&h.action, st)?, (h.x0 + h.x1) / 2.0))) else {
            self.hide_label();
            return Ok(());
        };
        if self.label.shown.as_ref().is_some_and(|(s, _)| *s == what) {
            return Ok(());
        }
        // from the config i3 runs now, so it's right after a change too
        let key = match &self.label.shown {
            Some((s, key)) if s.cmd == what.cmd => key.clone(),
            _ if what.cmd.is_empty() => String::new(),
            _ => I3::connect().and_then(|mut i3| i3.config()).ok().and_then(|c| dusk_core::i3::key_of(&dusk_core::i3::execs(&c), &what.cmd)).unwrap_or_default(),
        };
        let surf = self.label.picture(&what, &key)?;
        let (w, h) = (surf.width(), surf.height());
        let left = self.mon_x as i32 + 6;
        let x = (self.mon_x as i32 + x::px(middle) - w / 2).min(self.mon_x as i32 + self.size.0 as i32 - w - 6).max(left);
        let y = if self.cfg.bar.position == "bottom" { self.bar_y as i32 - 6 - h } else { self.bar_y as i32 + self.size.1 as i32 + 6 };
        let conn = &self.xc.conn;
        if self.label.win == x11rb::NONE {
            let win = conn.generate_id()?;
            let look = CreateWindowAux::new().override_redirect(1).background_pixmap(x11rb::NONE).event_mask(EventMask::EXPOSURE);
            conn.create_window(self.xc.depth, win, self.xc.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, self.xc.visual, &look)?;
            self.xc.set_title(win, "dusk-bar label", "dusk-bar-label")?;
            let gc = conn.generate_id()?;
            conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
            (self.label.win, self.label.gc) = (win, gc);
        }
        conn.configure_window(self.label.win, &ConfigureWindowAux::new().x(x).y(y).width(w as u32).height(h as u32).stack_mode(StackMode::ABOVE))?;
        self.xc.round_corners(self.label.win, w as u16, h as u16, x::px(8.0) as u16)?;
        conn.map_window(self.label.win)?;
        self.xc.put_surface(self.label.win, self.label.gc, &surf, 0, 0)?;
        conn.flush()?;
        self.label.shown = Some((what, key));
        Ok(())
    }

    pub fn is_label(&self, win: Window) -> bool {
        win == self.label.win
    }

    /// Something was over the label: draw it again.
    pub fn redraw_label(&self) -> Res<()> {
        if let Some((what, key)) = &self.label.shown {
            self.xc.put_surface(self.label.win, self.label.gc, &self.label.picture(what, key)?, 0, 0)?;
            self.xc.conn.flush()?;
        }
        Ok(())
    }

    fn what(&self, a: &Action, st: &State) -> Option<Say> {
        let today = Local::now().date_naive();
        match a {
            // their numbers say it all
            Action::Workspace(_) => None,
            Action::Window(id) => say(&st.wins.iter().find(|w| w.id == *id)?.title, "", "Click: go to it · middle-click: close it"),
            Action::Snooze(_) => say("5 more minutes", "", ""),
            Action::Caffeine if st.caffeine => say("Keep awake: on", "", "Click: the screen may turn off again"),
            Action::Caffeine => say("Keep awake: off", "", "Click: the screen stays on"),
            Action::Keyboard => say(format!("Keyboard: {}", dusk_core::keyboard::name(&st.kb)), "dusk kb next", "Click: the next language"),
            Action::Volume => match st.vol? {
                (_, true) => say("Sound is off", "dusk-pick audio", "Right-click: sound on"),
                (v, _) => say(format!("Volume {v} %"), "dusk-pick audio", "Wheel: change · right-click: mute"),
            },
            Action::Brightness => say(format!("Brightness {} %", st.light?), "", "Wheel: change"),
            Action::Battery => {
                let b = st.bat.as_ref()?;
                say(format!("Battery {} %", b.percent), "dusk-pick quick", if b.charging { "Charging" } else { "Not charging" })
            }
            Action::Status => say("Quick settings", "dusk-pick quick", "Wheel: volume · right-click: mute"),
            Action::Media(c) => {
                let m = st.media.as_ref()?;
                let title = match *c {
                    "previous" => "Previous",
                    "next" => "Next",
                    _ if m.playing => "Pause",
                    _ => "Play",
                };
                say(title, "", &m.label)
            }
            Action::Drive(dev) => say(st.drives.iter().find(|d| d.dev == *dev)?.label(), "", "Click: open · right-click: eject"),
            Action::Run(c) if c == "dusk" => say("Dusk settings", "dusk", "Theme, bar, wallpaper and the rest"),
            Action::Run(c) => say(dusk_core::ui::capital(c.split(' ').next()?.rsplit('/').next()?), c, ""),
            Action::Picker(p) => match *p {
                "apps" => say("Apps", "dusk-pick apps", "Open or find an app"),
                "ctx" => match &st.ctx {
                    CtxShow::Running(_, text) => say(text, "dusk-pick ctx", "Right-click: timers and reminders"),
                    _ => say("Contexts", "dusk-pick ctx", "Right-click: timers and reminders"),
                },
                "now" => {
                    let t = now::most_urgent_first(st).into_iter().next()?;
                    say(format!("{} {}{}", t.value, t.text, t.tail).trim(), "dusk-pick now", "Click: timers and reminders · right-click: contexts")
                }
                "shelf" => say("The shelf", "dusk-pick shelf", "Files you're carrying somewhere"),
                "monitor cpu" => say(format!("CPU {} %", st.cpu), "dusk-pick monitor", if st.cpu >= 90 { "Very busy · click: what's using it" } else { "Click: what's using it" }),
                "monitor memory" => say(format!("Memory {} %", st.mem_pct), "dusk-pick monitor", format!("{}{} in use · click: by what", if st.mem_pct >= 90 { "Nearly full: " } else { "" }, st.mem)),
                "storage" => {
                    let gb = |b: u64| format!("{:.0} GB", b as f64 / 1e9);
                    say("Storage", "dusk-pick storage", sys::disk_space("/").map(|(free, total)| format!("{} of {} free", gb(free), gb(total))).unwrap_or_default())
                }
                "clock" => {
                    let date = hijri(today, self.cfg.panels.hijri_shift()).map(|h| format!("{} {} {}", h.day, HIJRI_MONTHS[h.month], h.year));
                    let missed = (st.missed > 0).then(|| format!("{} missed", st.missed));
                    say("Calendar", "dusk-pick clock", date.into_iter().chain(missed).collect::<Vec<_>>().join(" · "))
                }
                "clock nakaiy" => {
                    let s = nakaiy(today);
                    say(NAKAIY[s.i].name, "", format!("Nakaiy · day {} of {}", s.day(today), s.len))
                }
                "notes" => say("Notifications", "dusk-notify focus", {
                    let missed = if st.missed > 0 { format!("{} missed", st.missed) } else { "None missed".into() };
                    if st.dnd { format!("Do not disturb is on · {missed}") } else { missed }
                }),
                "updates" => {
                    let (n, news) = st.updates;
                    say(format!("{n} update{}", if n == 1 { "" } else { "s" }), "dusk-pick updates", if news { "Arch news to read first" } else { "Click: see and install them" })
                }
                "packages" => say(st.pkg.as_ref().map_or("Packages", |p| p.0.as_str()), "dusk-pick packages", if st.pkg.as_ref().is_some_and(|p| p.1) { "It has a question for you" } else { "Click: how far it is" }),
                "tray" => {
                    let wants = st.tray.iter().find(|t| t.status == "NeedsAttention").map(|t| format!("{} wants you", t.title));
                    let all = st.tray.iter().filter(|t| t.status != "Passive").map(|t| t.title.clone()).collect::<Vec<_>>().join(", ");
                    say("Running in the background", "dusk-pick tray", wants.unwrap_or(all))
                }
                "wifi" => {
                    let w = st.wifi.as_ref()?;
                    match &w.ssid {
                        Some(s) => say(format!("Wi-Fi: {s}"), "dusk-pick wifi", format!("Signal {} %", w.signal)),
                        None if w.wired => say("Wired", "dusk-pick wifi", "Connected by cable"),
                        None if !w.enabled => say("Wi-Fi: off", "dusk-pick wifi", ""),
                        None => say("Wi-Fi: not connected", "dusk-pick wifi", ""),
                    }
                }
                "bluetooth" => match st.bt.as_ref()? {
                    (false, ..) => say("Bluetooth: off", "dusk-pick bluetooth", ""),
                    (_, Some(d), b) if !d.is_empty() => say(format!("Bluetooth: {d}"), "dusk-pick bluetooth", b.map(|b| format!("Its battery: {b} %")).unwrap_or_default()),
                    _ => say("Bluetooth: on", "dusk-pick bluetooth", "Nothing connected"),
                },
                "quick" => say("Quick settings", "dusk-pick quick", ""),
                "screenshot" => say("Screenshot", "dusk-pick screenshot", "The screen, an area, or with a timer"),
                "color" => say("Colour picker", "dusk-pick color", "Click a pixel to copy its colour"),
                "power" => say("Power", "dusk-pick power", "Lock, sleep, restart, turn off"),
                _ => None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything on the bar says what it is, in a label that fits. To see them:
    /// DUSK_LABEL_PNG=file cargo test -p dusk-bar label
    #[test]
    fn everything_has_a_label() {
        let mut cfg = Config::default();
        cfg.bar.style = "colourful".into();
        cfg.bar.left = ["logo", "context", "caffeine", "media"].map(String::from).to_vec();
        cfg.bar.right = ["updates", "tray", "eyedropper", "screenshot", "theme", "volume", "brightness", "battery", "bluetooth", "wifi", "nakaiy", "clock", "quick", "power"].map(String::from).to_vec();
        let mut bar = super::super::tests::test_bar(cfg, 1920);
        let item = |title: &str, status: &str| tray::Item { title: title.into(), status: status.into() };
        let st = State {
            vol: Some((45, false)),
            wifi: Some(WifiStatus { enabled: true, ssid: Some("Home".into()), signal: 73, wired: false }),
            bt: Some((true, Some("WH-1000XM4".into()), Some(60))),
            bat: Some(Battery { percent: 84, charging: false }),
            media: Some(Media { playing: true, label: "Ghibli Music Ensemble - Tranquil Melodies, the long version for studying".into() }),
            updates: (14, true),
            tray: vec![item("Steam", "Active"), item("Nextcloud", "NeedsAttention")],
            missed: 2,
            clock: "08:09 PM".into(),
            mem: "9.4G".into(),
            kb: "us".into(),
            ..State::default()
        };
        bar.compose(&st).unwrap();
        let said: Vec<Say> = bar.hits.iter().map(|h| bar.what(&h.action, &st).expect("no label")).collect();
        let sub = |t: &str| said.iter().find(|s| s.title == t).unwrap_or_else(|| panic!("no {t}: {said:?}")).sub.clone();
        assert_eq!(sub("Volume 45 %"), "Wheel: change · right-click: mute");
        assert_eq!(sub("Keep awake: off"), "Click: the screen stays on");
        assert_eq!(sub("Running in the background"), "Nextcloud wants you");
        assert_eq!(sub("Battery 84 %"), "Not charging");
        assert!(sub("Calendar").ends_with(" · 2 missed"));
        let page = x::new_surface(900, (said.len().div_ceil(2) * 64 + 12) as u16);
        let cr = cairo::Context::new(&page).unwrap();
        for (i, s) in said.iter().enumerate() {
            let p = bar.label.picture(s, if s.cmd.is_empty() { "" } else { "Super+Shift+D" }).unwrap();
            assert!(p.width() as f64 <= MAX_W);
            cr.set_source_surface(&p, 12.0 + (i % 2) as f64 * 444.0, 12.0 + (i / 2) as f64 * 64.0).unwrap();
            cr.paint().unwrap();
        }
        if let Ok(f) = std::env::var("DUSK_LABEL_PNG") {
            page.write_to_png(&mut std::fs::File::create(f).unwrap()).unwrap();
        }
    }
}
