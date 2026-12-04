//! Dropdown terminal: one press shows a terminal across the top of the screen (under the bar),
//! the next hides it again, with whatever was running still there.
//!
//!   dusk-pick drop
//!
//! The terminal is started once with the instance name `dusk-drop`; i3 floats it and keeps it
//! in the scratchpad (see the i3 config). It follows you to whichever workspace you're on.

use dusk_core::i3::I3;
use dusk_core::x::Res;
use dusk_core::{sys, Config};
use serde_json::Value;
use std::time::Duration;

const NAME: &str = "dusk-drop";

/// Where it is right now.
#[derive(Debug, PartialEq)]
enum Seen {
    Missing,
    /// In the scratchpad, or on another workspace.
    Hidden,
    /// On this workspace but something else has the focus.
    Visible,
    Focused,
}

/// Walk the tree; `ws` is the workspace name above the node (if any).
fn find<'a>(v: &'a Value, ws: Option<&'a str>, out: &mut Option<(&'a Value, Option<&'a str>)>) {
    let ws = if v.get("type").and_then(Value::as_str) == Some("workspace") { v.get("name").and_then(Value::as_str) } else { ws };
    if v.pointer("/window_properties/instance").and_then(Value::as_str) == Some(NAME) {
        *out = Some((v, ws));
        return;
    }
    for k in ["nodes", "floating_nodes"] {
        if let Some(kids) = v.get(k).and_then(Value::as_array) {
            for c in kids {
                find(c, ws, out);
                if out.is_some() {
                    return;
                }
            }
        }
    }
}

fn seen(c: &mut I3) -> Seen {
    let Ok(tree) = c.tree() else { return Seen::Missing };
    let mut hit = None;
    find(&tree, None, &mut hit);
    let Some((node, ws)) = hit else { return Seen::Missing };
    let here = c.workspaces().ok().and_then(|w| w.into_iter().find(|w| w.focused)).map(|w| w.name);
    if node.get("focused").and_then(Value::as_bool) == Some(true) {
        Seen::Focused
    } else if ws.is_some() && ws.map(str::to_string) == here {
        Seen::Visible
    } else {
        Seen::Hidden
    }
}

/// The command that starts `term` with our instance name.
fn launch(term: &str) -> String {
    let bin = term.split_whitespace().next().unwrap_or("kitty");
    let base = bin.rsplit('/').next().unwrap_or(bin);
    match base {
        "kitty" => format!("{term} --name {NAME}"),
        "alacritty" => format!("{term} --class {NAME},{NAME}"),
        "wezterm" => format!("{term} start --class {NAME}"),
        "foot" => format!("{term} --app-id {NAME}"),
        "gnome-terminal" | "xfce4-terminal" => format!("{term} --class={NAME}"),
        _ => format!("{term} -name {NAME}"), // xterm, urxvt, st
    }
}

pub fn run(cfg: &Config) -> Res<()> {
    let mut c = I3::connect()?;
    let sel = format!("[instance=\"{NAME}\"]");
    match seen(&mut c) {
        Seen::Focused => {
            c.command(&format!("{sel} move scratchpad"))?;
            return Ok(());
        }
        Seen::Visible => {
            c.command(&format!("{sel} focus"))?;
            return Ok(());
        }
        Seen::Hidden => {}
        Seen::Missing => {
            sys::spawn(&launch(&cfg.terminal));
            // wait for it to map (the i3 rule floats it and puts it in the scratchpad)
            let mut up = false;
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(75));
                if seen(&mut c) != Seen::Missing {
                    up = true;
                    break;
                }
            }
            if !up {
                return Err(format!("the terminal didn't start: {}", launch(&cfg.terminal)).into());
            }
        }
    }
    // across the top of this workspace's free area (below the bar), 45 % high
    let ws = c.workspaces()?.into_iter().find(|w| w.focused).map(|w| w.rect).unwrap_or_default();
    let gap = cfg.i3.gaps as i32;
    let (w, h) = ((ws.width - gap * 2).max(400), (ws.height * 45 / 100).max(240));
    let (x, y) = (ws.x + gap, ws.y + gap);
    c.command(&format!("{sel} scratchpad show, {sel} resize set {w} px {h} px, {sel} move absolute position {x} px {y} px"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_flags() {
        assert_eq!(launch("kitty"), "kitty --name dusk-drop");
        assert_eq!(launch("/usr/bin/alacritty"), "/usr/bin/alacritty --class dusk-drop,dusk-drop");
        assert_eq!(launch("xterm"), "xterm -name dusk-drop");
    }

    #[test]
    fn finds_it() {
        let t: Value = serde_json::from_str(
            r#"{"type":"root","nodes":[{"type":"output","nodes":[{"type":"workspace","name":"__i3_scratch","floating_nodes":[{"nodes":[{"focused":false,"window_properties":{"instance":"dusk-drop"}}]}]}]}]}"#,
        )
        .unwrap();
        let mut hit = None;
        find(&t, None, &mut hit);
        assert_eq!(hit.map(|h| h.1), Some(Some("__i3_scratch")));
    }
}
