//! Passwords: your Bitwarden vault, through `rbw` (a small Bitwarden client with an agent
//! that keeps the unlocked vault in memory). The vault, its encryption and syncing are
//! Bitwarden's; this is the quick way in. Browsers autofill with Bitwarden's own extension.
//!
//! Opening it unlocks the vault first if needed (the Dusk password prompt, dusk-pinentry), and
//! the first time it asks for your Bitwarden email and logs in.
//!
//!   j k / ↑ ↓   move        g G   first / last       Ctrl+D / Ctrl+U   page
//!   ⏎           copy the password (cleared from the clipboard after 30 s, kept out of history)
//!   u           copy the username          t   copy the two-step code
//!   a           type username ⇥ password into the window you came from     A   just the password
//!   o l →       details (⏎ copies a field, v shows the password, w opens the website)
//!   /           search (type; ⏎ copies the top match's password; Esc stops searching)
//!   r           sync now       L   lock        q Esc   close       ?   every key

use crate::secret;
use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, FieldState, Kit, RowState, EDGE, FIELD, FOOT, INSET, ROW, TOP};
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{groups, sys, Config, Palette, Rgb};
use std::process::Command;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 460.0;
const H: f64 = 460.0;
const SEARCH_Y: f64 = TOP;
const LIST_Y: f64 = TOP + 48.0;
/// The first-run fields, and their names above them.
const SETUP_Y: [f64; 2] = [TOP + 26.0, TOP + 96.0];

const LIST_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Ctrl+D", "a page down"), ("Ctrl+U", "a page up"), ("/", "search")]),
    ("Login", &[("⏎", "copy the password"), ("u", "copy the username"), ("t", "copy the code"), ("a", "type both for you"), ("A", "type the password"), ("o", "everything in it")]),
    ("Anywhere", &[("r", "sync now"), ("L", "lock the vault"), ("?", "this list"), ("Esc", "back, then close"), ("q", "close")]),
];
const LOGIN_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("h", "back")]),
    ("Login", &[("⏎", "copy the lit one"), ("u", "copy the username"), ("t", "copy the code"), ("v", "show the password"), ("w", "open the website"), ("a", "type both for you"), ("A", "type the password")]),
    ("Anywhere", ui::ANYWHERE),
];

const G_KEY: &str = "\u{f0306}";
const G_USER: &str = "\u{f0004}";
const G_LOCK: &str = "\u{f033e}";
const G_CODE: &str = "\u{f0bc4}";
const G_WEB: &str = "\u{f059f}";
const G_NOTE: &str = "\u{f039b}";
const G_EMAIL: &str = "\u{f01ee}";
const G_SERVER: &str = "\u{f048b}";

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    id: String,
    name: String,
    user: String,
    folder: String,
}

/// One entry, opened (holds the password while the details are shown).
#[derive(Default)]
struct Full {
    user: String,
    password: String,
    totp: bool,
    uris: Vec<String>,
    notes: String,
    /// The two-step code now, and which half minute it's for.
    code: (u64, String),
}

impl Drop for Full {
    fn drop(&mut self) {
        wipe(&mut self.password);
    }
}

/// Overwrite a secret before it's freed.
fn wipe(s: &mut String) {
    // SAFETY: zero bytes are valid UTF-8.
    unsafe { s.as_bytes_mut().fill(0) };
    s.clear();
}

/// The rows of the details view.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    User,
    Password,
    Code,
    Web,
    Notes,
}

fn rbw(args: &[&str]) -> Option<String> {
    let o = Command::new("rbw").args(args).stderr(std::process::Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn installed() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("rbw").is_file()))
}

/// (email, server) from rbw's config; None when it isn't set up.
fn account() -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(&rbw(&["config", "show"])?).ok()?;
    let email = v.get("email")?.as_str()?.to_string();
    let server = v.get("base_url").and_then(|b| b.as_str()).unwrap_or("").to_string();
    (!email.is_empty()).then_some((email, server))
}

/// rbw asks for the master password through dusk-pinentry (the Dusk prompt).
fn use_dusk_prompt() {
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("dusk-pinentry").is_file()));
    let current = rbw(&["config", "show"]).and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v.get("pinentry").and_then(|p| p.as_str()).map(String::from));
    if on_path && current.as_deref() != Some("dusk-pinentry") {
        let _ = rbw(&["config", "set", "pinentry", "dusk-pinentry"]);
    }
}

fn entries() -> Vec<Entry> {
    let mut v: Vec<Entry> = rbw(&["list", "--fields", "id,name,user,folder"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            Some(Entry { id: f.first()?.to_string(), name: f.get(1).unwrap_or(&"").to_string(), user: f.get(2).unwrap_or(&"").to_string(), folder: f.get(3).unwrap_or(&"").to_string() })
        })
        .filter(|e| !e.id.is_empty())
        .collect();
    v.sort_by_key(|e| e.name.to_lowercase());
    v
}

fn open(e: &Entry) -> Option<Full> {
    let raw = rbw(&["get", "--raw", &e.id])?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let d = v.get("data")?;
    let s = |x: Option<&serde_json::Value>| x.and_then(|x| x.as_str()).unwrap_or("").to_string();
    Some(Full {
        user: s(d.get("username")),
        password: s(d.get("password")),
        totp: d.get("totp").and_then(|t| t.as_str()).is_some_and(|t| !t.is_empty()),
        uris: d.get("uris").and_then(|u| u.as_array()).map(|a| a.iter().filter_map(|u| u.get("uri").and_then(|x| x.as_str()).map(String::from)).collect()).unwrap_or_default(),
        notes: s(v.get("notes")),
        code: Default::default(),
    })
}

fn password(e: &Entry) -> Option<String> {
    rbw(&["get", &e.id]).map(|s| s.trim_end_matches('\n').to_string())
}

fn code(e: &Entry) -> Option<String> {
    rbw(&["code", &e.id]).map(|s| s.trim().to_string())
}

/// Matches for the search: every word somewhere in the name, username or folder.
fn matches(e: &Entry, q: &str) -> bool {
    let hay = format!("{} {} {}", e.name, e.user, e.folder).to_lowercase();
    q.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

/// Seconds left in the current 30-second two-step code window.
fn code_left() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    30 - now % 30
}

/// A new two-step code every half minute, while a login is open.
fn refresh_code(st: &mut St) {
    let e = st.shown().get(st.sel).map(|e| (*e).clone());
    let half = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 30).unwrap_or(0);
    if let (View::Details(f, ..), Some(e)) = (&mut st.view, e) {
        if f.totp && f.code.0 != half {
            f.code = (half, code(&e).unwrap_or_default());
        }
    }
}

fn note(title: &str, body: &str) {
    let _ = Command::new("notify-send").args(["-a", "Passwords", "-i", "dialog-password", "-t", "3000", "-h", "boolean:transient:true", "--", title, body]).spawn();
}

fn copy(what: &str, mut value: String) {
    if value.is_empty() {
        note(&format!("No {what}"), "This login doesn't have one.");
        return;
    }
    if secret::copy(&value) {
        note(&format!("{} copied", capital(what)), &format!("Cleared from the clipboard in {} s.", secret::CLEAR_AFTER));
    }
    wipe(&mut value);
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

// ---------------------------------------------------------------- the popup

enum View {
    List,
    Details(Full, usize, bool),
    /// First run: email and (optional) server; which field is being typed in.
    Setup { email: String, server: String, field: usize },
    /// Something to say instead of a list (rbw missing).
    Message(&'static str, Vec<&'static str>),
}

struct St {
    all: Vec<Entry>,
    query: String,
    searching: bool,
    sel: usize,
    top: usize,
    hover: Option<usize>,
    view: View,
    account: String,
    note: Option<(String, bool)>,
}

impl St {
    fn shown(&self) -> Vec<&Entry> {
        self.all.iter().filter(|e| self.query.trim().is_empty() || matches(e, &self.query)).collect()
    }
}

fn visible() -> usize {
    ((H - FOOT - LIST_Y) / ROW) as usize
}

fn follow(st: &mut St) {
    let v = visible();
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + v {
        st.top = st.sel + 1 - v;
    }
}

fn fields(f: &Full) -> Vec<Field> {
    let mut v = vec![Field::User, Field::Password];
    if f.totp {
        v.push(Field::Code);
    }
    if !f.uris.is_empty() {
        v.push(Field::Web);
    }
    if !f.notes.trim().is_empty() {
        v.push(Field::Notes);
    }
    v
}

/// What happens after the popup closes.
enum After {
    Copy(&'static str, String),
    Type(String),
    Lock,
    Login(String, String),
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let mono = Font::new(&cfg.font).sized(1.05);

    // ---- before the popup: installed? set up? unlocked?
    let mut st = St { all: vec![], query: String::new(), searching: false, sel: 0, top: 0, hover: None, view: View::List, account: String::new(), note: None };
    if !installed() {
        st.view = View::Message("rbw isn't installed", vec!["The vault uses rbw, a small Bitwarden client.", "Install it:  sudo pacman -S rbw"]);
    } else {
        use_dusk_prompt();
        match account() {
            None => st.view = View::Setup { email: String::new(), server: String::new(), field: 0 },
            Some((email, _)) => {
                // the master password prompt (dusk-pinentry) appears here when locked
                if !sys::run_ok("rbw", &["unlocked"]) {
                    // it needs the keyboard, so the popup this one was opened from goes now
                    groups::arrived(&args.kind);
                    if !sys::run_ok("rbw", &["unlock"]) {
                        return Ok(()); // cancelled
                    }
                }
                st.account = email;
                st.all = entries();
            }
        }
    }

    let rect = place(&xc, cfg, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk passwords")?;
    let keymap = Keymap::load(&xc)?;
    let (tx, rx) = channel::<Option<Event>>();
    {
        let (xc, tx) = (xc.clone(), tx.clone());
        std::thread::spawn(move || {
            while let Ok(e) = xc.conn.wait_for_event() {
                if tx.send(Some(e)).is_err() {
                    break;
                }
            }
        });
    }

    let draw = |st: &St| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &k, &mono, st)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };

    let mut after: Option<After> = None;
    draw(&st)?;
    loop {
        // the details view ticks once a second (the two-step code's countdown)
        let ev = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let Some(ev) = ev else {
            if matches!(st.view, View::Details(..)) {
                refresh_code(&mut st);
                draw(&st)?;
            }
            continue;
        };
        let Some(ev) = k.event(&xc, &keymap, ev) else { continue };
        let mut done = false;
        match ev {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                let (c, ctrl) = keymap.lookup(e.detail, e.state);
                match (&st.view, c) {
                    (View::Details(..), Key::Char('?')) => k.open_help(&xc, win, "Passwords", LOGIN_KEYS)?,
                    (View::List, Key::Char('?')) if !st.searching => k.open_help(&xc, win, "Passwords", LIST_KEYS)?,
                    _ => done = key(&mut st, c, ctrl, &mut after),
                }
            }
            Event::ButtonPress(e) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes
                }
                done = click(&mut st, x, y, e.detail, &mut after);
            }
            Event::MotionNotify(e) => {
                let y = e.event_y as f64;
                let h = if (LIST_Y..H - FOOT - 8.0).contains(&y) { Some(st.top + ((y - LIST_Y) / ROW) as usize) } else { None };
                if h == st.hover {
                    continue;
                }
                st.hover = h;
            }
            _ => continue,
        }
        if done {
            break;
        }
        refresh_code(&mut st);
        draw(&st)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    drop(st);

    match after {
        Some(After::Copy(what, v)) => copy(what, v),
        Some(After::Type(mut text)) => {
            // the keyboard goes back to the window you came from first
            std::thread::sleep(Duration::from_millis(250));
            let typed = secret::type_text(&xc, &text).unwrap_or(false);
            if !typed {
                copy("password", text.rsplit('\t').next().unwrap_or("").to_string());
                note("Couldn't type it here", "A character isn't on your keyboard layout; the password was copied instead.");
            }
            wipe(&mut text);
        }
        Some(After::Lock) => {
            let _ = rbw(&["lock"]);
            note("Passwords locked", "Your master password unlocks them again.");
        }
        Some(After::Login(email, server)) => {
            let _ = rbw(&["config", "set", "email", email.trim()]);
            if !server.trim().is_empty() {
                let _ = rbw(&["config", "set", "base_url", server.trim()]);
            }
            use_dusk_prompt();
            // locks itself after 15 min unused (and always with the screen)
            let _ = rbw(&["config", "set", "lock_timeout", "900"]);
            // logs in (the master password and any two-step code come up as Dusk prompts)
            let out = Command::new("rbw").arg("login").output();
            match out {
                Ok(o) if o.status.success() => {
                    let _ = rbw(&["sync"]);
                    note("Bitwarden is set up", "Open Passwords again (mod+Shift+p) to see your logins.");
                }
                Ok(o) => note("Couldn't log in", String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("Check the email and password.")),
                Err(e) => note("Couldn't log in", &e.to_string()),
            }
        }
        None => {}
    }
    Ok(())
}

/// Keys. Returns true when the popup should close.
fn key(st: &mut St, k: Key, ctrl: bool, after: &mut Option<After>) -> bool {
    st.note = None;
    let n = st.shown().len();
    let current = st.shown().get(st.sel).map(|e| (*e).clone());
    // ---- first run: two text fields
    if let View::Setup { email, server, field } = &mut st.view {
        let f = if *field == 0 { email } else { server };
        match k {
            Key::Escape => return true,
            Key::Char('c' | '[') if ctrl => return true,
            Key::Tab | Key::Down | Key::Up => *field = 1 - *field,
            Key::Backspace => {
                f.pop();
            }
            Key::Char('u') if ctrl => f.clear(),
            Key::Enter => {
                if let View::Setup { email, server, .. } = &st.view {
                    if email.contains('@') {
                        *after = Some(After::Login(email.clone(), server.clone()));
                        return true;
                    }
                }
                st.note = Some(("Type your Bitwarden email first".into(), false));
            }
            Key::Char(c) if !ctrl => f.push(c),
            _ => {}
        }
        return false;
    }
    if matches!(st.view, View::Message(..)) {
        return matches!(k, Key::Escape | Key::Enter | Key::Char('q'));
    }
    // ---- details
    if let View::Details(full, row, reveal) = &mut st.view {
        let fs = fields(full);
        match k {
            Key::Escape | Key::Left | Key::Char('h' | 'q') | Key::Backspace => st.view = View::List,
            Key::Char('c' | '[') if ctrl => return true,
            Key::Down | Key::Char('j') | Key::Tab => *row = (*row + 1).min(fs.len() - 1),
            Key::Up | Key::Char('k') => *row = row.saturating_sub(1),
            Key::Char('v') => *reveal = !*reveal,
            Key::Char('u') => {
                *after = Some(After::Copy("username", full.user.clone()));
                return true;
            }
            Key::Char('a') => {
                *after = Some(After::Type(format!("{}\t{}", full.user, full.password)));
                return true;
            }
            Key::Char('A') => {
                *after = Some(After::Type(full.password.clone()));
                return true;
            }
            Key::Char('w') if !full.uris.is_empty() => {
                let _ = Command::new("xdg-open").arg(&full.uris[0]).spawn();
                return true;
            }
            Key::Enter | Key::Char(' ' | 'l' | 't') => {
                let f = if k == Key::Char('t') { Field::Code } else { fs[*row] };
                let e = current;
                *after = Some(match f {
                    Field::User => After::Copy("username", full.user.clone()),
                    Field::Password => After::Copy("password", full.password.clone()),
                    Field::Code => After::Copy("two-step code", e.and_then(|e| code(&e)).unwrap_or_default()),
                    Field::Notes => After::Copy("notes", full.notes.clone()),
                    Field::Web => {
                        let _ = Command::new("xdg-open").arg(&full.uris[0]).spawn();
                        return true;
                    }
                });
                return true;
            }
            _ => {}
        }
        return false;
    }
    // ---- searching (insert mode)
    if st.searching {
        match k {
            Key::Escape => st.searching = false,
            Key::Char('c' | '[') if ctrl => st.searching = false,
            Key::Enter => return act(st, 'p', after),
            Key::Down => st.sel = (st.sel + 1).min(n.saturating_sub(1)),
            Key::Up => st.sel = st.sel.saturating_sub(1),
            Key::Char('j') if ctrl => st.sel = (st.sel + 1).min(n.saturating_sub(1)),
            Key::Char('k') if ctrl => st.sel = st.sel.saturating_sub(1),
            Key::Backspace => {
                st.query.pop();
                st.sel = 0;
            }
            Key::Char('u') if ctrl => {
                st.query.clear();
                st.sel = 0;
            }
            Key::Char('w') if ctrl => {
                let keep = st.query.trim_end().rfind(' ').map(|i| i + 1).unwrap_or(0);
                st.query.truncate(keep);
                st.sel = 0;
            }
            Key::Char(c) if !ctrl => {
                st.query.push(c);
                st.sel = 0;
            }
            _ => {}
        }
        follow(st);
        return false;
    }
    // ---- the list (normal mode)
    let last = n.saturating_sub(1);
    match k {
        Key::Escape | Key::Char('q') => {
            if st.query.is_empty() {
                return true;
            }
            st.query.clear(); // first Esc clears the search, the next closes
            st.sel = 0;
        }
        Key::Char('c' | '[') if ctrl => return true,
        Key::Down | Key::Char('j') => st.sel = (st.sel + 1).min(last),
        Key::Up | Key::Char('k') => st.sel = st.sel.saturating_sub(1),
        Key::Char('d') if ctrl => st.sel = (st.sel + visible()).min(last),
        Key::Char('u') if ctrl => st.sel = st.sel.saturating_sub(visible()),
        Key::Char('g') | Key::Home => st.sel = 0,
        Key::Char('G') | Key::End => st.sel = last,
        Key::Char('/' | 'i') => st.searching = true,
        Key::Enter | Key::Char(' ') => return act(st, 'p', after),
        Key::Char(c @ ('u' | 't' | 'a' | 'A')) => return act(st, c, after),
        Key::Char('o' | 'l') | Key::Right => {
            if let Some(e) = st.shown().get(st.sel).map(|e| (*e).clone()) {
                match open(&e) {
                    Some(f) => st.view = View::Details(f, 1, false),
                    None => st.note = Some(("Couldn't open it (is the vault still unlocked?)".into(), true)),
                }
            }
        }
        Key::Char('r') => {
            st.note = Some(if rbw(&["sync"]).is_some() { ("Synced".into(), false) } else { ("Couldn't sync (offline?)".into(), true) });
            st.all = entries();
            st.sel = st.sel.min(st.shown().len().saturating_sub(1));
        }
        Key::Char('L') => {
            *after = Some(After::Lock);
            return true;
        }
        _ => {}
    }
    follow(st);
    false
}

/// Do something with the selected login: p password, u username, t code, a/A type.
fn act(st: &mut St, what: char, after: &mut Option<After>) -> bool {
    let Some(e) = st.shown().get(st.sel).map(|e| (*e).clone()) else { return false };
    *after = Some(match what {
        'u' => After::Copy("username", e.user.clone()),
        't' => match code(&e) {
            Some(c) => After::Copy("two-step code", c),
            None => {
                st.note = Some(("This login has no two-step code".into(), false));
                return false;
            }
        },
        'a' => match open(&e) {
            Some(f) => After::Type(format!("{}\t{}", f.user, f.password)),
            None => return false,
        },
        'A' => After::Type(password(&e).unwrap_or_default()),
        _ => After::Copy("password", password(&e).unwrap_or_default()),
    });
    true
}

fn click(st: &mut St, x: f64, y: f64, button: u8, after: &mut Option<After>) -> bool {
    let _ = x;
    match &mut st.view {
        View::Setup { field, .. } => {
            for (i, y0) in SETUP_Y.iter().enumerate() {
                if (*y0..*y0 + FIELD).contains(&y) {
                    *field = i;
                }
            }
            false
        }
        View::Message(..) => true,
        View::Details(full, row, _) => {
            let fs = fields(full);
            let i = ((y - TOP) / ROW).floor();
            if button == 3 {
                st.view = View::List;
                return false;
            }
            if y >= TOP && button == 1 && (i as usize) < fs.len() {
                *row = i as usize;
                return key(st, Key::Enter, false, after);
            }
            false
        }
        View::List => {
            if (SEARCH_Y..SEARCH_Y + FIELD).contains(&y) {
                st.searching = true;
                return false;
            }
            match button {
                4 => st.top = st.top.saturating_sub(2),
                5 => st.top = (st.top + 2).min(st.shown().len().saturating_sub(visible())),
                1 | 3 if (LIST_Y..H - FOOT - 8.0).contains(&y) => {
                    let i = st.top + ((y - LIST_Y) / ROW) as usize;
                    if i < st.shown().len() {
                        st.sel = i;
                        // click copies the password; right-click opens the details
                        return if button == 1 { act(st, 'p', after) } else { key(st, Key::Char('o'), false, after) };
                    }
                }
                _ => {}
            }
            false
        }
    }
}

fn colour_for(p: &Palette, s: &str) -> Rgb {
    let c = [p.blue, p.green, p.mauve, p.peach, p.sky, p.pink, p.yellow, p.teal];
    c[s.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize)) % c.len()]
}

/// "482915" → "482 915"
fn spaced(c: &str) -> String {
    if c.chars().count() == 6 {
        format!("{} {}", &c[..c.len() / 2], &c[c.len() / 2..])
    } else {
        c.to_string()
    }
}

fn paint(cr: &cairo::Context, k: &Kit, mono: &Font, st: &St) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    let (left, c, keys): (String, Rgb, &[(&str, &str)]) = match &st.view {
        View::Message(t, lines) => {
            k.head(cr, W, G_KEY, p.accent, "Passwords", "Your Bitwarden vault", "");
            k.empty(cr, W, (TOP + H - FOOT) / 2.0, G_LOCK, t, &lines.join("\n"));
            (String::new(), p.accent, &[("q", "close")])
        }
        View::Setup { email, server, field } => {
            k.head(cr, W, G_KEY, p.accent, "Set up Bitwarden", "Once, to connect your account", "");
            let f = [("Your Bitwarden email", G_EMAIL, email, "you@example.com"), ("Server (leave empty for bitwarden.com)", G_SERVER, server, "https://vault.example.com")];
            for (i, (name, icon, v, hint)) in f.iter().enumerate() {
                k.s.draw(cr, name, EDGE, SETUP_Y[i] - 14.0, p.subtext0);
                k.field(cr, EDGE, SETUP_Y[i], W - EDGE * 2.0, icon, v, hint, if *field == i { FieldState::Typing } else { FieldState::Rest });
            }
            let lines = ["Next, Dusk asks for your master password (and a two-step", "code if you use one). rbw keeps the vault encrypted on this", "computer and locks it with the screen."];
            for (i, l) in lines.iter().enumerate() {
                k.s.draw(cr, l, EDGE, SETUP_Y[1] + FIELD + 28.0 + i as f64 * 17.0, k.quiet);
            }
            (String::new(), p.accent, &[("Tab", "next"), ("⏎", "log in"), ("Esc", "close")])
        }
        View::List => {
            let n = st.all.len();
            k.head(cr, W, G_KEY, p.accent, "Passwords", &format!("{} · unlocked", st.account), &format!("{n} login{}", if n == 1 { "" } else { "s" }));
            k.field(cr, EDGE, SEARCH_Y, W - EDGE * 2.0, ui::G_SEARCH, &st.query, "Search", if st.searching { FieldState::Typing } else { FieldState::Rest });

            let shown = st.shown();
            if shown.is_empty() {
                let cy = (LIST_Y + H - FOOT) / 2.0;
                if st.all.is_empty() {
                    k.empty(cr, W, cy, G_KEY, "No logins yet", "Add them with the Bitwarden browser extension or app");
                } else {
                    k.empty(cr, W, cy, ui::G_SEARCH, &format!("Nothing has “{}” in it", st.query.trim()), "Names, usernames and folders are searched");
                }
            }
            for (row, (i, e)) in shown.iter().enumerate().skip(st.top).take(visible()).enumerate() {
                let y = LIST_Y + row as f64 * ROW;
                let s = RowState::of(i == st.sel, st.hover == Some(i));
                let bg = k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
                let cy = y + ROW / 2.0;
                k.letter(cr, (EDGE + 16.0, cy, 16.0), &e.name, colour_for(p, &e.name), bg);
                let sub = match (e.user.is_empty(), e.folder.is_empty()) {
                    (false, false) => format!("{} · {}", e.user, e.folder),
                    (false, true) => e.user.clone(),
                    (true, false) => e.folder.clone(),
                    (true, true) => "No username".into(),
                };
                k.two(cr, 64.0, cy, W - 64.0 - EDGE - 20.0, &e.name, &sub, s);
                if s != RowState::Rest {
                    k.i.draw_centered(cr, ui::G_MORE, W - EDGE - 2.0, cy, k.quiet_on(s));
                }
            }
            k.scroll(cr, W, LIST_Y, visible() as f64 * ROW, st.top, visible(), shown.len());
            let name = shown.get(st.sel).map(|e| e.name.clone()).unwrap_or_default();
            if st.searching {
                (name, p.subtext0, if shown.is_empty() { &[("Esc", "stop searching")] } else { &[("⏎", "copy password"), ("Esc", "stop searching")] })
            } else {
                (name, p.subtext0, if shown.is_empty() { &[("/", "search"), ("?", "all keys")] } else { &[("⏎", "copy password"), ("a", "type it"), ("?", "all keys")] })
            }
        }
        View::Details(full, row, reveal) => {
            let e = st.shown().get(st.sel).map(|e| (*e).clone());
            let (name, folder) = e.map(|e| (e.name, e.folder)).unwrap_or_default();
            k.head(cr, W, G_KEY, p.accent, &name, if folder.is_empty() { "Login" } else { &folder }, "");
            let fs = fields(full);
            for (i, f) in fs.iter().enumerate() {
                let y = TOP + i as f64 * ROW;
                let s = RowState::of(i == *row, false);
                let bg = k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
                let cy = y + ROW / 2.0;
                let (g, label, value, c, key) = match f {
                    Field::User => (G_USER, "Username", if full.user.is_empty() { "None".into() } else { full.user.clone() }, p.blue, "u"),
                    Field::Password => (G_LOCK, "Password", full.password.clone(), p.mauve, if *reveal { "v" } else { "⏎" }),
                    Field::Code => (G_CODE, "Two-step code", spaced(&full.code.1), p.green, "t"),
                    Field::Web => (G_WEB, "Website", full.uris[0].trim_start_matches("https://").trim_end_matches('/').to_string(), p.sky, "w"),
                    Field::Notes => (G_NOTE, "Notes", full.notes.lines().next().unwrap_or("").to_string(), p.peach, ""),
                };
                k.circle(cr, (EDGE + 16.0, cy, 16.0), g, c, bg);
                let kw = if key.is_empty() { 0.0 } else { k.key(cr, W - EDGE - k.key_w(cr, key), cy, key) };
                let mut max = W - 64.0 - EDGE - kw - 12.0;
                let mut sub = label.to_string();
                if *f == Field::Code {
                    // how long this one still works
                    let left = code_left();
                    sub = format!("{label} · {left} s left");
                    let x0 = W - EDGE - kw - 12.0 - 64.0;
                    fill_rounded(cr, x0, cy - 2.0, 64.0, 4.0, 2.0, if s.lit() { p.surface2 } else { p.surface1 });
                    fill_rounded(cr, x0, cy - 2.0, (64.0 * left as f64 / 30.0).max(4.0), 4.0, 2.0, if left <= 5 { p.peach } else { p.green });
                    max -= 76.0;
                }
                if *f == Field::Password && !*reveal {
                    k.two(cr, 64.0, cy, max, "", &sub, s);
                    k.dots(cr, 64.0, cy - 8.0, full.password.chars().count().clamp(8, 16), max);
                } else if *f == Field::Password {
                    k.two(cr, 64.0, cy, max, "", &sub, s);
                    mono.draw_clipped(cr, &value, 64.0, cy - 8.0, max, p.text);
                } else {
                    k.two(cr, 64.0, cy, max, &value, &sub, s);
                }
            }
            match fs.get(*row) {
                Some(Field::Web) => ("Opens the website".into(), p.sky, &[("⏎", "open"), ("h", "back"), ("?", "all keys")]),
                Some(Field::Password | Field::Code) => ("Copies, then clears in 30 s".into(), p.subtext0, &[("⏎", "copy"), ("v", "show"), ("?", "all keys")]),
                _ => ("Copies it".into(), p.subtext0, &[("⏎", "copy"), ("h", "back"), ("?", "all keys")]),
            }
        }
    };
    match &st.note {
        Some((n, err)) => k.foot(cr, W, H, n, if *err { p.red } else { p.peach }, keys),
        None => k.foot(cr, W, H, &left, c, keys),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, user: &str, folder: &str) -> Entry {
        Entry { id: name.into(), name: name.into(), user: user.into(), folder: folder.into() }
    }

    #[test]
    fn search_matches_every_word() {
        let gh = e("GitHub", "rifey", "Work");
        assert!(matches(&gh, "git"));
        assert!(matches(&gh, "work rif"));
        assert!(!matches(&gh, "gitlab"));
    }

    #[test]
    fn details_rows_follow_the_login() {
        let f = Full { user: "u".into(), password: "p".into(), totp: true, uris: vec!["https://x".into()], notes: String::new(), code: Default::default() };
        assert_eq!(spaced("482915"), "482 915");
        assert!(fields(&f) == vec![Field::User, Field::Password, Field::Code, Field::Web]);
        let mut s = String::from("secret");
        wipe(&mut s);
        assert!(s.is_empty());
        assert!(code_left() >= 1 && code_left() <= 30);
    }
}
