//! What the popup shows and what its keys do (no X here, so it can be tested).

use crate::library::{self, Row};
use crate::mpv::{name_of, Loop, Mpv, Now, Res};
use crate::state::{self, On, State};
use chrono::{Duration, Timelike};
use dusk_core::x::Key;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Files,
    Queue,
    Schedule,
}

pub const TABS: [Tab; 3] = [Tab::Files, Tab::Queue, Tab::Schedule];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Typing {
    Search,
    Address,
}

#[derive(PartialEq, Debug)]
pub enum Flow {
    Stay,
    Close,
    /// Ask for the music folder.
    Folder,
    /// Open Packages (mpv isn't there).
    Packages,
    Help,
}

pub struct App {
    pub s: State,
    pub player: Option<Mpv>,
    pub now: Now,
    pub all: Vec<PathBuf>,
    pub dir: PathBuf,
    pub rows: Vec<Row>,
    pub tab: Tab,
    /// The lit row and the first one shown, of each tab.
    pub sel: [usize; 3],
    pub top: [usize; 3],
    pub typing: Option<Typing>,
    pub query: String,
    pub address: String,
    /// What just happened; true: it went wrong.
    pub note: Option<(String, bool)>,
    /// What x took out of the queue, and its place.
    gone: Option<(usize, String)>,
    pub scanning: Option<Receiver<Vec<PathBuf>>>,
    /// An address that was opened and isn't playing yet.
    pub opening: Option<Instant>,
    /// The schedule changed and systemd doesn't know yet.
    pub dirty: Option<Instant>,
    pub has_mpv: bool,
}

impl App {
    pub fn new(s: State, player: Option<Mpv>, has_mpv: bool) -> App {
        let dir = s.folder.clone().unwrap_or_default();
        let mut a = App {
            s,
            player,
            now: Now::default(),
            all: vec![],
            dir,
            rows: vec![],
            tab: Tab::Files,
            sel: [0; 3],
            top: [0; 3],
            typing: None,
            query: String::new(),
            address: String::new(),
            note: None,
            gone: None,
            scanning: None,
            opening: None,
            dirty: None,
            has_mpv,
        };
        a.scan();
        a.refresh();
        a
    }

    pub fn scan(&mut self) {
        let Some(d) = self.s.folder.clone() else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || tx.send(library::scan(&d)));
        self.scanning = Some(rx);
    }

    /// The scan is done: show it, with what's playing lit.
    pub fn scanned(&mut self, all: Vec<PathBuf>) {
        self.scanning = None;
        self.all = all;
        let p = PathBuf::from(if self.now.path.is_empty() { &self.s.last } else { &self.now.path });
        if self.all.contains(&p) {
            self.dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
        }
        self.list();
        self.light(&p);
    }

    pub fn set_folder(&mut self, d: PathBuf) {
        self.dir = d.clone();
        self.s.folder = Some(d);
        self.all.clear();
        self.query.clear();
        self.list();
        self.save();
        self.scan();
    }

    fn list(&mut self) {
        self.rows = if self.query.is_empty() { library::inside(&self.all, &self.dir) } else { library::find(&self.all, self.s.folder.as_deref().unwrap_or(Path::new("/")), &self.query) };
        (self.sel[0], self.top[0]) = (0, 0);
    }

    fn light(&mut self, p: &Path) {
        self.sel[0] = self.rows.iter().position(|r| matches!(r, Row::Dir(d, _) | Row::File(d) if d == p)).unwrap_or(0);
        self.follow();
    }

    // ------------------------------------------------------------ the player

    /// Ask the player how it's doing.
    pub fn refresh(&mut self) {
        let Some(m) = &mut self.player else { return };
        match m.now() {
            Ok(n) => {
                let moved = n.path != self.now.path || n.queue != self.now.queue;
                self.now = n;
                if moved && !self.now.path.is_empty() {
                    self.s.last = self.now.path.clone();
                    if let Err(e) = self.write_queue(&self.now.queue.clone()) {
                        self.note = Some((e, true));
                    }
                    self.save();
                }
            }
            Err(_) => {
                self.player = None;
                self.now = Now::default();
            }
        }
        if let Some(t) = self.opening {
            if !self.now.path.is_empty() && self.now.long + self.now.at > 0.0 {
                self.opening = None;
            } else if self.now.path.is_empty() && t.elapsed().as_secs() >= 2 {
                self.opening = None;
                let pages = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("yt-dlp").exists()));
                self.note = Some((if pages { "Couldn't play that address" } else { "Couldn't play it. Pages like YouTube need yt-dlp" }.into(), true));
            }
        }
        self.follow();
    }

    fn save(&mut self) {
        if let Err(e) = self.s.save() {
            self.note = Some((e, true));
        }
    }

    fn write_queue(&self, files: &[String]) -> Res<()> {
        let f = state::queue_file();
        let _ = f.parent().map(std::fs::create_dir_all);
        // (a name with a line break in it can't be in such a list)
        let text: String = files.iter().filter(|p| !p.contains('\n')).map(|p| format!("{p}\n")).collect();
        std::fs::write(f, format!("#EXTM3U\n{text}")).map_err(|e| format!("Couldn't save the queue: {e}"))
    }

    /// Do something with the player, starting it when it isn't running.
    fn with(&mut self, f: impl FnOnce(&mut Mpv) -> Res<()>) {
        let r = match &mut self.player {
            Some(m) => f(m),
            None => Mpv::start().and_then(|mut m| {
                let r = f(&mut m);
                self.player = Some(m);
                r
            }),
        };
        if let Err(e) = r {
            self.note = Some((e, true));
        }
        self.refresh();
    }

    fn play_list(&mut self, files: Vec<String>, first: &str) {
        if let Err(e) = self.write_queue(&files) {
            self.note = Some((e, true));
            return;
        }
        let (shuffle, repeat) = (self.s.shuffle, self.s.repeat);
        self.with(|m| m.play(&state::queue_file(), first, shuffle, repeat));
    }

    /// Pause, go on, or start again where it was.
    fn play_pause(&mut self) {
        if !self.now.path.is_empty() {
            let p = !self.now.paused;
            return self.with(|m| m.set("pause", p));
        }
        if state::queue_file().exists() {
            let (s, last) = ((self.s.shuffle, self.s.repeat), self.s.last.clone());
            self.with(|m| m.play(&state::queue_file(), &last, s.0, s.1));
        } else if !self.all.is_empty() {
            let files = strings(&self.all);
            let first = files[0].clone();
            self.play_list(files, &first);
        } else {
            self.say("Nothing to play yet: choose a song");
        }
    }

    fn skip(&mut self, how: &str) {
        if !self.now.path.is_empty() {
            self.with(|m| m.ask(json!([how, "weak"])).map(drop));
        }
    }

    pub fn seek_to(&mut self, part: f64) {
        if self.now.long > 0.0 {
            let t = self.now.long * part.clamp(0.0, 1.0);
            self.with(|m| m.ask(json!(["seek", t, "absolute"])).map(drop));
        }
    }

    fn seek(&mut self, by: i32) {
        if !self.now.path.is_empty() {
            self.with(|m| m.ask(json!(["seek", by, "relative"])).map(drop));
        }
    }

    pub fn volume(&mut self, to: f64) {
        if self.player.is_some() {
            self.with(|m| m.set("volume", to.clamp(0.0, 100.0).round()));
        }
    }

    fn shuffle(&mut self) {
        self.s.shuffle = !self.s.shuffle;
        self.save();
        let on = self.s.shuffle;
        if !self.now.queue.is_empty() {
            self.with(|m| m.ask(json!([if on { "playlist-shuffle" } else { "playlist-unshuffle" }])).map(drop));
        }
        self.say(if on { "Shuffled" } else { "In order" });
    }

    fn repeat(&mut self) {
        self.s.repeat = match self.s.repeat {
            Loop::Off => Loop::All,
            Loop::All => Loop::One,
            Loop::One => Loop::Off,
        };
        self.save();
        let l = self.s.repeat;
        if self.player.is_some() {
            self.with(|m| m.set_loop(l));
        }
        self.say(match l {
            Loop::Off => "Plays the queue once",
            Loop::All => "Repeats the queue",
            Loop::One => "Repeats this one",
        });
    }

    /// Repeat a part: from here, to here, off.
    fn part(&mut self) {
        if self.now.path.is_empty() {
            return;
        }
        let at = self.now.at;
        match self.now.part {
            (None, _) => {
                self.with(|m| m.set("ab-loop-a", at));
                self.say(&format!("Repeats from {}: press b where it ends", clock(at)));
            }
            (Some(a), None) if at > a => {
                self.with(|m| m.set("ab-loop-b", at));
                self.say(&format!("Repeats {} to {}", clock(a), clock(at)));
            }
            _ => {
                self.with(|m| m.set("ab-loop-a", "no").and_then(|_| m.set("ab-loop-b", "no")));
                self.say("Plays on");
            }
        }
    }

    fn speed(&mut self, by: f64) {
        if self.player.is_some() {
            let s = (self.now.speed + by).clamp(0.5, 3.0);
            self.with(|m| m.set("speed", s));
            self.say(&format!("{s}× speed"));
        }
    }

    fn say(&mut self, t: &str) {
        // (what went wrong is worth more)
        if !matches!(self.note, Some((_, true))) {
            self.note = Some((t.into(), false));
        }
    }

    // ------------------------------------------------------------ the lists

    pub fn len(&self) -> usize {
        match self.tab {
            Tab::Files => self.rows.len(),
            Tab::Queue => self.now.queue.len(),
            Tab::Schedule => 3,
        }
    }

    /// How many rows fit.
    pub fn fits(&self) -> usize {
        match self.tab {
            Tab::Files => 11,
            Tab::Queue => 12,
            Tab::Schedule => 3,
        }
    }

    pub fn at(&self) -> usize {
        self.sel[self.tab as usize]
    }

    /// Keep the lit row there is, and in sight.
    fn follow(&mut self) {
        let (n, fits, t) = (self.len(), self.fits(), self.tab as usize);
        self.sel[t] = self.sel[t].min(n.saturating_sub(1));
        self.top[t] = self.top[t].min(n.saturating_sub(fits)).clamp((self.sel[t] + 1).saturating_sub(fits), self.sel[t]);
    }

    fn step(&mut self, d: isize) {
        let t = self.tab as usize;
        self.sel[t] = self.sel[t].saturating_add_signed(d);
        self.follow();
    }

    /// The wheel: the list moves, the lit row stays in sight.
    pub fn scroll(&mut self, d: isize) {
        let (t, fits) = (self.tab as usize, self.fits());
        self.top[t] = self.top[t].saturating_add_signed(d).min(self.len().saturating_sub(fits));
        self.sel[t] = self.sel[t].clamp(self.top[t], self.top[t] + fits - 1);
        self.follow();
    }

    pub fn show(&mut self, t: Tab) {
        self.tab = t;
        self.typing = None;
        if t == Tab::Queue {
            self.sel[1] = self.now.pos.unwrap_or(0);
        }
        self.follow();
    }

    pub fn enter(&mut self) -> Flow {
        let i = self.at();
        match self.tab {
            Tab::Files if !self.has_mpv => return Flow::Packages,
            Tab::Files if self.s.folder.is_none() || (self.all.is_empty() && self.scanning.is_none()) => return Flow::Folder,
            Tab::Files => match self.rows.get(i).cloned() {
                Some(Row::Dir(d, _)) => {
                    self.dir = d;
                    self.list();
                }
                Some(Row::File(p)) => {
                    let files: Vec<PathBuf> = self.rows.iter().filter_map(|r| if let Row::File(p) = r { Some(p.clone()) } else { None }).collect();
                    self.play_list(strings(&files), &p.to_string_lossy());
                }
                None => {}
            },
            Tab::Queue if i < self.now.queue.len() => self.with(|m| m.set("playlist-pos", i).and_then(|_| m.set("pause", false))),
            Tab::Queue => {}
            Tab::Schedule => {
                match i {
                    0 => self.s.sleep = if self.s.sleep.is_some() { None } else { Some(state::now() + Duration::minutes(30)) },
                    1 => self.s.start.on = !self.s.start.on,
                    _ => self.s.stop.on = !self.s.stop.on,
                }
                self.dirty = Some(Instant::now());
            }
        }
        Flow::Stay
    }

    fn up(&mut self) {
        if !self.query.is_empty() {
            self.query.clear();
            return self.list();
        }
        if Some(&self.dir) != self.s.folder.as_ref() {
            let from = self.dir.clone();
            self.dir = from.parent().map(Path::to_path_buf).unwrap_or_default();
            self.list();
            self.light(&from);
        }
    }

    fn add(&mut self) {
        let files: Vec<PathBuf> = match (self.tab, self.rows.get(self.at())) {
            (Tab::Files, Some(Row::File(p))) => vec![p.clone()],
            (Tab::Files, Some(Row::Dir(d, _))) => self.all.iter().filter(|p| p.starts_with(d)).cloned().collect(),
            _ => return,
        };
        let names = strings(&files);
        let n = names.len();
        self.with(|m| names.iter().try_for_each(|p| m.add(p)));
        self.say(&if n == 1 { format!("Added “{}”", name_of(&names[0])) } else { format!("Added {n} songs") });
        self.step(1);
    }

    fn take_out(&mut self) {
        let i = self.at();
        let Some(p) = self.now.queue.get(i).cloned() else { return };
        self.with(|m| m.ask(json!(["playlist-remove", i])).map(drop));
        self.say(&format!("Took out “{}”", name_of(&p)));
        self.gone = Some((i, p));
    }

    fn undo(&mut self) {
        let Some((i, p)) = self.gone.take() else { return };
        let last = self.now.queue.len();
        self.with(|m| {
            m.ask(json!(["loadfile", p, "append"]))?;
            m.ask(json!(["playlist-move", last, i])).map(drop)
        });
        self.say(&format!("“{}” is back", name_of(&p)));
    }

    /// Move the lit one of the queue.
    fn carry(&mut self, down: bool) {
        let i = self.at();
        if if down { i + 1 >= self.now.queue.len() } else { i == 0 } {
            return;
        }
        self.with(|m| m.ask(json!(["playlist-move", i, if down { i + 2 } else { i - 1 }])).map(drop));
        self.step(if down { 1 } else { -1 });
    }

    /// Change the lit time.
    pub fn adjust(&mut self, by: i32) {
        match self.at() {
            0 => {
                let left = self.s.sleep.map_or(0, |t| (t - state::now()).num_seconds() as i32).max(0);
                // whole quarters of an hour (or minutes) from now
                let step = if by.abs() > 1 { 15 * 60 } else { 60 };
                let secs = if by > 0 { left / step * step + step } else { (left + step - 1) / step * step - step };
                self.s.sleep = (secs > 0).then(|| state::now() + Duration::seconds(secs.min(12 * 3600) as i64));
            }
            i => {
                let a = if i == 1 { &mut self.s.start } else { &mut self.s.stop };
                a.at = (a.at as i32 + by).rem_euclid(24 * 60) as u32;
            }
        }
        self.dirty = Some(Instant::now());
    }

    fn days(&mut self) {
        let a = match self.at() {
            0 => return,
            1 => &mut self.s.start,
            _ => &mut self.s.stop,
        };
        a.days = a.days.next();
        self.dirty = Some(Instant::now());
    }

    /// Give a changed schedule to systemd.
    pub fn apply(&mut self) {
        if self.dirty.take().is_some() {
            if let Err(e) = self.s.schedule() {
                self.note = Some((e, true));
            }
        }
    }

    // ------------------------------------------------------------ keys

    fn type_key(&mut self, t: Typing, k: Key, ctrl: bool) -> Flow {
        let text = if t == Typing::Search { &mut self.query } else { &mut self.address };
        match (k, ctrl) {
            (Key::Escape, _) | (Key::Char('[' | 'c'), true) => {
                text.clear();
                self.typing = None;
            }
            (Key::Enter, _) => {
                self.typing = None;
                if t == Typing::Address {
                    self.open_address();
                    return Flow::Stay;
                }
                return if self.rows.is_empty() || self.query.is_empty() { Flow::Stay } else { self.enter() };
            }
            (Key::Down, _) | (Key::Char('n'), true) => {
                self.step(1);
                return Flow::Stay;
            }
            (Key::Up, _) | (Key::Char('p'), true) => {
                self.step(-1);
                return Flow::Stay;
            }
            (Key::Char('u'), true) => text.clear(),
            (Key::Char('v'), true) => text.push_str(dusk_core::sys::output("timeout", &["1", "xclip", "-selection", "clipboard", "-o"]).lines().next().unwrap_or("").trim()),
            (Key::Backspace, _) => drop(text.pop()),
            (Key::Char(c), false) => text.push(c),
            _ => return Flow::Stay,
        }
        if t == Typing::Search {
            self.list();
        }
        Flow::Stay
    }

    fn open_address(&mut self) {
        let mut a = std::mem::take(&mut self.address).trim().to_string();
        if a.is_empty() {
            return;
        }
        if !a.contains("://") {
            a = format!("https://{a}");
        }
        self.play_list(vec![a.clone()], &a);
        if self.player.is_some() {
            self.opening = Some(Instant::now());
        }
    }

    pub fn key(&mut self, k: Key, ctrl: bool) -> Flow {
        self.note = None;
        if let Some(t) = self.typing {
            return self.type_key(t, k, ctrl);
        }
        let page = self.fits() as isize - 1;
        match (k, ctrl) {
            (Key::Escape, _) if !self.query.is_empty() && self.tab == Tab::Files => self.up(),
            (Key::Escape | Key::Char('q'), false) | (Key::Char('c' | '['), true) => return Flow::Close,
            (Key::Char('d'), true) | (Key::PageDown, _) => self.step(page),
            (Key::Char('u'), true) | (Key::PageUp, _) => self.step(-page),
            (_, true) => {}
            (Key::Char('?'), _) => return Flow::Help,
            (Key::Char('j') | Key::Down, _) => self.step(1),
            (Key::Char('k') | Key::Up, _) => self.step(-1),
            (Key::Char('g') | Key::Home, _) => self.step(isize::MIN),
            (Key::Char('G') | Key::End, _) => self.step(isize::MAX),
            (Key::Tab, _) => self.show(TABS[(self.tab as usize + 1) % 3]),
            (Key::Char(c @ '1'..='3'), _) => self.show(TABS[c as usize - '1' as usize]),
            (Key::Enter, _) => return self.enter(),
            (Key::Char('h' | 'l') | Key::Left | Key::Right, _) if self.tab == Tab::Schedule => self.adjust(if matches!(k, Key::Char('l') | Key::Right) { 10 } else { -10 }),
            (Key::Char(c @ ('H' | 'L')), _) if self.tab == Tab::Schedule => self.adjust(if c == 'L' { 1 } else { -1 }),
            (Key::Char('d'), _) if self.tab == Tab::Schedule => self.days(),
            (Key::Char('l') | Key::Right, _) if self.tab == Tab::Files => return self.enter(),
            (Key::Char('h') | Key::Left | Key::Backspace, _) if self.tab == Tab::Files => self.up(),
            (Key::Char('J' | 'K'), _) if self.tab == Tab::Queue => self.carry(k == Key::Char('J')),
            (Key::Char('x') | Key::Delete, _) if self.tab == Tab::Queue => self.take_out(),
            (Key::Char('u'), _) => self.undo(),
            (Key::Char(' '), _) => self.play_pause(),
            (Key::Char('n'), _) => self.skip("playlist-next"),
            (Key::Char('p'), _) => self.skip("playlist-prev"),
            (Key::Char(','), _) => self.seek(-5),
            (Key::Char('.'), _) => self.seek(5),
            (Key::Char('<'), _) => self.seek(-30),
            (Key::Char('>'), _) => self.seek(30),
            (Key::Char('-'), _) => self.volume(self.now.volume - 5.0),
            (Key::Char('+' | '='), _) => self.volume(self.now.volume + 5.0),
            (Key::Char('['), _) => self.speed(-0.25),
            (Key::Char(']'), _) => self.speed(0.25),
            (Key::Char('z'), _) => self.shuffle(),
            (Key::Char('r'), _) => self.repeat(),
            (Key::Char('b'), _) => self.part(),
            (Key::Char('a'), _) => self.add(),
            (Key::Char('o'), _) => return Flow::Folder,
            (Key::Char('/'), _) => {
                self.show(Tab::Files);
                self.typing = Some(Typing::Search);
            }
            (Key::Char('i'), _) => {
                self.show(Tab::Files);
                self.typing = Some(Typing::Address);
            }
            (Key::Char('S'), _) => {
                if let Some(mut m) = self.player.take() {
                    let _ = m.ask(json!(["quit"]));
                    self.now = Now::default();
                    self.say("Stopped");
                }
            }
            _ => {}
        }
        Flow::Stay
    }

    // ------------------------------------------------------------ words

    /// What Enter will do.
    pub fn will(&self) -> String {
        let i = self.at();
        match self.tab {
            Tab::Files if !self.has_mpv => "Find mpv in Packages".into(),
            Tab::Files if self.rows.is_empty() => if self.query.is_empty() && self.scanning.is_none() { "Choose a folder" } else { "" }.into(),
            Tab::Files => match &self.rows[i] {
                Row::Dir(d, _) => format!("Open {}", name(d)),
                Row::File(p) => format!("Play {}", name_of(&p.to_string_lossy())),
            },
            Tab::Queue => self.now.queue.get(i).map(|p| format!("Play {}", name_of(p))).unwrap_or_default(),
            Tab::Schedule => if [self.s.sleep.is_some(), self.s.start.on, self.s.stop.on][i] { "Turn it off" } else { "Turn it on" }.into(),
        }
    }

    /// A row of the schedule: its name, what it does, its time, whether it's on.
    pub fn plan(&self, i: usize) -> (&'static str, String, String, bool) {
        let t = state::now();
        if i == 0 {
            return match self.s.sleep {
                Some(at) => ("Sleep timer", format!("Fades out at {:02}:{:02}", at.hour(), at.minute()), format!("{} min", ((at - t).num_seconds() + 59) / 60), true),
                None => ("Sleep timer", "Fades out after a while".into(), "off".into(), false),
            };
        }
        let (a, name) = if i == 1 { (&self.s.start, "Start playing") } else { (&self.s.stop, "Stop playing") };
        let next = a.next(t);
        let day = match (next.date() - t.date()).num_days() {
            0 => "today".into(),
            1 => "tomorrow".into(),
            _ => next.format("%A").to_string(),
        };
        let sub = match (a.days, a.on) {
            (On::Once, true) => format!("Once, {day}"),
            (d, true) => format!("{}, next {day}", dusk_core::ui::capital(d.name())),
            (d, false) => dusk_core::ui::capital(d.name()),
        };
        (name, sub, a.time(), a.on)
    }
}

fn strings(files: &[PathBuf]) -> Vec<String> {
    files.iter().map(|p| p.to_string_lossy().into_owned()).collect()
}

/// A folder's name.
pub fn name(p: &Path) -> String {
    p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned()
}

/// 3:07, 1:02:09
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::mpv::tests::fake;

    /// An app with a fake player and a made-up folder (its state goes to a folder of its own).
    pub fn app() -> App {
        std::env::set_var("XDG_STATE_HOME", std::env::temp_dir().join(format!("dusk-music-state-{}", std::process::id())));
        let mut a = App::new(State::default(), Some(fake().0), true);
        a.s.folder = Some("/m".into());
        a.dir = "/m".into();
        let files = ["Air/Moon Safari/01 La femme d'argent.flac", "Air/Moon Safari/02 Sexy boy.flac", "Air/Talkie Walkie.opus", "Nina Simone/Sinnerman.mp3", "Concert in Paris.mkv", "Gymnopédie No. 1.flac", "Weightless.m4a"];
        a.scanned(files.iter().map(|f| PathBuf::from("/m").join(f)).collect());
        a
    }

    fn press(a: &mut App, keys: &str) -> Flow {
        keys.chars().map(|c| a.key(if c == '\n' { Key::Enter } else { Key::Char(c) }, false)).last().unwrap()
    }

    #[test]
    fn browsing_and_the_queue() {
        let mut a = app();
        assert_eq!(a.rows.len(), 5);
        press(&mut a, "l");
        assert_eq!(a.dir, PathBuf::from("/m/Air"));
        press(&mut a, "h");
        assert_eq!((a.at(), a.dir.as_path()), (0, Path::new("/m")));
        // the folder's songs become the queue, from the chosen one
        press(&mut a, "G\n");
        assert_eq!((a.now.queue.len(), a.now.pos, a.now.title.as_str()), (3, Some(2), "Weightless"));
        assert_eq!(a.s.last, "/m/Weightless.m4a");
        // a whole folder after it
        press(&mut a, "ga");
        assert_eq!(a.now.queue.len(), 6);
        // taken out, and back in its place
        press(&mut a, "2g");
        let was = a.now.queue.clone();
        press(&mut a, "jx");
        assert_eq!(a.now.queue.len(), 5);
        press(&mut a, "u");
        assert_eq!(a.now.queue, was);
        // carried down and up again
        press(&mut a, "J");
        assert_eq!((a.now.queue[2].as_str(), a.at()), (was[1].as_str(), 2));
        press(&mut a, "K");
        assert_eq!(a.now.queue, was);
        // searching: letters are text, Esc gives the folder back
        press(&mut a, "/air boy");
        assert_eq!(a.rows.len(), 1);
        a.key(Key::Escape, false);
        assert_eq!((a.rows.len(), a.typing), (5, None));
        assert_eq!(press(&mut a, "o"), Flow::Folder);
        assert_eq!(press(&mut a, "q"), Flow::Close);
    }

    #[test]
    fn looping_and_the_schedule() {
        let mut a = app();
        press(&mut a, "G\nrr");
        assert_eq!(a.s.repeat, Loop::One);
        press(&mut a, "3l");
        assert!(a.dirty.is_some() && a.plan(0).2 == "15 min", "{:?}", a.plan(0));
        press(&mut a, "ll");
        assert_eq!(a.plan(0).2, "45 min");
        press(&mut a, "hhh");
        assert!(a.s.sleep.is_none());
        press(&mut a, "jhHd\n");
        assert!(a.s.start.on && a.s.start.days == On::Daily);
        assert_eq!(a.plan(1).2, "06:49");
        press(&mut a, "i");
        press(&mut a, "example.com/a.mp3\n");
        assert_eq!(a.now.queue, vec!["https://example.com/a.mp3"]);
        assert_eq!((clock(187.9), clock(3729.0)), ("3:07".into(), "1:02:09".into()));
    }
}
