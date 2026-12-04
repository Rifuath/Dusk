//! dusk-greet — a small login screen for greetd, drawn on the text console: the date, a block
//! clock, a greeting with your name and a password field, centred like the lock screen.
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
/// Boot messages (`[ OK ] Finished …`) can still land on the console after we start;
/// redraw every couple of seconds for this long, then only on the minute and on keys.
const SETTLE: Duration = Duration::from_secs(90);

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
    clock_fmt: String,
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
                C::Dim => Color::DarkCyan,
                C::Text => Color::Grey,
            };
        }
        let p = &self.pal;
        let r = match c {
            C::Bg => p.crust,
            C::Field => p.surface0,
            C::Text => p.text,
            C::Dim => p.overlay1,
            C::Accent => p.accent,
            C::Red => p.red,
            C::Green => p.green,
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
            (0, p.crust),
            (1, p.red),
            (2, p.green),
            (3, p.surface0),
            (4, p.accent),
            (5, p.base),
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
        clock_fmt: cfg.bar.clock_format.clone(),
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

    if paint.vt && !preview {
        // a font sized for the screen (the boot one is usually huge or tiny)
        let font = dusk_core::sys::console_font(dusk_core::sys::screen_width());
        let _ = std::process::Command::new("setfont").arg(font).stderr(std::process::Stdio::null()).status();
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
    let started = std::time::Instant::now();
    loop {
        draw(st, paint)?;
        if preview && std::env::var("DUSK_PREVIEW_ONCE").is_ok() {
            std::thread::sleep(Duration::from_millis(300));
            return Ok(());
        }
        // Wake at the next minute boundary for the clock, otherwise only on keys.
        let now = Local::now();
        let mut wait = Duration::from_millis(((60 - now.second() as u64) * 1000).saturating_sub(now.nanosecond() as u64 / 1_000_000) + 20);
        if started.elapsed() < SETTLE {
            wait = wait.min(Duration::from_secs(2));
        }
        if !event::poll(wait)? {
            continue;
        }
        match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release && handle(st, k, preview) => return Ok(()),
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

/// The time in block digits, 5 rows tall, each block 2 cells wide (cells are twice as tall
/// as wide, so the blocks come out square).
fn big_clock(t: &str) -> Vec<String> {
    let mut rows = vec![String::new(); 5];
    for (i, ch) in t.chars().enumerate() {
        let g = match ch {
            '0'..='9' => &DIGITS[ch as usize - '0' as usize],
            ':' => &DIGITS[10],
            _ => continue,
        };
        for (r, row) in rows.iter_mut().enumerate() {
            if i > 0 {
                row.push_str("  ");
            }
            row.push_str(&g[r].chars().flat_map(|c| [c, c]).collect::<String>());
        }
    }
    rows
}

/// The clock text in your bar's style: ("1:28", Some("AM")) for a 12-hour format.
fn clock_text(fmt: &str, now: chrono::DateTime<Local>) -> (String, Option<String>) {
    if ["%I", "%l", "%-I", "%p", "%r"].iter().any(|c| fmt.contains(c)) {
        (now.format("%-I:%M").to_string(), Some(now.format("%p").to_string()))
    } else {
        (now.format("%H:%M").to_string(), None)
    }
}

/// "Good morning" / "Good afternoon" / "Good evening" / "Welcome back" (at night).
fn greeting(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        18..=23 => "Good evening",
        _ => "Welcome back",
    }
}

/// The screen, everything centred like the lock screen: the date and a block clock, a
/// greeting and your name, the password (and user) field, then a quiet line of keys at the
/// bottom with the session on the left and the machine's name on the right.
fn draw(st: &St, p: &Paint) -> std::io::Result<()> {
    let mut o = stdout();
    let (cols, rows) = terminal::size()?;
    queue!(o, SetAttribute(Attribute::Reset), SetBackgroundColor(p.c(C::Bg)), terminal::Clear(terminal::ClearType::All))?;
    let now = Local::now();

    let at = |o: &mut std::io::Stdout, x: u16, y: u16, fg: C, bg: C, s: &str| -> std::io::Result<()> {
        queue!(o, cursor::MoveTo(x, y), SetForegroundColor(p.c(fg)), SetBackgroundColor(p.c(bg)), Print(s))
    };
    let w = |s: &str| s.chars().count();
    let cx = |n: usize| cols.saturating_sub(n as u16) / 2;

    let (time, ampm) = clock_text(&st.clock_fmt, now);
    let clock = big_clock(&time);
    let editing_user = st.field == Field::User || st.user.is_empty();
    // date, gap, clock (5), gap 3, greeting, name, gap, field(s), gap, message
    let fields = if editing_user { 4 } else { 2 };
    let stack = 1 + 1 + 5 + 3 + 1 + 1 + 1 + fields + 1 + 1;
    let mut y = rows.saturating_sub(stack + 2) / 2;

    let date = now.format("%A, %B %-d").to_string();
    at(&mut o, cx(w(&date)), y, C::Dim, C::Bg, &date)?;
    y += 2;
    let cw = w(&clock[0]);
    let x = cx(cw + ampm.as_ref().map(|a| a.len() + 2).unwrap_or(0));
    for (i, line) in clock.iter().enumerate() {
        at(&mut o, x, y + i as u16, C::Text, C::Bg, line)?;
    }
    if let Some(a) = &ampm {
        at(&mut o, x + cw as u16 + 2, y + 4, C::Dim, C::Bg, a)?;
    }
    y += 5 + 3;

    let hello = greeting(now.hour());
    at(&mut o, cx(w(hello)), y, C::Dim, C::Bg, hello)?;
    y += 1;
    let who = if st.user.is_empty() { "who's there?" } else { st.user.as_str() };
    queue!(o, SetAttribute(Attribute::Bold))?;
    at(&mut o, cx(w(who)), y, if st.user.is_empty() { C::Dim } else { C::Text }, C::Bg, who)?;
    queue!(o, SetAttribute(Attribute::NormalIntensity))?;
    y += 2;

    let fw = 40.min(cols.saturating_sub(4) as usize);
    let fx = cx(fw);
    if editing_user {
        field(&mut o, p, fx, y, fw, "user", &st.user, "username", st.field == Field::User)?;
        y += 2;
    }
    let dots = "•".repeat(st.pass.chars().count());
    field(&mut o, p, fx, y, fw, "pass", &dots, "password", st.field == Field::Pass)?;
    y += 2;

    // what happened (wrong password, shutting down…)
    if !st.msg.is_empty() {
        let c = if st.msg_err { C::Red } else { C::Green };
        let m: String = st.msg.chars().take(cols as usize).collect();
        at(&mut o, cx(w(&m)), y, c, C::Bg, &m)?;
    }

    // ---- bottom line: session (left), keys (middle), host (right)
    let by = rows.saturating_sub(2);
    let sess = st.sessions.get(st.sess).map(|s| s.name.as_str()).unwrap_or("i3");
    let (l, r) = if p.vt { ("<", ">") } else { ("‹", "›") };
    let left = format!("  {l} {sess} {r}");
    at(&mut o, 0, by, C::Accent, C::Bg, &left)?;
    let host = format!("{}  ", st.host);
    at(&mut o, cols.saturating_sub(w(&host) as u16), by, C::Dim, C::Bg, &host)?;
    let room = (cols as usize).saturating_sub(2 * (w(&left).max(w(&host)) + 2));
    let keys = ["Tab user · ←/→ session · F11 shut down · F12 restart", "F11 shut down · F12 restart"];
    if let Some(k) = keys.iter().find(|k| w(k) <= room) {
        at(&mut o, cx(w(k)), by, C::Dim, C::Bg, k)?;
    }
    o.flush()
}

/// One input field, rounded with half blocks:  ▐ pass  value▌             ▌
/// The left cap and label turn accent when it has the focus.
#[allow(clippy::too_many_arguments)]
fn field(o: &mut std::io::Stdout, p: &Paint, x: u16, y: u16, w: usize, label: &str, value: &str, placeholder: &str, active: bool) -> std::io::Result<()> {
    let at = |o: &mut std::io::Stdout, x: u16, fg: C, bg: C, s: &str| -> std::io::Result<()> {
        queue!(o, cursor::MoveTo(x, y), SetForegroundColor(p.c(fg)), SetBackgroundColor(p.c(bg)), Print(s))
    };
    let cap = if active { C::Accent } else { C::Field };
    at(o, x, cap, C::Bg, "▐")?;
    let label = format!(" {label}  ");
    if active {
        queue!(o, SetAttribute(Attribute::Bold))?;
    }
    at(o, x + 1, if active { C::Accent } else { C::Dim }, C::Field, &label)?;
    queue!(o, SetAttribute(Attribute::NormalIntensity))?;
    let vx = x + 1 + label.chars().count() as u16;
    let vw = w.saturating_sub(3 + label.chars().count()); // room for text + cursor
    let shown: String = {
        let v: Vec<char> = value.chars().collect();
        v[v.len().saturating_sub(vw.saturating_sub(1))..].iter().collect()
    };
    let mut used = shown.chars().count();
    at(o, vx, C::Text, C::Field, &shown)?;
    if active {
        at(o, vx + used as u16, C::Accent, C::Field, "▏")?;
        used += 1;
    }
    if value.is_empty() {
        let ph: String = placeholder.chars().take(vw.saturating_sub(used)).collect();
        at(o, vx + used as u16, C::Dim, C::Field, &ph)?;
        used += ph.chars().count();
    }
    at(o, vx + used as u16, C::Text, C::Field, &" ".repeat(vw.saturating_sub(used) + 1))?;
    at(o, x + w as u16 - 1, C::Field, C::Bg, "▌")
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
