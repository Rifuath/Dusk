//! dusk-send — LocalSend for Dusk. Phones and PCs running LocalSend see this machine; what
//! they send waits for your Accept in a notification and lands in Downloads, sorted into
//! Pictures, Videos, Music, Documents, Archives, Apps and Other.
//!
//!   dusk-send daemon [--force]   receive (started at login when on; --force ignores the setting)
//!   dusk-send on | off           turn receiving on or off (and remember it)
//!   dusk-send status             exit 0 when receiving
//!   dusk-send scan [SECS]        print nearby devices as JSON lines while looking (default 30 s)
//!   dusk-send to IP PORT PROTO NAME [--text T] [FILE…]   send to one device
//!   dusk-send [FILE…]            open the send popup with these files (file manager action)

mod daemon;
mod discover;
mod http;
mod note;
mod proto;
mod send;
mod sort;
mod tls;

use proto::{Info, Peer};
use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How we describe ourselves to other devices.
pub fn my_info(cfg: &dusk_core::Config, fingerprint: &str) -> Info {
    Info {
        alias: cfg.localsend.alias(),
        version: "2.1".into(),
        device_model: Some("Dusk".into()),
        device_type: Some("desktop".into()),
        fingerprint: fingerprint.into(),
        port: Some(proto::PORT),
        protocol: Some("https".into()),
        download: Some(false),
        announce: None,
    }
}

fn running() -> bool {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let Some(pid) = std::fs::read_to_string(format!("{dir}/dusk-send.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok()) else {
        return false;
    };
    pid != std::process::id() && std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "dusk-send")
}

fn set_enabled(on: bool) {
    let mut cfg = dusk_core::Config::load();
    if cfg.localsend.enabled != on {
        cfg.localsend.enabled = on;
        let _ = cfg.save();
    }
    if on {
        if !running() {
            let _ = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "dusk-send".into())).arg("daemon").spawn();
        }
    } else {
        let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
        if running() {
            if let Some(pid) = std::fs::read_to_string(format!("{dir}/dusk-send.pid")).ok().map(|s| s.trim().to_string()) {
                let _ = std::process::Command::new("kill").arg(pid).status();
            }
        }
    }
}

/// Look for devices: our own multicast hello (answers come by multicast when we aren't
/// receiving), plus what the receiving service has heard. One JSON line per new device.
fn scan(secs: u64) {
    let cfg = dusk_core::Config::load();
    let me = my_info(&cfg, &tls::fingerprint());
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = std::io::stdout();
    let mut emit = |p: Peer| -> bool {
        let key = if p.fingerprint.is_empty() { format!("{}:{}", p.ip, p.port) } else { p.fingerprint.clone() };
        // false once the popup has closed (stdout gone)
        !seen.insert(key) || writeln!(out, "{}", serde_json::to_string(&p).unwrap_or_default()).and_then(|_| out.flush()).is_ok()
    };
    let sock = discover::socket().ok();
    if let Some(s) = &sock {
        let _ = s.set_read_timeout(Some(Duration::from_millis(400)));
    }
    let start = Instant::now();
    let mut next_hello = start;
    let mut buf = [0u8; 4096];
    while start.elapsed() < Duration::from_secs(secs) {
        if Instant::now() >= next_hello {
            if let Some(s) = &sock {
                discover::announce(s, &me, true);
            }
            next_hello = Instant::now() + Duration::from_secs(if start.elapsed() < Duration::from_secs(5) { 2 } else { 6 });
        }
        // devices that talked to the service in the last few minutes
        for p in proto::load_peers(240) {
            if !emit(p) {
                return;
            }
        }
        match &sock {
            Some(s) => {
                if let Ok((n, from)) = s.recv_from(&mut buf) {
                    if let Some((p, _)) = discover::parse(&buf[..n], from, &me) {
                        if !emit(p) {
                            return;
                        }
                    }
                }
            }
            None => std::thread::sleep(Duration::from_millis(400)),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r: tls::Res<()> = match args.first().map(String::as_str) {
        Some("daemon") => daemon::run(args.iter().any(|a| a == "--force")),
        Some(w @ ("on" | "off")) => {
            set_enabled(w == "on");
            Ok(())
        }
        Some("status") => std::process::exit(if running() { 0 } else { 1 }),
        Some("scan") => {
            scan(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30));
            Ok(())
        }
        Some("to") if args.len() >= 5 => {
            let peer = Peer {
                ip: args[1].clone(),
                port: args[2].parse().unwrap_or(proto::PORT),
                protocol: args[3].clone(),
                alias: args[4].clone(),
                device_type: String::new(),
                device_model: String::new(),
                fingerprint: String::new(),
                seen: 0,
            };
            let mut text = None;
            let mut files = vec![];
            let mut it = args[5..].iter();
            while let Some(a) = it.next() {
                if a == "--text" {
                    text = it.next().cloned();
                } else {
                    files.push(PathBuf::from(a));
                }
            }
            send::send(&peer, &files, text)
        }
        Some("-h" | "--help" | "help") => {
            println!("usage: dusk-send daemon | on | off | status | scan [SECS] | to IP PORT PROTO NAME [--text T] [FILE…] | [FILE…]");
            Ok(())
        }
        _ => {
            // file manager action: the popup, with these files picked
            let files: Vec<String> = args.iter().filter_map(|a| std::fs::canonicalize(a.strip_prefix("file://").unwrap_or(a)).ok()).map(|p| p.display().to_string()).collect();
            let _ = std::process::Command::new("dusk-pick").arg("send").args(files).spawn();
            Ok(())
        }
    };
    if let Err(e) = r {
        eprintln!("dusk-send: {e}");
        std::process::exit(1);
    }
}
