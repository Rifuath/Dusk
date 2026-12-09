//! Keyboard languages (X keyboard layouts): the ones you chose in Settings, the one in use, and
//! switching between them (the bar, Super+Ctrl+Space, `dusk kb next`).
//!
//! The first one is used at login. Switching runs `setxkbmap -layout <code>` (the other xkb
//! settings, like Ctrl+Alt+Backspace, are kept) and remembers the code in
//! `$XDG_RUNTIME_DIR/dusk/kb` for the bar.

use std::path::PathBuf;
use std::process::Command;

const RULES: &str = "/usr/share/X11/xkb/rules/base.lst";

/// Every layout X knows: (code, name), like ("us", "English (US)"), in the order X lists them.
pub fn all() -> Vec<(String, String)> {
    parse_list(&std::fs::read_to_string(RULES).unwrap_or_default())
}

fn parse_list(text: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut on = false;
    for l in text.lines() {
        if let Some(h) = l.strip_prefix("! ") {
            on = h.trim() == "layout";
            continue;
        }
        if !on {
            continue;
        }
        let t = l.trim();
        if let Some((code, name)) = t.split_once(char::is_whitespace) {
            out.push((code.to_string(), name.trim().to_string()));
        }
    }
    out
}

/// A layout's name ("Arabic"), or the code itself when X doesn't know it.
pub fn name(code: &str) -> String {
    all().into_iter().find(|(c, _)| c == code).map(|(_, n)| n).unwrap_or_else(|| code.to_string())
}

/// What the bar shows: "EN" for the English ones, "AR" for Arabic, "DV" for Dhivehi, else the
/// code in capitals.
pub fn label(code: &str) -> String {
    match code {
        "us" | "gb" | "au" | "ca" | "ie" | "nz" | "za" => "EN".into(),
        "ara" => "AR".into(),
        "mv" => "DV".into(),
        "se" => "SV".into(),
        "dk" => "DA".into(),
        "jp" => "JA".into(),
        "kr" => "KO".into(),
        "cn" => "ZH".into(),
        "gr" => "EL".into(),
        "ir" => "FA".into(),
        "il" => "HE".into(),
        "ua" => "UK".into(),
        "cz" => "CS".into(),
        "latam" => "ES".into(),
        "br" => "PT".into(),
        c => c.chars().take(2).collect::<String>().to_uppercase(),
    }
}

fn state_file() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("dusk/kb")
}

/// The layout in use now ("us").
pub fn current() -> String {
    if let Ok(c) = std::fs::read_to_string(state_file()) {
        let c = c.trim();
        if !c.is_empty() {
            return c.to_string();
        }
    }
    query()
}

/// What X says is in use (the first one if there are several).
fn query() -> String {
    let out = Command::new("setxkbmap").arg("-query").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    out.lines().find_map(|l| l.strip_prefix("layout:")).map(|l| l.trim().split(',').next().unwrap_or("us").to_string()).unwrap_or_else(|| "us".into())
}

/// Use this layout now, and tell the bar.
pub fn set(code: &str) -> Result<(), String> {
    let ok = Command::new("setxkbmap").args(["-layout", code]).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        return Err(format!("setxkbmap couldn't use the layout “{code}”"));
    }
    let f = state_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(f, format!("{code}\n"));
    crate::sys::poke_bar();
    Ok(())
}

/// The one after `now` in `layouts` (round to the first).
pub fn after(layouts: &[String], now: &str) -> String {
    match layouts.iter().position(|l| l == now) {
        Some(i) => layouts[(i + 1) % layouts.len()].clone(),
        None => layouts.first().cloned().unwrap_or_else(|| "us".into()),
    }
}

/// Switch to the next of your layouts, with the toast; returns the one now in use.
pub fn next(layouts: &[String]) -> Result<String, String> {
    if layouts.len() < 2 {
        return Err("Only one keyboard language: add more in Settings › Keyboard & apps".into());
    }
    let to = after(layouts, &current());
    set(&to)?;
    toast(&to);
    Ok(to)
}

/// The toast at the bottom middle: which language you just switched to (dusk-osd). Only for
/// switches you made: not at login, nor the lock screen's.
pub fn toast(code: &str) {
    let _ = Command::new("dusk-osd").args(["keyboard", code]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_layout_list() {
        let text = "! model\n  pc105  Generic 105-key PC\n\n! layout\n  us              English (US)\n  ara             Arabic\n  mv              Dhivehi\n\n! variant\n  chr             us: Cherokee\n";
        let l = parse_list(text);
        assert_eq!(l, vec![("us".into(), "English (US)".into()), ("ara".into(), "Arabic".into()), ("mv".into(), "Dhivehi".into())]);
    }

    #[test]
    fn round_and_round() {
        let ls = vec!["us".to_string(), "ara".to_string(), "mv".to_string()];
        assert_eq!(after(&ls, "us"), "ara");
        assert_eq!(after(&ls, "mv"), "us");
        assert_eq!(after(&ls, "de"), "us");
        assert_eq!(label("us"), "EN");
        assert_eq!(label("mv"), "DV");
        assert_eq!(label("de"), "DE");
    }
}
