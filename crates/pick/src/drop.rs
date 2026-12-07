//! Dropdown terminal: one press shows a terminal down the left side of the screen (or the
//! right, or across the top: Settings → Terminal), the next hides it again, with whatever was running still there.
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
    // along one side of this workspace's free area (below the bar), Settings → Terminal
    let ws = c.workspaces()?.into_iter().find(|w| w.focused).map(|w| w.rect).unwrap_or_default();
    let (x, y, w, h) = place((ws.x, ws.y, ws.width, ws.height), cfg.i3.gaps as i32, &cfg.term.drop_side, cfg.term.drop_size);
    c.command(&format!("{sel} scratchpad show, {sel} resize set {w} px {h} px, {sel} move absolute position {x} px {y} px"))?;
    Ok(())
}

/// (x, y, w, h) in a workspace's (x, y, w, h): full height on the left or right, `size` % of
/// the width; or across the top, `size` % of the height.
fn place((wx, wy, ww, wh): (i32, i32, i32, i32), gap: i32, side: &str, size: u8) -> (i32, i32, i32, i32) {
    let size = size.clamp(20, 80) as i32;
    match side {
        "top" => (wx + gap, wy + gap, (ww - gap * 2).max(400), (wh * size / 100).max(240)),
        _ => {
            let (w, h) = ((ww * size / 100).max(420), (wh - gap * 2).max(240));
            let x = if side == "right" { wx + ww - gap - w } else { wx + gap };
            (x, wy + gap, w, h)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placed_on_a_side() {
        // 1920×1048 below a 32 px bar, 6 px gaps
        let ws = (0, 32, 1920, 1048);
        assert_eq!(place(ws, 6, "left", 34), (6, 38, 652, 1036));
        assert_eq!(place(ws, 6, "right", 34), (1920 - 6 - 652, 38, 652, 1036));
        assert_eq!(place(ws, 6, "top", 45), (6, 38, 1908, 471));
    }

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
