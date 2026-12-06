//! Packages: search the official repos and the AUR, install, uninstall, and follow what's
//! installing in the background (`dusk-pkg` does the work; closing this popup doesn't stop it).
//!
//!   Tab / 1 2 3   Search · Installed · Activity
//!   Search:     type to search (/ or i to type again, Esc to stop typing), j k move, ⏎ details
//!   Installed:  / filter, j k move, ⏎ details, x x uninstall
//!   Details:    ⏎ install (AUR: read the PKGBUILD, ⏎ again), x x uninstall, j k scroll, h back
//!   Activity:   x x stop the job (while downloading or building), l its log, ⏎ an old job's log
//!   q / Esc     close (jobs keep going)

use crate::{place, Args};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use dusk_pkg::Job;
use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

const W: f64 = 540.0;
const H: f64 = 580.0;
const PAD: f64 = 16.0;
const HEAD: f64 = 44.0;
const TABS_Y: f64 = 76.0;
const FIELD_Y: f64 = 112.0;
const FIELD_H: f64 = 36.0;
const LIST_Y: f64 = 158.0;
const ROW: f64 = 46.0;
const FOOT: f64 = 30.0;

const G_PKG: &str = "\u{f03d7}";
const G_AUR: &str = "\u{f08c7}";
const G_SEARCH: &str = "\u{f0349}";
const G_CHECK: &str = "\u{f012c}";
const G_CROSS: &str = "\u{f0156}";
const G_STOP: &str = "\u{f04db}";
const G_WARN: &str = "\u{f0026}";

/// Packages Dusk (and the system) can't do without: never uninstalled from here.
const PROTECTED: &[&str] = &[
    "base", "base-devel", "linux", "linux-lts", "linux-zen", "linux-firmware", "linux-headers", "systemd", "pacman", "sudo", "glibc", "bash", "coreutils", "filesystem", "dbus", "polkit", "grub",
    "efibootmgr", "intel-ucode", "amd-ucode", "mesa", "xorg-server", "xorg-xinit", "i3-wm", "i3lock", "xss-lock", "kitty", "picom", "networkmanager", "pipewire", "pipewire-pulse", "wireplumber",
    "greetd", "git", "curl", "cairo", "pango", "pam", "xclip", "udisks2", "libnotify", "xdg-utils", "playerctl", "brightnessctl", "ttf-jetbrains-mono-nerd", "terminus-font", "yay-bin", "yay",
    "pacman-contrib", "rbw",
];

#[derive(Clone, Debug, PartialEq)]
struct Hit {
    name: String,
    version: String,
    desc: String,
    /// "extra", "core", … or "aur"
    repo: String,
    installed: bool,
    votes: u64,
    popularity: f64,
    out_of_date: bool,
    orphan: bool,
}

impl Hit {
    fn aur(&self) -> bool {
        self.repo == "aur"
    }
}

/// What the details view shows.
#[derive(Default)]
struct Info {
    facts: Vec<(String, String)>,
    /// The AUR build script, for reading before installing.
    pkgbuild: Option<String>,
    /// What uninstalling takes with it.
    removes: Option<Vec<String>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Search,
    Installed,
    Activity,
}

enum Msg {
    X(Event),
    Results(u64, Vec<Hit>),
    Info(String, Info),
    Tick,
}

struct St {
    tab: Tab,
    query: String,
    typing: bool,
    gen: u64,
    searching: bool,
    hits: Vec<Hit>,
    installed: Vec<Hit>,
    names: HashSet<String>,
    sel: usize,
    top: usize,
    hover: Option<usize>,
    /// Details of this package (index into the list shown).
    details: Option<Hit>,
    info: Option<Info>,
    scroll: usize,
    /// x / ⏎ pressed once: the next one does it.
    armed: Option<&'static str>,
    note: Option<(String, bool)>,
    job: Option<Job>,
    queue: Vec<Job>,
    history: Vec<Job>,
    updates: usize,
    hist_sel: usize,
}

fn sh(prog: &str, args: &[&str]) -> String {
    Command::new(prog).args(args).stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// pacman -Ss takes a regular expression; search for the words as typed.
fn regex_escape(s: &str) -> String {
    s.chars().flat_map(|c| if "\\^$.|?*+()[]{}".contains(c) { vec!['\\', c] } else { vec![c] }).collect()
}

fn url_escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// "extra/htop 3.5.3-1 [installed]\n    Interactive process viewer"
fn parse_ss(text: &str, names: &HashSet<String>) -> Vec<Hit> {
    let mut out = vec![];
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        if l.starts_with(' ') {
            continue;
        }
        let mut f = l.split_whitespace();
        let (Some(full), Some(ver)) = (f.next(), f.next()) else { continue };
        let (repo, name) = full.split_once('/').unwrap_or(("", full));
        let desc = lines.next_if(|n| n.starts_with(' ')).map(|d| d.trim().to_string()).unwrap_or_default();
        out.push(Hit { name: name.into(), version: ver.into(), desc, repo: repo.into(), installed: names.contains(name), votes: 0, popularity: 0.0, out_of_date: false, orphan: false });
    }
    out
}

fn search(q: &str, names: &HashSet<String>) -> Vec<Hit> {
    let q = q.trim();
    if q.len() < 2 {
        return vec![];
    }
    let words: Vec<String> = q.split_whitespace().map(regex_escape).collect();
    let mut args = vec!["-Ss", "--"];
    args.extend(words.iter().map(String::as_str));
    let mut official = parse_ss(&sh("pacman", &args), names);
    let ql = q.to_lowercase();
    let rank = |h: &Hit| -> u8 {
        let n = h.name.to_lowercase();
        if n == ql {
            0
        } else if n.starts_with(&ql) {
            1
        } else if n.contains(&ql) {
            2
        } else {
            3
        }
    };
    official.sort_by_key(|h| (rank(h), h.name.len()));
    official.truncate(60);
    // the AUR's own search (name and description), most popular first
    let mut aur: Vec<Hit> = vec![];
    let url = format!("https://aur.archlinux.org/rpc/v5/search/{}?by=name-desc", url_escape(q.split_whitespace().next().unwrap_or(q)));
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&sh("curl", &["-sf", "--max-time", "8", &url])) {
        for r in v.get("results").and_then(|r| r.as_array()).into_iter().flatten() {
            let s = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let name = s("Name");
            // every word must be in the name or description
            let hay = format!("{} {}", name, s("Description")).to_lowercase();
            if !q.to_lowercase().split_whitespace().all(|w| hay.contains(w)) || official.iter().any(|o| o.name == name) {
                continue;
            }
            aur.push(Hit {
                installed: names.contains(&name),
                name,
                version: s("Version"),
                desc: s("Description"),
                repo: "aur".into(),
                votes: r.get("NumVotes").and_then(|x| x.as_u64()).unwrap_or(0),
                popularity: r.get("Popularity").and_then(|x| x.as_f64()).unwrap_or(0.0),
                out_of_date: r.get("OutOfDate").is_some_and(|x| !x.is_null()),
                orphan: r.get("Maintainer").is_none_or(|x| x.is_null()),
            });
        }
    }
    aur.sort_by(|a, b| rank(a).min(1).cmp(&rank(b).min(1)).then(b.popularity.partial_cmp(&a.popularity).unwrap_or(std::cmp::Ordering::Equal)));
    aur.truncate(40);
    official.extend(aur);
    official
}

/// The packages you installed yourself (not the ones pulled in as dependencies).
fn installed_list() -> (Vec<Hit>, HashSet<String>) {
    let names: HashSet<String> = sh("pacman", &["-Qq"]).lines().map(String::from).collect();
    let foreign: HashSet<String> = sh("pacman", &["-Qqm"]).lines().map(String::from).collect();
    let v = sh("pacman", &["-Qe"])
        .lines()
        .filter_map(|l| {
            let (n, ver) = l.split_once(' ')?;
            Some(Hit { name: n.into(), version: ver.into(), desc: String::new(), repo: if foreign.contains(n) { "aur".into() } else { "local".into() }, installed: true, votes: 0, popularity: 0.0, out_of_date: false, orphan: false })
        })
        .collect();
    (v, names)
}

/// "Key : value" fields of pacman -Si / -Qi.
fn fields(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for l in text.lines() {
        if let Some((k, v)) = l.split_once(" : ") {
            out.push((k.trim().to_string(), v.trim().to_string()));
        } else if let Some(last) = out.last_mut() {
            last.1 += &format!(" {}", l.trim());
        }
    }
    out
}

fn load_info(h: &Hit) -> Info {
    let mut info = Info::default();
    let pick = |f: &[(String, String)], keys: &[&str]| -> Vec<(String, String)> { keys.iter().filter_map(|k| f.iter().find(|(a, _)| a == k).cloned()).filter(|(_, v)| v != "None").collect() };
    if h.aur() && !h.installed {
        let url = format!("https://aur.archlinux.org/rpc/v5/info?arg[]={}", url_escape(&h.name));
        if let Some(r) = serde_json::from_str::<serde_json::Value>(&sh("curl", &["-sf", "--max-time", "8", &url])).ok().and_then(|v| v.get("results")?.get(0).cloned()) {
            let s = |k: &str| r.get(k).map(|x| if let Some(a) = x.as_array() { a.iter().filter_map(|y| y.as_str()).collect::<Vec<_>>().join("  ") } else { x.as_str().map(String::from).unwrap_or_else(|| x.to_string()) }).unwrap_or_default();
            let when = r.get("LastModified").and_then(|x| x.as_i64()).and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
            info.facts = vec![
                ("Votes".into(), format!("{} · popularity {:.2}", h.votes, h.popularity)),
                ("Maintainer".into(), if h.orphan { "nobody (orphaned)".into() } else { s("Maintainer") }),
                ("Updated".into(), if h.out_of_date { format!("{when} · flagged out of date") } else { when }),
                ("Website".into(), s("URL")),
                ("Depends on".into(), s("Depends")),
                ("Builds with".into(), s("MakeDepends")),
            ]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .collect();
        }
        let pb = sh("curl", &["-sf", "--max-time", "8", &format!("https://aur.archlinux.org/cgit/aur.git/plain/PKGBUILD?h={}", url_escape(&h.name))]);
        info.pkgbuild = Some(if pb.trim().is_empty() { "(couldn't fetch the PKGBUILD)".into() } else { pb });
    } else if h.installed {
        let f = fields(&sh("pacman", &["-Qi", "--", &h.name]));
        info.facts = pick(&f, &["Description", "Installed Size", "Install Date", "URL", "Required By", "Depends On"]);
    } else {
        let f = fields(&sh("pacman", &["-Si", "--", &h.name]));
        info.facts = pick(&f, &["Description", "Download Size", "Installed Size", "URL", "Depends On"]);
    }
    if h.installed {
        // what uninstalling takes along (dependencies only it needed)
        let list = sh("pacman", &["-Rsp", "--print-format", "%n", "--", &h.name]);
        info.removes = Some(list.lines().map(String::from).filter(|l| !l.is_empty()).collect());
    }
    for (k, v) in &mut info.facts {
        *k = match k.as_str() {
            "Required By" => "Needed by".into(),
            "Depends On" => "Depends on".into(),
            "URL" => "Website".into(),
            k => k.to_string(),
        };
        let _ = v;
    }
    info
}

fn list(st: &St) -> Vec<&Hit> {
    match st.tab {
        Tab::Search => st.hits.iter().collect(),
        Tab::Installed => st.installed.iter().filter(|h| st.query.trim().is_empty() || h.name.to_lowercase().contains(&st.query.trim().to_lowercase())).collect(),
        Tab::Activity => vec![],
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

fn refresh_jobs(st: &mut St) {
    st.job = dusk_pkg::current();
    st.queue = dusk_pkg::queue();
    st.history = dusk_pkg::history();
}

fn show_log(id: u64) {
    let term = Config::load().terminal;
    let _ = Command::new(term).arg("-e").arg("less").arg("+G").arg(dusk_pkg::log_path(id)).spawn();
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let p = cfg.palette();
    let ui = Ui { font: Font::new(&cfg.font), bold: Font::new(&cfg.font).bold(), small: Font::new(&cfg.font).sized(0.88), icon: Font::new(&cfg.font).sized(1.4), mono: Font::new(&format!("{} {}", cfg.font_parts().0, (cfg.font_parts().1 * 0.9).round())) };
    let (installed, names) = installed_list();
    let mut st = St {
        tab: Tab::Search,
        query: String::new(),
        typing: true,
        gen: 0,
        searching: false,
        hits: vec![],
        installed,
        names,
        sel: 0,
        top: 0,
        hover: None,
        details: None,
        info: None,
        scroll: 0,
        armed: None,
        note: None,
        job: None,
        queue: vec![],
        history: vec![],
        updates: dusk_core::updates::load().map(|r| r.pkgs.len()).unwrap_or(0),
        hist_sel: 0,
    };
    refresh_jobs(&mut st);
    // something's installing: start on what it's doing
    if st.job.is_some() || !st.queue.is_empty() || args.mode.as_deref() == Some("activity") {
        st.tab = Tab::Activity;
        st.typing = false;
    }

    let rect = place(&xc, args, W as u16, H as u16);
    let xc = Arc::new(xc);
    let (win, gc) = xc.popup(rect, "dusk packages")?;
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
    let draw = |st: &St| -> Res<()> {
        let surf = x::new_surface(W as u16, H as u16);
        {
            let cr = cairo::Context::new(&surf)?;
            paint(&cr, &ui, &p, st)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    draw(&st)?;
    // a job's question popup needs the keyboard and pointer: let go while it's up
    let mut yielded = false;
    loop {
        // a job's question, or the password prompt: they need the keyboard and pointer
        let asking = st.job.as_ref().is_some_and(|j| j.question.is_some()) || dusk_core::sys::prompt_waiting();
        if asking && !yielded {
            let _ = xc.ungrab();
            yielded = true;
        } else if !asking && yielded && xc.try_grab(win).unwrap_or(false) {
            yielded = false;
        }
        let msg = match rx.recv_timeout(Duration::from_millis(if asking { 150 } else { 400 })) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => Msg::Tick,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match msg {
            Msg::Tick => {
                let before = (st.job.clone(), st.queue.len(), st.history.len());
                refresh_jobs(&mut st);
                // something finished: the installed list changed
                if st.history.len() != before.2 {
                    let (i, n) = installed_list();
                    st.installed = i;
                    st.names = n;
                    for h in &mut st.hits {
                        h.installed = st.names.contains(&h.name);
                    }
                }
                if (st.job.clone(), st.queue.len(), st.history.len()) == before && !st.searching {
                    continue;
                }
            }
            Msg::Results(g, hits) => {
                if g == st.gen {
                    st.hits = hits;
                    st.searching = false;
                    st.sel = 0;
                    st.top = 0;
                }
            }
            Msg::Info(name, info) => {
                if st.details.as_ref().is_some_and(|d| d.name == name) {
                    st.info = Some(info);
                }
            }
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let (k, ctrl) = keymap.lookup(e.detail, e.state);
                if key(&mut st, k, ctrl, &tx) {
                    break;
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes (jobs keep going)
                }
                click(&mut st, x, y, e.detail, &tx);
            }
            Msg::X(Event::MotionNotify(e)) => {
                let y = e.event_y as f64;
                let h = (st.details.is_none() && st.tab != Tab::Activity && (LIST_Y..H - FOOT).contains(&y)).then(|| st.top + ((y - LIST_Y) / ROW) as usize);
                if h == st.hover {
                    continue;
                }
                st.hover = h;
            }
            Msg::X(_) => continue,
        }
        draw(&st)?;
    }
    let _ = xc.conn.destroy_window(win);
    let _ = xc.conn.flush();
    Ok(())
}

fn start_search(st: &mut St, tx: &Sender<Msg>) {
    st.gen += 1;
    let (g, q, names, tx) = (st.gen, st.query.clone(), st.names.clone(), tx.clone());
    if q.trim().len() < 2 {
        st.hits.clear();
        st.searching = false;
        return;
    }
    st.searching = true;
    std::thread::spawn(move || {
        // wait for a pause in the typing
        std::thread::sleep(Duration::from_millis(300));
        let _ = tx.send(Msg::Results(g, search(&q, &names)));
    });
}

fn open_details(st: &mut St, h: Hit, tx: &Sender<Msg>) {
    st.details = Some(h.clone());
    st.info = None;
    st.scroll = 0;
    st.armed = None;
    let tx = tx.clone();
    std::thread::spawn(move || {
        let info = load_info(&h);
        let _ = tx.send(Msg::Info(h.name.clone(), info));
    });
}

/// Install / uninstall from the details view (two presses where it matters).
fn act(st: &mut St, what: &'static str) {
    let Some(h) = st.details.clone() else { return };
    if what == "remove" {
        if !h.installed {
            return;
        }
        let removes = st.info.as_ref().and_then(|i| i.removes.clone()).unwrap_or_else(|| vec![h.name.clone()]);
        if let Some(p) = removes.iter().find(|p| PROTECTED.contains(&p.as_str())) {
            st.note = Some((format!("Dusk needs {p}: it stays installed"), true));
            return;
        }
        if st.armed != Some("remove") {
            st.armed = Some("remove");
            return;
        }
        submit(st, Job::new("remove", vec![h.name.clone()], false));
    } else {
        if h.installed {
            st.note = Some(("It's already installed".into(), false));
            return;
        }
        // AUR: the build script is code from another user: read it, then confirm
        if st.armed != Some("install") {
            st.armed = Some("install");
            return;
        }
        submit(st, Job::new("install", vec![h.name.clone()], h.aur()));
    }
}

fn submit(st: &mut St, j: Job) {
    let title = j.title();
    match dusk_pkg::submit(j) {
        Ok(()) => {
            st.details = None;
            st.armed = None;
            st.tab = Tab::Activity;
            st.typing = false;
            st.note = Some((format!("{title}: it carries on if you close this"), false));
            refresh_jobs(st);
        }
        Err(e) => st.note = Some((format!("Couldn't start: {e}"), true)),
    }
}

/// Keys; true closes the popup.
fn key(st: &mut St, k: Key, ctrl: bool, tx: &Sender<Msg>) -> bool {
    st.note = None;
    if !matches!(k, Key::Char('x') | Key::Enter | Key::Char(' ')) {
        st.armed = None;
    }
    // ---- details
    if st.details.is_some() {
        match k {
            Key::Escape | Key::Left | Key::Char('h' | 'q') | Key::Backspace => st.details = None,
            Key::Char('c' | '[') if ctrl => return true,
            Key::Down | Key::Char('j') => st.scroll += 1,
            Key::Up | Key::Char('k') => st.scroll = st.scroll.saturating_sub(1),
            Key::Char('d') if ctrl => st.scroll += 10,
            Key::Char('u') if ctrl => st.scroll = st.scroll.saturating_sub(10),
            Key::Enter | Key::Char(' ' | 'i') => act(st, "install"),
            Key::Char('x') => act(st, "remove"),
            Key::Char('o' | 'w') => {
                if let Some(u) = st.info.as_ref().and_then(|i| i.facts.iter().find(|(k, _)| k == "Website").map(|(_, v)| v.clone())) {
                    let _ = Command::new("xdg-open").arg(u).spawn();
                }
            }
            _ => {}
        }
        return false;
    }
    // ---- typing in the search / filter field
    if st.typing && st.tab != Tab::Activity {
        match k {
            Key::Escape => st.typing = false,
            Key::Char('c' | '[') if ctrl => st.typing = false,
            Key::Enter | Key::Down => {
                st.typing = false;
                if k == Key::Enter {
                    if let Some(h) = list(st).get(st.sel).map(|h| (*h).clone()) {
                        open_details(st, h, tx);
                    }
                }
            }
            Key::Tab => {
                st.typing = false;
                st.tab = if st.tab == Tab::Search { Tab::Installed } else { Tab::Activity };
            }
            Key::Backspace => {
                st.query.pop();
                if st.tab == Tab::Search {
                    start_search(st, tx);
                }
            }
            Key::Char('u') if ctrl => {
                st.query.clear();
                if st.tab == Tab::Search {
                    start_search(st, tx);
                }
            }
            Key::Char(c) if !ctrl => {
                st.query.push(c);
                st.sel = 0;
                st.top = 0;
                if st.tab == Tab::Search {
                    start_search(st, tx);
                }
            }
            _ => {}
        }
        return false;
    }
    // ---- everywhere
    match k {
        Key::Escape | Key::Char('q') => return true,
        Key::Char('c' | '[') if ctrl => return true,
        Key::Tab => {
            st.tab = match st.tab {
                Tab::Search => Tab::Installed,
                Tab::Installed => Tab::Activity,
                Tab::Activity => Tab::Search,
            };
            st.sel = 0;
            st.top = 0;
            return false;
        }
        Key::Char('1') => {
            st.tab = Tab::Search;
            return false;
        }
        Key::Char('2') => {
            st.tab = Tab::Installed;
            return false;
        }
        Key::Char('3') => {
            st.tab = Tab::Activity;
            return false;
        }
        _ => {}
    }
    // ---- activity
    if st.tab == Tab::Activity {
        match k {
            Key::Char('x') => {
                if let Some(j) = st.job.clone() {
                    if !j.can_stop() {
                        st.note = Some(("Can't stop now: pacman is changing the system".into(), true));
                    } else if st.armed == Some("stop") {
                        dusk_pkg::cancel(j.id);
                        st.armed = None;
                    } else {
                        st.armed = Some("stop");
                    }
                } else if let Some(q) = st.queue.first().cloned() {
                    dusk_pkg::cancel(q.id);
                    refresh_jobs(st);
                }
            }
            Key::Char('l') => {
                if let Some(j) = &st.job {
                    show_log(j.id);
                }
            }
            Key::Down | Key::Char('j') => st.hist_sel = (st.hist_sel + 1).min(st.history.len().saturating_sub(1)),
            Key::Up | Key::Char('k') => st.hist_sel = st.hist_sel.saturating_sub(1),
            Key::Enter => {
                if let Some(h) = st.history.get(st.hist_sel) {
                    show_log(h.id);
                }
            }
            _ => {}
        }
        return false;
    }
    // ---- a list (search results / installed)
    let n = list(st).len();
    let last = n.saturating_sub(1);
    match k {
        Key::Char('/' | 'i' | 'a') => st.typing = true,
        Key::Down | Key::Char('j') => st.sel = (st.sel + 1).min(last),
        Key::Up | Key::Char('k') => st.sel = st.sel.saturating_sub(1),
        Key::Char('d') if ctrl => st.sel = (st.sel + visible()).min(last),
        Key::Char('u') if ctrl => st.sel = st.sel.saturating_sub(visible()),
        Key::Char('g') | Key::Home => st.sel = 0,
        Key::Char('G') | Key::End => st.sel = last,
        Key::Enter | Key::Char('l' | 'o') | Key::Right => {
            if let Some(h) = list(st).get(st.sel).map(|h| (*h).clone()) {
                open_details(st, h, tx);
            }
        }
        Key::Char('x') => {
            if let Some(h) = list(st).get(st.sel).map(|h| (*h).clone()) {
                if h.installed {
                    open_details(st, h, tx);
                    st.armed = None;
                    st.note = Some(("x again to uninstall (see what it takes along below)".into(), false));
                }
            }
        }
        _ => {}
    }
    follow(st);
    false
}

fn click(st: &mut St, x: f64, y: f64, button: u8, tx: &Sender<Msg>) {
    st.note = None;
    // tabs
    if (TABS_Y..TABS_Y + 26.0).contains(&y) && st.details.is_none() {
        let i = ((x - PAD) / 110.0).floor();
        if (0.0..3.0).contains(&i) {
            st.tab = [Tab::Search, Tab::Installed, Tab::Activity][i as usize];
            st.sel = 0;
            st.top = 0;
        }
        return;
    }
    if st.details.is_some() {
        if button == 3 {
            st.details = None;
            return;
        }
        let b = action_button();
        if y >= b.1 && y < b.1 + b.3 && x >= b.0 && x < b.0 + b.2 {
            let installed = st.details.as_ref().is_some_and(|h| h.installed);
            act(st, if installed { "remove" } else { "install" });
        }
        match button {
            4 => st.scroll = st.scroll.saturating_sub(3),
            5 => st.scroll += 3,
            _ => {}
        }
        return;
    }
    if st.tab == Tab::Activity {
        return;
    }
    if (FIELD_Y..FIELD_Y + FIELD_H).contains(&y) {
        st.typing = true;
        return;
    }
    match button {
        4 => st.top = st.top.saturating_sub(2),
        5 => st.top = (st.top + 2).min(list(st).len().saturating_sub(visible())),
        1 | 3 if (LIST_Y..H - FOOT).contains(&y) => {
            let i = st.top + ((y - LIST_Y) / ROW) as usize;
            if let Some(h) = list(st).get(i).map(|h| (*h).clone()) {
                st.sel = i;
                st.typing = false;
                open_details(st, h, tx);
            }
        }
        _ => {}
    }
}

fn action_button() -> (f64, f64, f64, f64) {
    (PAD, H - FOOT - 40.0, W - PAD * 2.0, 34.0)
}

struct Ui {
    font: Font,
    bold: Font,
    small: Font,
    icon: Font,
    mono: Font,
}

fn ago(ms: u64) -> String {
    let s = dusk_pkg::now_ms().saturating_sub(ms) / 1000;
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86400),
    }
}

fn paint(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St) -> Res<()> {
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
    ui.icon.draw_centered(cr, G_PKG, ax, ay, p.crust);
    ui.bold.draw(cr, "Packages", ax + 32.0, ay - 9.0, p.text);
    let sub = match (&st.job, st.updates) {
        (Some(j), _) => format!("{} · {}", j.title(), j.stage_label()),
        (None, 0) => "Official packages and the AUR · installs run in the background".into(),
        (None, n) => format!("{n} updates waiting: installs bring them along"),
    };
    ui.small.draw_clipped(cr, &sub, ax + 32.0, ay + 10.0, W - ax - 32.0 - 90.0, p.overlay1);
    let (kw, _) = ui.small.measure(cr, "Esc");
    let (cw, _) = ui.small.measure(cr, "close");
    let kx = W - PAD - cw - 6.0 - kw - 10.0;
    fill_rounded(cr, kx, ay - 9.0, kw + 10.0, 18.0, 5.0, p.surface0);
    ui.small.draw(cr, "Esc", kx + 5.0, ay, p.subtext1);
    ui.small.draw(cr, "close", kx + kw + 16.0, ay, p.overlay1);

    if let Some(h) = &st.details {
        return paint_details(cr, ui, p, st, h);
    }

    // ---- tabs
    let busy = st.job.is_some() as usize + st.queue.len();
    for (i, (t, label)) in [(Tab::Search, "Search".to_string()), (Tab::Installed, format!("Installed · {}", st.installed.len())), (Tab::Activity, if busy > 0 { format!("Activity · {busy}") } else { "Activity".into() })].iter().enumerate() {
        let x0 = PAD + i as f64 * 110.0;
        let on = st.tab == *t;
        fill_rounded(cr, x0, TABS_Y, 104.0, 26.0, 13.0, if on { p.surface1 } else { p.mantle });
        let (lw, _) = ui.small.measure(cr, label);
        let c = if on { p.text } else if *t == Tab::Activity && busy > 0 { p.accent } else { p.overlay1 };
        (if on { ui.small.bold() } else { ui.small.sized(1.0) }).draw(cr, label, x0 + (104.0 - lw) / 2.0, TABS_Y + 13.0, c);
    }

    let foot: String = match st.tab {
        Tab::Activity => {
            paint_activity(cr, ui, p, st)?;
            match &st.job {
                Some(j) if j.can_stop() => "x x stop · l log · j k old jobs · ⏎ a log · Tab view · q close (it carries on)".into(),
                Some(_) => "l log · j k old jobs · ⏎ a log · Tab view · q close (it carries on)".into(),
                None => "j k · ⏎ the job's log · Tab view · q close".into(),
            }
        }
        tab => {
            // ---- the field
            let edge = if st.typing { p.accent } else { p.surface1 };
            fill_rounded(cr, PAD, FIELD_Y, W - PAD * 2.0, FIELD_H, FIELD_H / 2.0, p.mantle);
            x::set(cr, edge);
            cr.set_line_width(if st.typing { 1.5 } else { 1.0 });
            x::rounded(cr, PAD + 0.75, FIELD_Y + 0.75, W - PAD * 2.0 - 1.5, FIELD_H - 1.5, FIELD_H / 2.0 - 0.75);
            cr.stroke()?;
            let cy = FIELD_Y + FIELD_H / 2.0;
            ui.font.sized(1.15).draw_centered(cr, G_SEARCH, PAD + 20.0, cy, if st.typing { p.accent } else { p.overlay1 });
            let tx0 = PAD + 38.0;
            let w = if st.query.is_empty() {
                ui.font.draw(cr, if tab == Tab::Search { "Search official packages and the AUR" } else { "Filter" }, tx0, cy, p.overlay0);
                0.0
            } else {
                ui.font.draw_clipped(cr, &st.query, tx0, cy, W - tx0 - PAD - 90.0, p.text)
            };
            if st.typing {
                fill_rounded(cr, tx0 + w + 1.0, cy - 9.0, 2.0, 18.0, 1.0, p.accent);
            }
            if st.searching {
                let (sw, _) = ui.small.measure(cr, "searching…");
                ui.small.draw(cr, "searching…", W - PAD - 16.0 - sw, cy, p.overlay1);
            }
            // ---- rows
            let items = list(st);
            if items.is_empty() {
                let (t, s) = match (tab, st.query.trim().len()) {
                    (Tab::Search, 0..=1) => ("Type a name or a word", "e.g. obs, \"video editor\", firefox".to_string()),
                    (Tab::Search, _) if st.searching => ("Searching…", String::new()),
                    (Tab::Search, _) => ("Nothing found", "Try fewer or other words.".to_string()),
                    _ => ("Nothing matches", String::new()),
                };
                let (tw, _) = ui.bold.measure(cr, t);
                ui.bold.draw(cr, t, (W - tw) / 2.0, LIST_Y + 70.0, p.subtext1);
                let (sw, _) = ui.small.measure(cr, &s);
                ui.small.draw(cr, &s, (W - sw) / 2.0, LIST_Y + 92.0, p.overlay1);
            }
            for (row, (i, h)) in items.iter().enumerate().skip(st.top).take(visible()).enumerate() {
                let y = LIST_Y + row as f64 * ROW;
                let (sel, hot) = (i == st.sel && !st.typing, st.hover == Some(i));
                if sel || hot || (i == st.sel && st.typing) {
                    fill_rounded(cr, PAD - 4.0, y + 2.0, W - PAD * 2.0 + 8.0, ROW - 4.0, 10.0, if sel { p.surface0 } else { p.surface0.mix(p.base, 0.5) });
                }
                let cy = y + ROW / 2.0;
                let (g, c) = if h.aur() { (G_AUR, p.mauve) } else { (G_PKG, p.sky) };
                ui.font.sized(1.2).draw_centered(cr, g, PAD + 12.0, cy, c);
                let tx = PAD + 32.0;
                // right side: installed, or the AUR's trust signals
                let (right, rc): (String, Rgb) = if h.installed && tab == Tab::Search {
                    ("installed".into(), p.green)
                } else if h.aur() && tab == Tab::Search {
                    let mut s = format!("▲ {} · {:.1}", h.votes, h.popularity);
                    if h.out_of_date {
                        s += " · out of date";
                    } else if h.orphan {
                        s += " · orphan";
                    }
                    (s, if h.out_of_date || h.orphan { p.peach } else { p.overlay1 })
                } else if h.aur() {
                    ("AUR".into(), p.mauve)
                } else {
                    (String::new(), p.overlay1)
                };
                let (rw, _) = ui.small.measure(cr, &right);
                if !right.is_empty() {
                    if h.installed && tab == Tab::Search {
                        ui.small.draw_centered(cr, G_CHECK, W - PAD - rw - 12.0, cy - 8.0, p.green);
                    }
                    ui.small.draw(cr, &right, W - PAD - rw, cy - 8.0, rc);
                }
                let nw = ui.bold.draw_clipped(cr, &h.name, tx, cy - 8.0, W - tx - PAD - rw - 30.0, p.text);
                ui.small.draw_clipped(cr, &h.version, tx + nw + 8.0, cy - 8.0, (W - tx - PAD - rw - 40.0 - nw).max(0.0), p.overlay0);
                let desc = if h.desc.is_empty() && tab == Tab::Installed { if h.aur() { "from the AUR".to_string() } else { "official".to_string() } } else { h.desc.clone() };
                ui.small.draw_clipped(cr, &desc, tx, cy + 10.0, W - tx - PAD - 10.0, p.overlay1);
            }
            let n = items.len();
            if n > visible() {
                let track = visible() as f64 * ROW;
                let bh = (track * visible() as f64 / n as f64).max(20.0);
                let by = LIST_Y + (track - bh) * st.top as f64 / (n - visible()) as f64;
                fill_rounded(cr, W - 7.0, by, 3.0, bh, 1.5, p.surface2);
            }
            if st.typing {
                "type · ⏎ / ↓ the results · Esc stop typing · Tab next view".into()
            } else if tab == Tab::Installed {
                "j k · ⏎ details · x uninstall · / filter · Tab view · q close".into()
            } else {
                "j k · ⏎ details & install · / search · Tab view · q close".into()
            }
        }
    };
    footer(cr, ui, p, st, &foot);
    Ok(())
}

fn footer(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St, keys: &str) {
    let (line, c) = match &st.note {
        Some((n, err)) => (n.clone(), if *err { p.red } else { p.peach }),
        None => (keys.to_string(), p.overlay0),
    };
    let (lw, _) = ui.small.measure(cr, &line);
    ui.small.draw(cr, &line, ((W - lw) / 2.0).max(PAD), H - FOOT / 2.0 - 4.0, c);
}

fn paint_details(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St, h: &Hit) -> Res<()> {
    let mut y = TABS_Y + 8.0;
    let (g, c) = if h.aur() { (G_AUR, p.mauve) } else { (G_PKG, p.sky) };
    x::set(cr, c.mix(p.base, 0.8));
    cr.arc(PAD + 18.0, y + 18.0, 18.0, 0.0, std::f64::consts::TAU);
    cr.fill()?;
    ui.font.sized(1.3).draw_centered(cr, g, PAD + 18.0, y + 18.0, c);
    let nw = ui.bold.sized(1.15).draw(cr, &h.name, PAD + 46.0, y + 9.0, p.text);
    ui.small.draw(cr, &h.version, PAD + 54.0 + nw, y + 9.0, p.overlay1);
    let src = if h.aur() { "AUR: built on this computer from a user's script".to_string() } else if h.repo == "local" { "installed".into() } else { format!("official · {}", h.repo) };
    ui.small.draw_clipped(cr, &src, PAD + 46.0, y + 28.0, W - PAD * 2.0 - 46.0, if h.aur() { p.peach } else { p.overlay1 });
    y += 50.0;
    let bottom = action_button().1 - 26.0;
    match &st.info {
        None => {
            ui.small.draw(cr, "Reading…", PAD, y + 10.0, p.overlay1);
        }
        Some(info) => {
            // facts, then (AUR) the build script; j k scrolls the whole thing
            let mut lines: Vec<(String, String, bool)> = vec![];
            if !h.desc.is_empty() {
                lines.push((String::new(), h.desc.clone(), false));
            }
            for (k, v) in &info.facts {
                if k == "Description" && !h.desc.is_empty() {
                    continue;
                }
                lines.push((k.clone(), v.clone(), false));
            }
            if let Some(r) = &info.removes {
                let others: Vec<&String> = r.iter().filter(|n| **n != h.name).collect();
                lines.push(("Uninstall removes".into(), if others.is_empty() { h.name.clone() } else { format!("{} and {} only it needed: {}", h.name, others.len(), others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")) }, false));
            }
            if let Some(pb) = &info.pkgbuild {
                lines.push(("".into(), "".into(), false));
                lines.push(("PKGBUILD".into(), "read it: this script runs on your computer".into(), false));
                for l in pb.lines() {
                    lines.push((String::new(), l.to_string(), true));
                }
            }
            let fits = ((bottom - y) / 18.0) as usize;
            let from = st.scroll.min(lines.len().saturating_sub(fits));
            let mut yy = y;
            for (k, v, code) in lines.iter().skip(from).take(fits) {
                if *code {
                    ui.mono.draw_clipped(cr, v, PAD + 8.0, yy + 9.0, W - PAD * 2.0 - 16.0, p.subtext0);
                } else if k.is_empty() {
                    ui.font.draw_clipped(cr, v, PAD, yy + 9.0, W - PAD * 2.0, p.subtext1);
                } else {
                    let kc = if k == "PKGBUILD" { p.peach } else { p.overlay1 };
                    let kw = ui.small.bold().draw(cr, k, PAD, yy + 9.0, kc);
                    let vc = if v.contains("out of date") || v.contains("orphaned") { p.peach } else { p.subtext1 };
                    ui.small.draw_clipped(cr, v, PAD + kw.max(110.0) + 10.0, yy + 9.0, W - PAD * 2.0 - kw.max(110.0) - 10.0, vc);
                }
                yy += 18.0;
            }
            if lines.len() > fits {
                let track = bottom - y;
                let bh = (track * fits as f64 / lines.len() as f64).max(20.0);
                let by = y + (track - bh) * from as f64 / (lines.len() - fits).max(1) as f64;
                fill_rounded(cr, W - 7.0, by, 3.0, bh, 1.5, p.surface2);
            }
        }
    }
    // ---- what installing brings along
    if !h.installed && st.updates > 0 {
        ui.small.draw_clipped(cr, &format!("Also installs the {} waiting updates: Arch installs these together.", st.updates), PAD, bottom + 12.0, W - PAD * 2.0, p.overlay1);
    }
    // ---- the button
    let b = action_button();
    let protected = h.installed && st.info.as_ref().and_then(|i| i.removes.as_ref()).is_some_and(|r| r.iter().any(|n| PROTECTED.contains(&n.as_str())));
    let (label, bg, fg) = match (h.installed, st.armed, h.aur()) {
        (true, _, _) if protected => ("Dusk needs it: it can't be uninstalled here".to_string(), p.surface0, p.overlay1),
        (true, Some("remove"), _) => (format!("Press x again to uninstall {}", h.name), p.red, p.crust),
        (true, _, _) => ("Uninstall  (x)".to_string(), p.surface0, p.red),
        (false, Some("install"), true) => ("Press ⏎ again: build and install from the AUR".to_string(), p.peach, p.crust),
        (false, Some("install"), false) => (format!("Press ⏎ again to install {}", h.name), p.accent, p.crust),
        (false, _, true) => ("Install from the AUR  (⏎, after reading the PKGBUILD)".to_string(), p.accent.mix(p.base, 0.2), p.crust),
        (false, _, false) => ("Install  (⏎)".to_string(), p.accent, p.crust),
    };
    fill_rounded(cr, b.0, b.1, b.2, b.3, 10.0, bg);
    let (lw, _) = ui.bold.measure(cr, &label);
    ui.bold.draw(cr, &label, b.0 + (b.2 - lw) / 2.0, b.1 + b.3 / 2.0, fg);
    footer(cr, ui, p, st, if h.installed { "x x uninstall · j k scroll · w website · h back" } else { "⏎ ⏎ install · j k scroll · w website · h back" });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn bar(cr: &cairo::Context, p: &Palette, x0: f64, y: f64, w: f64, frac: Option<f32>, c: Rgb, tick: u64) {
    fill_rounded(cr, x0, y, w, 6.0, 3.0, p.surface0);
    match frac {
        Some(f) => fill_rounded(cr, x0, y, (w * (f as f64 / 100.0)).clamp(6.0, w), 6.0, 3.0, c),
        // no percent (building): a small block sliding along
        None => {
            let pos = (tick % 40) as f64 / 40.0;
            fill_rounded(cr, x0 + (w - 60.0) * pos, y, 60.0, 6.0, 3.0, c);
        }
    }
}

fn paint_activity(cr: &cairo::Context, ui: &Ui, p: &Palette, st: &St) -> Res<()> {
    let mut y = FIELD_Y;
    let tick = dusk_pkg::now_ms() / 100;
    match &st.job {
        Some(j) => {
            // the card for the job running now
            let h = 128.0;
            fill_rounded(cr, PAD, y, W - PAD * 2.0, h, 14.0, p.mantle);
            let c = if j.question.is_some() { p.peach } else { p.accent };
            ui.bold.draw_clipped(cr, &j.title(), PAD + 16.0, y + 20.0, W - PAD * 2.0 - 140.0, p.text);
            let stage = match j.percent {
                Some(pc) => format!("{} · {:.0} %", j.stage_label(), pc),
                None => j.stage_label(),
            };
            let (sw, _) = ui.small.measure(cr, &stage);
            ui.small.draw(cr, &stage, W - PAD - 16.0 - sw, y + 20.0, c);
            // the steps it goes through
            let steps: Vec<(&str, &str)> = if j.kind == "remove" { vec![("remove", "Remove"), ("hooks", "Finish")] } else if j.aur { vec![("sync", "Lists"), ("download", "Download"), ("build", "Build"), ("install", "Install"), ("hooks", "Finish")] } else { vec![("sync", "Lists"), ("download", "Download"), ("install", "Install"), ("hooks", "Finish")] };
            let order = |s: &str| match s {
                "sync" => 0,
                "download" => 1,
                "source" | "build" => 2,
                "check" | "install" | "remove" => 3,
                "hooks" => 4,
                _ => 0,
            };
            let mut sx = PAD + 16.0;
            for (key, label) in &steps {
                let (done, now) = (order(key) < order(&j.stage), order(key) == order(&j.stage));
                let col = if now { c } else if done { p.green } else { p.overlay0 };
                let g = if done { G_CHECK } else { "•" };
                let gw = ui.small.draw(cr, g, sx, y + 44.0, col);
                let lw = (if now { ui.small.bold() } else { ui.small.sized(1.0) }).draw(cr, label, sx + gw + 4.0, y + 44.0, if now { p.text } else { col });
                sx += gw + lw + 18.0;
            }
            bar(cr, p, PAD + 16.0, y + 62.0, W - PAD * 2.0 - 32.0, j.percent, c, tick);
            let mut line = j.detail.clone();
            if !j.speed.is_empty() && matches!(j.stage.as_str(), "download" | "source") {
                line = format!("{line} · {}", j.speed);
            }
            ui.small.draw_clipped(cr, &line, PAD + 16.0, y + 86.0, W - PAD * 2.0 - 32.0, p.subtext0);
            let msg = if let Some(q) = &j.question {
                (format!("Waiting for your answer: {q}"), p.peach)
            } else if !j.note.is_empty() {
                (j.note.clone(), p.peach)
            } else if st.armed == Some("stop") {
                ("Press x again to stop it (nothing has changed yet)".to_string(), p.red)
            } else {
                (format!("Started {} · keeps going if you close this", ago(j.started)), p.overlay1)
            };
            ui.small.draw_clipped(cr, &msg.0, PAD + 16.0, y + 108.0, W - PAD * 2.0 - 32.0, msg.1);
            y += h + 12.0;
        }
        None => {
            fill_rounded(cr, PAD, y, W - PAD * 2.0, 52.0, 14.0, p.mantle);
            ui.small.draw(cr, "Nothing installing right now.", PAD + 16.0, y + 26.0, p.overlay1);
            y += 64.0;
        }
    }
    // ---- waiting
    if !st.queue.is_empty() {
        ui.small.bold().draw(cr, "WAITING", PAD + 2.0, y + 8.0, p.overlay1);
        y += 20.0;
        for q in &st.queue {
            ui.font.draw_clipped(cr, &q.title(), PAD + 22.0, y + 12.0, W - PAD * 2.0 - 30.0, p.subtext1);
            ui.small.draw(cr, "•", PAD + 8.0, y + 12.0, p.overlay0);
            y += 26.0;
        }
        y += 6.0;
    }
    // ---- earlier
    if !st.history.is_empty() {
        ui.small.bold().draw(cr, "EARLIER", PAD + 2.0, y + 8.0, p.overlay1);
        y += 20.0;
        for (i, h) in st.history.iter().enumerate() {
            if y + 28.0 > H - FOOT - 4.0 {
                break;
            }
            if i == st.hist_sel {
                fill_rounded(cr, PAD - 4.0, y, W - PAD * 2.0 + 8.0, 28.0, 8.0, p.surface0);
            }
            let (g, c) = match h.state.as_str() {
                "done" => (G_CHECK, p.green),
                "cancelled" => (G_STOP, p.overlay1),
                _ => (G_CROSS, p.red),
            };
            ui.small.draw_centered(cr, g, PAD + 10.0, y + 14.0, c);
            let when = ago(if h.ended > 0 { h.ended } else { h.id });
            let (ww, _) = ui.small.measure(cr, &when);
            ui.small.draw(cr, &when, W - PAD - ww, y + 14.0, p.overlay0);
            let what = match (&h.error, h.state.as_str()) {
                (Some(e), "failed") => format!("{}: {e}", h.title().replacen("Installing", "Couldn't install", 1).replacen("Removing", "Couldn't remove", 1)),
                (_, "cancelled") => format!("{} (stopped)", h.title().replacen("Installing", "Install", 1)),
                _ => h.title(),
            };
            ui.font.draw_clipped(cr, &what, PAD + 26.0, y + 14.0, W - PAD * 2.0 - 40.0 - ww, if h.state == "failed" { p.red.mix(p.text, 0.3) } else { p.subtext1 });
            y += 30.0;
        }
    }
    if st.queue.is_empty() && st.history.is_empty() && st.job.is_none() {
        ui.small.draw(cr, &format!("{G_WARN}  Installs and removals you start show up here."), PAD + 4.0, y + 10.0, p.overlay1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_output() {
        let names: HashSet<String> = ["htop".to_string()].into();
        let h = parse_ss("extra/htop 3.5.3-1 [installed]\n    Interactive process viewer\nextra/btop 1.4.8-1\n    Resource monitor\n", &names);
        assert_eq!(h.len(), 2);
        assert!(h[0].installed && !h[1].installed);
        assert_eq!(h[1].desc, "Resource monitor");
        assert_eq!(regex_escape("c++"), "c\\+\\+");
        assert_eq!(url_escape("obs studio"), "obs%20studio");
        let f = fields("Name            : htop\nDepends On      : libcap  ncurses\n                  libnl\n");
        assert_eq!(f[1].1, "libcap  ncurses libnl");
        assert!(PROTECTED.contains(&"i3-wm"));
    }
}
