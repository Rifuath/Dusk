//! Send with LocalSend: what to send (files, or the text on the clipboard) and the devices
//! nearby. Pick one and the popup closes; `dusk-send` does the sending and tells you in a
//! notification when the other side accepts and when it's done.
//!
//!   dusk-pick send [FILE…]      (the file manager's "Send with LocalSend" passes the files)
//!
//!   j k / ↑ ↓   device        g G   first / last           ⏎ l / click   send to it
//!   f           choose files  c     clipboard text         i             type a message
//!   s *         favourite (kept at the top, even before it's seen)       x   clear   q Esc close
//!   ?           every key
//! Typing a message:  ⏎ send to the selected device · Esc stop typing · Ctrl+U clear · Ctrl+W word
//! In the file chooser:  j k move · l / ⏎ open or pick · h / ⌫ up · Space pick · . hidden ·
//!                       Tab / d done · Esc back

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, FieldState, Kit, RowState, BTN, EDGE, FIELD, FOOT, INSET, ROW, ROW1, TOP};
use dusk_core::x::{self, fill_rounded, Key, Keymap, Res, Xc};
use dusk_core::Config;
use serde::{Deserialize, Serialize};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 440.0;
const H: f64 = 436.0;
const WHAT_Y: f64 = 102.0;
const WHAT_H: f64 = 52.0;
const DEV_Y: f64 = 194.0;
const ROWS: usize = 4;
/// The file chooser's rows, under the folder it's in.
const LIST_Y: f64 = 124.0;

const KEYS: &[ui::Keys] = &[
    ("What", &[("f", "choose files"), ("c", "the clipboard's text"), ("i", "type a message"), ("x", "start over")]),
    ("Who", &[("j/k", "down, up"), ("g/G", "first, last"), ("1-9", "send to that one"), ("⏎", "send"), ("s", "favourite, on top")]),
    ("Anywhere", ui::ANYWHERE),
];
const FILE_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("l", "into the folder"), ("h", "up a folder")]),
    ("Files", &[("Space", "pick it"), (".", "hidden files"), ("Tab", "done")]),
    ("Anywhere", &[("?", "this list"), ("Esc", "back")]),
];

const G_SEND: &str = "\u{f048a}";
const G_PHONE: &str = "\u{f011c}";
const G_LAPTOP: &str = "\u{f0322}";
const G_DESKTOP: &str = "\u{f0379}";
const G_WEB: &str = "\u{f059f}";
const G_FOLDER: &str = "\u{f024b}";
const G_FILE: &str = "\u{f0214}";
const G_CLIP: &str = "\u{f0147}";
const G_STAR: &str = "\u{f04ce}";
const G_STAR_O: &str = "\u{f04d2}";
const G_TYPE: &str = "\u{f03eb}";

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Peer {
    alias: String,
    ip: String,
    port: u16,
    protocol: String,
    #[serde(default)]
    device_type: String,
    #[serde(default)]
    device_model: String,
    #[serde(default)]
    fingerprint: String,
    /// Heard from since the popup opened (favourites show before they are).
    #[serde(skip)]
    online: bool,
    #[serde(skip)]
    fav: bool,
}

impl Peer {
    /// The same device, even when its address changed.
    fn same(&self, o: &Peer) -> bool {
        if !self.fingerprint.is_empty() && !o.fingerprint.is_empty() {
            self.fingerprint == o.fingerprint
        } else {
            self.ip == o.ip && self.port == o.port
        }
    }

    fn glyph(&self) -> &'static str {
        match self.device_type.as_str() {
            "mobile" => G_PHONE,
            "web" => G_WEB,
            "laptop" => G_LAPTOP,
            _ => G_DESKTOP,
        }
    }
}

struct Entry {
    name: String,
    dir: bool,
    size: u64,
}

struct Browser {
    dir: PathBuf,
    entries: Vec<Entry>,
    sel: usize,
    top: usize,
    hidden: bool,
}

impl Browser {
    fn open(dir: PathBuf, hidden: bool) -> Browser {
        let mut entries: Vec<Entry> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if !hidden && name.starts_with('.') {
                            return None;
                        }
                        let m = std::fs::metadata(e.path()).ok()?;
                        Some(Entry { name, dir: m.is_dir(), size: m.len() })
                    })
                    .collect()
            })
            .unwrap_or_default();
        entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Browser { dir, entries, sel: 0, top: 0, hidden }
    }

    fn visible() -> usize {
        ((H - FOOT - 8.0 - LIST_Y) / ROW1) as usize
    }

    fn follow(&mut self) {
        let v = Self::visible();
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + v {
            self.top = self.sel + 1 - v;
        }
    }

    fn path(&self, i: usize) -> Option<PathBuf> {
        self.entries.get(i).map(|e| self.dir.join(&e.name))
    }
}

struct St {
    files: Vec<PathBuf>,
    text: Option<String>,
    /// Typing the message (keys go into `text`).
    typing: bool,
    /// Favourites first, then what the scan finds.
    peers: Vec<Peer>,
    sel: usize,
    /// First device row shown.
    top: usize,
    hover: Option<usize>,
    browse: Option<Browser>,
    /// A line for the footer ("Choose something to send first").
    note: Option<String>,
    tick: u32,
    scanning: bool,
}

enum Msg {
    X(Event),
    Peer(Peer),
    ScanDone,
    Tick,
}

fn favs_file() -> PathBuf {
    Config::path().with_file_name("localsend-favourites.json")
}

fn load_favs() -> Vec<Peer> {
    let v: Vec<Peer> = std::fs::read_to_string(favs_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v.into_iter().map(|p| Peer { fav: true, online: false, ..p }).collect()
}

fn save_favs(peers: &[Peer]) {
    let favs: Vec<&Peer> = peers.iter().filter(|p| p.fav).collect();
    if let Ok(j) = serde_json::to_string_pretty(&favs) {
        let _ = std::fs::write(favs_file(), j);
    }
}

/// Favourites first (stable), keeping the cursor on the same device.
fn sort_peers(st: &mut St) {
    let cur = st.peers.get(st.sel).cloned();
    st.peers.sort_by_key(|p| !p.fav);
    if let Some(c) = cur {
        st.sel = st.peers.iter().position(|p| p.same(&c)).unwrap_or(0);
    }
    follow(st);
}

/// Keep the selected device in view.
fn follow(st: &mut St) {
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + ROWS {
        st.top = st.sel + 1 - ROWS;
    }
}

fn has_content(st: &St) -> bool {
    !st.files.is_empty() || st.text.as_ref().is_some_and(|t| !t.trim().is_empty())
}

fn receiving() -> bool {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let Some(pid) = std::fs::read_to_string(format!("{dir}/dusk-send.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok()) else { return false };
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-send")
}

fn clipboard_text() -> Option<String> {
    let t = dusk_core::sys::output("timeout", &["1", "xclip", "-selection", "clipboard", "-o"]);
    (!t.trim().is_empty()).then_some(t)
}

fn human(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..=999 => format!("{bytes} B"),
        1000..=999_999 => format!("{:.0} KB", b / 1e3),
        1_000_000..=999_999_999 => format!("{:.1} MB", b / 1e6),
        _ => format!("{:.1} GB", b / 1e9),
    }
}

fn short_path(p: &Path) -> String {
    match p.strip_prefix(dusk_core::config::home()) {
        Ok(r) if r.as_os_str().is_empty() => "~".into(),
        Ok(r) => format!("~/{}", r.display()),
        Err(_) => p.display().to_string(),
    }
}

/// Which visible device row is at (x, y) on the main view (0 = the top one shown).
fn device_at(x: f64, y: f64, n: usize) -> Option<usize> {
    if !(INSET..W - INSET).contains(&x) || y < DEV_Y {
        return None;
    }
    let i = ((y - DEV_Y) / ROW) as usize;
    (i < n.min(ROWS)).then_some(i)
}

/// The Send button of visible row `row`, and the star left of it.
fn send_button(row: usize) -> (f64, f64, f64, f64) {
    (W - EDGE - 80.0, DEV_Y + row as f64 * ROW + (ROW - BTN) / 2.0, 80.0, BTN)
}

fn star_button(row: usize) -> (f64, f64, f64, f64) {
    let b = send_button(row);
    (b.0 - 36.0, b.1, 32.0, BTN)
}

/// The three ways to start: files, clipboard, type.
fn what_buttons() -> [(f64, f64, f64, f64); 3] {
    [0.0, 1.0, 2.0].map(|i| (EDGE + i * 136.0, WHAT_Y, 128.0, WHAT_H))
}

fn change_button() -> (f64, f64, f64, f64) {
    (W - EDGE - 64.0, WHAT_Y, 72.0, WHAT_H)
}

fn done_button() -> (f64, f64, f64, f64) {
    (W - EDGE - 104.0, TOP, 104.0, BTN)
}

fn inside(r: (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

struct Ui {
    k: Kit,
    alias: String,
    on: bool,
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let ui = Ui {
        k: Kit::new(cfg),
        alias: cfg.localsend.alias(),
        on: receiving(),
    };
    let files: Vec<PathBuf> = args.files.iter().map(PathBuf::from).filter(|p| p.is_file()).collect();
    let mut st = St { files, text: None, typing: false, peers: load_favs(), sel: 0, top: 0, hover: None, browse: None, note: None, tick: 0, scanning: true };

    let rect = place(&xc, cfg, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk send")?;
    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel::<Msg>();
    {
        let (xc, tx) = (xc.clone(), tx.clone());
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(Msg::X(e)).is_err() {
                    break;
                }
            }
        });
    }
    // look for devices for as long as the popup is open
    let mut scan = std::process::Command::new("dusk-send").args(["scan", "600"]).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok();
    match scan.as_mut().and_then(|c| c.stdout.take()) {
        Some(out) => {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if let Ok(p) = serde_json::from_str::<Peer>(&l) {
                        let _ = tx.send(Msg::Peer(p));
                    }
                }
                let _ = tx.send(Msg::ScanDone);
            });
        }
        None => {
            st.scanning = false;
            st.note = Some("dusk-send isn't installed".into());
        }
    }

    draw(&xc, win, gc, &ui, &st)?;
    let mut go: Option<usize> = None;
    loop {
        let msg = match rx.recv_timeout(Duration::from_millis(450)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => Msg::Tick,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let mut redraw = true;
        let msg = match msg {
            Msg::X(e) => match ui.k.event(&xc, &keymap, e) {
                Some(e) => Msg::X(e),
                None => continue,
            },
            m => m,
        };
        match msg {
            Msg::Tick => {
                st.tick += 1;
                redraw = st.scanning && st.browse.is_none();
            }
            Msg::Peer(p) => {
                match st.peers.iter_mut().find(|o| o.same(&p)) {
                    Some(o) => {
                        // a favourite (or a repeat): take its current address and name
                        let fav = o.fav;
                        *o = Peer { online: true, fav, ..p };
                        if fav {
                            save_favs(&st.peers);
                        }
                    }
                    None => st.peers.push(Peer { online: true, fav: false, ..p }),
                }
                sort_peers(&mut st);
            }
            Msg::ScanDone => st.scanning = false,
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if k == Key::Char('?') && !st.typing {
                    let keys = if st.browse.is_some() { FILE_KEYS } else { KEYS };
                    ui.k.open_help(&xc, win, "Send", keys)?;
                    continue;
                }
                if let Some(b) = st.browse.as_mut() {
                    match k {
                        Key::Escape | Key::Tab | Key::Char('d' | 'q') => st.browse = None,
                        Key::Char('c' | '[') if ctrl => st.browse = None,
                        Key::Down | Key::Char('j') => b.sel = (b.sel + 1).min(b.entries.len().saturating_sub(1)),
                        Key::Up | Key::Char('k') => b.sel = b.sel.saturating_sub(1),
                        Key::Char('g') | Key::Home => b.sel = 0,
                        Key::Char('G') | Key::End => b.sel = b.entries.len().saturating_sub(1),
                        Key::Left | Key::Char('h') | Key::Backspace => up(b),
                        Key::Char('.') => *b = Browser::open(b.dir.clone(), !b.hidden),
                        Key::Char(' ') => {
                            pick(b, &mut st.files, b.sel);
                            b.sel = (b.sel + 1).min(b.entries.len().saturating_sub(1));
                        }
                        Key::Right | Key::Char('l') | Key::Enter => {
                            let i = b.sel;
                            if b.entries.get(i).is_some_and(|e| e.dir) {
                                *b = Browser::open(b.dir.join(&b.entries[i].name), b.hidden);
                            } else {
                                pick(b, &mut st.files, i);
                            }
                        }
                        _ => redraw = false,
                    }
                    if let Some(b) = st.browse.as_mut() {
                        b.follow();
                    }
                    if st.browse.is_none() && !st.files.is_empty() {
                        st.text = None;
                    }
                } else if st.typing {
                    st.note = None;
                    let t = st.text.get_or_insert_with(String::new);
                    match k {
                        Key::Escape => stop_typing(&mut st),
                        Key::Char('c' | '[') if ctrl => stop_typing(&mut st),
                        Key::Enter => {
                            let i = st.sel;
                            if st.peers.is_empty() || !has_content(&st) {
                                stop_typing(&mut st);
                            } else if let Some(i) = try_send(&mut st, i) {
                                go = Some(i);
                                break;
                            }
                        }
                        Key::Backspace => {
                            t.pop();
                        }
                        Key::Char('u') if ctrl => t.clear(),
                        Key::Char('w') if ctrl => {
                            let keep = t.trim_end().rfind(' ').map(|i| i + 1).unwrap_or(0);
                            t.truncate(keep);
                        }
                        Key::Char(c) if !ctrl && t.len() < 64 * 1024 => t.push(c),
                        _ => redraw = false,
                    }
                } else {
                    st.note = None;
                    let last = st.peers.len().saturating_sub(1);
                    match k {
                        Key::Escape | Key::Char('q') => break,
                        Key::Char('c' | '[') if ctrl => break,
                        Key::Down | Key::Char('j') | Key::Tab => st.sel = (st.sel + 1).min(last),
                        Key::Up | Key::Char('k') => st.sel = st.sel.saturating_sub(1),
                        Key::Char('d') if ctrl => st.sel = (st.sel + ROWS).min(last),
                        Key::Char('u') if ctrl => st.sel = st.sel.saturating_sub(ROWS),
                        Key::Char('g') | Key::Home => st.sel = 0,
                        Key::Char('G') | Key::End => st.sel = last,
                        Key::Char('f' | 'o') => st.browse = Some(Browser::open(start_dir(&st.files), false)),
                        Key::Char('c') => use_clipboard(&mut st),
                        Key::Char('i' | 'a' | 't') => start_typing(&mut st),
                        Key::Char('s' | '*') => {
                            let i = st.sel;
                            toggle_fav(&mut st, i);
                        }
                        Key::Char('x') => {
                            st.files.clear();
                            st.text = None;
                        }
                        Key::Enter | Key::Char(' ' | 'l') => {
                            let i = st.sel;
                            if let Some(i) = try_send(&mut st, i) {
                                go = Some(i);
                                break;
                            }
                        }
                        Key::Char(d @ '1'..='9') => {
                            let i = d as usize - '1' as usize;
                            if i < st.peers.len() {
                                st.sel = i;
                            }
                            if let Some(i) = try_send(&mut st, i) {
                                go = Some(i);
                                break;
                            }
                        }
                        _ => redraw = false,
                    }
                    follow(&mut st);
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes
                }
                if let Some(b) = st.browse.as_mut() {
                    match e.detail {
                        4 => b.top = b.top.saturating_sub(3),
                        5 => b.top = (b.top + 3).min(b.entries.len().saturating_sub(Browser::visible())),
                        1 if inside(done_button(), x, y) => st.browse = None,
                        1 if x < done_button().0 && (TOP..TOP + BTN).contains(&y) => up(b),
                        1 if (LIST_Y..H - FOOT - 8.0).contains(&y) => {
                            let i = b.top + ((y - LIST_Y) / ROW1) as usize;
                            if i < b.entries.len() {
                                b.sel = i;
                                if b.entries[i].dir {
                                    *b = Browser::open(b.dir.join(&b.entries[i].name), b.hidden);
                                } else {
                                    pick(b, &mut st.files, i);
                                }
                            }
                        }
                        _ => redraw = false,
                    }
                    if st.browse.is_none() && !st.files.is_empty() {
                        st.text = None;
                    }
                } else if matches!(e.detail, 4 | 5) {
                    let max = st.peers.len().saturating_sub(ROWS);
                    st.top = if e.detail == 4 { st.top.saturating_sub(1) } else { (st.top + 1).min(max) };
                } else if e.detail == 1 {
                    st.note = None;
                    let empty = st.files.is_empty() && st.text.is_none();
                    let [fb, cb, tb] = what_buttons();
                    let in_what = (WHAT_Y..WHAT_Y + WHAT_H).contains(&y);
                    if empty && inside(fb, x, y) {
                        st.browse = Some(Browser::open(start_dir(&st.files), false));
                    } else if empty && inside(cb, x, y) {
                        use_clipboard(&mut st);
                    } else if empty && inside(tb, x, y) {
                        start_typing(&mut st);
                    } else if !empty && inside(change_button(), x, y) {
                        if st.text.is_some() {
                            st.text = None;
                            st.typing = false;
                        } else {
                            st.browse = Some(Browser::open(start_dir(&st.files), false));
                        }
                    } else if in_what && st.text.is_some() {
                        start_typing(&mut st);
                    } else if let Some(r) = device_at(x, y, st.peers.len() - st.top.min(st.peers.len())) {
                        let i = st.top + r;
                        st.sel = i;
                        if inside(star_button(r), x, y) {
                            toggle_fav(&mut st, i);
                        } else if let Some(i) = try_send(&mut st, i) {
                            go = Some(i);
                            break;
                        }
                    } else if st.typing {
                        stop_typing(&mut st);
                    }
                }
            }
            Msg::X(Event::MotionNotify(e)) => {
                let h = if st.browse.is_none() { device_at(e.event_x as f64, e.event_y as f64, st.peers.len().saturating_sub(st.top)).map(|r| st.top + r) } else { None };
                redraw = h != st.hover;
                st.hover = h;
            }
            _ => redraw = false,
        }
        if redraw {
            draw(&xc, win, gc, &ui, &st)?;
        }
    }
    if let Some(mut c) = scan {
        let _ = c.kill();
        let _ = c.wait();
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    if let Some(i) = go {
        let p = &st.peers[i];
        let mut c = std::process::Command::new("dusk-send");
        c.args(["to", &p.ip, &p.port.to_string(), &p.protocol, &p.alias]);
        if let Some(t) = &st.text {
            c.arg("--text").arg(t);
        }
        c.args(&st.files);
        let _ = c.spawn();
    }
    Ok(())
}

fn start_dir(files: &[PathBuf]) -> PathBuf {
    files.last().and_then(|f| f.parent()).map(Path::to_path_buf).unwrap_or_else(dusk_core::config::home)
}

fn up(b: &mut Browser) {
    if let Some(parent) = b.dir.parent() {
        let from = b.dir.file_name().map(|n| n.to_string_lossy().into_owned());
        *b = Browser::open(parent.to_path_buf(), b.hidden);
        if let Some(i) = from.and_then(|n| b.entries.iter().position(|e| e.name == n)) {
            b.sel = i;
            b.follow();
        }
    }
}

/// Toggle a file in the picked list.
fn pick(b: &Browser, files: &mut Vec<PathBuf>, i: usize) {
    let Some(p) = b.path(i).filter(|_| !b.entries[i].dir) else { return };
    match files.iter().position(|f| *f == p) {
        Some(j) => {
            files.remove(j);
        }
        None => files.push(p),
    }
}

fn use_clipboard(st: &mut St) {
    match clipboard_text() {
        Some(t) => {
            st.text = Some(t);
            st.files.clear();
        }
        None => st.note = Some("The clipboard has no text".into()),
    }
}

/// The device to send to, if there's something to send (else a hint in the footer).
fn try_send(st: &mut St, i: usize) -> Option<usize> {
    if i >= st.peers.len() {
        return None;
    }
    if !has_content(st) {
        st.note = Some("Pick what to send first".into());
        return None;
    }
    Some(i)
}

fn start_typing(st: &mut St) {
    st.files.clear();
    st.text.get_or_insert_with(String::new);
    st.typing = true;
}

fn stop_typing(st: &mut St) {
    st.typing = false;
    if st.text.as_ref().is_some_and(|t| t.trim().is_empty()) {
        st.text = None;
    }
}

fn toggle_fav(st: &mut St, i: usize) {
    let Some(p) = st.peers.get_mut(i) else { return };
    p.fav = !p.fav;
    let (name, on) = (p.alias.clone(), p.fav);
    // a favourite that was never seen this time and is no longer a favourite: drop it
    if !p.fav && !p.online {
        st.peers.remove(i);
        st.sel = st.sel.min(st.peers.len().saturating_sub(1));
    }
    save_favs(&st.peers);
    sort_peers(st);
    st.note = Some(if on { format!("★ {name} is a favourite") } else { format!("{name} is no longer a favourite") });
}

fn draw(xc: &Xc, win: u32, gc: u32, ui: &Ui, st: &St) -> Res<()> {
    let k = &ui.k;
    let surf = x::new_surface(W as u16, H as u16);
    {
        let cr = cairo::Context::new(&surf)?;
        k.frame(&cr, W, H);
        match &st.browse {
            None => {
                k.head(&cr, W, G_SEND, k.p.accent, "Send with LocalSend", &format!("You're “{}” · {}", ui.alias, if ui.on { "receiving" } else { "not receiving" }), "");
                draw_main(&cr, k, st)?;
            }
            Some(b) => {
                k.head(&cr, W, G_FOLDER, k.p.blue, "Choose files", &short_path(&b.dir), "");
                draw_browser(&cr, k, st, b)?;
            }
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

/// What's going, in a few words: "3 files", "your message".
fn what(st: &St) -> String {
    match (st.files.len(), &st.text) {
        (_, Some(t)) if t.contains('\n') => "the text".into(),
        (_, Some(_)) => "your message".into(),
        (1, _) => st.files[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        (n, _) => format!("{n} files"),
    }
}

fn draw_main(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    // ---- what
    k.caption(cr, EDGE, 88.0, "1  What");
    let cy = WHAT_Y + WHAT_H / 2.0;
    if st.files.is_empty() && st.text.is_none() {
        for (r, (glyph, name)) in what_buttons().into_iter().zip([(G_FOLDER, "Files"), (G_CLIP, "Clipboard"), (G_TYPE, "Message")]) {
            k.card(cr, r.0, r.1, r.2, r.3);
            let tw = 24.0 + k.f.measure(cr, name).0;
            let x0 = r.0 + (r.2 - tw) / 2.0;
            k.i.draw_centered(cr, glyph, x0 + 7.0, cy, p.accent);
            k.f.draw(cr, name, x0 + 24.0, cy, p.text);
        }
    } else if let (Some(t), true) = (&st.text, st.typing || st.text.as_ref().is_some_and(|t| !t.contains('\n'))) {
        // the message, as a text field (editable while typing)
        let cb = change_button();
        k.field(cr, EDGE, cy - FIELD / 2.0, cb.0 - EDGE - 8.0, G_TYPE, &t.replace('\n', " ⏎ "), "Type a message", if st.typing { FieldState::Typing } else { FieldState::Rest });
        k.right(cr, "Clear", W - EDGE, cy, p.accent);
    } else {
        k.card(cr, INSET, WHAT_Y, W - INSET * 2.0, WHAT_H);
        let (glyph, title, sub) = match &st.text {
            Some(t) => {
                let first: String = t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(120).collect();
                (G_CLIP, format!("Clipboard text · {} lines", t.lines().count()), first)
            }
            None => {
                let total: u64 = st.files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
                let names: Vec<String> = st.files.iter().map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
                if names.len() == 1 {
                    (G_FILE, names[0].clone(), human(total))
                } else {
                    (G_FILE, format!("{} files", names.len()), format!("{} · {}", human(total), names.join(", ")))
                }
            }
        };
        k.circle(cr, (EDGE + 16.0, cy, 16.0), glyph, p.peach, k.card);
        let rw = k.right(cr, if st.text.is_some() { "Clear" } else { "Change" }, W - EDGE, cy, p.accent);
        k.two(cr, 64.0, cy, W - EDGE - rw - 64.0 - 14.0, &title, &sub, RowState::Rest);
    }

    // ---- who
    let dots = ".".repeat(1 + (st.tick % 3) as usize);
    let found = st.peers.iter().filter(|p| p.online).count();
    let right = if st.scanning && found == 0 { format!("looking{dots}") } else { format!("{found} nearby") };
    k.caption_right(cr, W, 180.0, "2  Who", &right);
    if st.peers.is_empty() {
        let t = if st.scanning { "Looking for devices…" } else { "No devices found" };
        k.empty(cr, W, (DEV_Y + H - FOOT) / 2.0 - 6.0, G_PHONE, t, "Open LocalSend on your phone or computer.\nIt has to be on the same Wi-Fi as this one.");
    }
    let colours = [p.blue, p.green, p.mauve, p.peach];
    let ready = has_content(st);
    for (row, (i, d)) in st.peers.iter().enumerate().skip(st.top).take(ROWS).enumerate() {
        let y = DEV_Y + row as f64 * ROW;
        // nothing to send yet: the first step is above, so no row asks for attention
        let s = RowState::of(i == st.sel && ready, st.hover == Some(i) || (i == st.sel && !ready));
        let bg = k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
        let cy = y + ROW / 2.0;
        k.circle(cr, (EDGE + 16.0, cy, 16.0), d.glyph(), if d.online { colours[i % colours.len()] } else { k.quiet }, bg);
        let mut model = if d.device_model.is_empty() { d.ip.clone() } else { format!("{} · {}", d.device_model, d.ip) };
        if !d.online {
            model = format!("Not seen yet · {}", d.ip);
        }
        let mut right = W - EDGE;
        if s.lit() {
            k.btn(cr, send_button(row), "Send", BtnKind::Main, st.hover == Some(i), false);
            right = send_button(row).0;
        }
        // ★ for favourites (☆ to make one, on the row you're on)
        if d.fav || s != RowState::Rest {
            let sb = star_button(row);
            let cx = if s.lit() { sb.0 + sb.2 / 2.0 } else { W - EDGE - 9.0 };
            let (g, sc) = if d.fav { (G_STAR, p.yellow) } else { (G_STAR_O, p.subtext0) };
            k.i.draw_centered(cr, g, cx, cy, sc);
            right = cx - 14.0;
        }
        k.two(cr, 64.0, cy, right - 64.0 - 8.0, &d.alias, &model, s);
    }
    k.scroll(cr, W, DEV_Y, ROWS as f64 * ROW, st.top, ROWS, st.peers.len());

    // ---- the key line
    let to = st.peers.get(st.sel).map(|d| d.alias.clone());
    match (&st.note, st.typing) {
        (Some(n), _) if !ready => k.foot(cr, W, H, n, p.peach, &[("f", "files"), ("c", "clipboard"), ("i", "type"), ("?", "all keys")]),
        (Some(n), _) => k.foot(cr, W, H, n, p.peach, &[("⏎", "send"), ("?", "all keys")]),
        (_, true) => match to {
            Some(d) => k.foot(cr, W, H, &format!("To {d}"), p.accent, &[("⏎", "send"), ("Esc", "stop typing")]),
            None => k.foot(cr, W, H, "", p.accent, &[("Esc", "stop typing")]),
        },
        _ if !ready => k.foot(cr, W, H, "Pick what to send first", p.subtext0, &[("f", "files"), ("c", "clipboard"), ("?", "all keys")]),
        _ => match to {
            Some(d) => k.foot(cr, W, H, &format!("{} to {d}", what(st)), p.accent, &[("⏎", "send"), ("s", "star"), ("?", "all keys")]),
            None => k.foot(cr, W, H, "Waiting for a device", p.subtext0, &[("x", "start over"), ("?", "all keys")]),
        },
    }
    Ok(())
}

fn draw_browser(cr: &cairo::Context, k: &Kit, st: &St, b: &Browser) -> Res<()> {
    let p = &k.p;
    // ---- up, and done
    let cy = TOP + BTN / 2.0;
    k.i.draw_centered(cr, "\u{f0141}", EDGE + 5.0, cy, k.quiet);
    let n = st.files.len();
    k.f.draw(cr, "Up a folder", EDGE + 18.0, cy, p.subtext1);
    k.btn(cr, done_button(), &if n == 0 { "Back".to_string() } else { format!("Done {n}") }, if n == 0 { BtnKind::Plain } else { BtnKind::Main }, false, false);

    // ---- the list
    if b.entries.is_empty() {
        k.empty(cr, W, (LIST_Y + H - FOOT) / 2.0, G_FOLDER, "Nothing in here", "Press h to go back up");
    }
    for (row, i) in (b.top..b.entries.len()).take(Browser::visible()).enumerate() {
        let e = &b.entries[i];
        let y = LIST_Y + row as f64 * ROW1;
        let picked = !e.dir && st.files.contains(&b.dir.join(&e.name));
        let s = RowState::of(i == b.sel, false);
        if picked && !s.lit() {
            fill_rounded(cr, INSET, y, W - INSET * 2.0, ROW1, 8.0, p.accent.mix(p.base, 0.8));
        } else {
            k.row(cr, INSET, y, W - INSET * 2.0, ROW1, s);
        }
        let cy = y + ROW1 / 2.0;
        let (g, c) = if picked {
            (ui::G_CHECK, p.accent)
        } else if e.dir {
            (G_FOLDER, p.blue)
        } else {
            (G_FILE, k.quiet)
        };
        k.i.draw_centered(cr, g, EDGE + 8.0, cy, c);
        let sw = if e.dir { 0.0 } else { k.right(cr, &human(e.size), W - EDGE, cy, k.quiet_on(s)) };
        k.one(cr, 48.0, cy, W - 48.0 - EDGE - sw - 10.0, &e.name, s);
    }
    k.scroll(cr, W, LIST_Y, Browser::visible() as f64 * ROW1, b.top, Browser::visible(), b.entries.len());
    let left = if n == 0 { String::new() } else { format!("{n} picked") };
    k.foot(cr, W, H, &left, p.accent, &[("Space", "pick"), ("h", "up"), ("Tab", "done"), ("?", "all keys")]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_found() {
        assert_eq!(device_at(EDGE + 5.0, DEV_Y + 5.0, 3), Some(0));
        assert_eq!(device_at(EDGE + 5.0, DEV_Y + ROW + 5.0, 3), Some(1));
        assert_eq!(device_at(EDGE + 5.0, DEV_Y + ROW * 3.0 + 5.0, 3), None);
    }

    #[test]
    fn picking_toggles() {
        let dir = std::env::temp_dir().join(format!("dusk-pick-send-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        let b = Browser::open(dir.clone(), false);
        assert!(b.entries[0].dir); // folders first
        let mut files = vec![];
        pick(&b, &mut files, 1);
        assert_eq!(files, vec![dir.join("a.txt")]);
        pick(&b, &mut files, 0); // a folder isn't picked
        pick(&b, &mut files, 1);
        assert!(files.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
