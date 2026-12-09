//! dusk-pinentry — the Dusk password prompt for programs that ask through "pinentry" (rbw,
//! the Bitwarden client behind the password vault; also gpg and ssh-agent setups). It speaks
//! the Assuan protocol on stdin/stdout and shows the same popup as the admin prompt.
//!
//!   rbw config set pinentry dusk-pinentry
#[path = "backdrop.rs"]
mod backdrop;

#[path = "helper.rs"]
#[allow(dead_code)]
mod helper;
#[path = "prompt.rs"]
#[allow(dead_code)]
mod prompt;

use helper::Outcome;
use std::io::{BufRead, Write};
use std::sync::atomic::AtomicBool;

const G_LOCK: &str = "\u{f033e}";
const G_KEY: &str = "\u{f0306}";

/// Assuan escapes %, CR and LF (and anything below space) as %XX.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '%' => o.push_str("%25"),
            '\r' => o.push_str("%0D"),
            '\n' => o.push_str("%0A"),
            c => o.push(c),
        }
    }
    o
}

#[derive(Default)]
struct Ask {
    title: String,
    desc: String,
    prompt: String,
    error: Option<String>,
    ok: String,
}

impl Ask {
    /// The popup for what was set. rbw says "rbw" / "Master Password" / "Unlock the local
    /// database for 'rbw'"; say it the Dusk way.
    fn request(&self) -> prompt::Request {
        let rbw = self.title.trim().eq_ignore_ascii_case("rbw") || self.desc.contains("'rbw'");
        let p = self.prompt.trim().trim_end_matches(':').trim();
        let code = p.to_lowercase().contains("code") || p.to_lowercase().contains("authenticator") || p.to_lowercase().contains("token");
        let title = if code {
            "Two-step code".to_string()
        } else if rbw {
            "Unlock Bitwarden".to_string()
        } else if self.title.is_empty() {
            "Password needed".to_string()
        } else {
            self.title.clone()
        };
        let message = if code {
            "Enter the code from your authenticator app.".to_string()
        } else if rbw {
            "Your password vault is locked. Your master password unlocks it on this computer.".to_string()
        } else {
            self.desc.replace('\n', " ")
        };
        let account = std::process::Command::new("rbw").args(["config", "show"]).output().ok().and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout).to_string();
            s.lines().find_map(|l| l.trim().strip_prefix("\"email\":").map(|v| v.trim().trim_matches(',').trim_matches('"').to_string()))
        });
        let detail = match (rbw, account) {
            (true, Some(a)) if !a.is_empty() => a,
            _ if !self.desc.is_empty() && !rbw => self.desc.lines().next().unwrap_or("").to_string(),
            _ => "Bitwarden".to_string(),
        };
        let label = if p.is_empty() || p.eq_ignore_ascii_case("pin") || p.eq_ignore_ascii_case("passphrase") {
            "Password".to_string()
        } else {
            let low = p.to_lowercase();
            let mut c = low.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        };
        prompt::Request {
            title,
            app: None,
            message,
            detail,
            label,
            ok: if self.ok.is_empty() { if code { "Continue".into() } else { "Unlock".into() } } else { self.ok.replace('_', "") },
            icon: if code { G_KEY } else { G_LOCK },
            admin: false,
            error: self.error.clone(),
        }
    }
}

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    let mut say = |s: &str| {
        let _ = writeln!(out, "{s}");
        let _ = out.flush();
    };
    say("OK Pleased to meet you");
    let mut ask = Ask::default();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let (cmd, arg) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        let arg = unescape(arg);
        match cmd.to_ascii_uppercase().as_str() {
            "SETTITLE" => ask.title = arg,
            "SETDESC" => ask.desc = arg,
            "SETPROMPT" => ask.prompt = arg,
            "SETERROR" => ask.error = Some(if arg.trim().is_empty() { "Wrong password, try again".into() } else { arg }),
            "SETOK" => ask.ok = arg,
            "GETPIN" => {
                let req = ask.request();
                let never = AtomicBool::new(false);
                // pinentry doesn't check: the caller does, and asks again with SETERROR
                let mut take = |_: &str| Outcome::Ok;
                match prompt::ask(&req, &never, &mut take) {
                    Ok(Some(pin)) => {
                        say(&format!("D {}", escape(&pin)));
                        say("OK");
                    }
                    _ => say("ERR 83886179 Operation cancelled <Pinentry>"),
                }
                ask.error = None;
                continue;
            }
            "CONFIRM" | "MESSAGE" => {}
            "GETINFO" => {
                match arg.trim() {
                    "pid" => say(&format!("D {}", std::process::id())),
                    "version" => say(&format!("D {}", env!("CARGO_PKG_VERSION"))),
                    "flavor" => say("D dusk"),
                    _ => {}
                }
            }
            "BYE" => {
                say("OK closing connection");
                break;
            }
            _ => {}
        }
        say("OK");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assuan_escaping() {
        assert_eq!(unescape("Unlock%0Athe%20db %25"), "Unlock\nthe db %");
        assert_eq!(escape("a%b\nc"), "a%25b%0Ac");
    }

    #[test]
    fn rbw_prompts_read_well() {
        let a = Ask { title: "rbw".into(), prompt: "Master Password".into(), desc: "Unlock the local database for 'rbw'".into(), ..Default::default() };
        let r = a.request();
        assert_eq!(r.title, "Unlock Bitwarden");
        assert_eq!(r.label, "Master password");
        assert_eq!(r.ok, "Unlock");
        let c = Ask { title: "rbw".into(), prompt: "Authenticator App".into(), ..Default::default() };
        assert_eq!(c.request().title, "Two-step code");
    }
}
