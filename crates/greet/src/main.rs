//! dusk-greet — a small login screen for greetd, drawn on the text console.
//!
//! No X server or GPU is started just to log in, so it costs next to nothing.
//! On a real VT it reprograms the 16 console colours to the darker Mocha palette.
//!
//!   dusk-greet            (started by greetd as the `greeter` user)
//!   dusk-greet --preview  (draw in your terminal without logging anyone in)

mod ipc;

use chrono::{Local, Timelike};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Color, Print, SetAttribute, SetBackgroundColor, SetForegroundColor};
use crossterm::{cursor, execute, queue, terminal};
use ipc::{AuthKind, Greetd, Request, Response};
use std::io::{stdout, Write};
use std::time::Duration;

const CACHE: &str = "/var/cache/dusk-greet/last";

#[derive(Clone, Copy, PartialEq)]
enum Field {
    User,
    Pass,
}

struct Session {
    name: String,
    exec: String,
    wayland: bool,
    desktop: String,
}

struct St {
    user: String,
    pass: String,
    field: Field,
    sessions: Vec<Session>,
    sess: usize,
    msg: String,
    msg_err: bool,
    confirm: Option<&'static str>,
    host: String,
}

/// Colour roles. On the Linux VT we remap the 8 base colours, so we can only use those.
#[derive(Clone, Copy)]
enum C {
    Bg,
    Field,
    Text,
    Dim,
    Accent,
    Red,
    Green,
    Border,
}

struct Paint {
    vt: bool,
    pal: dusk_core::Palette,
}

impl Paint {
    fn c(&self, c: C) -> Color {
        if self.vt {
            return match c {
                C::Bg => Color::Black,
                C::Red => Color::DarkRed,
                C::Green => Color::DarkGreen,
                C::Field => Color::DarkYellow,
                C::Accent => Color::DarkBlue,
                C::Border => Color::DarkMagenta,
                C::Dim => Color::DarkCyan,
                C::Text => Color::Grey,
            };
        }
        let p = &self.pal;
        let r = match c {
            C::Bg => p.base,
            C::Field => p.surface0,
            C::Text => p.text,
            C::Dim => p.overlay1,
            C::Accent => p.accent,
            C::Red => p.red,
            C::Green => p.green,
            C::Border => p.surface1,
        };
        Color::Rgb { r: r.0, g: r.1, b: r.2 }
    }

    /// Reprogram the VT palette (ESC ] P n rrggbb). Indices match `c()` above.
    fn setup_vt(&self) {
        if !self.vt {
            return;
        }
        let p = &self.pal;
        let map = [
            (0, p.base),
            (1, p.red),
            (2, p.green),
            (3, p.surface0),
            (4, p.accent),
            (5, p.surface1),
            (6, p.overlay1),
            (7, p.text),
            (8, p.surface2),
            (9, p.red),
            (10, p.green),
            (11, p.yellow),
            (12, p.blue),
            (13, p.pink),
            (14, p.sky),
            (15, p.rosewater),
        ];
        let mut out = stdout();
        for (i, c) in map {
            let _ = write!(out, "\x1b]P{:x}{}", i, &c.to_hex()[1..]);
        }
        let _ = out.flush();
    }
}

fn main() {
    let preview = std::env::args().any(|a| a == "--preview");
    let cfg = dusk_core::Config::load_from("/etc/dusk/config.toml");
    let paint = Paint { vt: on_linux_vt(), pal: cfg.palette() };
    let mut st = St {
        user: std::fs::read_to_string(CACHE).map(|s| s.trim().to_string()).unwrap_or_default(),
        pass: String::new(),
        field: Field::User,
        sessions: sessions(),
        sess: 0,
        msg: String::new(),
        msg_err: false,
        confirm: None,
        host: std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()).unwrap_or_else(|_| "arch".into()),
    };
    if !st.user.is_empty() {
        st.field = Field::Pass;
    }
    if let Ok(last) = std::fs::read_to_string(format!("{CACHE}-session")) {
        if let Some(i) = st.sessions.iter().position(|s| s.name == last.trim()) {
            st.sess = i;
        }
    }

    paint.setup_vt();
    let _ = terminal::enable_raw_mode();
    let _ = execute!(stdout(), terminal::EnterAlternateScreen, cursor::Hide);
    let result = ui(&mut st, &paint, preview);
    let _ = execute!(stdout(), cursor::Show, terminal::LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
    if let Err(e) = result {
        eprintln!("dusk-greet: {e}");
        std::process::exit(1);
    }
}

/// greetd may start us without $TERM, so also look at which tty stdin is.
fn on_linux_vt() -> bool {
    match std::env::var("TERM") {
        Ok(t) if t == "linux" => return true,
        Ok(t) if !t.is_empty() => return false,
        _ => {}
    }
    std::fs::read_link("/proc/self/fd/0")
        .map(|p| {
            let s = p.to_string_lossy().to_string();
            s.starts_with("/dev/tty") && s[8..].chars().all(|c| c.is_ascii_digit()) && s.len() > 8
        })
        .unwrap_or(true)
}

fn ui(st: &mut St, paint: &Paint, preview: bool) -> std::io::Result<()> {
    loop {
        draw(st, paint)?;
        if preview && std::env::var("DUSK_PREVIEW_ONCE").is_ok() {
            std::thread::sleep(Duration::from_millis(300));
            return Ok(());
        }
        // Wake at the next minute boundary for the clock, otherwise only on keys.
        let now = Local::now();
        let wait = Duration::from_millis(((60 - now.second() as u64) * 1000).saturating_sub(now.nanosecond() as u64 / 1_000_000) + 20);
        if !event::poll(wait)? {
            continue;
        }
        match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if handle(st, k, preview) {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}

/// Returns true when the greeter should exit (session started).
fn handle(st: &mut St, k: KeyEvent, preview: bool) -> bool {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    if !matches!(k.code, KeyCode::F(11) | KeyCode::F(12)) {
        st.confirm = None;
    }
    match k.code {
        KeyCode::Esc if preview => return true,
        KeyCode::Tab | KeyCode::Down | KeyCode::Up | KeyCode::BackTab => {
            st.field = if st.field == Field::User { Field::Pass } else { Field::User };
        }
        KeyCode::F(2) => {
            st.field = Field::User;
            st.user.clear();
        }
        KeyCode::Left | KeyCode::F(3) if !st.sessions.is_empty() => {
            st.sess = (st.sess + st.sessions.len() - 1) % st.sessions.len();
        }
        KeyCode::Right | KeyCode::F(4) if !st.sessions.is_empty() => {
            st.sess = (st.sess + 1) % st.sessions.len();
        }
        KeyCode::F(11) => power(st, "poweroff", "shut down", preview),
        KeyCode::F(12) => power(st, "reboot", "reboot", preview),
        KeyCode::Char('u') if ctrl => match st.field {
            Field::User => st.user.clear(),
            Field::Pass => st.pass.clear(),
        },
        KeyCode::Backspace => {
            match st.field {
                Field::User => st.user.pop(),
                Field::Pass => st.pass.pop(),
            };
        }
        KeyCode::Char(c) if !ctrl => match st.field {
            Field::User => st.user.push(c),
            Field::Pass => st.pass.push(c),
        },
        KeyCode::Enter => {
            if st.field == Field::User {
                if !st.user.is_empty() {
                    st.field = Field::Pass;
                }
            } else if preview {
                st.msg = "preview: would log in now".into();
                st.msg_err = false;
            } else {
                return login(st);
            }
        }
        _ => {}
    }
    false
}

fn power(st: &mut St, action: &'static str, verb: &str, preview: bool) {
    if st.confirm == Some(action) {
        if !preview {
            let _ = std::process::Command::new("systemctl").arg(action).status();
        }
        st.msg = format!("{verb}…");
    } else {
        st.confirm = Some(action);
        st.msg = format!("press again to {verb}");
        st.msg_err = true;
    }
}

fn login(st: &mut St) -> bool {
    st.msg = "checking…".into();
    st.msg_err = false;
    let mut g = match Greetd::connect() {
        Ok(g) => g,
        Err(e) => {
            fail(st, &e.to_string());
            return false;
        }
    };
    let mut r = g.send(&Request::CreateSession { username: st.user.clone() });
    loop {
        match r {
            Ok(Response::AuthMessage { auth_message_type, auth_message }) => {
                let resp = match auth_message_type {
                    AuthKind::Secret | AuthKind::Visible => Some(st.pass.clone()),
                    AuthKind::Info | AuthKind::Error => {
                        st.msg = auth_message.trim().to_string();
                        None
                    }
                };
                r = g.send(&Request::PostAuthMessageResponse { response: resp });
            }
            Ok(Response::Success) => break,
            Ok(Response::Error { description, .. }) => {
                let _ = g.send(&Request::CancelSession);
                fail(st, if description.contains("auth") || description.is_empty() { "wrong password" } else { &description });
                return false;
            }
            Err(e) => {
                let _ = g.send(&Request::CancelSession);
                fail(st, &e.to_string());
                return false;
            }
        }
    }
    let (cmd, env) = session_cmd(st.sessions.get(st.sess));
    let _ = std::fs::write(CACHE, &st.user);
    if let Some(s) = st.sessions.get(st.sess) {
        let _ = std::fs::write(format!("{CACHE}-session"), &s.name);
    }
    match g.send(&Request::StartSession { cmd, env }) {
        Ok(Response::Success) => true,
        Ok(Response::Error { description, .. }) => {
            fail(st, &description);
            false
        }
        _ => {
            fail(st, "could not start session");
            false
        }
    }
}

fn fail(st: &mut St, m: &str) {
    st.msg = m.to_string();
    st.msg_err = true;
    st.pass.clear();
    st.field = Field::Pass;
}

/// X sessions go through `startx` + ~/.xinitrc (which reads $DUSK_SESSION),
/// so the usual xinitrc.d scripts (dbus, systemd env) still run.
fn session_cmd(s: Option<&Session>) -> (Vec<String>, Vec<String>) {
    match s {
        Some(s) if s.wayland => (
            s.exec.split_whitespace().map(String::from).collect(),
            vec!["XDG_SESSION_TYPE=wayland".into(), format!("XDG_CURRENT_DESKTOP={}", s.desktop)],
        ),
        Some(s) => (
            vec!["startx".into()],
            vec![
                format!("DUSK_SESSION={}", s.exec),
                "XDG_SESSION_TYPE=x11".into(),
                format!("XDG_CURRENT_DESKTOP={}", s.desktop),
            ],
        ),
        None => (vec!["startx".into()], vec!["XDG_SESSION_TYPE=x11".into()]),
    }
}

fn sessions() -> Vec<Session> {
    let mut out = vec![];
    for (dir, wayland) in [("/usr/share/xsessions", false), ("/usr/share/wayland-sessions", true)] {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            let Ok(t) = std::fs::read_to_string(&p) else { continue };
            let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
            let (Some(name), Some(exec)) = (get("Name="), get("Exec=")) else { continue };
            if name.to_lowercase().contains("with shmlog") {
                continue;
            }
            let desktop = get("DesktopNames=").unwrap_or_else(|| name.clone()).trim_end_matches(';').to_string();
            out.push(Session { name, exec, wayland, desktop });
        }
    }
    // i3 first
    out.sort_by_key(|s| s.exec != "i3");
    if out.is_empty() {
        out.push(Session { name: "i3".into(), exec: "i3".into(), wayland: false, desktop: "i3".into() });
    }
    out
}

// ---------------------------------------------------------------- drawing

const DIGITS: [[&str; 5]; 11] = [
    ["███", "█ █", "█ █", "█ █", "███"],
    [" █ ", "██ ", " █ ", " █ ", "███"],
    ["███", "  █", "███", "█  ", "███"],
    ["███", "  █", "███", "  █", "███"],
    ["█ █", "█ █", "███", "  █", "  █"],
    ["███", "█  ", "███", "  █", "███"],
    ["███", "█  ", "███", "█ █", "███"],
    ["███", "  █", "  █", "  █", "  █"],
    ["███", "█ █", "███", "█ █", "███"],
    ["███", "█ █", "███", "  █", "███"],
    [" ", "█", " ", "█", " "],
];

fn big_clock(t: &str) -> Vec<String> {
    let mut rows = vec![String::new(); 5];
    for (i, ch) in t.chars().enumerate() {
        let g = match ch {
            '0'..='9' => &DIGITS[ch as usize - '0' as usize],
            ':' => &DIGITS[10],
            _ => continue,
        };
        for r in 0..5 {
            if i > 0 {
                rows[r].push(' ');
            }
            // double each block horizontally so digits look square on a terminal
            rows[r].push_str(&g[r].chars().flat_map(|c| [c, c]).collect::<String>());
        }
    }
    rows
}

fn draw(st: &St, p: &Paint) -> std::io::Result<()> {
    let mut o = stdout();
    let (cols, rows) = terminal::size()?;
    queue!(o, SetBackgroundColor(p.c(C::Bg)), terminal::Clear(terminal::ClearType::All))?;
    let now = Local::now();
    let clock = big_clock(&now.format("%H:%M").to_string());
    let bw: u16 = 34; // box width
    let total_h: u16 = 5 + 1 + 1 + 1 + 7 + 1 + 1;
    let top = rows.saturating_sub(total_h) / 2;
    let cx = |w: usize| cols.saturating_sub(w as u16) / 2;

    let at = |o: &mut std::io::Stdout, x: u16, y: u16, fg: C, bg: C, s: &str| -> std::io::Result<()> {
        queue!(o, cursor::MoveTo(x, y), SetForegroundColor(p.c(fg)), SetBackgroundColor(p.c(bg)), Print(s))
    };

    let mut y = top;
    for line in &clock {
        at(&mut o, cx(line.chars().count()), y, C::Accent, C::Bg, line)?;
        y += 1;
    }
    y += 1;
    let date = now.format("%A, %-d %B").to_string();
    at(&mut o, cx(date.chars().count()), y, C::Dim, C::Bg, &date)?;
    y += 2;

    // box
    let x0 = cx(bw as usize);
    let inner = bw as usize - 2;
    at(&mut o, x0, y, C::Border, C::Bg, &format!("┌{}┐", "─".repeat(inner)))?;
    for i in 1..=5 {
        at(&mut o, x0, y + i, C::Border, C::Bg, &format!("│{}│", " ".repeat(inner)))?;
    }
    at(&mut o, x0, y + 6, C::Border, C::Bg, &format!("└{}┘", "─".repeat(inner)))?;

    let field = |o: &mut std::io::Stdout, row: u16, label: &str, value: &str, active: bool| -> std::io::Result<()> {
        let fx = x0 + 2;
        at(o, fx, row, if active { C::Accent } else { C::Dim }, C::Bg, label)?;
        let vx = fx + 6;
        let vw = inner - 9;
        let mut shown: String = value.chars().rev().take(vw - 1).collect::<Vec<_>>().into_iter().rev().collect();
        if active {
            shown.push('▏');
        }
        let pad = vw.saturating_sub(shown.chars().count());
        if active {
            queue!(o, SetAttribute(Attribute::Bold))?;
        }
        at(o, vx, row, C::Text, C::Field, &format!(" {shown}{}", " ".repeat(pad)))?;
        queue!(o, SetAttribute(Attribute::Reset))
    };
    field(&mut o, y + 2, "user", &st.user, st.field == Field::User)?;
    let dots = "•".repeat(st.pass.chars().count());
    field(&mut o, y + 4, "pass", &dots, st.field == Field::Pass)?;
    y += 8;

    let sess = st.sessions.get(st.sess).map(|s| s.name.as_str()).unwrap_or("i3");
    let line = format!("‹ {sess} ›  ·  {}", st.host);
    at(&mut o, cx(line.chars().count()), y, C::Dim, C::Bg, &line)?;
    y += 1;
    if !st.msg.is_empty() {
        let c = if st.msg_err { C::Red } else { C::Green };
        at(&mut o, cx(st.msg.chars().count()), y, c, C::Bg, &st.msg)?;
    }

    let help = "tab switch   ←/→ session   F2 user   F11 off   F12 reboot";
    let help = if (help.len() as u16) < cols { help } else { "F11 off  F12 reboot" };
    at(&mut o, cx(help.chars().count()), rows.saturating_sub(1), C::Border, C::Bg, help)?;
    o.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_width() {
        let r = big_clock("12:34");
        assert_eq!(r.len(), 5);
        assert!(r.iter().all(|l| l.chars().count() == r[0].chars().count()));
    }
    #[test]
    fn x_session_uses_startx() {
        let s = Session { name: "i3".into(), exec: "i3".into(), wayland: false, desktop: "i3".into() };
        let (cmd, env) = session_cmd(Some(&s));
        assert_eq!(cmd, vec!["startx"]);
        assert!(env.contains(&"DUSK_SESSION=i3".to_string()));
    }
}
