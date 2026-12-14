//! The receiving side: answers other devices on the network and takes offers. Every offer waits
//! for your Accept in a notification (it's declined after a minute without one); accepted files
//! are written as `name.part` and renamed when complete, sorted into the Downloads subfolders.

use crate::discover;
use crate::http::{self, Req};
use crate::note;
use crate::proto::{self, FileMeta, Info, Peer, Prepare, Prepared, API, PORT};
use crate::sort;
use crate::tls::Res;
use dusk_core::now;
use std::collections::HashMap;
use std::io::{BufReader, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ASK_SECS: u64 = 60;
const ICON: &str = "folder-download";

struct Incoming {
    meta: FileMeta,
    token: String,
    saved: Option<PathBuf>,
}

struct Session {
    id: String,
    from: String,
    ip: IpAddr,
    files: HashMap<String, Incoming>,
    total: u64,
    done_bytes: u64,
    note: Option<u32>,
    /// This transfer in the notification history.
    key: String,
    touched: Instant,
    last_note: Instant,
}

struct Shared {
    me: Info,
    root: PathBuf,
    session: Mutex<Option<Session>>,
    /// An offer is waiting for your answer.
    asking: Mutex<bool>,
}

pub fn run(force: bool) -> Res<()> {
    let cfg = dusk_core::Config::load();
    if !cfg.localsend.enabled && !force {
        return Ok(());
    }
    dusk_core::sys::replace_previous_instance("dusk-send");
    let ident = crate::tls::load()?;
    let me = crate::my_info(&cfg, &ident.fingerprint);
    let shared = Arc::new(Shared { me: me.clone(), root: cfg.localsend.dir(), session: Mutex::new(None), asking: Mutex::new(false) });

    // ---- multicast: say hello, answer others, remember who's around
    let udp = discover::socket()?;
    discover::announce(&udp, &me, true);
    {
        let me = me.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok((n, from)) = udp.recv_from(&mut buf) {
                if let Some((peer, first)) = discover::parse(&buf[..n], from, &me) {
                    proto::record_peer(peer);
                    if first {
                        discover::announce(&udp, &me, false);
                    }
                }
            }
        });
    }

    // ---- HTTPS API
    let listener = TcpListener::bind(("0.0.0.0", PORT))?;
    for stream in listener.incoming().flatten() {
        let (shared, server) = (shared.clone(), ident.server.clone());
        std::thread::spawn(move || {
            let _ = serve(stream, server, &shared);
        });
    }
    Ok(())
}

fn serve(tcp: TcpStream, server: Arc<rustls::ServerConfig>, sh: &Shared) -> Res<()> {
    let ip = tcp.peer_addr()?.ip();
    tcp.set_read_timeout(Some(Duration::from_secs(150)))?;
    let conn = rustls::ServerConnection::new(server)?;
    let mut r = BufReader::with_capacity(64 * 1024, rustls::StreamOwned::new(conn, tcp));
    while let Some(req) = http::read_head(&mut r)? {
        let (code, body) = route(&req, &mut r, ip, sh);
        http::respond(r.get_mut(), code, body.as_deref())?;
        if code >= 400 && req.method == "POST" && req.path.ends_with("/upload") {
            break; // the rest of a refused upload is still on the wire
        }
    }
    r.get_mut().conn.send_close_notify();
    let _ = r.get_mut().flush();
    Ok(())
}

type Reader = BufReader<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>;

fn route(req: &Req, r: &mut Reader, ip: IpAddr, sh: &Shared) -> (u16, Option<String>) {
    let me_json = || serde_json::to_string(&sh.me).ok();
    let path = req.path.trim_end_matches('/');
    let Some(ep) = path.strip_prefix(API).or_else(|| path.strip_prefix("/api/localsend/v1")) else {
        return (404, None);
    };
    match (req.method.as_str(), ep) {
        ("GET", "/info") => (200, me_json()),
        ("POST", "/register") => {
            if let Some(i) = http::read_body(r, req, 64 * 1024).ok().and_then(|b| serde_json::from_slice::<Info>(&b).ok()) {
                if i.fingerprint != sh.me.fingerprint {
                    proto::record_peer(Peer::from_info(&i, ip.to_string()));
                }
            }
            (200, me_json())
        }
        ("POST", "/prepare-upload") => {
            let Some(p) = http::read_body(r, req, 4 << 20).ok().and_then(|b| serde_json::from_slice::<Prepare>(&b).ok()) else {
                return (400, None);
            };
            prepare(p, ip, sh)
        }
        ("POST", "/upload") => upload(req, r, ip, sh),
        ("POST", "/cancel") => {
            let _ = http::read_body(r, req, 64 * 1024);
            let mut s = sh.session.lock().unwrap();
            let ours = s.as_ref().is_some_and(|s| s.ip == ip && req.q("sessionId").is_none_or(|id| id == s.id));
            if ours {
                // the file in flight is removed by upload() when its connection drops;
                // finished files stay (they're complete and you accepted them)
                let s = s.take().unwrap();
                now::set_transfer(None);
                note::show_with(s.note, ICON, &format!("{} cancelled", s.from), "Nothing more will arrive.", 6, &[&note::about(&s.key)]);
            }
            (200, None)
        }
        _ => (404, None),
    }
}

/// An offer: messages are shown right away; files wait for your Accept.
fn prepare(p: Prepare, ip: IpAddr, sh: &Shared) -> (u16, Option<String>) {
    let from = if p.info.alias.is_empty() { ip.to_string() } else { p.info.alias.clone() };
    if p.info.fingerprint != sh.me.fingerprint {
        proto::record_peer(Peer::from_info(&p.info, ip.to_string()));
    }
    if p.files.is_empty() {
        return (400, None);
    }

    // a text message: show it, offer to copy it; nothing to upload
    if p.files.values().all(|f| f.file_type.starts_with("text/") && f.preview.is_some()) {
        let text: Vec<String> = p.files.values().filter_map(|f| f.preview.clone()).collect();
        let text = text.join("\n\n");
        let shown: String = text.chars().take(400).collect();
        let copy = text.clone();
        note::offer("mail-message-new", &format!("Message from {from}"), &shown, "Copy", vec![], move || copy_text(&copy));
        return (204, None);
    }

    // one transfer at a time
    {
        let mut s = sh.session.lock().unwrap();
        if s.as_ref().is_some_and(|s| s.touched.elapsed() > Duration::from_secs(300)) {
            *s = None; // stale: the sender went away
        }
        if s.is_some() {
            return (409, None);
        }
    }
    {
        let mut a = sh.asking.lock().unwrap();
        if *a {
            return (409, None);
        }
        *a = true;
    }

    let total: u64 = p.files.values().map(|f| f.size).sum();
    let cats: Vec<&str> = p.files.values().map(|f| sort::category(&f.file_name, &f.file_type)).collect();
    let mut names: Vec<&str> = p.files.values().map(|f| f.file_name.as_str()).collect();
    names.sort();
    let mut list = names.iter().take(3).map(|n| sort::safe_name(n)).collect::<Vec<_>>().join(", ");
    if names.len() > 3 {
        list += &format!(" and {} more", names.len() - 3);
    }
    // one row in the history for the whole transfer: the offer, then what came of it
    let key = proto::random_hex(8);
    let asked = Instant::now();
    let answer = note::ask(
        ICON,
        &format!("{from} wants to send {}", sort::describe(&cats)),
        &format!("{list} · {}", sort::human(total)),
        &[("accept", "Accept"), ("decline", "Decline")],
        ASK_SECS,
        &[&note::about(&key)],
    );
    *sh.asking.lock().unwrap() = false;
    if answer.as_deref() != Some("accept") {
        if answer.is_none() && asked.elapsed() >= Duration::from_secs(ASK_SECS) {
            let _ = dusk_core::notes::mark_missed(&dusk_core::sys::cache_dir().join("notes"), &key);
        }
        return (403, None);
    }

    let id = proto::random_hex(16);
    let files: HashMap<String, Incoming> = p.files.into_iter().map(|(k, meta)| (k, Incoming { meta, token: proto::random_hex(16), saved: None })).collect();
    let reply = Prepared { session_id: id.clone(), files: files.iter().map(|(k, f)| (k.clone(), f.token.clone())).collect() };
    let n = note::show_with(None, ICON, &format!("Receiving from {from}"), &format!("{} · {}", sort::describe(&cats), sort::human(total)), 600, &[note::PASSING]);
    *sh.session.lock().unwrap() = Some(Session { id, from, ip, files, total, done_bytes: 0, note: n, key, touched: Instant::now(), last_note: Instant::now() });
    (200, serde_json::to_string(&reply).ok())
}

fn upload(req: &Req, r: &mut Reader, ip: IpAddr, sh: &Shared) -> (u16, Option<String>) {
    let (sid, fid, token) = (req.q("sessionId").unwrap_or(""), req.q("fileId").unwrap_or(""), req.q("token").unwrap_or(""));
    // check the ticket, and pick where this file goes
    let (dest, file, from, note_id) = {
        let mut g = sh.session.lock().unwrap();
        let Some(s) = g.as_mut().filter(|s| s.id == sid && s.ip == ip) else {
            return (403, None);
        };
        let Some(f) = s.files.get(fid).filter(|f| f.token == token && f.saved.is_none()) else {
            return (403, None);
        };
        s.touched = Instant::now();
        // pick the name and create its .part while holding the lock, so files that arrive
        // side by side with the same name get " (1)", " (2)"… instead of the same path
        let dest = sort::destination(&sh.root, &f.meta.file_name, &f.meta.file_type);
        let Ok(file) = std::fs::File::create(sort::part(&dest)) else { return (500, None) };
        (dest, file, s.from.clone(), s.note)
    };
    let part = sort::part(&dest);
    let result = (|| -> std::io::Result<u64> {
        let mut out = std::io::BufWriter::with_capacity(256 * 1024, file);
        let n = http::copy_body(r, req, &mut out, |n| {
            let mut g = sh.session.lock().unwrap();
            if let Some(s) = g.as_mut() {
                s.touched = Instant::now();
                if s.last_note.elapsed() > Duration::from_millis(900) && s.total > 0 {
                    s.last_note = Instant::now();
                    let pct = ((s.done_bytes + n) * 100 / s.total).min(100);
                    let cats: Vec<&str> = s.files.values().map(|f| sort::category(&f.meta.file_name, &f.meta.file_type)).collect();
                    now::set_transfer(Some(&now::Transfer {
                        title: format!("{} from {}", sort::describe(&cats), s.from),
                        detail: format!("{} of {}", sort::human(s.done_bytes + n), sort::human(s.total)),
                        percent: Some(pct as u8),
                        receiving: true,
                    }));
                    note::show_with(s.note, ICON, &format!("Receiving from {}", s.from), &format!("{pct}% · {} of {}", sort::human(s.done_bytes + n), sort::human(s.total)), 600, &[note::PASSING]);
                }
            }
        })?;
        out.flush()?;
        Ok(n)
    })();
    let n = match result {
        Ok(n) => n,
        Err(_) => {
            now::set_transfer(None);
            let _ = std::fs::remove_file(&part);
            return (500, None);
        }
    };
    if std::fs::rename(&part, &dest).is_err() {
        let _ = std::fs::remove_file(&part);
        return (500, None);
    }

    // the last file? then say where everything went
    let mut g = sh.session.lock().unwrap();
    let Some(s) = g.as_mut() else {
        return (200, None);
    };
    if let Some(f) = s.files.get_mut(fid) {
        f.saved = Some(dest);
    }
    s.done_bytes += n;
    if s.files.values().any(|f| f.saved.is_none()) {
        return (200, None);
    }
    let s = g.take().unwrap();
    now::set_transfer(None);
    drop(g);
    finished(&s, &sh.root, &from, note_id);
    (200, None)
}

fn finished(s: &Session, root: &std::path::Path, from: &str, note_id: Option<u32>) {
    let mut saved: Vec<PathBuf> = s.files.values().filter_map(|f| f.saved.clone()).collect();
    saved.sort();
    let cats: Vec<&str> = s.files.values().map(|f| sort::category(&f.meta.file_name, &f.meta.file_type)).collect();
    // open the one subfolder they all went to, else Downloads itself
    let folder = match saved.first().and_then(|p| p.parent()) {
        Some(d) if saved.iter().all(|p| p.parent() == Some(d)) => d.to_path_buf(),
        _ => root.to_path_buf(),
    };
    let shown = folder.strip_prefix(dusk_core::config::home()).map(|p| format!("~/{}", p.display())).unwrap_or_else(|_| folder.display().to_string());
    if let Some(id) = note_id {
        note::close(id);
    }
    let title = format!("Received {} from {from}", sort::describe(&cats));
    let names: Vec<String> = saved.iter().take(3).filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned())).collect();
    let mut list = names.join(", ");
    if saved.len() > names.len() {
        list += &format!(" and {} more", saved.len() - names.len());
    }
    // (the text of a notification is markup)
    let body = format!("{list}\nSaved to {shown}").replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let got = dusk_core::notes::Received { from: from.into(), folder: folder.clone(), count: saved.len(), files: saved.iter().take(dusk_core::notes::Received::MAX).cloned().collect() };
    let hints = vec![note::about(&s.key), note::received(&got)];
    let open = if saved.len() == 1 { saved[0].clone() } else { folder };
    note::offer(ICON, &title, &body, "Open", hints, move || {
        let _ = std::process::Command::new("xdg-open").arg(open).spawn();
    });
}

fn copy_text(t: &str) {
    if let Ok(mut c) = std::process::Command::new("xclip").args(["-selection", "clipboard"]).stdin(std::process::Stdio::piped()).spawn() {
        if let Some(mut i) = c.stdin.take() {
            let _ = i.write_all(t.as_bytes());
        }
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
}
