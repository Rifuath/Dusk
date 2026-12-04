//! Small root helpers (shell scripts built into the binaries) that quick settings runs through
//! `sudo` without asking for a password every time.
//!
//! The first time, sudo wants the user's password (typed in the panel, fed to `sudo -S`; no
//! polkit agent needed). With it we install the script as root under `/usr/local/lib/dusk/`
//! plus a sudoers rule allowing just that script, so it never asks again, unless a newer Dusk
//! ships a changed script. Each script checks its own arguments: being allowed to run it as
//! root must not let anyone do more than it's for.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub enum Err {
    /// sudo wants the user's password (ask, then call `install`).
    NeedPassword,
    Msg(String),
}

impl Err {
    pub fn msg(self, need_password: &str) -> String {
        match self {
            Err::NeedPassword => need_password.to_string(),
            Err::Msg(m) => m,
        }
    }
}

pub struct Helper {
    /// "hotspot" → /usr/local/lib/dusk/hotspot and /etc/sudoers.d/dusk-hotspot
    pub name: &'static str,
    /// The script.
    pub src: &'static str,
    /// What it's for, for the sudoers comment.
    pub purpose: &'static str,
}

impl Helper {
    pub fn path(&self) -> String {
        format!("/usr/local/lib/dusk/{}", self.name)
    }

    pub fn sudoers(&self) -> String {
        format!("/etc/sudoers.d/dusk-{}", self.name)
    }

    /// The installed script is the one this binary carries.
    pub fn current(&self) -> bool {
        std::fs::read_to_string(self.path()).is_ok_and(|s| s == self.src)
    }

    /// The sudoers rule letting `user` run the script without a password.
    pub fn rule(&self, user: &str) -> Option<String> {
        let ok = !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) && !user.starts_with('-');
        ok.then(|| format!("# Written by Dusk: lets {} without a password.\n{user} ALL=(root) NOPASSWD: {}\n", self.purpose, self.path()))
    }

    /// Write the script and rule to a temp dir and return (dir, sh -c SCRIPT, its two args)
    /// for something running as root to install them (the rule checked by visudo first, so a
    /// bad file can't break sudo). Remove the dir afterwards.
    pub fn stage(&self) -> Result<(PathBuf, String, [String; 2]), String> {
        let user = std::env::var("USER").unwrap_or_default();
        let rule = self.rule(&user).ok_or_else(|| format!("Unusual user name {user:?}"))?;
        let dir = std::env::temp_dir().join(format!("dusk-{}-{}", self.name, std::process::id()));
        let _ = std::fs::create_dir(&dir);
        let (script, sudoers) = (dir.join("helper"), dir.join("sudoers"));
        if std::fs::write(&script, self.src).is_err() || std::fs::write(&sudoers, rule).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return Err("Can't write temporary files".into());
        }
        // sudo skips dotted names in sudoers.d, so the file only counts once visudo approves it
        let sh = format!(
            "install -d -m 755 /usr/local/lib/dusk && install -m 0755 -o root -g root \"$1\" {path} || exit 1; \
             t=/etc/sudoers.d/.dusk-{name}.tmp; install -m 0440 -o root -g root \"$2\" $t && visudo -cqf $t && mv $t {rule} || {{ rm -f $t; exit 1; }}",
            path = self.path(),
            name = self.name,
            rule = self.sudoers(),
        );
        Ok((dir, sh, [path_str(&script), path_str(&sudoers)]))
    }

    /// Install the script and rule with the user's password.
    pub fn install(&self, password: &str) -> Result<(), Err> {
        let (dir, sh, [a, b]) = self.stage().map_err(Err::Msg)?;
        let r = sudo(&["sh", "-c", &sh, "sh", &a, &b], Some(password), "");
        let _ = std::fs::remove_dir_all(&dir);
        r.map(|_| ()).map_err(|e| sudo_err(&e, true, self.name))
    }

    /// Run the script as root, without asking (`input` on its stdin). Ok(stdout) or the reason
    /// it failed (Err::NeedPassword: install it first).
    pub fn run(&self, args: &[&str], input: &str) -> Result<String, Err> {
        if !self.current() {
            return Err(Err::NeedPassword);
        }
        let path = self.path();
        let mut a = vec![path.as_str()];
        a.extend_from_slice(args);
        sudo(&a, None, input).map_err(|e| sudo_err(&e, false, self.name))
    }
}

fn path_str(p: &Path) -> String {
    p.to_str().unwrap_or_default().to_string()
}

/// Run `sudo ARGS`. `password` Some = sudo may ask for it (fed on stdin); None = it mustn't
/// ask (`-n`), and `input` goes to the command's stdin. Ok(stdout) or Err(stderr).
fn sudo(args: &[&str], password: Option<&str>, input: &str) -> Result<String, String> {
    let mut a = vec![];
    match password {
        Some(_) => a.extend(["-S", "-p", ""]),
        None => a.push("-n"),
    }
    a.extend_from_slice(args);
    let mut child = Command::new("sudo")
        .args(&a)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("sudo: {e}"))?;
    if let Some(mut i) = child.stdin.take() {
        let _ = match password {
            Some(pw) => writeln!(i, "{pw}"),
            None => i.write_all(input.as_bytes()),
        };
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).to_string())
    }
}

/// What a failed sudo means for the user.
fn sudo_err(err: &str, asked: bool, name: &str) -> Err {
    let e = err.to_lowercase();
    if e.contains("locked") || e.contains("failed login") {
        Err::Msg("Too many wrong tries: sudo is locked for ~10 minutes".into())
    } else if !asked && e.contains("password is required") {
        Err::NeedPassword
    } else if e.contains("incorrect password") || e.contains("sorry, try again") {
        Err::Msg("Wrong password (3 wrong tries lock sudo for 10 min)".into())
    } else if e.contains("not in the sudoers") || e.contains("not allowed") {
        Err::Msg("Your account can't use sudo".into())
    } else {
        Err::Msg(err.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string).unwrap_or_else(|| format!("The {name} helper failed")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: Helper = Helper { name: "gpu", src: "#!/bin/sh\n", purpose: "quick settings turn the NVIDIA card on and off" };

    #[test]
    fn rule() {
        assert_eq!(H.rule("rifey").unwrap().lines().nth(1), Some("rifey ALL=(root) NOPASSWD: /usr/local/lib/dusk/gpu"));
        assert!(H.rule("bad user").is_none());
        assert!(H.rule("-x").is_none());
        assert_eq!(H.sudoers(), "/etc/sudoers.d/dusk-gpu");
    }
}
