//! Send with LocalSend: what to send (files, or the text on the clipboard) and the devices
//! nearby. Pick one and the popup closes; `dusk-send` does the sending and tells you in a
//! notification when the other side accepts and when it's done.
//!
//!   dusk-pick send [FILE…]      (the file manager's "Send with LocalSend" passes the files)
//!
//!   j k / ↑ ↓   device        g G   first / last           ⏎ l / click   send to it
//!   f           choose files  c     clipboard text         i             type a message
//!   s *         favourite (kept at the top, even before it's seen)       x   clear   q Esc close
//! Typing a message:  ⏎ send to the selected device · Esc stop typing · Ctrl+U clear · Ctrl+W word
//! In the file chooser:  j k move · l / ⏎ open or pick · h / ⌫ up · Space pick · . hidden ·
//!                       Tab / d done · Esc back

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use serde::{Deserialize, Serialize};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 440.0;
const H: f64 = 480.0;
const PAD: f64 = 16.0;
const WHAT_Y: f64 = 94.0;
const WHAT_H: f64 = 64.0;
const DEV_Y: f64 = 194.0;
const ROW_H: f64 = 52.0;
const ROWS: usize = 4;
const LIST_Y: f64 = 122.0;
const LINE_H: f64 = 30.0;
const FOOT: f64 = 40.0;

const G_SEND: &str = "\u{f048a}";
const G_PHONE: &str = "\u{f011c}";
const G_LAPTOP: &str = "\u{f0322}";
const G_DESKTOP: &str = "\u{f0379}";
const G_WEB: &str = "\u{f059f}";
const G_FOLDER: &str = "\u{f024b}";
const G_FILE: &str = "\u{f0214}";
const G_CLIP: &str = "\u{f0147}";
const G_CHECK: &str = "\u{f012c}";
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
        ((H - FOOT - LIST_Y) / LINE_H) as usize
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
    if x < PAD || x > W - PAD || y < DEV_Y {
        return None;
    }
    let i = ((y - DEV_Y) / ROW_H) as usize;
    (i < n.min(ROWS) && (y - DEV_Y) - i as f64 * ROW_H < ROW_H - 6.0).then_some(i)
}

/// The star button of visible row `row`.
fn star_button(row: usize) -> (f64, f64, f64, f64) {
    let y = DEV_Y + row as f64 * ROW_H;
    (W - PAD - 64.0 - 34.0, y + (ROW_H - 6.0 - 28.0) / 2.0, 28.0, 28.0)
}

/// The three buttons in the empty "what" box: files, clipboard, type.
fn what_buttons() -> [(f64, f64, f64, f64); 3] {
    let bw = (W - PAD * 2.0 - 24.0 - 16.0) / 3.0;
    let y = WHAT_Y + 10.0;
    [0.0, 1.0, 2.0].map(|i| (PAD + 12.0 + i * (bw + 8.0), y, bw, WHAT_H - 20.0))
}

fn change_button() -> (f64, f64, f64, f64) {
    (W - PAD - 12.0 - 76.0, WHAT_Y + (WHAT_H - 30.0) / 2.0, 76.0, 30.0)
}

fn done_button() -> (f64, f64, f64, f64) {
    (W - PAD - 96.0, 84.0, 96.0, 28.0)
}

fn inside(r: (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

struct Ui {
    p: Palette,
    font: Font,
    bold: Font,
    small: Font,
    icon: Font,
    alias: String,
    on: bool,
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let ui = Ui {
        p: cfg.palette(),
        font: Font::new(&cfg.font),
        bold: Font::new(&cfg.font).bold(),
        small: Font::new(&cfg.font).sized(0.88),
        icon: Font::new(&cfg.font).sized(1.4),
        alias: cfg.localsend.alias(),
        on: receiving(),
    };
    let files: Vec<PathBuf> = args.files.iter().map(PathBuf::from).filter(|p| p.is_file()).collect();
    let mut st = St { files, text: None, typing: false, peers: load_favs(), sel: 0, top: 0, hover: None, browse: None, note: None, tick: 0, scanning: true };

    let rect = place(&xc, args, W as u16, H as u16);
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
                        1 if (PAD..PAD + 30.0).contains(&x) && (84.0..112.0).contains(&y) => up(b),
                        1 if (LIST_Y..H - FOOT).contains(&y) => {
                            let i = b.top + ((y - LIST_Y) / LINE_H) as usize;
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
        st.note = Some("Choose files (f), clipboard (c) or type a message (i) first".into());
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

fn chip(cr: &cairo::Context, ui: &Ui, r: (f64, f64, f64, f64), glyph: &str, label: &str, bg: Rgb, fg: Rgb) {
    fill_rounded(cr, r.0, r.1, r.2, r.3, 10.0, bg);
    let (lw, _) = ui.font.measure(cr, label);
    let gw = if glyph.is_empty() { 0.0 } else { 22.0 };
    let x0 = r.0 + (r.2 - lw - gw) / 2.0;
    if !glyph.is_empty() {
        ui.font.sized(1.2).draw_centered(cr, glyph, x0 + 8.0, r.1 + r.3 / 2.0, fg);
    }
    ui.font.draw(cr, label, x0 + gw, r.1 + r.3 / 2.0, fg);
}

fn draw(xc: &Xc, win: u32, gc: u32, ui: &Ui, st: &St) -> Res<()> {
    let p = &ui.p;
    let surf = x::new_surface(W as u16, H as u16);
    {
        let cr = cairo::Context::new(&surf)?;
        x::panel_bg(&cr, W, H, p.base, p.surface1);
        x::set(&cr, p.lavender.mix(p.base, 0.35));
        cr.set_line_width(1.5);
        x::rounded(&cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
        cr.stroke()?;

        // ---- header: send icon, title, who we are
        let (ax, ay) = (PAD + 20.0, PAD + 22.0);
        x::set(&cr, p.accent.mix(p.base, 0.78));
        cr.arc(ax, ay, 20.0, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        ui.icon.draw_centered(&cr, G_SEND, ax + 1.0, ay, p.accent);
        ui.bold.draw(&cr, "Send with LocalSend", ax + 32.0, ay - 9.0, p.text);
        let sub = format!("You're “{}”{}", ui.alias, if ui.on { " · receiving" } else { " · not receiving" });
        ui.small.draw_clipped(&cr, &sub, ax + 32.0, ay + 10.0, W - ax - 32.0 - 80.0, p.overlay1);
        let (kw, _) = ui.small.measure(&cr, "Esc");
        let kx = W - PAD - kw - 10.0;
        fill_rounded(&cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
        ui.small.draw(&cr, "Esc", kx + 5.0, ay, p.subtext1);

        match &st.browse {
            None => draw_main(&cr, ui, st)?,
            Some(b) => draw_browser(&cr, ui, st, b)?,
        }
    }
    xc.put_surface(win, gc, &surf, 0, 0)?;
    xc.conn.flush()?;
    Ok(())
}

fn label(cr: &cairo::Context, ui: &Ui, text: &str, y: f64) {
    ui.small.bold().draw(cr, text, PAD + 2.0, y, ui.p.overlay1);
}

fn draw_main(cr: &cairo::Context, ui: &Ui, st: &St) -> Res<()> {
    let p = &ui.p;
    // ---- what
    label(cr, ui, "SEND", WHAT_Y - 12.0);
    fill_rounded(cr, PAD, WHAT_Y, W - PAD * 2.0, WHAT_H, 14.0, p.mantle);
    if st.files.is_empty() && st.text.is_none() {
        let [fb, cb, tb] = what_buttons();
        chip(cr, ui, fb, G_FOLDER, "Files", p.surface0, p.text);
        chip(cr, ui, cb, G_CLIP, "Clipboard", p.surface0, p.text);
        chip(cr, ui, tb, G_TYPE, "Message", p.surface0, p.text);
    } else if let (Some(t), true) = (&st.text, st.typing || st.text.as_ref().is_some_and(|t| !t.contains('\n'))) {
        // the message, as a text field (editable while typing)
        let cb = change_button();
        let f = (PAD + 12.0, WHAT_Y + 12.0, cb.0 - PAD - 22.0, WHAT_H - 24.0);
        fill_rounded(cr, f.0, f.1, f.2, f.3, 10.0, p.base);
        if st.typing {
            x::set(cr, p.accent.mix(p.base, 0.25));
            cr.set_line_width(1.5);
            x::rounded(cr, f.0 + 0.75, f.1 + 0.75, f.2 - 1.5, f.3 - 1.5, 10.0);
            cr.stroke()?;
        }
        let cy = f.1 + f.3 / 2.0;
        ui.font.sized(1.15).draw_centered(cr, G_TYPE, f.0 + 18.0, cy, if st.typing { p.accent } else { p.overlay1 });
        let (tx, tw) = (f.0 + 36.0, f.2 - 46.0);
        if t.is_empty() {
            ui.font.draw(cr, "Type a message…", tx, cy, p.overlay0);
            if st.typing {
                fill_rounded(cr, tx, cy - 9.0, 2.0, 18.0, 1.0, p.accent);
            }
        } else {
            // show the end of what's typed, so the cursor stays in view
            let shown: String = {
                let flat = t.replace('\n', " ⏎ ");
                let mut v: Vec<char> = flat.chars().collect();
                while v.len() > 1 && ui.font.measure(cr, &v.iter().collect::<String>()).0 > tw - 6.0 {
                    v.remove(0);
                }
                v.into_iter().collect()
            };
            let w = ui.font.draw(cr, &shown, tx, cy, p.text);
            if st.typing {
                fill_rounded(cr, tx + w + 1.0, cy - 9.0, 2.0, 18.0, 1.0, p.accent);
            }
        }
        chip(cr, ui, cb, "", "Clear", p.surface0, p.subtext1);
    } else {
        let (icx, icy) = (PAD + 32.0, WHAT_Y + WHAT_H / 2.0);
        x::set(cr, p.peach.mix(p.base, 0.8));
        cr.arc(icx, icy, 18.0, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        let tx = PAD + 60.0;
        let tw = change_button().0 - tx - 10.0;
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
        ui.icon.sized(0.85).draw_centered(cr, glyph, icx, icy, p.peach);
        ui.bold.draw_clipped(cr, &title, tx, icy - 9.0, tw, p.text);
        ui.small.draw_clipped(cr, &sub, tx, icy + 10.0, tw, p.subtext0);
        chip(cr, ui, change_button(), "", if st.text.is_some() { "Clear" } else { "Change" }, p.surface0, p.subtext1);
    }

    // ---- devices
    label(cr, ui, "NEARBY", DEV_Y - 12.0);
    if st.scanning {
        let dots = ".".repeat(1 + (st.tick % 3) as usize);
        let s = format!("looking{dots}");
        let (sw, _) = ui.small.measure(cr, "looking...");
        ui.small.draw(cr, &s, W - PAD - sw, DEV_Y - 12.0, p.overlay0);
    }
    if st.peers.is_empty() {
        let cy = DEV_Y + ROW_H * 2.0 - 10.0;
        ui.icon.sized(1.3).draw_centered(cr, G_PHONE, W / 2.0, cy - 36.0, p.surface2);
        let t = if st.scanning { "Looking for devices…" } else { "No devices found" };
        let (tw, _) = ui.bold.measure(cr, t);
        ui.bold.draw(cr, t, (W - tw) / 2.0, cy, p.subtext1);
        for (i, l) in ["Open LocalSend on your phone or computer.", "It has to be on the same Wi-Fi as this PC."].iter().enumerate() {
            let (lw, _) = ui.small.measure(cr, l);
            ui.small.draw(cr, l, (W - lw) / 2.0, cy + 22.0 + i as f64 * 17.0, p.overlay1);
        }
    }
    let colours = [p.blue, p.green, p.mauve, p.peach];
    for (row, (i, d)) in st.peers.iter().enumerate().skip(st.top).take(ROWS).enumerate() {
        let y = DEV_Y + row as f64 * ROW_H;
        let h = ROW_H - 6.0;
        let (sel, hot) = (i == st.sel, st.hover == Some(i));
        let c = if d.online { colours[i % colours.len()] } else { p.overlay0 };
        fill_rounded(cr, PAD, y, W - PAD * 2.0, h, 12.0, if sel || hot { p.surface0 } else { p.mantle });
        if sel {
            x::set(cr, p.accent.mix(p.base, 0.3));
            cr.set_line_width(1.5);
            x::rounded(cr, PAD + 0.75, y + 0.75, W - PAD * 2.0 - 1.5, h - 1.5, 12.0);
            cr.stroke()?;
        }
        let (icx, icy) = (PAD + 26.0, y + h / 2.0);
        x::set(cr, c.mix(p.base, 0.8));
        cr.arc(icx, icy, 16.0, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        ui.font.sized(1.25).draw_centered(cr, d.glyph(), icx, icy, c);
        let tx = PAD + 52.0;
        let tw = star_button(row).0 - tx - 6.0;
        ui.bold.draw_clipped(cr, &d.alias, tx, icy - 8.0, tw, if d.online { p.text } else { p.subtext0 });
        let mut model = if d.device_model.is_empty() { d.ip.clone() } else { format!("{} · {}", d.device_model, d.ip) };
        if !d.online {
            model = format!("not seen yet · {model}");
        }
        ui.small.draw_clipped(cr, &model, tx, icy + 9.0, tw, p.overlay1);
        // ★ for favourites (☆ to make one, on the row you're on)
        let sb = star_button(row);
        if d.fav || sel || hot {
            let (g, sc) = if d.fav { (G_STAR, p.yellow) } else { (G_STAR_O, p.overlay1) };
            ui.font.sized(1.25).draw_centered(cr, g, sb.0 + sb.2 / 2.0, sb.1 + sb.3 / 2.0, sc);
        }
        if sel || hot {
            let r = (W - PAD - 64.0, y + (h - 26.0) / 2.0, 54.0, 26.0);
            let ready = has_content(st);
            chip(cr, ui, r, "", "Send", if ready { p.accent } else { p.surface1 }, if ready { p.crust } else { p.overlay1 });
        }
    }
    // more devices than fit: a thin scrollbar
    if st.peers.len() > ROWS {
        let track = ROWS as f64 * ROW_H - 6.0;
        let bh = (track * ROWS as f64 / st.peers.len() as f64).max(20.0);
        let by = DEV_Y + (track - bh) * st.top as f64 / (st.peers.len() - ROWS) as f64;
        fill_rounded(cr, W - 7.0, by, 3.0, bh, 1.5, p.surface2);
    }

    // ---- footer
    let (line, c) = match (&st.note, st.typing) {
        (Some(n), _) => (n.clone(), p.peach),
        (None, true) => (
            match st.peers.get(st.sel) {
                Some(d) => format!("⏎ send to {} · Esc stop typing · Ctrl+U clear", d.alias),
                None => "Esc stop typing · Ctrl+U clear".to_string(),
            },
            p.overlay1,
        ),
        (None, false) => ("j/k · ⏎ send · f files · c clipboard · i type · s ★ · q".to_string(), p.overlay0),
    };
    let (lw, _) = ui.small.measure(cr, &line);
    ui.small.draw(cr, &line, (W - lw) / 2.0, H - FOOT / 2.0 - 2.0, c);
    Ok(())
}

fn draw_browser(cr: &cairo::Context, ui: &Ui, st: &St, b: &Browser) -> Res<()> {
    let p = &ui.p;
    // ---- path bar: up, where, Done
    fill_rounded(cr, PAD, 84.0, 28.0, 28.0, 8.0, p.surface0);
    ui.bold.draw_centered(cr, "‹", PAD + 14.0, 97.0, p.subtext1);
    let done = done_button();
    ui.font.draw_clipped(cr, &short_path(&b.dir), PAD + 38.0, 98.0, done.0 - PAD - 48.0, p.subtext1);
    let n = st.files.len();
    chip(cr, ui, done, "", &if n == 0 { "Back".to_string() } else { format!("Done ({n})") }, if n == 0 { p.surface0 } else { p.accent }, if n == 0 { p.subtext1 } else { p.crust });

    // ---- the list
    if b.entries.is_empty() {
        let t = "Nothing here";
        let (tw, _) = ui.font.measure(cr, t);
        ui.font.draw(cr, t, (W - tw) / 2.0, LIST_Y + 40.0, p.overlay1);
    }
    for (row, i) in (b.top..b.entries.len()).take(Browser::visible()).enumerate() {
        let e = &b.entries[i];
        let y = LIST_Y + row as f64 * LINE_H;
        let path = b.dir.join(&e.name);
        let picked = !e.dir && st.files.contains(&path);
        if i == b.sel || picked {
            fill_rounded(cr, PAD, y + 1.0, W - PAD * 2.0, LINE_H - 2.0, 8.0, if picked { p.accent.mix(p.base, 0.82) } else { p.surface0 });
        }
        let cy = y + LINE_H / 2.0;
        let (g, c) = if picked {
            (G_CHECK, p.accent)
        } else if e.dir {
            (G_FOLDER, p.blue)
        } else {
            (G_FILE, p.overlay1)
        };
        ui.font.sized(1.15).draw_centered(cr, g, PAD + 16.0, cy, c);
        let size = if e.dir { String::new() } else { human(e.size) };
        let (sw, _) = ui.small.measure(cr, &size);
        ui.font.draw_clipped(cr, &e.name, PAD + 34.0, cy, W - PAD * 2.0 - 50.0 - sw, if e.dir || picked { p.text } else { p.subtext1 });
        ui.small.draw(cr, &size, W - PAD - 10.0 - sw, cy, p.overlay0);
    }
    // a thin scrollbar when it doesn't all fit
    let v = Browser::visible();
    if b.entries.len() > v {
        let track = H - FOOT - LIST_Y;
        let h = (track * v as f64 / b.entries.len() as f64).max(24.0);
        let y = LIST_Y + (track - h) * b.top as f64 / (b.entries.len() - v) as f64;
        fill_rounded(cr, W - 6.0, y, 3.0, h, 1.5, p.surface2);
    }
    let line = "j/k move · l open · Space pick · h up · . hidden · Tab done";
    let (lw, _) = ui.small.measure(cr, line);
    ui.small.draw(cr, line, (W - lw) / 2.0, H - FOOT / 2.0 - 2.0, p.overlay0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_found() {
        assert_eq!(device_at(PAD + 5.0, DEV_Y + 5.0, 3), Some(0));
        assert_eq!(device_at(PAD + 5.0, DEV_Y + ROW_H + 5.0, 3), Some(1));
        assert_eq!(device_at(PAD + 5.0, DEV_Y + ROW_H * 3.0 + 5.0, 3), None);
        assert_eq!(device_at(PAD + 5.0, DEV_Y + ROW_H - 2.0, 3), None); // the gap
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
