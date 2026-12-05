//! Checking the password: polkit's own helper does it (PAM, as root), we only pass it along.
//! Newer polkit runs the helper behind a socket (`/run/polkit/agent-helper.socket`: send the
//! user name and the request's cookie); older polkit has a setuid `polkit-agent-helper-1
//! USER` that reads the cookie. Either way it then speaks a line protocol:
//!
//!   helper → `PAM_PROMPT_ECHO_OFF Password:`   we → the password
//!   helper → `PAM_ERROR_MSG …` / `PAM_TEXT_INFO …` (shown), then `SUCCESS` or `FAILURE`

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

const SOCKET: &str = "/run/polkit/agent-helper.socket";
const HELPERS: [&str; 2] = ["/usr/lib/polkit-1/polkit-agent-helper-1", "/usr/libexec/polkit-agent-helper-1"];

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Ok,
    /// Wrong password (or PAM said no), with PAM's message when it gave one.
    Wrong(Option<String>),
    /// Couldn't talk to the helper at all.
    Broken(String),
}

/// Run the conversation on an open helper connection.
fn converse<R: BufRead, W: Write>(r: &mut R, w: &mut W, password: &str) -> Outcome {
    let mut answered = false;
    let mut said: Option<String> = None;
    let mut line = String::new();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) => return Outcome::Broken("the helper hung up".into()),
            Ok(_) => {}
            Err(e) => return Outcome::Broken(e.to_string()),
        }
        let l = line.trim_end();
        if l == "SUCCESS" {
            return Outcome::Ok;
        }
        if l == "FAILURE" {
            return Outcome::Wrong(said);
        }
        if l.starts_with("PAM_PROMPT_ECHO_OFF") || l.starts_with("PAM_PROMPT_ECHO_ON") {
            // one password; a second prompt (a code, a token) isn't something we ask for
            let reply = if answered { "" } else { password };
            answered = true;
            if writeln!(w, "{reply}").and_then(|_| w.flush()).is_err() {
                return Outcome::Broken("the helper hung up".into());
            }
        } else if let Some(m) = l.strip_prefix("PAM_ERROR_MSG ").or_else(|| l.strip_prefix("PAM_TEXT_INFO ")) {
            said = Some(m.trim().to_string());
        }
    }
}

/// Is `password` right for `user`, for the request with this `cookie`?
pub fn check(user: &str, cookie: &str, password: &str) -> Outcome {
    if let Ok(s) = UnixStream::connect(SOCKET) {
        let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
        let Ok(mut w) = s.try_clone() else { return Outcome::Broken("socket".into()) };
        if writeln!(w, "{user}\n{cookie}").is_err() {
            return Outcome::Broken("the helper socket refused us".into());
        }
        return converse(&mut BufReader::new(s), &mut w, password);
    }
    let Some(helper) = HELPERS.iter().find(|h| std::path::Path::new(h).exists()) else {
        return Outcome::Broken("polkit's helper isn't installed".into());
    };
    let Ok(mut child) = Command::new(helper).arg(user).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
        return Outcome::Broken("couldn't start polkit's helper".into());
    };
    let (Some(mut w), Some(out)) = (child.stdin.take(), child.stdout.take()) else { return Outcome::Broken("pipes".into()) };
    if writeln!(w, "{cookie}").is_err() {
        return Outcome::Broken("the helper hung up".into());
    }
    let r = converse(&mut BufReader::new(out), &mut w, password);
    drop(w);
    let _ = child.wait();
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(script: &str, pw: &str) -> (Outcome, String) {
        let mut r = std::io::Cursor::new(script.as_bytes().to_vec());
        let mut w = vec![];
        let o = converse(&mut r, &mut w, pw);
        (o, String::from_utf8(w).unwrap())
    }

    #[test]
    fn conversations() {
        assert_eq!(run("PAM_PROMPT_ECHO_OFF Password: \nSUCCESS\n", "pw"), (Outcome::Ok, "pw\n".into()));
        assert_eq!(run("PAM_PROMPT_ECHO_OFF Password: \nPAM_ERROR_MSG Account locked\nFAILURE\n", "pw").0, Outcome::Wrong(Some("Account locked".into())));
        // a second prompt gets an empty answer, not the password again
        assert_eq!(run("PAM_PROMPT_ECHO_OFF Password: \nPAM_PROMPT_ECHO_OFF Code: \nFAILURE\n", "pw").1, "pw\n\n");
        assert!(matches!(run("", "pw").0, Outcome::Broken(_)));
    }
}
