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
//!   r           sync now       L   lock        q Esc   close

use crate::secret;
use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{sys, Config, Palette, Rgb};
use std::process::Command;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 460.0;
const H: f64 = 500.0;
const PAD: f64 = 16.0;
const HEAD: f64 = 44.0;
const SEARCH_Y: f64 = 78.0;
const SEARCH_H: f64 = 36.0;
const LIST_Y: f64 = 126.0;
const ROW: f64 = 46.0;
const FOOT: f64 = 46.0;

const G_KEY: &str = "\u{f0306}";
const G_SEARCH: &str = "\u{f0349}";
const G_USER: &str = "\u{f0004}";
const G_LOCK: &str = "\u{f033e}";
const G_CODE: &str = "\u{f0fa4}";
const G_WEB: &str = "\u{f059f}";
const G_NOTE: &str = "\u{f039b}";
const G_MORE: &str = "\u{f0142}";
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

struct Ui {
    p: Palette,
    font: Font,
    bold: Font,
    small: Font,
    glyph: Font,
    mono: Font,
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let ui = Ui {
        p: cfg.palette(),
        font: Font::new(&cfg.font),
        bold: Font::new(&cfg.font).bold(),
        small: Font::new(&cfg.font).sized(0.88),
        glyph: Font::new(&cfg.font).sized(1.2),
        mono: Font::new(&cfg.font).sized(1.05),
    };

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
                if !sys::run_ok("rbw", &["unlocked"]) && !sys::run_ok("rbw", &["unlock"]) {
                    return Ok(()); // cancelled
                }
                st.account = email;
                st.all = entries();
            }
        }
    }

    let rect = place(&xc, args, W as u16, H as u16);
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
            paint(&cr, &ui, st)?;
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
                draw(&st)?;
            }
            continue;
        };
        let mut done = false;
        match ev {
            Event::Expose(_) => {}
            Event::KeyPress(e) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                done = key(&mut st, k, ctrl, &mut after);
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
                let h = if (LIST_Y..H - FOOT).contains(&y) { Some(st.top + ((y - LIST_Y) / ROW) as usize) } else { None };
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
            if (150.0..190.0).contains(&y) {
                *field = 0;
            } else if (212.0..252.0).contains(&y) {
                *field = 1;
            }
            false
        }
        View::Message(..) => true,
        View::Details(full, row, _) => {
            let fs = fields(full);
            let i = ((y - LIST_Y) / ROW).floor();
            if button == 3 {
                st.view = View::List;
                return false;
            }
            if y >= LIST_Y && (i as usize) < fs.len() {
                *row = i as usize;
                return key(st, Key::Enter, false, after);
            }
            false
        }
        View::List => {
            if (SEARCH_Y..SEARCH_Y + SEARCH_H).contains(&y) {
                st.searching = true;
                return false;
            }
            match button {
                4 => st.top = st.top.saturating_sub(2),
                5 => st.top = (st.top + 2).min(st.shown().len().saturating_sub(visible())),
                1 | 3 if (LIST_Y..H - FOOT).contains(&y) => {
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

fn paint(cr: &cairo::Context, ui: &Ui, st: &St) -> Res<()> {
    let p = &ui.p;
    x::panel_bg(cr, W, H, p.base, p.surface1);
    x::set(cr, p.lavender.mix(p.base, 0.35));
    cr.set_line_width(1.5);
    x::rounded(cr, 0.75, 0.75, W - 1.5, H - 1.5, 12.0);
    cr.stroke()?;

    // ---- header
    let (ax, ay) = (PAD + 20.0, PAD + HEAD / 2.0);
    x::set(cr, p.accent);
    cr.arc(ax, ay, 20.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.font.sized(1.4).draw_centered(cr, G_KEY, ax, ay, p.crust);
    let (title, sub) = match &st.view {
        View::Details(..) => {
            let e = st.shown().get(st.sel).map(|e| (e.name.clone(), if e.folder.is_empty() { "Login".to_string() } else { e.folder.clone() }));
            e.unwrap_or_default()
        }
        View::Setup { .. } => ("Set up Bitwarden".to_string(), "Once, to connect your account".to_string()),
        View::Message(t, _) => ("Passwords".to_string(), t.to_string()),
        View::List => {
            let n = st.all.len();
            ("Passwords".to_string(), format!("{} · {} login{} · unlocked", st.account, n, if n == 1 { "" } else { "s" }))
        }
    };
    ui.bold.draw_clipped(cr, &title, ax + 32.0, ay - 9.0, W - ax - 32.0 - 90.0, p.text);
    ui.small.draw_clipped(cr, &sub, ax + 32.0, ay + 10.0, W - ax - 32.0 - 90.0, p.overlay1);
    let (kw, _) = ui.small.measure(cr, "Esc");
    let (cw, _) = ui.small.measure(cr, "close");
    let kx = W - PAD - cw - 6.0 - kw - 10.0;
    fill_rounded(cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
    ui.small.draw(cr, "Esc", kx + 5.0, ay, p.subtext1);
    ui.small.draw(cr, "close", kx + kw + 16.0, ay, p.overlay1);

    let mut footer: Vec<String> = vec![];
    match &st.view {
        View::Message(_, lines) => {
            let cy = H / 2.0 - 20.0;
            ui.font.sized(2.0).draw_centered(cr, G_LOCK, W / 2.0, cy - 40.0, p.surface2);
            for (i, l) in lines.iter().enumerate() {
                let f = if i == 0 { &ui.bold } else { &ui.mono };
                let (lw, _) = f.measure(cr, l);
                f.draw(cr, l, (W - lw) / 2.0, cy + i as f64 * 24.0, if i == 0 { p.subtext1 } else { p.text });
            }
            footer.push("q close".into());
        }
        View::Setup { email, server, field } => {
            ui.small.draw(cr, "Your Bitwarden email", PAD + 2.0, 138.0, p.subtext1);
            text_field(cr, ui, 150.0, G_EMAIL, email, "you@example.com", *field == 0)?;
            ui.small.draw(cr, "Server (leave empty for bitwarden.com)", PAD + 2.0, 200.0, p.subtext1);
            text_field(cr, ui, 212.0, G_SERVER, server, "https://vault.example.com", *field == 1)?;
            let lines = [
                "Next, the Dusk prompt asks for your master password (and a",
                "two-step code if you use one). rbw keeps the vault encrypted",
                "on this computer and locks it with the screen.",
            ];
            for (i, l) in lines.iter().enumerate() {
                ui.small.draw(cr, l, PAD + 2.0, 284.0 + i as f64 * 17.0, p.overlay1);
            }
            footer.push("Tab next field · ⏎ log in · Ctrl+U clear · Esc close".into());
        }
        View::List => {
            // ---- search field
            let edge = if st.searching { p.accent } else { p.surface1 };
            fill_rounded(cr, PAD, SEARCH_Y, W - PAD * 2.0, SEARCH_H, SEARCH_H / 2.0, p.mantle);
            x::set(cr, edge);
            cr.set_line_width(if st.searching { 1.5 } else { 1.0 });
            x::rounded(cr, PAD + 0.75, SEARCH_Y + 0.75, W - PAD * 2.0 - 1.5, SEARCH_H - 1.5, SEARCH_H / 2.0 - 0.75);
            cr.stroke()?;
            let cy = SEARCH_Y + SEARCH_H / 2.0;
            ui.glyph.draw_centered(cr, G_SEARCH, PAD + 20.0, cy, if st.searching { p.accent } else { p.overlay1 });
            let tx = PAD + 38.0;
            if st.query.is_empty() {
                ui.font.draw(cr, if st.searching { "Type to search" } else { "Search  /" }, tx, cy, p.overlay0);
                if st.searching {
                    fill_rounded(cr, tx - 2.0, cy - 9.0, 2.0, 18.0, 1.0, p.accent);
                }
            } else {
                let w = ui.font.draw_clipped(cr, &st.query, tx, cy, W - tx - PAD - 20.0, p.text);
                if st.searching {
                    fill_rounded(cr, tx + w + 1.0, cy - 9.0, 2.0, 18.0, 1.0, p.accent);
                }
            }

            // ---- the logins
            let shown = st.shown();
            if shown.is_empty() {
                let (t, s) = if st.all.is_empty() { ("No logins yet", "Add them with the Bitwarden browser extension or app.".to_string()) } else { ("No matches", format!("Nothing has “{}” in its name, username or folder.", st.query.trim())) };
                let (tw, _) = ui.bold.measure(cr, t);
                ui.bold.draw(cr, t, (W - tw) / 2.0, LIST_Y + 60.0, p.subtext1);
                let (sw, _) = ui.small.measure(cr, &s);
                ui.small.draw(cr, &s, (W - sw) / 2.0, LIST_Y + 82.0, p.overlay1);
            }
            for (row, (i, e)) in shown.iter().enumerate().skip(st.top).take(visible()).enumerate() {
                let y = LIST_Y + row as f64 * ROW;
                let (sel, hot) = (i == st.sel, st.hover == Some(i));
                if sel || hot {
                    fill_rounded(cr, PAD - 4.0, y + 2.0, W - PAD * 2.0 + 8.0, ROW - 4.0, 10.0, if sel { p.surface0 } else { p.surface0.mix(p.base, 0.5) });
                }
                if sel {
                    x::set(cr, p.accent.mix(p.base, 0.3));
                    cr.set_line_width(1.5);
                    x::rounded(cr, PAD - 3.25, y + 2.75, W - PAD * 2.0 + 6.5, ROW - 5.5, 10.0);
                    cr.stroke()?;
                }
                let c = colour_for(p, &e.name);
                let (icx, icy) = (PAD + 16.0, y + ROW / 2.0);
                x::set(cr, c.mix(p.base, if sel { 0.78 } else { 0.85 }));
                cr.arc(icx, icy, 15.0, 0.0, std::f64::consts::TAU);
                cr.fill()?;
                let initial: String = e.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
                ui.bold.draw_centered(cr, &initial, icx, icy, c);
                let tx = PAD + 42.0;
                ui.bold.draw_clipped(cr, &e.name, tx, icy - 8.0, W - tx - PAD - 24.0, p.text);
                let sub = match (e.user.is_empty(), e.folder.is_empty()) {
                    (false, false) => format!("{} · {}", e.user, e.folder),
                    (false, true) => e.user.clone(),
                    (true, false) => e.folder.clone(),
                    (true, true) => "No username".into(),
                };
                ui.small.draw_clipped(cr, &sub, tx, icy + 9.0, W - tx - PAD - 24.0, p.overlay1);
                if sel || hot {
                    ui.font.draw_centered(cr, G_MORE, W - PAD - 6.0, icy, p.overlay1);
                }
            }
            if shown.len() > visible() {
                let track = visible() as f64 * ROW;
                let bh = (track * visible() as f64 / shown.len() as f64).max(20.0);
                let by = LIST_Y + (track - bh) * st.top as f64 / (shown.len() - visible()) as f64;
                fill_rounded(cr, W - 7.0, by, 3.0, bh, 1.5, p.surface2);
            }
            if st.searching {
                footer.push("type to search · ⏎ copy password · ↑ ↓ move · Esc stop".into());
            } else {
                footer.push("⏎ copy password · u user · t 2FA code · a type it · o details".into());
                footer.push("/ search · j k move · r sync · L lock · q close".into());
            }
        }
        View::Details(full, row, reveal) => {
            for (i, f) in fields(full).iter().enumerate() {
                let y = LIST_Y - 40.0 + i as f64 * ROW;
                let on = i == *row;
                fill_rounded(cr, PAD - 4.0, y + 2.0, W - PAD * 2.0 + 8.0, ROW - 4.0, 10.0, if on { p.surface0 } else { p.mantle });
                let (g, label, value, c) = match f {
                    Field::User => (G_USER, "Username", if full.user.is_empty() { "—".into() } else { full.user.clone() }, p.blue),
                    Field::Password => (G_LOCK, "Password", if *reveal { full.password.clone() } else { "•".repeat(full.password.chars().count().clamp(8, 16)) }, p.mauve),
                    Field::Code => (G_CODE, "Two-step code", format!("⏎ copies it · {} s left in this code", code_left()), p.green),
                    Field::Web => (G_WEB, "Website", full.uris[0].clone(), p.sky),
                    Field::Notes => (G_NOTE, "Notes", full.notes.lines().next().unwrap_or("").to_string(), p.peach),
                };
                let (icx, icy) = (PAD + 16.0, y + ROW / 2.0);
                x::set(cr, c.mix(p.base, if on { 0.78 } else { 0.85 }));
                cr.arc(icx, icy, 15.0, 0.0, std::f64::consts::TAU);
                cr.fill()?;
                ui.glyph.draw_centered(cr, g, icx, icy, c);
                let tx = PAD + 42.0;
                ui.small.draw(cr, label, tx, icy - 8.0, p.overlay1);
                let f = if matches!(f, Field::Password) && *reveal { &ui.mono } else { &ui.font };
                f.draw_clipped(cr, &value, tx, icy + 9.0, W - tx - PAD - 10.0, if on { p.text } else { p.subtext1 });
            }
            footer.push("⏎ copy · v show password · a type it · w open website".into());
            footer.push("j k move · u username · t code · h back".into());
        }
    }

    // ---- footer (a note replaces the first line for a moment)
    if let Some((n, err)) = &st.note {
        footer[0] = n.clone();
        let (lw, _) = ui.small.measure(cr, n);
        ui.small.draw(cr, n, (W - lw) / 2.0, H - FOOT + 12.0, if *err { p.red } else { p.peach });
        footer.remove(0);
        for (i, l) in footer.iter().enumerate() {
            let (lw, _) = ui.small.measure(cr, l);
            ui.small.draw(cr, l, (W - lw) / 2.0, H - FOOT + 12.0 + (i + 1) as f64 * 16.0, p.overlay0);
        }
    } else {
        let top = H - FOOT + if footer.len() == 1 { 20.0 } else { 12.0 };
        for (i, l) in footer.iter().enumerate() {
            let (lw, _) = ui.small.measure(cr, l);
            ui.small.draw(cr, l, (W - lw) / 2.0, top + i as f64 * 16.0, p.overlay0);
        }
    }
    Ok(())
}

fn text_field(cr: &cairo::Context, ui: &Ui, y: f64, glyph: &str, value: &str, placeholder: &str, active: bool) -> Res<()> {
    let p = &ui.p;
    let h = 40.0;
    fill_rounded(cr, PAD, y, W - PAD * 2.0, h, h / 2.0, p.mantle);
    x::set(cr, if active { p.accent } else { p.surface1 });
    cr.set_line_width(if active { 1.5 } else { 1.0 });
    x::rounded(cr, PAD + 0.75, y + 0.75, W - PAD * 2.0 - 1.5, h - 1.5, h / 2.0 - 0.75);
    cr.stroke()?;
    let cy = y + h / 2.0;
    ui.glyph.draw_centered(cr, glyph, PAD + 20.0, cy, if active { p.accent } else { p.overlay1 });
    let tx = PAD + 40.0;
    let w = if value.is_empty() {
        ui.font.draw(cr, placeholder, tx, cy, p.overlay0);
        0.0
    } else {
        ui.font.draw_clipped(cr, value, tx, cy, W - tx - PAD - 20.0, p.text)
    };
    if active {
        fill_rounded(cr, tx + w + 1.0, cy - 9.0, 2.0, 18.0, 1.0, p.accent);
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
        let f = Full { user: "u".into(), password: "p".into(), totp: true, uris: vec!["https://x".into()], notes: String::new() };
        assert!(fields(&f) == vec![Field::User, Field::Password, Field::Code, Field::Web]);
        let mut s = String::from("secret");
        wipe(&mut s);
        assert!(s.is_empty());
        assert!(code_left() >= 1 && code_left() <= 30);
    }
}
