//! Monitors (Settings › Displays): which are on, their resolution, refresh rate, place and the
//! main one, set with one `xrandr` call; and a scale for the whole session (Xft.dpi).
//! Runs at login and on every i3 restart (`dusk display` from the i3 config). Monitors the
//! config doesn't name are left as they are, so an empty config changes nothing.

use crate::config::DisplaysConfig;
use crate::sys::output;
use std::io::Write;
use std::process::{Command, Stdio};

/// A monitor as `xrandr --query` lists it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Monitor {
    pub name: String,
    pub connected: bool,
    pub primary: bool,
    /// Showing a picture now (it has a size and place).
    pub active: bool,
    /// Resolutions, best first, each with its refresh rates.
    pub modes: Vec<(String, Vec<String>)>,
    /// The mode and rate in use now (`*`) and the preferred mode (`+`).
    pub current: Option<(String, String)>,
    pub preferred: Option<String>,
}

pub fn parse(query: &str) -> Vec<Monitor> {
    let mut v: Vec<Monitor> = vec![];
    for l in query.lines() {
        if l.starts_with("Screen ") {
            continue;
        }
        if !l.starts_with(' ') {
            let w: Vec<&str> = l.split_whitespace().collect();
            if w.len() < 2 {
                continue;
            }
            let primary = w.contains(&"primary");
            // "1920x1080+0+0" after the name (and "primary")
            let active = w.iter().skip(2).take(2).any(|s| s.contains('+') && s.contains('x'));
            v.push(Monitor { name: w[0].into(), connected: w[1] == "connected", primary, active, ..Default::default() });
            continue;
        }
        let Some(m) = v.last_mut() else { continue };
        let mut w = l.split_whitespace();
        let Some(mode) = w.next().filter(|s| s.contains('x')) else { continue };
        let mut rates = vec![];
        for r in w {
            let rate = r.trim_end_matches(['*', '+']);
            if rate.is_empty() {
                continue; // a lone "+" after a space
            }
            if r.contains('*') {
                m.current = Some((mode.into(), rate.into()));
            }
            rates.push(rate.to_string());
        }
        // "+" marks the preferred mode, after a rate or on its own
        if l.contains('+') && m.preferred.is_none() {
            m.preferred = Some(mode.into());
        }
        m.modes.push((mode.into(), rates));
    }
    v
}

/// The `xrandr` arguments for the config, for the monitors connected now (empty: nothing to do).
pub fn args(cfg: &DisplaysConfig, now: &[Monitor]) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    for o in &cfg.outputs {
        if !now.iter().any(|m| m.name == o.name && m.connected) {
            continue;
        }
        a.extend(["--output".into(), o.name.clone()]);
        if !o.on {
            a.push("--off".into());
            continue;
        }
        if o.mode.is_empty() {
            a.push("--auto".into());
        } else {
            a.extend(["--mode".into(), o.mode.clone()]);
            if !o.rate.is_empty() {
                a.extend(["--rate".into(), o.rate.clone()]);
            }
        }
        // "right-of eDP-1": only when that one is connected too
        if let Some((side, of)) = o.place.split_once(' ') {
            if ["left-of", "right-of", "above", "below", "same-as"].contains(&side) && now.iter().any(|m| m.name == of && m.connected) {
                a.extend([format!("--{side}"), of.into()]);
            }
        }
        if o.primary {
            a.push("--primary".into());
        }
    }
    a
}

/// What `xrandr` and `xrdb` were told (or why not), one line each.
pub fn apply(cfg: &DisplaysConfig) -> Vec<String> {
    let mut log = vec![];
    let now = parse(&output("xrandr", &["--query"]));
    let a = args(cfg, &now);
    // never turn every monitor off
    let left_on = now.iter().filter(|m| m.connected).any(|m| !cfg.outputs.iter().any(|o| o.name == m.name && !o.on));
    if !a.is_empty() && !left_on {
        log.push("displays: not applied, it would turn every monitor off".into());
    } else if !a.is_empty() {
        match Command::new("xrandr").args(&a).status() {
            Ok(s) if s.success() => log.push(format!("xrandr {}", a.join(" "))),
            _ => log.push(format!("xrandr failed: {}", a.join(" "))),
        }
    }
    if cfg.scale > 0 {
        let dpi = 96 * cfg.scale as u32 / 100;
        let ok = Command::new("xrdb")
            .args(["-merge", "-"])
            .stdin(Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                c.stdin.take().expect("piped").write_all(format!("Xft.dpi: {dpi}\n").as_bytes())?;
                c.wait()
            })
            .is_ok_and(|s| s.success());
        log.push(if ok { format!("Xft.dpi: {dpi}") } else { "xrdb failed".into() });
    }
    log
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::OutputConfig;

    const Q: &str = "Screen 0: minimum 320 x 200, current 3840 x 1080, maximum 16384 x 16384
eDP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 344mm x 193mm
   1920x1080     60.03*+  48.02
   1280x720      60.03
HDMI-1 connected (normal left inverted right x axis y axis)
   2560x1440     59.95 +  74.97
   1920x1080     60.00
DP-1 disconnected (normal left inverted right x axis y axis)
";

    #[test]
    fn reads_monitors() {
        let m = parse(Q);
        assert_eq!(m.len(), 3);
        assert!(m[0].primary && m[0].active && m[0].connected);
        assert_eq!(m[0].current, Some(("1920x1080".into(), "60.03".into())));
        assert_eq!(m[0].modes[0].1, vec!["60.03", "48.02"]);
        assert_eq!(m[0].preferred.as_deref(), Some("1920x1080"));
        assert!(m[1].connected && !m[1].active && !m[1].primary);
        assert_eq!(m[1].preferred.as_deref(), Some("2560x1440"));
        assert_eq!(m[1].modes[0].1, vec!["59.95", "74.97"]);
        assert!(!m[2].connected);
    }

    #[test]
    fn builds_xrandr_args() {
        let now = parse(Q);
        assert!(args(&DisplaysConfig::default(), &now).is_empty());
        let out = |name: &str, mode: &str, rate: &str, place: &str, primary: bool| OutputConfig { name: name.into(), on: true, mode: mode.into(), rate: rate.into(), place: place.into(), primary };
        let cfg = DisplaysConfig {
            outputs: vec![out("HDMI-1", "2560x1440", "74.97", "right-of eDP-1", true), out("eDP-1", "", "", "", false), out("DP-1", "", "", "", false), out("eDP-2", "", "", "above HDMI-9", false)],
            scale: 0,
        };
        assert_eq!(args(&cfg, &now).join(" "), "--output HDMI-1 --mode 2560x1440 --rate 74.97 --right-of eDP-1 --primary --output eDP-1 --auto");
    }
}
