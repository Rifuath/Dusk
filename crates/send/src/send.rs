//! The sending side: offer files (or a text message) to a device, then upload each one once
//! it's accepted. HTTP goes through curl (LocalSend devices use self-signed certificates, so
//! `-k`: the offer itself is what the other side checks and accepts).

use crate::note;
use crate::proto::{self, FileMeta, Peer, Prepare, Prepared};
use crate::sort;
use crate::tls::Res;
use dusk_core::now;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const ICON: &str = "document-send";

/// POST `body` (or a file) to `url`; returns (status, response body).
fn post(url: &str, body: Option<&[u8]>, file: Option<&PathBuf>, timeout: u32) -> Res<(u16, String)> {
    let mut c = Command::new("curl");
    c.args(["-sk", "-X", "POST", "--max-time", &timeout.to_string(), "--connect-timeout", "5", "-w", "\n%{http_code}"]);
    // show who we are: the receiver checks our certificate against the fingerprint we sent
    if let Some((cert, key)) = crate::tls::files() {
        c.arg("--cert").arg(cert).arg("--key").arg(key);
    }
    match (body, file) {
        (_, Some(f)) => {
            c.args(["-H", "Content-Type: application/octet-stream", "--data-binary"]).arg(format!("@{}", f.display()));
        }
        (Some(_), _) => {
            c.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
        }
        _ => {}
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
        note::show(None, ICON, "Nothing to send", "Those files couldn't be read.", 6);
        return Ok(());
    }
    let total: u64 = paths.keys().map(|k| metas[k].size).sum();
    let cats: Vec<&str> = paths.keys().map(|k| sort::category(&metas[k].file_name, &metas[k].file_type)).collect();
    let what = if paths.is_empty() { "a message".to_string() } else { format!("{} ({})", sort::describe(&cats), sort::human(total)) };
    let n = note::show(None, ICON, &format!("Waiting for {to}…"), &format!("Offering {what}. They need to accept."), 120);

    let offer = serde_json::to_vec(&Prepare { info: me, files: metas.clone() })?;
    let (code, body) = post(&peer.url("prepare-upload"), Some(&offer), None, 120)?;
    let say = |title: &str, body: &str| {
        note::show(n, ICON, title, body, 8);
    };
    let prepared: Prepared = match code {
        200 => serde_json::from_str(&body)?,
        204 => {
            say(&format!("Sent to {to}"), if paths.is_empty() { "Message delivered." } else { "They already had everything." });
            return Ok(());
        }
        403 => {
            say(&format!("{to} declined"), "Nothing was sent.");
            return Ok(());
        }
        409 => {
            say(&format!("{to} is busy"), "Another transfer is running there; try again in a moment.");
            return Ok(());
        }
        401 => {
            say(&format!("{to} wants a PIN"), "Turn off \"Require PIN\" in LocalSend there.");
            return Ok(());
        }
        0 => {
            say(&format!("Couldn't reach {to}"), "Is LocalSend open there, on the same network?");
            return Ok(());
        }
        c => {
            say(&format!("{to} said no ({c})"), "Nothing was sent.");
            return Ok(());
        }
    };

    // ---- the uploads, smallest first so the count moves
    let mut ids: Vec<&String> = prepared.files.keys().filter(|k| paths.contains_key(*k)).collect();
    ids.sort_by_key(|k| metas[*k].size);
    let mut sent = 0u64;
    let _progress = Progress;
    for (i, id) in ids.iter().enumerate() {
        let m = &metas[*id];
        let pct = (sent * 100).checked_div(total).unwrap_or(0);
        now::set_transfer(Some(&now::Transfer {
            title: format!("{} to {to}", sort::describe(&cats)),
            detail: format!("{} of {} · {}", i + 1, ids.len(), m.file_name),
            percent: (i > 0).then_some(pct.min(100) as u8),
            receiving: false,
        }));
        note::show(n, ICON, &format!("Sending to {to}"), &format!("{} of {} · {} · {pct}%", i + 1, ids.len(), m.file_name), 600);
        let url = format!("{}?sessionId={}&fileId={}&token={}", peer.url("upload"), prepared.session_id, id, prepared.files[*id]);
        let (code, _) = post(&url, None, Some(&paths[*id]), 24 * 3600)?;
        if code != 200 {
            let _ = post(&format!("{}?sessionId={}", peer.url("cancel"), prepared.session_id), Some(b""), None, 5);
            say(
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
