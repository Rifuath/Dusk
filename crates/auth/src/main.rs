//! dusk-auth — the password prompt for apps that need admin rights (a polkit agent).
//!
//! Apps ask polkit ("may this user install software?"); polkit asks the agent of your
//! session to confirm it's you. Without an agent the request just fails (pkexec's error 127,
//! "no polkit authentication agent"). dusk-auth registers as that agent and shows a popup:
//! what's asking, the command, your password. polkit's own helper checks the password; it
//! isn't kept anywhere.
//!
//!   dusk-auth      (started with i3; one per session, a new one replaces the old)

mod backdrop;
mod helper;
mod prompt;

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use zbus::zvariant::{OwnedValue, Value};

const PATH: &str = "/org/dusk/PolicyKit1/AuthenticationAgent";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.PolicyKit1.Error")]
enum PkError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Failed(String),
    Cancelled(String),
}

#[derive(Default)]
struct Agent {
    /// Requests in progress, by cookie: set to cancel one (polkit's CancelAuthentication).
    open: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    /// One popup at a time; others wait their turn.
    turn: Arc<Mutex<()>>,
}

/// uid → login name, from /etc/passwd.
fn user_name(uid: u32) -> Option<String> {
    std::fs::read_to_string("/etc/passwd").ok()?.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.get(2)?.parse::<u32>().ok()? == uid).then(|| f[0].to_string())
    })
}

/// Group members (for a "unix-group" identity), from /etc/group.
fn in_group(gid: u32, user: &str) -> bool {
    std::fs::read_to_string("/etc/group").ok().is_some_and(|g| {
        g.lines().any(|l| {
            let f: Vec<&str> = l.split(':').collect();
            f.get(2).and_then(|x| x.parse::<u32>().ok()) == Some(gid) && f.get(3).is_some_and(|m| m.split(',').any(|u| u == user))
        })
    })
}

fn my_uid() -> u32 {
    std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX)
}

/// Whose password to ask for: you when you're one of the allowed identities (or in an allowed
/// group), else the first allowed user (often root).
fn pick_user(identities: &[(String, HashMap<String, OwnedValue>)]) -> Option<String> {
    let me = my_uid();
    let my_name = user_name(me);
    let num = |m: &HashMap<String, OwnedValue>, k: &str| m.get(k).and_then(|v| v.downcast_ref::<u32>().ok());
    let mut first = None;
    for (kind, m) in identities {
        match kind.as_str() {
            "unix-user" => {
                let Some(uid) = num(m, "uid") else { continue };
                if uid == me {
                    return my_name;
                }
                first = first.or(Some(uid));
            }
            "unix-group" => {
                if let (Some(gid), Some(n)) = (num(m, "gid"), &my_name) {
                    if in_group(gid, n) {
                        return my_name;
                    }
                }
            }
            _ => {}
        }
    }
    first.and_then(user_name)
}

fn proc_args(pid: u32) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline")).map(|b| b.split(|c| *c == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect()).unwrap_or_default()
}

fn proc_name(pid: u32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// What pkexec is about to run: its arguments without pkexec and its own options.
fn pkexec_command(argv: &[String]) -> Option<String> {
    let mut it = argv.iter().skip(1).peekable();
    while let Some(a) = it.peek() {
        match a.as_str() {
            "--user" | "-u" => {
                it.next();
                it.next();
            }
            a if a.starts_with("--") => {
                it.next();
            }
            _ => break,
        }
    }
    let rest: Vec<&str> = it.map(String::as_str).collect();
    (!rest.is_empty()).then(|| rest.join(" "))
}

/// Who's asking and, for pkexec, the command. polkit only tells us process ids: the subject
/// (the app the answer is for) and the caller (who asked polkit: pkexec, for pkexec).
fn requester(details: &HashMap<String, String>) -> (Option<String>, Option<String>) {
    let pid = |k: &str| details.get(k).and_then(|p| p.parse::<u32>().ok());
    let app = pid("polkit.subject-pid").and_then(proc_name);
    let command = pid("polkit.caller-pid").map(proc_args).filter(|a| a.first().is_some_and(|a0| a0.rsplit('/').next() == Some("pkexec"))).and_then(|a| pkexec_command(&a));
    (app, command)
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    async fn begin_authentication(
        &self,
        action_id: String,
        message: String,
        _icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> Result<(), PkError> {
        let user = pick_user(&identities).ok_or_else(|| PkError::Failed("no user to ask".into()))?;
        let (app, command) = requester(&details);
        let detail = command.map(|c| format!("$ {c}")).unwrap_or_else(|| action_id.clone());
        let req = prompt::Request {
            title: "Admin rights needed".into(),
            app,
            message,
            detail,
            label: format!("Password for {user}"),
            ok: "Allow".into(),
            icon: prompt::SHIELD,
            admin: true,
            error: None,
        };
        let flag = Arc::new(AtomicBool::new(false));
        self.open.lock().unwrap().insert(cookie.clone(), flag.clone());

        // the popup runs on its own thread; this call waits for its answer
        let (tx, rx) = async_channel::bounded::<Result<bool, String>>(1);
        let turn = self.turn.clone();
        let cookie_for_check = cookie.clone();
        std::thread::spawn(move || {
            let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
            let mut check = |pw: &str| helper::check(&user, &cookie_for_check, pw);
            let r = if flag.load(Ordering::SeqCst) { Ok(false) } else { prompt::ask(&req, &flag, &mut check).map(|p| p.is_some()).map_err(|e| e.to_string()) };
            let _ = tx.send_blocking(r);
        });
        let r = rx.recv().await.unwrap_or(Ok(false));
        self.open.lock().unwrap().remove(&cookie);
        match r {
            Ok(true) => Ok(()),
            Ok(false) => Err(PkError::Cancelled("cancelled".into())),
            Err(e) => Err(PkError::Failed(e)),
        }
    }

    async fn cancel_authentication(&self, cookie: String) {
        if let Some(f) = self.open.lock().unwrap().get(&cookie) {
            f.store(true, Ordering::SeqCst);
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    dusk_core::sys::replace_previous_instance("dusk-auth");
    let conn = match dusk_core::sys::bus_socket(true) {
        // our own socket: see dusk_core::sys::bus_socket
        Ok(s) => zbus::blocking::connection::Builder::async_io_unix_stream(s),
        Err(_) => zbus::blocking::connection::Builder::system()?,
    }
    .serve_at(PATH, Agent::default())?.build()?;

    // register for this login session (or, without one, for our process)
    let mut subject: HashMap<&str, Value> = HashMap::new();
    let kind = match std::env::var("XDG_SESSION_ID").ok().filter(|s| !s.is_empty()) {
        Some(sid) => {
            subject.insert("session-id", Value::from(sid));
            "unix-session"
        }
        None => {
            subject.insert("pid", Value::from(std::process::id()));
            subject.insert("start-time", Value::from(0u64));
            "unix-process"
        }
    };
    let locale = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into());
    conn.call_method(
        Some("org.freedesktop.PolicyKit1"),
        "/org/freedesktop/PolicyKit1/Authority",
        Some("org.freedesktop.PolicyKit1.Authority"),
        "RegisterAuthenticationAgent",
        &((kind, subject), locale.as_str(), PATH),
    )
    .map_err(|e| format!("couldn't register with polkit (is another agent running?): {e}"))?;

    // requests arrive on zbus's own threads; nothing else to do here
    loop {
        std::thread::park();
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dusk-auth: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkexec_commands() {
        let v = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(pkexec_command(&v("pkexec /usr/bin/pacman -U x.pkg")).as_deref(), Some("/usr/bin/pacman -U x.pkg"));
        assert_eq!(pkexec_command(&v("/usr/bin/pkexec --disable-internal-agent --user root ls /root")).as_deref(), Some("ls /root"));
        assert_eq!(pkexec_command(&v("pkexec")), None);
    }

    #[test]
    fn asks_for_you_when_allowed() {
        let me = my_uid();
        let mut m = HashMap::new();
        m.insert("uid".to_string(), OwnedValue::from(me));
        let mut root = HashMap::new();
        root.insert("uid".to_string(), OwnedValue::from(0u32));
        let ids = vec![("unix-user".to_string(), root), ("unix-user".to_string(), m)];
        assert_eq!(pick_user(&ids), user_name(me));
        assert_eq!(user_name(0).as_deref(), Some("root"));
    }
}
