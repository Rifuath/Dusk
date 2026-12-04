//! Notifications through `notify-send` (shown by dusk-notify, or any other daemon).

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const APP: &str = "LocalSend";

/// Show (or update, when `id` is given) a notification; returns its id.
pub fn show(id: Option<u32>, icon: &str, title: &str, body: &str, secs: u32) -> Option<u32> {
    let mut c = Command::new("notify-send");
    c.args(["-a", APP, "-i", icon, "-p", "-t", &(secs * 1000).to_string()]);
    if let Some(id) = id {
        c.args(["-r", &id.to_string()]);
    }
    let out = c.arg("--").arg(title).arg(body).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok().or(id)
}

/// Close a notification we showed.
pub fn close(id: u32) {
    let _ = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.Notifications",
            "--object-path",
            "/org/freedesktop/Notifications",
            "--method",
            "org.freedesktop.Notifications.CloseNotification",
            &id.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// A notification with buttons; waits up to `secs` for one to be pressed and returns its key
/// ("accept"), or None when dismissed or timed out.
pub fn ask(icon: &str, title: &str, body: &str, actions: &[(&str, &str)], secs: u64) -> Option<String> {
    let mut c = Command::new("notify-send");
    c.args(["-a", APP, "-i", icon, "-t", &(secs * 1000).to_string(), "--wait"]);
    for (k, label) in actions {
        c.arg("-A").arg(format!("{k}={label}"));
    }
    let mut child = c.arg("--").arg(title).arg(body).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(secs + 2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut s = String::new();
    use std::io::Read;
    child.stdout.take()?.read_to_string(&mut s).ok()?;
    let k = s.trim().to_string();
    actions.iter().any(|(a, _)| *a == k).then_some(k)
}

/// A notification with one button that runs `then` when pressed (in the background).
pub fn offer(icon: &str, title: &str, body: &str, button: &str, then: impl FnOnce() + Send + 'static) {
    let (icon, title, body, button) = (icon.to_string(), title.to_string(), body.to_string(), button.to_string());
    std::thread::spawn(move || {
        if ask(&icon, &title, &body, &[("go", &button)], 15).is_some() {
            then();
        }
    });
}
