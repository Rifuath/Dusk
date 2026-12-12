//! The Updates view of the Packages popup (`mod+u`, the bar's icon): what's waiting (official
//! packages and AUR), and the Arch news since your last upgrade, read first. Update opens a
//! terminal running the upgrade, so you see and answer every question; nothing is ever updated
//! behind your back.
//!
//!   j k / ↑ ↓   move (past the last row: the Update button)   g G   first / the button
//!   Ctrl+D / Ctrl+U   page
//!   ⏎ l         open the news post or the package's page; on the button, update
//!   u           update now (a terminal: yay -Syu)      r   check again

use crate::packages::{FIELD_Y, H, W};
use dusk_core::updates::{self, Report};
use dusk_core::ui::{self, BtnKind, Kit, RowState, BTN, EDGE, FOOT, INSET};
use dusk_core::x::{fill_rounded, Key, Res};
use dusk_core::Config;

const LIST_Y: f64 = FIELD_Y - 4.0;
const ROW: f64 = ui::ROW1;
const CAP: f64 = 30.0;

const G_PKG: &str = "\u{f03d7}";
const G_NEWS: &str = "\u{f0395}";
const G_AUR: &str = "\u{f08c7}";

pub const KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, the button"), ("Ctrl+D", "page down"), ("Ctrl+U", "page up"), ("Tab", "next view"), ("1-4", "that view")]),
    ("Updates", &[("⏎", "read or open"), ("u", "update now"), ("r", "check again")]),
    ("Anywhere", ui::ANYWHERE),
];

/// One line of the list.
enum Line {
    Caption(String, usize, bool),
    News(usize),
    Pkg(usize),
}

fn lines(r: &Report) -> Vec<Line> {
    let mut v = vec![];
    if !r.news.is_empty() {
        v.push(Line::Caption("Read first".into(), 0, true));
        v.extend((0..r.news.len()).map(Line::News));
    }
    let official: Vec<usize> = r.pkgs.iter().enumerate().filter(|(_, p)| !p.aur).map(|(i, _)| i).collect();
    let aur: Vec<usize> = r.pkgs.iter().enumerate().filter(|(_, p)| p.aur).map(|(i, _)| i).collect();
    if !official.is_empty() {
        v.push(Line::Caption("Official".into(), official.len(), false));
        v.extend(official.into_iter().map(Line::Pkg));
    }
    if !aur.is_empty() {
        v.push(Line::Caption("AUR".into(), aur.len(), false));
        v.extend(aur.into_iter().map(Line::Pkg));
    }
    v
}

fn height(l: &Line) -> f64 {
    if matches!(l, Line::Caption(..)) {
        CAP
    } else {
        ROW
    }
}

fn selectable(l: &Line) -> bool {
    !matches!(l, Line::Caption(..))
}

fn list_bottom() -> f64 {
    H - FOOT - 20.0 - BTN - 12.0
}

/// "12 min ago", "3 h ago", "yesterday".
fn ago(t: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let s = now.saturating_sub(t);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        86400..=172799 => "yesterday".into(),
        _ => format!("{} days ago", s / 86400),
    }
}

/// Run the upgrade in a terminal.
pub fn update(cfg: &Config) -> Result<(), String> {
    let script = dusk_core::sys::cache_dir().join("upgrade.sh");
    std::fs::create_dir_all(dusk_core::sys::cache_dir()).map_err(|e| e.to_string())?;
    std::fs::write(&script, updates::upgrade_script()).map_err(|e| e.to_string())?;
    std::process::Command::new(&cfg.terminal).arg("-e").arg("sh").arg(&script).spawn().map_err(|e| format!("{}: {e}", cfg.terminal))?;
    Ok(())
}

fn open(url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// What a key or a click asks of the popup.
#[derive(Debug, PartialEq)]
pub enum Act {
    None,
    /// Something opened elsewhere: get out of its way.
    Close,
    Update,
    Check,
}

/// The view's state.
pub struct View {
    r: Report,
    ls: Vec<Line>,
    sel: usize,
    top: usize,
    hover: Option<usize>,
    pub checking: bool,
    hot_btn: bool,
    /// The keyboard is on the button (Update / Check again) instead of the list.
    on_btn: bool,
}

impl View {
    pub fn new(r: Report) -> View {
        let ls = lines(&r);
        // nothing to list: the keyboard starts on the button
        let on_btn = !ls.iter().any(selectable);
        View { sel: ls.iter().position(selectable).unwrap_or(0), ls, r, top: 0, hover: None, checking: false, hot_btn: false, on_btn }
    }

    pub fn load() -> View {
        View::new(updates::load().unwrap_or_default())
    }

    /// How many are waiting.
    pub fn count(&self) -> usize {
        self.r.pkgs.len()
    }

    /// Nothing known yet, or it's old: look again (the list shows what we had meanwhile).
    pub fn stale(&self) -> bool {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        self.r.checked == 0 || now.saturating_sub(self.r.checked) > 3 * 3600
    }

    /// The quiet line under the title.
    pub fn sub(&self) -> String {
        match (self.checking, self.r.checked) {
            (true, _) => "Checking…".into(),
            (_, 0) => "Not checked yet".into(),
            (_, t) => format!("Checked {}", ago(t)),
        }
    }

    /// The button: update, or look again when there's nothing to.
    fn press(&self) -> Act {
        match (self.r.pkgs.is_empty(), self.checking) {
            (false, _) => Act::Update,
            (true, false) => Act::Check,
            _ => Act::None,
        }
    }

    /// Open a line's page.
    fn go(&self, i: usize) -> Act {
        match self.ls.get(i) {
            Some(Line::News(n)) => open(&self.r.news[*n].link),
            Some(Line::Pkg(n)) => {
                let pk = &self.r.pkgs[*n];
                open(&if pk.aur { format!("https://aur.archlinux.org/packages/{}", pk.name) } else { format!("https://archlinux.org/packages/?q={}", pk.name) });
            }
            _ => return Act::None,
        }
        Act::Close
    }

    /// Light the line nearest to `to` that isn't a caption, looking `down` first.
    fn light(&mut self, to: usize, down: bool) {
        let to = to.min(self.ls.len().saturating_sub(1));
        let after = (to..self.ls.len()).find(|&i| selectable(&self.ls[i]));
        let before = (0..=to).rev().find(|&i| self.ls.get(i).is_some_and(selectable));
        if let Some(n) = if down { after.or(before) } else { before.or(after) } {
            self.sel = n;
        }
    }

    pub fn key(&mut self, k: Key, ctrl: bool) -> Act {
        let any = self.ls.iter().any(selectable);
        match k {
            Key::Char('d') if ctrl => self.light(self.sel + 8, true),
            Key::Char('u') if ctrl => self.light(self.sel.saturating_sub(8), false),
            // the list, then the button below it
            Key::Down | Key::Char('j') if !self.on_btn => match (self.sel + 1..self.ls.len()).find(|&i| selectable(&self.ls[i])) {
                Some(n) => self.sel = n,
                None => self.on_btn = true,
            },
            Key::Up | Key::Char('k') if self.on_btn => self.on_btn = !any,
            Key::Up | Key::Char('k') => {
                if let Some(n) = (0..self.sel).rev().find(|&i| selectable(&self.ls[i])) {
                    self.sel = n;
                }
            }
            Key::Char('g') | Key::Home => {
                self.light(0, true);
                self.on_btn = !any;
            }
            Key::Char('G') | Key::End => {
                self.light(usize::MAX, false);
                self.on_btn = true;
            }
            Key::Enter | Key::Char(' ') if self.on_btn => return self.press(),
            Key::Enter | Key::Char('l' | ' ' | 'o') if !self.on_btn => return self.go(self.sel),
            Key::Char('u' | 'U') if !self.r.pkgs.is_empty() => return Act::Update,
            Key::Char('r') if !self.checking => return Act::Check,
            _ => {}
        }
        if !self.on_btn {
            self.follow();
        }
        Act::None
    }

    pub fn click(&mut self, x: f64, y: f64, b: u8) -> Act {
        match b {
            4 => self.top = self.top.saturating_sub(2),
            5 if shown(&self.ls, self.top).last().is_some_and(|(i, _)| i + 1 < self.ls.len()) => self.top += 2,
            1 if on_button(x, y) => return self.press(),
            1 => {
                if let Some(i) = self.at(y) {
                    self.sel = i;
                    self.on_btn = false;
                    return self.go(i);
                }
            }
            _ => {}
        }
        Act::None
    }

    /// The pointer moved; true when something lights up or goes out.
    pub fn motion(&mut self, x: f64, y: f64) -> bool {
        let now = (self.at(y), on_button(x, y));
        let was = (self.hover, self.hot_btn);
        (self.hover, self.hot_btn) = now;
        now != was
    }

    fn at(&self, y: f64) -> Option<usize> {
        shown(&self.ls, self.top).into_iter().find(|(i, ry)| y >= *ry && y < ry + height(&self.ls[*i]) && selectable(&self.ls[*i])).map(|(i, _)| i)
    }

    fn follow(&mut self) {
        if self.sel < self.top {
            self.top = self.sel;
        }
        // show the caption above the first row of a section
        if self.sel == self.top && self.top > 0 && matches!(self.ls.get(self.top - 1), Some(Line::Caption(..))) {
            self.top -= 1;
        }
        while !shown(&self.ls, self.top).iter().any(|(i, _)| *i == self.sel) && self.top < self.sel {
            self.top += 1;
        }
    }
}

fn on_button(x: f64, y: f64) -> bool {
    let b = button();
    x >= b.0 && x < b.0 + b.2 && y >= b.1 && y < b.1 + b.3
}

/// The rows that fit, from `top`.
fn shown(ls: &[Line], top: usize) -> Vec<(usize, f64)> {
    let mut y = LIST_Y;
    let mut out = vec![];
    for (i, l) in ls.iter().enumerate().skip(top) {
        let h = height(l);
        if y + h > list_bottom() {
            break;
        }
        out.push((i, y));
        y += h;
    }
    out
}

fn button() -> (f64, f64, f64, f64) {
    (EDGE, H - FOOT - 20.0 - BTN, W - EDGE * 2.0, BTN)
}

/// The button's words: what pressing it does.
fn button_label(st: &View) -> String {
    match st.r.pkgs.len() {
        0 if st.checking => "Checking…".into(),
        0 => "Check again".into(),
        n => format!("Update all {n}"),
    }
}

/// The list, the button, and what the key line says: (what Enter does, its colour, the keys).
#[allow(clippy::type_complexity)]
pub fn paint(cr: &cairo::Context, k: &Kit, st: &View) -> Res<(String, dusk_core::Rgb, &'static [(&'static str, &'static str)])> {
    let p = &k.p;
    let ls = &st.ls;
    let n = st.r.pkgs.len();

    // ---- the list (or how things stand)
    if ls.is_empty() {
        let (g, t, s) = match (&st.r.error, st.checking, st.r.checked) {
            (_, true, _) => (G_PKG, "Looking for updates…", "This takes a few seconds."),
            (Some(e), _, _) => (ui::G_ALERT, "Couldn't check", e.as_str()),
            (None, _, 0) => (G_PKG, "Not checked yet", "Press r to check now."),
            _ => (ui::G_CHECK, "Everything is up to date", "Nothing to install."),
        };
        k.empty(cr, W, (LIST_Y + list_bottom()) / 2.0, g, t, s);
    }
    // old and new versions line up in two columns
    let rows = shown(ls, st.top);
    let new_w = rows.iter().filter_map(|(i, _)| if let Line::Pkg(n) = &ls[*i] { Some(k.s.measure(cr, &st.r.pkgs[*n].new).0) } else { None }).fold(0.0, f64::max).min(150.0);
    for (i, y) in &rows {
        let (i, y) = (*i, *y);
        let cy = y + ROW / 2.0;
        let s = RowState::of(i == st.sel && !st.on_btn, st.hover == Some(i));
        match &ls[i] {
            Line::Caption(t, n, warn) => {
                let cy = y + CAP / 2.0 + 2.0;
                k.sb.draw(cr, &t.to_uppercase(), EDGE, cy, if *warn { p.peach } else { k.quiet });
                if *n > 0 {
                    k.right(cr, &n.to_string(), W - EDGE, cy, k.quiet);
                }
            }
            Line::News(n) => {
                k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
                let it = &st.r.news[*n];
                k.i.draw_centered(cr, G_NEWS, EDGE + 8.0, cy, p.peach);
                let dw = k.right(cr, &it.date, W - EDGE, cy, k.quiet_on(s));
                k.one(cr, 48.0, cy, W - 48.0 - EDGE - dw - 12.0, &it.title, s);
            }
            Line::Pkg(n) => {
                k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
                let pk = &st.r.pkgs[*n];
                k.i.draw_centered(cr, if pk.aur { G_AUR } else { G_PKG }, EDGE + 8.0, cy, if pk.aur { p.mauve } else { p.sky });
                let nw = k.s.measure(cr, &pk.new).0.min(new_w);
                k.s.draw_clipped(cr, &pk.new, W - EDGE - nw, cy, new_w, p.text);
                let ax = W - EDGE - new_w - 20.0;
                k.s.draw(cr, "→", ax, cy, k.quiet_on(s));
                let ow = k.s.measure(cr, &pk.old).0.min(150.0);
                k.s.draw_clipped(cr, &pk.old, ax - 6.0 - ow, cy, 150.0, k.quiet_on(s));
                k.one(cr, 48.0, cy, ax - 6.0 - ow - 12.0 - 48.0, &pk.name, s);
            }
        }
    }
    // more below / above: a thin scrollbar
    let total: f64 = ls.iter().map(height).sum();
    let room = list_bottom() - LIST_Y;
    if total > room {
        let before: f64 = ls.iter().take(st.top).map(height).sum();
        let bh = (room * room / total).max(24.0);
        fill_rounded(cr, W - 6.0, LIST_Y + (room - bh) * (before / (total - room)).min(1.0), 3.0, bh, 1.5, p.surface2);
    }

    k.btn(cr, button(), &button_label(st), if n > 0 { BtnKind::Main } else if st.checking { BtnKind::Off } else { BtnKind::Plain }, st.hot_btn, st.on_btn);

    Ok(match (n > 0, st.on_btn, ls.get(st.sel)) {
        (true, true, _) => ("Opens a terminal".into(), p.accent, &[("⏎", "update"), ("k", "the list"), ("?", "all keys")]),
        (false, true, _) if st.r.error.is_some() => ("Couldn't check".into(), p.red, &[("r", "try again"), ("?", "all keys")]),
        (false, true, _) => (String::new(), p.accent, &[("r", "check again"), ("?", "all keys")]),
        (_, _, Some(Line::News(_))) => ("Opens the news".into(), p.peach, &[("⏎", "read"), ("u", "update"), ("?", "all keys")]),
        _ => ("Opens its page".into(), p.accent, &[("⏎", "open"), ("u", "update"), ("?", "all keys")]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dusk_core::updates::{News, Pkg};

    #[test]
    fn news_comes_first_then_official_then_aur() {
        let pk = |n: &str, aur| Pkg { name: n.into(), old: "1".into(), new: "2".into(), aur };
        let r = Report { pkgs: vec![pk("linux", false), pk("yay-bin", true)], news: vec![News { title: "t".into(), link: "l".into(), date: "d".into(), when: 1 }], checked: 1, error: None };
        let ls = lines(&r);
        assert!(matches!(ls[0], Line::Caption(_, _, true)));
        assert!(matches!(ls[1], Line::News(0)));
        assert!(matches!(ls[2], Line::Caption(_, _, false)));
        assert!(matches!(ls[3], Line::Pkg(0)));
        assert!(matches!(ls[5], Line::Pkg(1)));
        assert_eq!(ago(0).contains("days"), true);
    }

    #[test]
    fn keys_reach_the_button_and_skip_captions() {
        let pk = |n: &str, aur| Pkg { name: n.into(), old: "1".into(), new: "2".into(), aur };
        let mut v = View::new(Report { pkgs: vec![pk("linux", false), pk("yay-bin", true)], checked: 1, ..Default::default() });
        assert_eq!((v.sel, v.on_btn), (1, false));
        v.key(Key::Char('j'), false);
        assert_eq!(v.sel, 3, "past the AUR caption");
        v.key(Key::Char('j'), false);
        assert!(v.on_btn);
        assert_eq!(v.key(Key::Enter, false), Act::Update);
        v.key(Key::Char('k'), false);
        assert!(!v.on_btn);
        v.key(Key::Char('u'), true);
        assert_eq!(v.sel, 1, "Ctrl+U pages up, it doesn't update");
        assert_eq!(v.key(Key::Char('u'), false), Act::Update);
        // nothing waiting: the button looks again
        let mut v = View::new(Report::default());
        assert!(v.on_btn && v.stale());
        assert_eq!(v.key(Key::Enter, false), Act::Check);
        assert_eq!(v.key(Key::Char('u'), false), Act::None);
    }
}
