//! The sending side: offer files (or a text message) to a device, then upload each one once
//! it's accepted. HTTP goes through curl (LocalSend devices use self-signed certificates, so
//! `-k`: the offer itself is what the other side checks and accepts).

use crate::note;
use crate::proto::{self, FileMeta, Peer, Prepare, Prepared};
use crate::sort;
use crate::tls::Res;
use dusk_core::{now, volume::ERROR_HINT};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const ICON: &str = "document-send";

/// curl with what every request here needs: -k, a timeout, our certificate, the status code last.
fn curl(timeout: u32) -> Command {
    let mut c = Command::new("curl");
    c.args(["-sk", "-X", "POST", "--max-time", &timeout.to_string(), "--connect-timeout", "5", "-w", "\n%{http_code}"]);
    // show who we are: the receiver checks our certificate against the fingerprint we sent
    if let Some((cert, key)) = crate::tls::files() {
        c.arg("--cert").arg(cert).arg("--key").arg(key);
    }
    c
}

/// POST a JSON `body` (or nothing) to `url`; returns (status, response body).
fn post(url: &str, body: Option<&[u8]>, timeout: u32) -> Res<(u16, String)> {
    let mut c = curl(timeout);
    if body.is_some() {
        c.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
    }
    let mut child = c.arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    if let (Some(b), Some(mut i)) = (body, child.stdin.take()) {
        i.write_all(b)?;
    }
    let out = child.wait_with_output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (resp, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    Ok((code.trim().parse().unwrap_or(0), resp.to_string()))
}

/// Upload a file, fed to curl a piece at a time (`--data-binary @file` read it all into memory
/// first, and said nothing until it was through); `on(bytes so far)` after every piece.
fn upload(url: &str, path: &PathBuf, size: u64, mut on: impl FnMut(u64)) -> Res<u16> {
    let mut c = curl(24 * 3600);
    // a known length, not chunked (LocalSend apps want Content-Length), and no 100-continue wait
    c.args(["-T", "-", "-H", "Content-Type: application/octet-stream", "-H", "Transfer-Encoding:", "-H", "Expect:"]);
    c.arg("-H").arg(format!("Content-Length: {size}"));
    let mut file = std::fs::File::open(path)?;
    let mut child = c.arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let (mut buf, mut done) = (vec![0u8; 256 * 1024], 0u64);
    while done < size {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 || stdin.write_all(&buf[..n]).is_err() {
            break; // the file shrank, or curl gave up (its code says why)
        }
        done += n as u64;
        on(done);
    }
    drop(stdin);
    let out = child.wait_with_output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let code = text.rsplit_once('\n').map_or(&*text, |(_, c)| c).trim().parse().unwrap_or(0);
    Ok(if done < size && code == 200 { 0 } else { code })
}

/// "4 s", "3 min", "1 h 5 min"
fn left(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs.div_ceil(60)),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

/// Takes the progress off the bar however the sending ends.
struct Progress;

impl Drop for Progress {
    fn drop(&mut self) {
        now::set_transfer(None);
    }
}

pub fn send(peer: &Peer, files: &[PathBuf], text: Option<String>) -> Res<()> {
    let cfg = dusk_core::Config::load();
    let me = crate::my_info(&cfg, &crate::tls::fingerprint());
    let to = &peer.alias;

    // ---- the offer
    let mut metas: HashMap<String, FileMeta> = HashMap::new();
    let mut paths: HashMap<String, PathBuf> = HashMap::new();
    if let Some(t) = &text {
        let id = proto::random_hex(8);
        metas.insert(id.clone(), FileMeta { id, file_name: "message.txt".into(), size: t.len() as u64, file_type: "text/plain".into(), sha256: None, preview: Some(t.clone()) });
    }
    for f in files {
        let Ok(m) = std::fs::metadata(f) else {
            continue;
        };
        if !m.is_file() {
            continue;
        }
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        let id = proto::random_hex(8);
        metas.insert(id.clone(), FileMeta { id: id.clone(), file_type: sort::mime(&name).into(), file_name: name, size: m.len(), sha256: None, preview: None });
        paths.insert(id, f.clone());
    }
    if metas.is_empty() {
        note::show_with(None, ICON, "Nothing to send", "Those files couldn't be read.", 6, &[ERROR_HINT]);
        return Ok(());
    }
    let total: u64 = paths.keys().map(|k| metas[k].size).sum();
    let cats: Vec<&str> = paths.keys().map(|k| sort::category(&metas[k].file_name, &metas[k].file_type)).collect();
    let what = if paths.is_empty() { "a message".to_string() } else { format!("{} ({})", sort::describe(&cats), sort::human(total)) };
    let n_id = note::show(None, ICON, &format!("Waiting for {to}…"), &format!("Offering {what}. They need to accept."), 120);

    let offer = serde_json::to_vec(&Prepare { info: me, files: metas.clone() })?;
    let (code, body) = post(&peer.url("prepare-upload"), Some(&offer), 120)?;
    let say = |title: &str, body: &str| {
        note::show(n_id, ICON, title, body, 8);
    };
    let failed = |title: &str, body: &str| {
        note::show_with(n_id, ICON, title, body, 8, &[ERROR_HINT]);
    };
    let prepared: Prepared = match code {
        200 => serde_json::from_str(&body)?,
        204 => {
            say(&format!("Sent to {to}"), if paths.is_empty() { "Message delivered." } else { "They already had everything." });
            return Ok(());
        }
        403 => {
            failed(&format!("{to} declined"), "Nothing was sent.");
            return Ok(());
        }
        409 => {
            failed(&format!("{to} is busy"), "Another transfer is running there; try again in a moment.");
            return Ok(());
        }
        401 => {
            failed(&format!("{to} wants a PIN"), "Turn off \"Require PIN\" in LocalSend there.");
            return Ok(());
        }
        0 => {
            failed(&format!("Couldn't reach {to}"), "Is LocalSend open there, on the same network?");
            return Ok(());
        }
        c => {
            failed(&format!("{to} said no ({c})"), "Nothing was sent.");
            return Ok(());
        }
    };

    // ---- the uploads, smallest first so the count moves
    let mut ids: Vec<&String> = prepared.files.keys().filter(|k| paths.contains_key(*k)).collect();
    ids.sort_by_key(|k| metas[*k].size);
    let mut sent = 0u64;
    let _progress = Progress;
    let start = std::time::Instant::now();
    let mut last: Option<std::time::Instant> = None;
    for (i, id) in ids.iter().enumerate() {
        let m = &metas[*id];
        let url = format!("{}?sessionId={}&fileId={}&token={}", peer.url("upload"), prepared.session_id, id, prepared.files[*id]);
        // the whole transfer, by bytes, about once a second: the bar, and the notification
        let code = upload(&url, &paths[*id], m.size, |n| {
            if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(900)) && n < m.size {
                return;
            }
            last = Some(std::time::Instant::now());
            let done = sent + n;
            let pct = (done * 100).checked_div(total).unwrap_or(0).min(100);
            let secs = start.elapsed().as_secs_f64();
            let speed = if secs > 1.0 { done as f64 / secs } else { 0.0 };
            let eta = if speed > 0.0 { format!(" · {}/s · {} left", sort::human(speed as u64), left(((total - done) as f64 / speed) as u64)) } else { String::new() };
            let files = if ids.len() > 1 { format!("{} of {} · ", i + 1, ids.len()) } else { String::new() };
            now::set_transfer(Some(&now::Transfer {
                title: format!("{} to {to}", sort::describe(&cats)),
                detail: format!("{files}{} of {}", sort::human(done), sort::human(total)),
                percent: Some(pct as u8),
                receiving: false,
            }));
            note::show(n_id, ICON, &format!("Sending to {to} · {pct}%"), &format!("{files}{}\n{} of {}{eta}", m.file_name, sort::human(done), sort::human(total)), 600);
        })?;
        if code != 200 {
            let _ = post(&format!("{}?sessionId={}", peer.url("cancel"), prepared.session_id), Some(b""), 5);
            failed(
                &format!("Sending to {to} stopped"),
                &format!("{} didn't go through ({}).", m.file_name, if code == 0 { "connection lost".into() } else { code.to_string() }),
            );
            return Ok(());
        }
        sent += m.size;
    }
    say(&format!("Sent {} to {to}", sort::describe(&cats)), &sort::human(total));
    Ok(())
}
