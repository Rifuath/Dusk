//! Packages: search the official repos and the AUR, install, uninstall, see what updates are
//! waiting (updates.rs), and follow what's installing in the background (`dusk-pkg` does the
//! work; closing this popup doesn't stop it).
//!
//!   Tab / 1 2 3 4   Search · Installed · Updates (`mod+u` opens here) · Activity
//!   Search:     type to search (/ or i to type again, Esc to stop typing), j k move, ⏎ details
//!   Installed:  / filter, j k move, ⏎ details, x x uninstall
//!   Details:    ⏎ install (AUR: read the PKGBUILD, ⏎ again), x x uninstall, j k scroll, h back
//!   Activity:   the running job's terminal. A yes or no question gets two buttons: y, n or ⏎
//!               answer it. Any other question gets a field (it starts typing by itself); i types
//!               into the terminal at any time, Esc stops typing, Ctrl+C there stops the job. x x stop the job (while downloading or
//!               building), l its log, ⏎ an old job's log, r tries a failed one again
//!   q / Esc     close (jobs keep going); ? lists every key
//!
//! `--text WORDS` opens it searching for them (the launcher does, for an app you don't have).

use crate::{place, updates, Args};
use dusk_core::x::x11rb::connection::Connection as _;
use dusk_core::x::x11rb::protocol::xproto::ConnectionExt as _;
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::ui::{self, BtnKind, FieldState, Kit, RowState, BTN, EDGE, FIELD, FOOT, INSET, ROW, ROW1, TABS, TOP};
use dusk_core::x::{self, fill_rounded, Font, Key, Keymap, Res, Xc};
use dusk_core::{Config, Palette, Rgb};
use dusk_pkg::Job;
use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const W: f64 = 540.0;
pub const H: f64 = 600.0;
const PAD: f64 = EDGE;
const TABS_Y: f64 = TOP;
pub const FIELD_Y: f64 = 120.0;
const LIST_Y: f64 = 168.0;

const G_PKG: &str = "\u{f03d7}";
const G_AUR: &str = "\u{f08c7}";
const G_CROSS: &str = "\u{f0156}";
const G_STOP: &str = "\u{f04db}";

const LIST_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("g/G", "first, last"), ("Ctrl+D", "a page down"), ("Ctrl+U", "a page up"), ("Tab", "next view"), ("1-4", "that view")]),
    ("Package", &[("⏎", "look, then install"), ("x", "uninstall"), ("/", "search")]),
    ("Anywhere", ui::ANYWHERE),
];
const INFO_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "scroll"), ("Ctrl+D", "half a page down"), ("Ctrl+U", "half a page up"), ("h", "back")]),
    ("Package", &[("⏎", "install (twice)"), ("x", "uninstall (twice)"), ("w", "its website")]),
    ("Anywhere", ui::ANYWHERE),
];
const JOB_KEYS: &[ui::Keys] = &[
    ("Move", &[("j/k", "down, up"), ("Tab", "next view"), ("1-4", "that view")]),
    ("Activity", &[("y/n", "answer a yes or no question"), ("i", "type in the terminal"), ("Esc", "stop typing"), ("⏎", "see its log"), ("r", "try it again"), ("l", "the running one's log"), ("x", "stop it (twice)"), ("k", "update the keyring, then retry"), ("c", "clear a left-over lock")]),
    ("Anywhere", ui::ANYWHERE),
];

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
    Updates,
    Activity,
}

const VIEWS: [Tab; 4] = [Tab::Search, Tab::Installed, Tab::Updates, Tab::Activity];

impl Tab {
    /// Has a field to type in.
    fn field(self) -> bool {
        matches!(self, Tab::Search | Tab::Installed)
    }
}

enum Msg {
    X(Event),
    Results(u64, Vec<Hit>),
    Info(String, Info),
    Checked(dusk_core::updates::Report),
    /// pacman's lock cleared (or why not).
    Cleared(Result<(), String>),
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
    upd: updates::View,
    hist_sel: usize,
    /// Typing into the running job's terminal (keys go to pacman / yay).
    term: bool,
    /// The running job's last lines (or the failed one's).
    tail: Vec<String>,
    /// When y or n last answered a question.
    answered: Option<Instant>,
    /// It couldn't start (a lock, no network): why, and the job, to try again.
    blocked: Option<(dusk_pkg::Block, Job)>,
    /// The job that just failed: it stays on the card, with its terminal, until you move on.
    failed: Option<Job>,
    /// Clearing pacman's lock (the password prompt is up).
    clearing: bool,
}

impl St {
    fn new(installed: Vec<Hit>, names: HashSet<String>, upd: updates::View) -> St {
        St {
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
            upd,
            hist_sel: 0,
            term: false,
            tail: vec![],
            answered: None,
            blocked: None,
            failed: None,
            clearing: false,
        }
    }

    fn view(&mut self, t: Tab) {
        if t != Tab::Activity {
            self.blocked = None;
            self.failed = None;
        }
        self.tab = t;
        self.sel = 0;
        self.top = 0;
        self.hover = None;
    }

    /// Tab: the next view.
    fn next_view(&mut self) {
        let i = VIEWS.iter().position(|t| *t == self.tab).unwrap_or(0);
        self.view(VIEWS[(i + 1) % VIEWS.len()]);
    }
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
        Tab::Updates | Tab::Activity => vec![],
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
    let was_waiting = st.job.as_ref().is_some_and(|j| j.question.is_some());
    let ran = st.job.as_ref().map(|j| j.id);
    st.job = dusk_pkg::current();
    st.queue = dusk_pkg::queue();
    st.history = dusk_pkg::history();
    if st.job.is_some() {
        st.failed = None;
    } else if let Some(h) = st.history.first().filter(|h| Some(h.id) == ran && h.state == "failed") {
        // the one we were following just failed: it stays in sight
        st.failed = Some(h.clone());
    }
    st.tail = st.job.as_ref().or(st.failed.as_ref()).map(|j| dusk_pkg::log_tail(j.id, TERM_LINES_MAX)).unwrap_or_default();
    match &st.job {
        None => st.term = false,
        // it just started waiting for you: your keys go to it, and the key line says what ⏎ does
        Some(j) if j.question.is_some() && !was_waiting => {
            st.note = None;
            st.term |= st.tab == Tab::Activity;
        }
        _ => {}
    }
}

fn show_log(id: u64) {
    let term = Config::load().terminal;
    let _ = Command::new(term).arg("-e").arg("less").arg("+G").arg(dusk_pkg::log_path(id)).spawn();
}

pub fn run(xc: Xc, cfg: &Config, args: &Args) -> Res<()> {
    let k = Kit::new(cfg);
    let mono = Font::new(&format!("{} {}", cfg.font_parts().0, (cfg.font_parts().1 * 0.9).round()));
    let (installed, names) = installed_list();
    let mut st = St::new(installed, names, updates::View::load());
    refresh_jobs(&mut st);
    // a job that failed in the last quarter of an hour is still news
    if st.job.is_none() {
        st.failed = st.history.first().filter(|h| h.state == "failed" && dusk_pkg::now_ms().saturating_sub(h.ended) < 15 * 60 * 1000).cloned();
        if let Some(f) = &st.failed {
            st.tail = dusk_pkg::log_tail(f.id, TERM_LINES_MAX);
        }
    }
    // asked for the updates (mod+u, the bar's icon); else, something's installing: start on
    // what it's doing
    if matches!(args.kind.as_str(), "updates" | "update") {
        st.tab = Tab::Updates;
        st.typing = false;
    } else if st.job.is_some() || !st.queue.is_empty() || args.mode.as_deref() == Some("activity") {
        st.tab = Tab::Activity;
        st.typing = false;
    }

    let rect = place(&xc, cfg, args, W as u16, H as u16);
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
            paint(&cr, &k, &mono, st)?;
        }
        xc.put_surface(win, gc, &surf, 0, 0)?;
        xc.conn.flush()?;
        Ok(())
    };
    // the worker's files and a password prompt's marker: look the moment they change
    {
        let tx = tx.clone();
        std::thread::spawn(move || dusk_pkg::on_change(move || tx.send(Msg::Tick).is_ok()));
    }
    // what to look for, when something else opened this
    if let Some(q) = args.text.as_ref().filter(|q| !q.trim().is_empty()) {
        st.query = q.trim().to_string();
        st.tab = Tab::Search;
        st.typing = true;
        start_search(&mut st, &tx);
    }
    // looked at for the first time: check, if what we know is old
    let mut looked = false;
    draw(&st)?;
    // the password prompt needs the keyboard and pointer: let go while it's up
    let mut yielded = false;
    // while Activity shows, a job waiting for you needs no notification
    let mut watch = None;
    loop {
        if st.tab == Tab::Activity {
            watch.get_or_insert_with(dusk_pkg::watching);
        } else {
            watch = None;
        }
        if st.tab == Tab::Updates && !looked {
            looked = true;
            if st.upd.stale() {
                check(&mut st, &tx);
                draw(&st)?;
            }
        }
        let asking = dusk_core::sys::prompt_waiting();
        if asking && !yielded {
            let _ = xc.ungrab();
            yielded = true;
        } else if !asking && yielded && xc.try_grab(win).unwrap_or(false) {
            yielded = false;
        }
        // the prompt may still hold the keyboard after its marker goes: try again soon
        let wait = if yielded || st.clearing { 25 } else { 400 };
        let msg = match rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(m) => m,
            Err(RecvTimeoutError::Timeout) => Msg::Tick,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let msg = match msg {
            Msg::X(e) => match k.event(&xc, &keymap, e) {
                Some(e) => Msg::X(e),
                None => continue,
            },
            m => m,
        };
        match msg {
            Msg::Tick => {
                // (the newest job's id, not the length: the history stops at 20)
                let newest = |st: &St| st.history.first().map(|h| h.id);
                let before = (st.job.clone(), st.queue.len(), newest(&st), st.tail.clone());
                refresh_jobs(&mut st);
                // something finished: the installed list changed
                if newest(&st) != before.2 {
                    let (i, n) = installed_list();
                    st.installed = i;
                    st.names = n;
                    for h in &mut st.hits {
                        h.installed = st.names.contains(&h.name);
                    }
                    // and installs bring updates along
                    if !st.upd.checking {
                        // without what it just upgraded (the bar saves that in its own time)
                        let mut r = dusk_core::updates::load().unwrap_or_default();
                        dusk_core::updates::prune(&mut r, &dusk_core::updates::installed());
                        st.upd = updates::View::new(r);
                    }
                }
                if (st.job.clone(), st.queue.len(), newest(&st), st.tail.clone()) == before && !st.searching {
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
            Msg::Checked(r) => st.upd = updates::View::new(r),
            Msg::Cleared(r) => {
                st.clearing = false;
                match r {
                    // cleared: on with what it was in the way of
                    Ok(()) => {
                        if let Some((_, j)) = st.blocked.take() {
                            submit(&mut st, Job::new(&j.kind, j.pkgs, j.aur));
                        } else if let Some(f) = st.failed.take() {
                            submit(&mut st, Job::new(&f.kind, f.pkgs, f.aur));
                        }
                    }
                    Err(e) => st.note = Some((e, true)),
                }
            }
            Msg::Info(name, info) => {
                if st.details.as_ref().is_some_and(|d| d.name == name) {
                    st.info = Some(info);
                }
            }
            Msg::X(Event::Expose(_)) => {}
            Msg::X(Event::KeyPress(e)) => {
                let (c, ctrl) = keymap.lookup(e.detail, e.state);
                let in_term = st.term && st.tab == Tab::Activity;
                if c == Key::Char('?') && (!in_term || asked(&st).and_then(yes_no).is_some()) && (st.details.is_some() || !st.tab.field() || !st.typing) {
                    let (name, keys) = match (&st.details, st.tab) {
                        (Some(_), _) => ("Package", INFO_KEYS),
                        (_, Tab::Activity) => ("Activity", JOB_KEYS),
                        (_, Tab::Updates) => ("Updates", updates::KEYS),
                        _ => ("Packages", LIST_KEYS),
                    };
                    k.open_help(&xc, win, name, keys)?;
                    continue;
                }
                if let Then::Close = key(&mut st, c, ctrl, &tx) {
                    break;
                }
            }
            Msg::X(Event::ButtonPress(e)) => {
                let (x, y) = (e.event_x as f64, e.event_y as f64);
                if x < 0.0 || y < 0.0 || x > W || y > H {
                    break; // click outside closes (jobs keep going)
                }
                if let Then::Close = click(&mut st, x, y, e.detail, &tx) {
                    break;
                }
            }
            Msg::X(Event::MotionNotify(e)) => {
                let y = e.event_y as f64;
                if st.tab == Tab::Updates && st.details.is_none() {
                    if !st.upd.motion(e.event_x as f64, y) {
                        continue;
                    }
                    draw(&st)?;
                    continue;
                }
                let h = (st.details.is_none() && st.tab.field() && (LIST_Y..H - FOOT - 8.0).contains(&y)).then(|| st.top + ((y - LIST_Y) / ROW) as usize);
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

/// What the popup does after a key or a click.
enum Then {
    Stay,
    Close,
}

/// Look for updates in the background.
fn check(st: &mut St, tx: &Sender<Msg>) {
    st.upd.checking = true;
    let tx = tx.clone();
    std::thread::spawn(move || {
        let r = dusk_core::updates::check();
        dusk_core::updates::save(&r);
        let _ = tx.send(Msg::Checked(r));
    });
}

/// What the Updates view asked for.
fn updates_act(st: &mut St, a: updates::Act, tx: &Sender<Msg>) -> Then {
    match a {
        updates::Act::None => Then::Stay,
        updates::Act::Close => Then::Close,
        updates::Act::Check => {
            check(st, tx);
            Then::Stay
        }
        // pacman does one thing at a time
        updates::Act::Update if st.job.is_some() || !st.queue.is_empty() => {
            st.note = Some(("Update when the running job is done".into(), true));
            Then::Stay
        }
        updates::Act::Update => {
            submit(st, Job::new("upgrade", vec![], dusk_core::updates::has("yay")));
            Then::Stay
        }
    }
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
    st.details = None;
    st.armed = None;
    st.tab = Tab::Activity;
    st.typing = false;
    st.failed = None;
    // what would only make it fail: say so instead of queueing it
    if let Err(b) = dusk_pkg::precheck(j.kind != "remove") {
        st.blocked = Some((b, j));
        return;
    }
    st.blocked = None;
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

/// Clear pacman's left-over lock, away from the popup's loop (the password prompt comes up).
fn clear_lock(st: &mut St, tx: &Sender<Msg>) {
    if st.clearing {
        return;
    }
    st.clearing = true;
    let tx = tx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(Msg::Cleared(dusk_pkg::clear_lock()));
    });
}

/// A failed job whose signatures couldn't be checked: the keyring first, then it again.
fn keyring_then(st: &mut St, f: &Job) {
    let first = Job::new("install", vec!["archlinux-keyring".into()], false);
    let mut again = Job::new(&f.kind, f.pkgs.clone(), f.aur);
    // both made in the same millisecond: ids must differ
    again.id = first.id + 1;
    submit(st, first);
    if st.blocked.is_none() {
        if let Err(e) = dusk_pkg::submit(again) {
            st.note = Some((format!("Couldn't queue it again: {e}"), true));
        }
    }
}

/// The two buttons of the "can't start" card: Not now, and what fixes it.
fn blocked_buttons() -> ((f64, f64, f64, f64), (f64, f64, f64, f64)) {
    let y = FIELD_Y + BLOCK_H - 16.0 - BTN;
    ((W - EDGE - 140.0 - 8.0 - 112.0, y, 112.0, BTN), (W - EDGE - 140.0, y, 140.0, BTN))
}

fn key(st: &mut St, k: Key, ctrl: bool, tx: &Sender<Msg>) -> Then {
    st.note = None;
    if !matches!(k, Key::Char('x') | Key::Enter | Key::Char(' ')) {
        // Esc only keeps what was about to go
        if st.armed.take().is_some() && k == Key::Escape {
            return Then::Stay;
        }
    }
    // ---- details
    if st.details.is_some() {
        match k {
            Key::Escape | Key::Left | Key::Char('h' | 'q') | Key::Backspace => st.details = None,
            Key::Char('c' | '[') if ctrl => return Then::Close,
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
        return Then::Stay;
    }
    // ---- a yes or no question waits: y, n and ⏎ answer it, no `i` needed
    let answered = st.answered.take();
    if st.tab == Tab::Activity && !ctrl {
        // the ⏎ pressed after y out of habit isn't for the next question
        if k == Key::Enter && answered.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return Then::Stay;
        }
        if asked(st).and_then(yes_no).is_some() {
            match k {
                Key::Char('y' | 'Y') => return answer(st, "y\n"),
                Key::Char('n' | 'N') => return answer(st, "n\n"),
                Key::Enter => return answer(st, "\n"),
                _ => {}
            }
        }
    }
    // ---- typing into the running job's terminal
    if st.term && st.tab == Tab::Activity {
        let Some(j) = st.job.clone() else {
            st.term = false;
            return Then::Stay;
        };
        let keys: &str = match k {
            Key::Escape => {
                st.term = false;
                return Then::Stay;
            }
            Key::Char('c') if ctrl => {
                if j.can_stop() {
                    dusk_pkg::cancel(j.id);
                } else {
                    st.note = Some(("Can't stop now: pacman is changing the system".into(), true));
                }
                return Then::Stay;
            }
            // kill the line (as a terminal does)
            Key::Char('u') if ctrl => "\x15",
            Key::Enter => "\n",
            Key::Backspace => "\x7f",
            Key::Char(c) if !ctrl => {
                type_in(st, c.encode_utf8(&mut [0u8; 4]));
                return Then::Stay;
            }
            _ => return Then::Stay,
        };
        type_in(st, keys);
        return Then::Stay;
    }
    // ---- typing in the search / filter field
    if st.typing && st.tab.field() {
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
                st.next_view();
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
        return Then::Stay;
    }
    // ---- a job that couldn't start, or just failed (before Esc closes the popup)
    if st.tab == Tab::Activity && st.job.is_none() {
        if let Some((b, j)) = st.blocked.clone() {
            match k {
                Key::Char('c') | Key::Enter if b == dusk_pkg::Block::StaleLock => clear_lock(st, tx),
                Key::Char('r') | Key::Enter => submit(st, Job::new(&j.kind, j.pkgs, j.aur)),
                Key::Escape | Key::Char('n') => st.blocked = None,
                _ => return key_rest(st, k, ctrl, tx),
            }
            return Then::Stay;
        }
        if let Some(f) = st.failed.clone() {
            match k {
                Key::Char('l') | Key::Enter => show_log(f.id),
                Key::Char('r') => submit(st, Job::new(&f.kind, f.pkgs, f.aur)),
                Key::Char('k') if f.trouble == "keyring" => keyring_then(st, &f),
                Key::Char('c') if f.trouble == "lock" && dusk_pkg::lock_stale() => clear_lock(st, tx),
                Key::Escape => st.failed = None,
                _ => return key_rest(st, k, ctrl, tx),
            }
            return Then::Stay;
        }
    }
    key_rest(st, k, ctrl, tx)
}

/// Keys everywhere, then those of the view.
fn key_rest(st: &mut St, k: Key, ctrl: bool, tx: &Sender<Msg>) -> Then {
    // ---- everywhere
    match k {
        Key::Escape | Key::Char('q') => return Then::Close,
        Key::Char('c' | '[') if ctrl => return Then::Close,
        Key::Tab => {
            st.next_view();
            return Then::Stay;
        }
        Key::Char(c @ '1'..='4') => {
            st.view(VIEWS[c as usize - '1' as usize]);
            return Then::Stay;
        }
        _ => {}
    }
    if st.tab == Tab::Updates {
        let a = st.upd.key(k, ctrl);
        return updates_act(st, a, tx);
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
            Key::Char('i' | 'a') if st.job.is_some() => st.term = true,
            Key::Down | Key::Char('j') => st.hist_sel = (st.hist_sel + 1).min(st.history.len().saturating_sub(1)),
            Key::Up | Key::Char('k') => st.hist_sel = st.hist_sel.saturating_sub(1),
            Key::Enter => {
                if let Some(h) = st.history.get(st.hist_sel) {
                    show_log(h.id);
                }
            }
            Key::Char('r') => {
                if let Some(h) = st.history.get(st.hist_sel).filter(|h| h.state != "done").cloned() {
                    submit(st, Job::new(&h.kind, h.pkgs, h.aur));
                }
            }
            _ => {}
        }
        return Then::Stay;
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
    Then::Stay
}

fn click(st: &mut St, x: f64, y: f64, button: u8, tx: &Sender<Msg>) -> Then {
    st.note = None;
    // tabs
    if (TABS_Y..TABS_Y + TABS).contains(&y) && st.details.is_none() {
        if let Some(i) = Kit::tab_at(PAD, TABS_Y, W - PAD * 2.0, VIEWS.len(), x, y) {
            st.view(VIEWS[i]);
        }
        return Then::Stay;
    }
    if st.details.is_some() {
        if button == 3 {
            st.details = None;
            return Then::Stay;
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
        return Then::Stay;
    }
    if st.tab == Tab::Updates {
        let a = st.upd.click(x, y, button);
        return updates_act(st, a, tx);
    }
    if st.tab == Tab::Activity {
        // the "can't start" card's buttons
        if let Some((b, j)) = st.blocked.clone().filter(|_| button == 1) {
            let (no, go) = blocked_buttons();
            let inside = |(bx, by, bw, bh): (f64, f64, f64, f64)| (bx..bx + bw).contains(&x) && (by..by + bh).contains(&y);
            if inside(no) {
                st.blocked = None;
            } else if inside(go) {
                if b == dusk_pkg::Block::StaleLock {
                    clear_lock(st, tx);
                } else {
                    submit(st, Job::new(&j.kind, j.pkgs, j.aur));
                }
            }
            if y < FIELD_Y + BLOCK_H {
                return Then::Stay;
            }
        }
        // a click on an answer's button gives it; elsewhere on the terminal types into it
        if let Some(j) = st.job.clone() {
            let (_, ty, _, th) = term_rect(&j);
            if button == 1 {
                if asked(st).and_then(yes_no).is_some() {
                    for ((bx, by, bw, bh), a) in answer_buttons(&j).into_iter().zip(["n\n", "y\n"]) {
                        if (bx..bx + bw).contains(&x) && (by..by + bh).contains(&y) {
                            return answer(st, a);
                        }
                    }
                }
                if (ty..ty + th).contains(&y) {
                    st.term = true;
                }
            }
            return Then::Stay;
        }
        // a click on an earlier job lights it, another shows its log
        let y0 = earlier_y(st);
        if button == 1 && y >= y0 {
            let i = ((y - y0) / ROW1) as usize;
            if i < st.history.len() && y0 + (i + 1) as f64 * ROW1 <= H - FOOT - 4.0 {
                if st.hist_sel == i {
                    show_log(st.history[i].id);
                }
                st.hist_sel = i;
            }
        }
        return Then::Stay;
    }
    if (FIELD_Y..FIELD_Y + FIELD).contains(&y) {
        st.typing = true;
        return Then::Stay;
    }
    match button {
        4 => st.top = st.top.saturating_sub(2),
        5 => st.top = (st.top + 2).min(list(st).len().saturating_sub(visible())),
        1 | 3 if (LIST_Y..H - FOOT - 8.0).contains(&y) => {
            let i = st.top + ((y - LIST_Y) / ROW) as usize;
            if let Some(h) = list(st).get(i).map(|h| (*h).clone()) {
                st.sel = i;
                st.typing = false;
                open_details(st, h, tx);
            }
        }
        _ => {}
    }
    Then::Stay
}

fn action_button() -> (f64, f64, f64, f64) {
    (PAD, H - FOOT - 20.0 - BTN, W - PAD * 2.0, BTN)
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

/// The key line: what just happened, else what the lit thing does.
fn foot(cr: &cairo::Context, k: &Kit, st: &St, left: &str, c: Rgb, keys: &[(&str, &str)]) {
    match &st.note {
        Some((n, err)) => k.foot(cr, W, H, n, if *err { k.p.red } else { k.p.peach }, keys),
        None => k.foot(cr, W, H, left, c, keys),
    }
}

fn paint(cr: &cairo::Context, k: &Kit, mono: &Font, st: &St) -> Res<()> {
    let p = &k.p;
    k.frame(cr, W, H);
    if let Some(h) = &st.details {
        return paint_details(cr, k, mono, st, h);
    }
    let sub = match (&st.job, st.upd.count()) {
        _ if st.tab == Tab::Updates => st.upd.sub(),
        (Some(j), _) => format!("{} · you can close this", j.title()),
        (None, 0) => "Official packages and the AUR".into(),
        (None, n) => format!("{n} updates waiting: installs bring them along"),
    };
    k.head(cr, W, G_PKG, p.accent, "Packages", &sub, &if st.tab == Tab::Updates && st.upd.count() > 0 { format!("{} waiting", st.upd.count()) } else { String::new() });

    // ---- tabs
    let busy = st.job.is_some() as usize + st.queue.len();
    let some = |n: usize| if n > 0 { n.to_string() } else { String::new() };
    let items = [("Search", String::new()), ("Installed", st.installed.len().to_string()), ("Updates", some(st.upd.count())), ("Activity", some(busy))];
    k.tabs(cr, PAD, TABS_Y, W - PAD * 2.0, &items, VIEWS.iter().position(|t| *t == st.tab).unwrap_or(0), None);
    if st.tab == Tab::Activity {
        return paint_activity(cr, k, st);
    }
    if st.tab == Tab::Updates {
        let (left, c, keys) = updates::paint(cr, k, &st.upd)?;
        foot(cr, k, st, &left, c, keys);
        return Ok(());
    }

    // ---- the field
    let tab = st.tab;
    k.field(cr, PAD, FIELD_Y, W - PAD * 2.0, ui::G_SEARCH, &st.query, if tab == Tab::Search { "Search official packages and the AUR" } else { "Filter" }, if st.typing { FieldState::Typing } else { FieldState::Rest });
    if st.searching {
        k.right(cr, "searching…", W - PAD - if st.typing { 18.0 } else { 40.0 }, FIELD_Y + FIELD / 2.0, k.quiet);
    }

    // ---- rows
    let items = list(st);
    if items.is_empty() {
        let q = st.query.trim();
        let (g, t, s) = match (tab, q.len()) {
            (Tab::Search, 0..=1) => (ui::G_SEARCH, "Type a name or a word".to_string(), "obs, video editor, firefox".to_string()),
            (Tab::Search, _) if st.searching => (ui::G_SEARCH, "Searching…".to_string(), String::new()),
            (Tab::Search, _) => (ui::G_SEARCH, format!("Nothing called “{q}”"), "Try fewer or other words".to_string()),
            _ => (G_PKG, format!("“{q}” isn't installed"), "Tab looks for it in every package".to_string()),
        };
        k.empty(cr, W, (LIST_Y + H - FOOT) / 2.0, g, &t, &s);
    }
    for (row, (i, h)) in items.iter().enumerate().skip(st.top).take(visible()).enumerate() {
        let y = LIST_Y + row as f64 * ROW;
        let s = RowState::of(i == st.sel, st.hover == Some(i));
        let bg = k.row(cr, INSET, y, W - INSET * 2.0, ROW, s);
        let cy = y + ROW / 2.0;
        let (g, c) = if h.aur() { (G_AUR, p.mauve) } else { (G_PKG, p.sky) };
        k.circle(cr, (EDGE + 16.0, cy, 16.0), g, c, bg);
        // right side: installed, or the AUR's trust signals
        let (right, rc): (String, Rgb) = if h.installed && tab == Tab::Search {
            ("installed".into(), p.green)
        } else if h.aur() && tab == Tab::Search {
            match (h.out_of_date, h.orphan) {
                (true, _) => ("AUR · out of date".into(), p.peach),
                (_, true) => ("AUR · nobody looks after it".into(), p.peach),
                _ => (format!("AUR · {} votes", h.votes), k.quiet_on(s)),
            }
        } else if h.aur() {
            ("AUR".into(), p.mauve)
        } else {
            (String::new(), k.quiet)
        };
        let mut rw = k.right(cr, &right, W - EDGE, cy, rc);
        if h.installed && tab == Tab::Search {
            k.i.draw_centered(cr, ui::G_CHECK, W - EDGE - rw - 12.0, cy, p.green);
            rw += 22.0;
        }
        let what = match (h.desc.is_empty(), h.aur()) {
            (false, _) => h.desc.as_str(),
            (_, true) => "from the AUR",
            _ => "official",
        };
        k.two(cr, 64.0, cy, W - 64.0 - EDGE - rw - 10.0, &h.name, &format!("{} · {what}", h.version), s);
    }
    k.scroll(cr, W, LIST_Y, visible() as f64 * ROW, st.top, visible(), items.len());

    let name = items.get(st.sel).map(|h| h.name.as_str()).unwrap_or("");
    let c = items.get(st.sel).map_or(p.sky, |h| if h.aur() { p.mauve } else { p.sky });
    let keys: &[(&str, &str)] = match (st.typing, tab, items.is_empty()) {
        (true, _, true) => &[("Tab", "next view"), ("Esc", "stop typing")],
        (true, _, _) => &[("⏎", "look"), ("Tab", "next view"), ("Esc", "stop typing")],
        (_, _, true) => &[("/", "search"), ("?", "all keys")],
        (_, Tab::Installed, _) => &[("⏎", "look"), ("x", "uninstall"), ("?", "all keys")],
        _ => &[("⏎", "look"), ("/", "search"), ("?", "all keys")],
    };
    foot(cr, k, st, name, c, keys);
    Ok(())
}

fn paint_details(cr: &cairo::Context, k: &Kit, mono: &Font, st: &St, h: &Hit) -> Res<()> {
    let p = &k.p;
    let (g, c) = if h.aur() { (G_AUR, p.mauve) } else { (G_PKG, p.sky) };
    let src = if h.aur() { "AUR: built here from a user's script".to_string() } else if h.repo == "local" { "installed".into() } else { format!("official · {}", h.repo) };
    k.head(cr, W, g, c, &h.name, &src, &h.version);
    let y = TOP + 4.0;
    let bottom = action_button().1 - 30.0;
    match &st.info {
        None => {
            k.s.draw(cr, "Reading…", PAD, y + 10.0, k.quiet);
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
                lines.push(("Uninstalling".into(), if others.is_empty() { format!("removes {}", h.name) } else { format!("removes {} and {} only it needed: {}", h.name, others.len(), others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")) }, false));
            }
            if let Some(pb) = &info.pkgbuild {
                lines.push(("".into(), "".into(), false));
                lines.push(("PKGBUILD".into(), "read it: this script runs on your computer".into(), false));
                for l in pb.lines() {
                    lines.push((String::new(), l.to_string(), true));
                }
            }
            let lh = 20.0;
            let fits = ((bottom - y) / lh) as usize;
            let from = st.scroll.min(lines.len().saturating_sub(fits));
            let mut cy = y + lh / 2.0;
            for (name, v, code) in lines.iter().skip(from).take(fits) {
                if *code {
                    mono.draw_clipped(cr, v, PAD, cy, W - PAD * 2.0, p.subtext1);
                } else if name.is_empty() {
                    k.f.draw_clipped(cr, v, PAD, cy, W - PAD * 2.0, p.text);
                } else {
                    let warn = name == "PKGBUILD" || v.contains("out of date") || v.contains("orphaned");
                    k.s.draw(cr, name, PAD, cy, if name == "PKGBUILD" { p.peach } else { k.quiet });
                    k.f.draw_clipped(cr, v, PAD + 120.0, cy, W - PAD * 2.0 - 120.0, if warn { p.peach } else { p.subtext1 });
                }
                cy += lh;
            }
            k.scroll(cr, W, y, fits as f64 * lh, from, fits, lines.len());
        }
    }
    // ---- what installing brings along
    if !h.installed && st.upd.count() > 0 {
        k.s.draw_clipped(cr, &format!("Also installs the {} waiting updates: Arch installs these together.", st.upd.count()), PAD, bottom + 14.0, W - PAD * 2.0, k.quiet);
    }
    // ---- the button
    let protected = h.installed && st.info.as_ref().and_then(|i| i.removes.as_ref()).is_some_and(|r| r.iter().any(|n| PROTECTED.contains(&n.as_str())));
    let (label, kind, left, lc, keys): (String, BtnKind, String, Rgb, &[(&str, &str)]) = match (h.installed, st.armed, h.aur()) {
        (true, _, _) if protected => ("Dusk needs it, so it stays".into(), BtnKind::Off, "Can't be uninstalled here".into(), k.quiet, &[("w", "website"), ("h", "back"), ("?", "all keys")]),
        (true, Some("remove"), _) => (format!("Uninstall {}?", h.name), BtnKind::Danger, "Press again to uninstall".into(), p.red, &[("x", "uninstall"), ("Esc", "keep")]),
        (true, _, _) => ("Uninstall".into(), BtnKind::Plain, "Installed".into(), p.green, &[("x", "uninstall"), ("h", "back"), ("?", "all keys")]),
        (false, Some("install"), true) => ("Build and install?".into(), BtnKind::Careful, "Press again to build it".into(), p.peach, &[("⏎", "install"), ("Esc", "cancel")]),
        (false, Some("install"), false) => (format!("Install {}?", h.name), BtnKind::Main, "Press again to install".into(), p.accent, &[("⏎", "install"), ("Esc", "cancel")]),
        (false, _, true) => ("Install from the AUR".into(), BtnKind::Main, "Read the PKGBUILD first".into(), p.peach, &[("⏎", "install"), ("h", "back"), ("?", "all keys")]),
        (false, _, false) => ("Install".into(), BtnKind::Main, String::new(), p.accent, &[("⏎", "install"), ("h", "back"), ("?", "all keys")]),
    };
    k.btn(cr, action_button(), &label, kind, false, false);
    foot(cr, k, st, &left, lc, keys);
    Ok(())
}

fn bar(cr: &cairo::Context, p: &Palette, (x0, y, w): (f64, f64, f64), frac: Option<f32>, c: Rgb, tick: u64) {
    fill_rounded(cr, x0, y, w, 8.0, 4.0, p.surface1);
    match frac {
        Some(f) => {
            if f > 0.0 {
                fill_rounded(cr, x0, y, (w * (f as f64 / 100.0)).clamp(8.0, w), 8.0, 4.0, c)
            }
        }
        // no percent (building): a small block sliding along
        None => {
            let pos = (tick % 40) as f64 / 40.0;
            fill_rounded(cr, x0 + (w - 60.0) * pos, y, 60.0, 8.0, 4.0, c);
        }
    }
}

const JOB_H: f64 = 120.0;
/// The "can't start" card.
const BLOCK_H: f64 = 128.0;
/// One package's row in the running card, and how many show before "and N more".
const ITEM_H: f64 = 24.0;
const ITEMS_MAX: usize = 2;
/// The terminal: its lines, and the most it ever shows (the log is read that far back).
const TERM_LINE: f64 = 16.0;
const TERM_LINES_MAX: usize = 40;
/// The answer card and the pinned progress line, at the terminal's bottom.
const ASK_H: f64 = 100.0;
const LIVE_H: f64 = 40.0;

/// Rows under the bar: the packages in progress, then "and N more" if they don't all fit.
fn item_rows(j: &Job) -> usize {
    match j.items.len() {
        n if n > ITEMS_MAX => ITEMS_MAX + 1,
        n => n,
    }
}

/// The running card's height: taller by a row for each package in progress.
fn job_h(j: &Job) -> f64 {
    match item_rows(j) {
        0 => JOB_H,
        n => JOB_H + n as f64 * ITEM_H + 8.0,
    }
}

/// Where the rows of earlier jobs start: under the running one and what waits.
fn earlier_y(st: &St) -> f64 {
    let mut y = FIELD_Y;
    if st.blocked.is_some() {
        y += BLOCK_H + 12.0;
    }
    if let Some(j) = &st.job {
        y += job_h(j) + 12.0;
    }
    if !st.queue.is_empty() {
        y += 28.0 + st.queue.len() as f64 * ROW1 + 8.0;
    }
    y + 28.0
}

/// Where the running job's terminal goes: under its card, down to the key line.
fn term_rect(j: &Job) -> (f64, f64, f64, f64) {
    let y = FIELD_Y + job_h(j) + 12.0;
    (INSET, y, W - INSET * 2.0, H - FOOT - 12.0 - y)
}

/// A terminal line's colour: pacman's and makepkg's own headings in the accent, errors red,
/// warnings peach.
fn term_colour(k: &Kit, l: &str) -> Rgb {
    let t = l.trim_start();
    let low = t.to_lowercase();
    if low.starts_with("error") || low.starts_with("==> error") || low.contains(" error:") || low.starts_with("-> error") || low.starts_with("ninja: build stopped") {
        k.p.red
    } else if low.starts_with("warning") || low.starts_with("==> warning") {
        k.p.peach
    } else if t.starts_with("::") || t.starts_with("==>") {
        k.p.accent
    } else {
        k.p.subtext1
    }
}

/// Send keys to the job's terminal.
fn type_in(st: &mut St, keys: &str) {
    if dusk_pkg::type_keys(keys).is_err() {
        st.note = Some(("Couldn't reach the job's terminal".into(), true));
    }
}

/// Answer a yes or no question.
fn answer(st: &mut St, keys: &str) -> Then {
    type_in(st, keys);
    st.answered = Some(Instant::now());
    Then::Stay
}

/// The question the running job is waiting on.
fn asked(st: &St) -> Option<&str> {
    st.job.as_ref()?.question.as_deref()
}

/// A question without pacman's and yay's leading marks.
fn words_of(q: &str) -> &str {
    q.trim().trim_start_matches([':', '=', '>', ' '])
}

/// A [Y/n] or [y/N] question: its words, and whether ⏎ means yes.
fn yes_no(q: &str) -> Option<(&str, bool)> {
    let q = q.trim_end();
    let (words, yes) = q.strip_suffix("[Y/n]").map(|w| (w, true)).or_else(|| q.strip_suffix("[y/N]").map(|w| (w, false)))?;
    Some((words_of(words), yes))
}

/// "(default=1)" → "1": what ⏎ alone takes.
fn default_of(q: &str) -> Option<&str> {
    q.split_once("(default=")?.1.split(')').next()
}

/// What you've typed after the question.
fn typed<'a>(j: &'a Job, q: &str) -> &'a str {
    j.line.trim_start().strip_prefix(q).unwrap_or("").trim()
}

/// What answering `n` picks, from the numbered list pacman or yay printed above the question.
fn choice(tail: &[String], n: &str) -> Option<String> {
    let want = format!("{n})");
    let (mut repo, mut found) = ("", None);
    for l in tail {
        if l.trim().starts_with(":: There are") {
            (repo, found) = ("", None);
        }
        if let Some(r) = l.trim().strip_prefix(":: Repository ") {
            repo = r.trim();
        }
        let mut words = l.split_whitespace();
        while let Some(w) = words.next() {
            if w == want {
                if let Some(name) = words.next() {
                    let from = match repo {
                        "" => String::new(),
                        r if r.eq_ignore_ascii_case("aur") => " · from the AUR".into(),
                        r => format!(" · from {r}"),
                    };
                    found = Some(format!("{n}) {name}{from}"));
                }
            }
        }
    }
    found
}

/// Under a question: who asks, and what it's about.
fn about(j: &Job, tail: &[String]) -> String {
    let who = if j.aur && j.kind != "remove" { "yay" } else { "pacman" };
    let q = j.question.as_deref().unwrap_or_default();
    let last = |p: &str| tail.iter().rev().find_map(|l| l.trim().strip_prefix(p));
    let Some((words, _)) = yes_no(q) else {
        let which = last(":: There are ").and_then(|l| l.rsplit_once("available for ")).map(|(_, x)| format!(" which {} to use", x.trim_end_matches(':')));
        let d = default_of(q).map(|d| format!(" · ⏎ alone takes {d}"));
        return format!("{who} asks{}{}", which.unwrap_or_default(), d.unwrap_or_default());
    };
    let mut parts = vec![];
    if words.starts_with("Proceed with install") || words.contains("remove these") {
        if let Some(n) = last("Packages (").and_then(|l| l.split_once(')')).and_then(|(n, _)| n.parse::<usize>().ok()) {
            parts.push(format!("{n} package{}", if n == 1 { "" } else { "s" }));
        }
        if let Some(s) = last("Total Download Size:") {
            parts.push(format!("{} to download", s.trim()));
        } else if let Some(s) = last("Total Removed Size:") {
            parts.push(format!("{} to free", s.trim()));
        }
    }
    if parts.is_empty() {
        format!("{who} asks")
    } else {
        format!("{who} asks · {}", parts.join(", "))
    }
}

/// A yes or no question's two buttons, and what ⏎ does.
fn yes_no_words(j: &Job, words: &str, yes: bool) -> (&'static str, &'static str, String) {
    let what = match j.pkgs.as_slice() {
        [one] => one.clone(),
        many => format!("{} packages", many.len()),
    };
    let (no, go, does) = if words.starts_with("Proceed with install") && j.kind == "upgrade" {
        ("No, stop", "Yes, update", "⏎ updates the system".to_string())
    } else if words.starts_with("Proceed with install") {
        ("No, stop", "Yes, install", format!("⏎ installs {what}"))
    } else if words.contains("remove these") {
        ("No, stop", "Yes, remove", format!("⏎ removes {what}"))
    } else {
        ("No", "Yes", "⏎ answers yes".to_string())
    };
    (no, go, if yes { does } else { "⏎ answers no".into() })
}

/// How far the line being printed is, if it's a progress bar: a file's own figure first (its
/// bar), else the step's or the build's.
fn live_percent(line: &str) -> Option<f32> {
    let u = dusk_pkg::parse::line(line);
    u.item.and_then(|(_, p)| p).or(u.percent)
}

/// The answer card, at the bottom of the terminal.
fn ask_rect(j: &Job) -> (f64, f64, f64, f64) {
    let (x, y, w, h) = term_rect(j);
    (x + 8.0, y + h - 8.0 - ASK_H, w - 16.0, ASK_H)
}

/// Its buttons: no, yes.
fn answer_buttons(j: &Job) -> [(f64, f64, f64, f64); 2] {
    let (x, y, w, _) = ask_rect(j);
    let bw = (w - 32.0) / 2.0;
    [(x + 12.0, y + 54.0, bw, BTN), (x + 20.0 + bw, y + 54.0, bw, BTN)]
}

/// A button with its key on it; the one ⏎ takes is solid.
fn answer_button(cr: &cairo::Context, k: &Kit, r: (f64, f64, f64, f64), key: &str, label: &str, solid: bool) {
    let p = &k.p;
    k.btn(cr, r, "", if solid { BtnKind::Careful } else { BtnKind::Plain }, false, false);
    let (x, y, w, h) = r;
    let (bg, fg) = if solid { (p.peach.mix(p.crust, 0.2), p.crust) } else { (p.surface1, p.text) };
    let f = if solid { &k.b } else { &k.f };
    let (lw, _) = f.measure(cr, label);
    let chip = k.s.measure(cr, key).0 + 12.0;
    let (x0, cy) = (x + (w - chip - 8.0 - lw) / 2.0, y + h / 2.0);
    fill_rounded(cr, x0, cy - 9.0, chip, 18.0, 5.0, bg);
    k.s.draw(cr, key, x0 + 6.0, cy, fg);
    f.draw(cr, label, x0 + chip + 8.0, cy, fg);
}

/// The question as a card: two buttons for yes or no, else a field for your answer.
fn paint_ask(cr: &cairo::Context, k: &Kit, st: &St, j: &Job, q: &str) {
    let p = &k.p;
    let (x, y, w, h) = ask_rect(j);
    fill_rounded(cr, x, y, w, h, 8.0, p.peach.mix(p.base, 0.9));
    k.edge(cr, x, y, w, h, 8.0, p.peach.mix(p.base, 0.55), 1.0);
    let asked = yes_no(q);
    let title = asked.map(|(words, _)| words).unwrap_or_else(|| words_of(q).trim_end_matches(':'));
    let tw = w - 24.0;
    if k.t.measure(cr, title).0 <= tw {
        k.t.draw(cr, title, x + 12.0, y + 19.0, p.text);
        k.s.draw_clipped(cr, &about(j, &st.tail), x + 12.0, y + 39.0, tw, p.subtext0);
    } else {
        // too long for one line: you must be able to read all you're answering
        k.sb.draw_wrapped(cr, title, (x + 12.0, y + 8.0), (tw, 44.0), p.text);
    }
    if let Some((words, yes)) = asked {
        let (no, go, _) = yes_no_words(j, words, yes);
        let [nr, yr] = answer_buttons(j);
        answer_button(cr, k, nr, if yes { "n" } else { "N" }, no, !yes);
        answer_button(cr, k, yr, if yes { "Y" } else { "y" }, go, yes);
        return;
    }
    let (fx, fy, fw) = (x + 12.0, y + 54.0, w - 24.0);
    let cy = fy + FIELD / 2.0;
    fill_rounded(cr, fx, fy, fw, FIELD, FIELD / 2.0, p.crust);
    k.edge(cr, fx, fy, fw, FIELD, FIELD / 2.0, p.peach, 2.0);
    k.b.draw(cr, "›", fx + 16.0, cy, p.peach);
    let text = typed(j, q);
    let used = if text.is_empty() { 0.0 } else { k.f.draw_clipped(cr, text, fx + 32.0, cy, fw / 2.0, p.text) };
    if st.term {
        fill_rounded(cr, fx + 33.0 + used, cy - 7.0, 7.0, 14.0, 1.0, p.peach);
    }
    if let Some(c) = choice(&st.tail, text) {
        k.right(cr, &c, fx + fw - 16.0, cy, k.quiet);
    }
}

/// The running job's terminal: its last lines and the line it's printing now. A progress line
/// stays pinned at the bottom with its own bar; a question waiting on you gets a card there.
fn paint_terminal(cr: &cairo::Context, k: &Kit, st: &St, j: &Job) {
    let p = &k.p;
    let (x, y, w, h) = term_rect(j);
    fill_rounded(cr, x, y, w, h, 8.0, p.crust);
    let running = st.job.is_some();
    let question = j.question.as_deref().filter(|_| running);
    let waiting = question.is_some();
    if waiting {
        k.edge(cr, x, y, w, h, 8.0, p.peach, 2.0);
    } else {
        k.edge(cr, x, y, w, h, 8.0, p.surface1, 1.0);
    }
    // ---- its header: whether it's alive, what runs, and what it wants from you
    let dot = if !running { p.red } else if waiting { p.peach } else { p.green };
    fill_rounded(cr, x + 12.0, y + 13.0, 7.0, 7.0, 3.5, dot);
    let (state, sc) = if waiting && (question.and_then(yes_no).is_some() || !st.term) {
        ("WAITING FOR YOU", p.peach)
    } else if st.term {
        ("TYPING", if waiting { p.peach } else { p.accent })
    } else {
        ("TERMINAL", k.quiet)
    };
    let sw = k.sb.measure(cr, state).0;
    k.sb.draw(cr, state, x + w - 12.0 - sw, y + 17.0, sc);
    k.s.draw_clipped(cr, &j.command(), x + 26.0, y + 17.0, w - 50.0 - sw, p.subtext1);
    fill_rounded(cr, x + 2.0, y + 32.0, w - 4.0, 1.0, 0.0, k.card);
    // ---- the lines
    let progress = live_percent(&j.line).filter(|_| running && !waiting);
    let below = if waiting { ASK_H + 16.0 } else if progress.is_some() { LIVE_H + 16.0 } else { 8.0 };
    let rows = ((h - 40.0 - below) / TERM_LINE).floor().max(1.0) as usize;
    // shortcut: long lines are cut at the right edge, not wrapped; wrap them if that hides errors
    let mut lines: Vec<(&str, bool)> = st.tail.iter().map(|l| (l.as_str(), false)).collect();
    // (a finished job's last line is in its log already)
    if running && !waiting && progress.is_none() && (!j.line.trim().is_empty() || st.term) {
        lines.push((j.line.as_str(), true));
    }
    let skip = lines.len().saturating_sub(rows);
    if lines.is_empty() {
        k.f.draw(cr, "Starting…", x + 12.0, y + 40.0 + TERM_LINE / 2.0, k.quiet);
    }
    for (i, (l, live)) in lines[skip..].iter().enumerate() {
        let cy = y + 40.0 + i as f64 * TERM_LINE + TERM_LINE / 2.0;
        let c = if *live { p.text } else { term_colour(k, l) };
        let lw = k.f.draw_clipped(cr, l, x + 12.0, cy, w - 24.0, c);
        if *live && st.term {
            let cx = (x + 12.0 + lw + if l.ends_with(' ') { 0.0 } else { 1.0 }).min(x + w - 19.0);
            fill_rounded(cr, cx, cy - 7.0, 7.0, 14.0, 1.0, p.accent);
        }
    }
    if let Some(q) = question {
        paint_ask(cr, k, st, j, q);
    } else if let Some(pc) = progress {
        let (sx, sy, sw) = (x + 8.0, y + h - 8.0 - LIVE_H, w - 16.0);
        k.card(cr, sx, sy, sw, LIVE_H);
        // the line without its "[####--]" bar: ours is under it
        let text = match j.line.rfind('[') {
            Some(i) if i > 0 => &j.line[..i],
            _ => &j.line,
        };
        let rw = k.right(cr, &format!("{pc:.0} %"), sx + sw - 12.0, sy + 15.0, k.quiet);
        k.f.draw_clipped(cr, text.trim(), sx + 12.0, sy + 15.0, sw - 32.0 - rw, p.text);
        fill_rounded(cr, sx + 12.0, sy + 29.0, sw - 24.0, 3.0, 1.5, p.surface1);
        fill_rounded(cr, sx + 12.0, sy + 29.0, (sw - 24.0) * (pc as f64 / 100.0).clamp(0.0, 1.0), 3.0, 1.5, p.accent);
    }
}

fn paint_activity(cr: &cairo::Context, k: &Kit, st: &St) -> Res<()> {
    let p = &k.p;
    let tick = dusk_pkg::now_ms() / 100;
    let lit = st.history.get(st.hist_sel);
    let mut y = FIELD_Y;
    // ---- it couldn't start: why, and what fixes it
    if let Some((b, _)) = &st.blocked {
        let (x0, w) = (INSET, W - INSET * 2.0);
        fill_rounded(cr, x0, y, w, BLOCK_H, 8.0, p.peach.mix(p.base, 0.72));
        k.edge(cr, x0, y, w, BLOCK_H, 8.0, p.peach, 2.0);
        k.t.draw(cr, b.title(), EDGE, y + 22.0, p.text);
        k.s.draw_wrapped(cr, b.why(), (EDGE, y + 36.0), (W - EDGE * 2.0, 32.0), p.subtext0);
        let (no, go) = blocked_buttons();
        k.btn(cr, no, "Not now", BtnKind::Plain, false, false);
        match b {
            dusk_pkg::Block::StaleLock => k.btn(cr, go, if st.clearing { "Clearing…" } else { "Clear the lock" }, BtnKind::Careful, false, false),
            _ => k.btn(cr, go, "Try again", BtnKind::Main, false, false),
        }
        y += BLOCK_H + 12.0;
    }
    // the job running now, or the one that just failed (with its terminal, for what went wrong)
    let failed = st.job.is_none();
    if let Some(j) = st.job.as_ref().or(st.failed.as_ref()).filter(|_| st.blocked.is_none()) {
        k.card(cr, INSET, y, W - INSET * 2.0, job_h(j));
        let c = if failed { p.red } else if j.question.is_some() { p.peach } else { p.accent };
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
        let waiting = !failed && j.question.is_some();
        // how far: a percent, or while it waits for you, the step it's at
        let (pc, pf, pcol) = if waiting {
            let at = steps.iter().position(|(key, _)| order(key) >= order(&j.stage)).unwrap_or(0) + 1;
            (format!("step {at} of {}", steps.len()), &k.s, k.quiet)
        } else {
            (if failed { String::new() } else { j.percent.map(|p| format!("{p:.0} %")).unwrap_or_default() }, &k.n, p.text)
        };
        let nw = pf.measure(cr, &pc).0;
        pf.draw(cr, &pc, W - EDGE - nw, y + if waiting { 22.0 } else { 25.0 }, pcol);
        let title = if failed { j.title().replacen("Installing", "Couldn't install", 1).replacen("Removing", "Couldn't remove", 1).replacen("Updating", "Couldn't update", 1) } else { j.title() };
        k.t.draw_clipped(cr, &title, EDGE, y + 22.0, W - EDGE * 2.0 - nw - 12.0, p.text);
        let (msg, mc) = if failed {
            k.i.draw_centered(cr, ui::G_ALERT, EDGE + 6.0, y + 44.0, p.red);
            (j.error.clone().unwrap_or_else(|| "It stopped with an error".into()), p.red)
        } else if j.question.is_some() {
            ("Waiting for your answer, below".to_string(), p.peach)
        } else if !j.note.is_empty() {
            (j.note.clone(), p.peach)
        } else {
            let mut parts = vec![j.stage_label()];
            if !j.speed.is_empty() && matches!(j.stage.as_str(), "download" | "source") {
                parts.push(j.speed.clone());
            }
            if !j.detail.is_empty() {
                parts.push(j.detail.clone());
            }
            (parts.join(" · "), p.subtext0)
        };
        let mx = if failed { EDGE + 18.0 } else { EDGE };
        k.s.draw_clipped(cr, &msg, mx, y + 44.0, W - mx - EDGE - nw - 12.0, mc);
        let level = if failed { j.percent.or(Some(100.0)) } else if waiting { j.percent.or(Some(0.0)) } else { j.percent };
        bar(cr, p, (EDGE, y + 64.0, W - EDGE * 2.0), level, c, tick);
        // each package in progress: name, its own bar, its percent
        let (name_w, pc_w) = (180.0, 44.0);
        for (i, (name, pc)) in j.items.iter().take(ITEMS_MAX).enumerate() {
            let cy = y + 80.0 + i as f64 * ITEM_H + ITEM_H / 2.0;
            k.s.draw_clipped(cr, name, EDGE, cy, name_w - 12.0, p.subtext0);
            let bx = EDGE + name_w;
            bar(cr, p, (bx, cy - 4.0, W - EDGE - pc_w - bx), *pc, c, tick);
            k.right(cr, &pc.map(|p| format!("{p:.0} %")).unwrap_or_default(), W - EDGE, cy, k.quiet);
        }
        if j.items.len() > ITEMS_MAX {
            let cy = y + 80.0 + ITEMS_MAX as f64 * ITEM_H + ITEM_H / 2.0;
            k.s.draw(cr, &format!("and {} more", j.items.len() - ITEMS_MAX), EDGE, cy, k.quiet);
        }
        let below = job_h(j) - JOB_H;
        let (mut sx, sy) = (EDGE, y + 96.0 + below);
        for (key, label) in &steps {
            let (done, now) = (order(key) < order(&j.stage), order(key) == order(&j.stage));
            if done {
                k.i.draw_centered(cr, ui::G_CHECK, sx + 5.0, sy, p.green);
            } else {
                fill_rounded(cr, sx + 2.0, sy - 3.0, 6.0, 6.0, 3.0, if now { c } else { p.surface2 });
            }
            let lw = (if now { &k.sb } else { &k.s }).draw(cr, label, sx + 16.0, sy, if now { p.text } else if done { p.subtext0 } else { k.quiet });
            sx += 16.0 + lw + 22.0;
        }
        k.right(cr, &if failed { format!("failed {}", ago(j.ended)) } else { format!("started {}", ago(j.started)) }, W - EDGE, sy, k.quiet);
        paint_terminal(cr, k, st, j);
        if failed {
            let mut keys = vec![("l", "full log"), ("r", "retry")];
            match j.trouble.as_str() {
                "keyring" => keys.push(("k", "keyring")),
                "lock" if dusk_pkg::lock_stale() => keys.push(("c", "clear the lock")),
                _ => {}
            }
            keys.push(("?", "all keys"));
            let left = match j.trouble.as_str() {
                "keyring" => "The keyring is out of date",
                "lock" => "pacman's lock is left over",
                _ => "It didn't work: the terminal shows why",
            };
            foot(cr, k, st, left, p.red, &keys);
            return Ok(());
        }
        // the terminal takes the rest: what waits and what ran show again when it's done
        let q = j.question.as_deref();
        let (left, lc, keys): (String, Rgb, Vec<(&str, &str)>) = if st.armed == Some("stop") {
            ("Press again to stop it".into(), p.red, vec![("x", "stop it"), ("Esc", "let it run")])
        } else if let Some((words, yes)) = q.and_then(yes_no) {
            (yes_no_words(j, words, yes).2, p.peach, vec![("y", "yes"), ("n", "no"), ("?", "all keys")])
        } else if st.term {
            match q {
                Some(q) => {
                    let text = typed(j, q);
                    let left = if !text.is_empty() {
                        format!("⏎ sends {text}")
                    } else if let Some(d) = default_of(q) {
                        format!("⏎ takes {d}")
                    } else {
                        "Type your answer, then ⏎".into()
                    };
                    (left, p.peach, vec![("⏎", "send"), ("Ctrl+U", "clear"), ("Esc", "stop typing")])
                }
                None => ("Typing into the terminal".into(), p.accent, vec![("⏎", "send"), ("Esc", "stop typing")]),
            }
        } else {
            let mut v = vec![("i", "type")];
            if j.can_stop() {
                v.push(("x", "stop"));
            }
            v.extend([("l", "log"), ("?", "all keys")]);
            match q {
                Some(_) => ("Waiting for you: i to answer".into(), p.peach, v),
                None => (j.stage_label(), p.accent, v),
            }
        };
        foot(cr, k, st, &left, lc, &keys);
        return Ok(());
    }
    // ---- waiting
    if !st.queue.is_empty() {
        k.caption(cr, EDGE, y + 14.0, "Next");
        y += 28.0;
        for q in &st.queue {
            let cy = y + ROW1 / 2.0;
            k.i.draw_centered(cr, if q.aur { G_AUR } else { G_PKG }, EDGE + 8.0, cy, if q.aur { p.mauve } else { p.sky });
            let rw = k.right(cr, "waiting", W - EDGE, cy, k.quiet);
            k.one(cr, 48.0, cy, W - 48.0 - EDGE - rw - 10.0, &q.title(), RowState::Rest);
            y += ROW1;
        }
        y += 8.0;
    }
    // ---- earlier
    if !st.history.is_empty() {
        k.caption(cr, EDGE, y + 14.0, "Earlier");
        y += 28.0;
        for (i, h) in st.history.iter().enumerate() {
            if y + ROW1 > H - FOOT - 4.0 {
                break;
            }
            let s = RowState::of(i == st.hist_sel, false);
            k.row(cr, INSET, y, W - INSET * 2.0, ROW1, s);
            let cy = y + ROW1 / 2.0;
            let (g, c) = match h.state.as_str() {
                "done" => (ui::G_CHECK, p.green),
                "cancelled" => (G_STOP, k.quiet),
                _ => (G_CROSS, p.red),
            };
            k.i.draw_centered(cr, g, EDGE + 8.0, cy, c);
            let rw = k.right(cr, &ago(if h.ended > 0 { h.ended } else { h.id }), W - EDGE, cy, k.quiet_on(s));
            let what = match (&h.error, h.state.as_str()) {
                (Some(e), "failed") => format!("{}: {e}", h.title().replacen("Installing", "Couldn't install", 1).replacen("Removing", "Couldn't remove", 1)),
                (_, "cancelled") => format!("{} (stopped)", h.title().replacen("Installing", "Install", 1)),
                _ => h.title(),
            };
            k.one(cr, 48.0, cy, W - 48.0 - EDGE - rw - 10.0, &what, s);
            y += ROW1;
        }
    }
    if st.queue.is_empty() && st.history.is_empty() && st.job.is_none() {
        k.empty(cr, W, (FIELD_Y + H - FOOT) / 2.0, G_PKG, "Nothing has been installed yet", "What you install or remove shows up here");
    }

    if let Some((b, _)) = &st.blocked {
        let keys: &[(&str, &str)] = if *b == dusk_pkg::Block::StaleLock { &[("c", "clear the lock"), ("Esc", "not now")] } else { &[("r", "try again"), ("Esc", "not now")] };
        let left = if st.clearing { "Clearing the lock…" } else { b.title() };
        foot(cr, k, st, left, p.peach, keys);
        return Ok(());
    }
    let left = match (st.armed, lit.map(|h| h.state.as_str()), &st.job) {
        (Some("stop"), _, _) => ("Press again to stop it".to_string(), p.red),
        (_, Some("failed"), _) => ("It didn't work".to_string(), p.red),
        (_, _, Some(j)) => (j.stage_label(), p.accent),
        (_, Some("cancelled"), _) => ("You stopped it".to_string(), p.subtext0),
        (_, Some(_), _) => ("Done".to_string(), p.green),
        _ => (String::new(), p.accent),
    };
    let stop = st.job.as_ref().is_some_and(|j| j.can_stop());
    let mut keys: Vec<(&str, &str)> = vec![];
    if st.armed == Some("stop") {
        keys = vec![("x", "stop it"), ("Esc", "let it run")];
    } else {
        if lit.is_some() {
            keys.push(("⏎", if lit.is_some_and(|h| h.state == "failed") { "see why" } else { "log" }));
        }
        if lit.is_some_and(|h| h.state != "done") {
            keys.push(("r", "retry"));
        }
        if stop {
            keys.push(("x", "stop"));
        }
        keys.push(("?", "all keys"));
    }
    foot(cr, k, st, &left.0, left.1, &keys);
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

    #[test]
    fn views_go_round() {
        let mut st = St::new(vec![], HashSet::new(), updates::View::new(Default::default()));
        let (tx, _rx) = channel();
        // typing: Tab leaves the field, digits are text
        key(&mut st, Key::Char('3'), false, &tx);
        assert!(st.tab == Tab::Search && st.query == "3");
        for t in [Tab::Installed, Tab::Updates, Tab::Activity, Tab::Search] {
            key(&mut st, Key::Tab, false, &tx);
            assert!(st.tab == t);
        }
        key(&mut st, Key::Char('3'), false, &tx);
        assert!(st.tab == Tab::Updates);
        // a job has pacman: updating waits
        st.upd = updates::View::new(dusk_core::updates::Report { pkgs: vec![dusk_core::updates::Pkg { name: "linux".into(), old: "1".into(), new: "2".into(), aur: false }], checked: 1, ..Default::default() });
        // (asked of the view only: the popup itself would queue a real upgrade)
        assert_eq!(st.upd.key(Key::Char('u'), false), updates::Act::Update);
        st.job = Some(Job::new("install", vec!["htop".into()], false));
        assert!(matches!(key(&mut st, Key::Char('u'), false, &tx), Then::Stay));
        assert!(st.note.is_some());
    }

    #[test]
    fn questions_are_read() {
        assert_eq!(yes_no(":: Proceed with installation? [Y/n]"), Some(("Proceed with installation?", true)));
        assert_eq!(yes_no("==> Remove make dependencies? [y/N]"), Some(("Remove make dependencies?", false)));
        assert_eq!(yes_no("Enter a number (default=1):"), None);
        assert_eq!(default_of("Enter a number (default=1):"), Some("1"));
        let list: Vec<String> = [":: There are 3 providers available for jack:", ":: Repository extra", "   1) jack2  2) pipewire-jack", ":: Repository AUR", "   3) jack1", ""].map(String::from).into();
        assert_eq!(choice(&list, "2").as_deref(), Some("2) pipewire-jack · from extra"));
        assert_eq!(choice(&list, "3").as_deref(), Some("3) jack1 · from the AUR"));
        assert_eq!(choice(&list, ""), None);
        let mut j = Job { question: Some("Enter a number (default=1):".into()), line: "Enter a number (default=1): 3".into(), ..Job::new("install", vec!["x".into()], true) };
        assert_eq!(typed(&j, "Enter a number (default=1):"), "3");
        assert_eq!(about(&j, &list), "yay asks which jack to use · ⏎ alone takes 1");
        j.question = Some(":: Proceed with installation? [Y/n]".into());
        let sizes: Vec<String> = ["Packages (2) a-1  b-2", "Total Download Size:    28.41 MiB"].map(String::from).into();
        assert_eq!(about(&j, &sizes), "yay asks · 2 packages, 28.41 MiB to download");
        assert_eq!(yes_no_words(&j, "Proceed with installation?", true).2, "⏎ installs x");
        assert_eq!(yes_no_words(&j, "Remove it?", false).2, "⏎ answers no");
        let up = Job::new("upgrade", vec![], true);
        assert_eq!(yes_no_words(&up, "Proceed with installation?", true).2, "⏎ updates the system");
        assert_eq!(live_percent(" obs-studio-31.0.0-2   17.6 MiB 14.2 MiB/s 00:01 [######----]  62%"), Some(62.0));
        assert_eq!(live_percent("resolving dependencies..."), None);
    }

    /// The Updates view, full and empty: DUSK_PKG_PNG=dir cargo test -p dusk-pick packages::tests::pictures
    #[test]
    fn pictures() {
        use dusk_core::updates::{News, Pkg, Report};
        let Ok(dir) = std::env::var("DUSK_PKG_PNG") else { return };
        let cfg = Config::load();
        let (k, mono) = (Kit::new(&cfg), Font::new(&cfg.font));
        let pk = |n: &str, old: &str, new: &str, aur| Pkg { name: n.into(), old: old.into(), new: new.into(), aur };
        let mut pkgs: Vec<Pkg> = ["cairo", "firefox", "harfbuzz", "linux", "linux-headers", "mesa", "networkmanager", "pipewire", "systemd", "wireplumber"].iter().map(|n| pk(n, "1.18.4-1", "1.18.6-1", false)).collect();
        pkgs.push(pk("prism-download-manager-bin", "1.3.2-1", "1.4.0-1", true));
        pkgs.push(pk("webkit2gtk-4.1-with-a-long-name", "2.54.4.r120.gabcdef-1", "2.54.6.r12.gfedcba9-1", true));
        let news = vec![News { title: "A package needs something done by hand before updating".into(), link: String::new(), date: "2026-12-11".into(), when: 1 }];
        let now = dusk_pkg::now_ms() / 1000;
        for (name, r) in [("full", Report { pkgs, news, checked: now - 720, error: None }), ("empty", Report { checked: now, ..Default::default() })] {
            let mut st = St::new(vec![], HashSet::new(), updates::View::new(r));
            st.view(Tab::Updates);
            let surf = x::new_surface(W as u16, H as u16);
            paint(&cairo::Context::new(&surf).unwrap(), &k, &mono, &st).unwrap();
            surf.write_to_png(&mut std::fs::File::create(format!("{dir}/{name}.png")).unwrap()).unwrap();
        }
        // Activity: installing, waiting for you, typing the answer
        let log = ":: Synchronizing package databases...\n core is up to date\n extra is up to date\n:: Starting full system upgrade...\nresolving dependencies...\nlooking for conflicting packages...\n\nPackages (2) qt6-svg-6.8.1-1  obs-studio-31.0.0-2\n\nTotal Download Size:    28.41 MiB\n:: Proceed with installation? [Y/n] y\n:: Retrieving packages...\nwarning: a mirror was slow\nerror: one thing failed";
        let job = Job { state: "running".into(), stage: "download".into(), percent: Some(62.0), speed: "14.2 MiB/s".into(), started: dusk_pkg::now_ms(), line: " obs-studio-31.0.0-2   17.6 MiB 14.2 MiB/s 00:01 [######----]  62%".into(), ..Job::new("install", vec!["obs-studio".into()], false) };
        let ask = Job { question: Some("Enter a number (default=1):".into()), stage: "sync".into(), percent: None, line: "Enter a number (default=1): ".into(), ..job.clone() };
        let yn = Job { question: Some(":: Proceed with installation? [Y/n]".into()), line: ":: Proceed with installation? [Y/n] ".into(), ..ask.clone() };
        let picks = ":: Resolving dependencies...\n:: There are 3 providers available for jack:\n:: Repository extra\n    1) jack2  2) pipewire-jack\n:: Repository AUR\n    3) jack1\n";
        let proceed = "resolving dependencies...\nPackages (2) qt6-svg-6.8.1-1  obs-studio-31.0.0-2\nTotal Download Size:    28.41 MiB";
        let upgrade = Job { kind: "upgrade".into(), pkgs: vec![], ..job.clone() };
        for (name, j, term, out) in [("upgrade", upgrade, false, log), ("running", job.clone(), false, log), ("asks", yn, true, proceed), ("waiting", ask.clone(), false, picks), ("typing", Job { line: "Enter a number (default=1): 3".into(), ..ask }, true, picks)] {
            let mut st = St::new(vec![], HashSet::new(), updates::View::new(Report::default()));
            st.view(Tab::Activity);
            st.tail = out.lines().map(String::from).collect();
            st.job = Some(j);
            st.term = term;
            let surf = x::new_surface(W as u16, H as u16);
            paint(&cairo::Context::new(&surf).unwrap(), &k, &mono, &st).unwrap();
            surf.write_to_png(&mut std::fs::File::create(format!("{dir}/activity-{name}.png")).unwrap()).unwrap();
        }
        // it couldn't start (a left-over lock), and it failed (signatures: the keyring)
        let bad = Job { state: "failed".into(), stage: "install".into(), percent: Some(40.0), ended: dusk_pkg::now_ms(), trouble: "keyring".into(), error: Some("A signature couldn't be checked: the keyring is out of date".into()), ..job };
        for (name, blocked, failed) in [("blocked", Some((dusk_pkg::Block::StaleLock, bad.clone())), None), ("failed", None, Some(bad))] {
            let mut st = St::new(vec![], HashSet::new(), updates::View::new(Report::default()));
            st.view(Tab::Activity);
            st.tail = log.lines().map(String::from).collect();
            st.blocked = blocked;
            st.failed = failed;
            st.history = vec![Job { state: "done".into(), ended: dusk_pkg::now_ms(), ..Job::new("install", vec!["handbrake".into()], false) }];
            let surf = x::new_surface(W as u16, H as u16);
            paint(&cairo::Context::new(&surf).unwrap(), &k, &mono, &st).unwrap();
            surf.write_to_png(&mut std::fs::File::create(format!("{dir}/activity-{name}.png")).unwrap()).unwrap();
        }
    }
}
