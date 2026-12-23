//! Turns an i3 config into a readable shortcut list: `bindsym` lines become rows with key
//! chips and a plain description, grouped (apps, windows, workspaces, …). Bindings that do
//! the same thing are merged: `mod+h`, `mod+j`, … `focus …` become one "Focus window" row
//! with `Super` + `H J K L` and `Super` + `← ↓ ↑ →`. Plain std, no X, so it's easy to test.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Alternatives (shown with "or" between them); each is a list of key chips.
    pub keys: Vec<Vec<String>>,
    pub desc: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub title: String,
    pub rows: Vec<Row>,
}

const ORDER: [&str; 6] = ["Apps", "Screenshots", "Windows", "Workspaces", "Hardware keys", "System"];

pub fn parse(conf: &str) -> Vec<Group> {
    // join `\` line continuations
    let joined = conf.replace("\\\n", " ");
    let mut vars: Vec<(String, String)> = vec![];
    let mut modes: Vec<String> = vec![];
    // (group, desc) → combos, in first-seen order
    let mut order: Vec<(String, String)> = vec![];
    let mut combos: HashMap<(String, String), Vec<Vec<String>>> = HashMap::new();

    for raw in joined.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "}" {
            modes.pop();
            continue;
        }
        let mut words = line.split_whitespace();
        match words.next() {
            Some("set") => {
                if let (Some(k), Some(_)) = (words.next(), line.split_whitespace().nth(2)) {
                    if k.starts_with('$') {
                        let v = line.splitn(3, char::is_whitespace).nth(2).unwrap_or("").trim().trim_matches('"').to_string();
                        vars.retain(|(n, _)| n != k);
                        vars.push((k.to_string(), v));
                        // longest names first so $ws10 isn't read as $ws1 + "0"
                        vars.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
                    }
                }
            }
            Some("mode") if line.ends_with('{') => {
                let name = line.split('"').nth(1).unwrap_or("mode").to_string();
                modes.push(name);
            }
            Some("bindsym") => {
                // flags like --release come before the key; later ones belong to the command
                let rest: Vec<&str> = words.skip_while(|w| w.starts_with("--")).collect();
                let Some((key, cmd)) = rest.split_first() else { continue };
                let cmd = cmd.join(" ");
                if cmd.is_empty() {
                    continue;
                }
                let (mut group, desc) = describe(&cmd, &vars);
                if let Some(m) = modes.last() {
                    group = format!("{} mode", title_case(m));
                }
                let chips = chips(&subst(key, &vars));
                let id = (group, desc);
                if !combos.contains_key(&id) {
                    order.push(id.clone());
                }
                let list = combos.entry(id).or_default();
                if !list.contains(&chips) {
                    list.push(chips);
                }
            }
            _ => {}
        }
    }

    let mut groups: Vec<Group> = vec![];
    for id in &order {
        let row = Row { keys: compress(&combos[id]), desc: id.1.clone() };
        match groups.iter_mut().find(|g| g.title == id.0) {
            Some(g) => g.rows.push(row),
            None => groups.push(Group { title: id.0.clone(), rows: vec![row] }),
        }
    }
    let rank = |t: &str| ORDER.iter().position(|o| *o == t).unwrap_or(if t == "Other" { 99 } else { 50 });
    groups.sort_by_key(|g| rank(&g.title)); // stable: modes keep their order
    groups
}

fn subst(s: &str, vars: &[(String, String)]) -> String {
    let mut out = s.to_string();
    for (k, v) in vars {
        out = out.replace(k.as_str(), v);
    }
    out
}

fn title_case(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// "Mod4+Shift+h" → ["Super", "Shift", "H"]
pub fn chips(key: &str) -> Vec<String> {
    key.split('+').filter(|p| !p.is_empty()).map(key_name).collect()
}

fn key_name(k: &str) -> String {
    let named = match k {
        "Mod4" | "Super" | "Super_L" => "Super",
        "Mod1" | "Alt" | "Alt_L" => "Alt",
        "Control" | "Ctrl" => "Ctrl",
        "Mod5" => "AltGr",
        "Shift" => "Shift",
        "Return" | "KP_Enter" => "Enter",
        "space" => "Space",
        "Escape" => "Esc",
        "Tab" => "Tab",
        "BackSpace" => "Backspace",
        "Delete" => "Del",
        "period" => ".",
        "comma" => ",",
        "slash" => "/",
        "question" => "?",
        "semicolon" => ";",
        "minus" => "-",
        "equal" => "=",
        "grave" => "`",
        "Print" => "Print",
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        "XF86AudioRaiseVolume" => "Vol +",
        "XF86AudioLowerVolume" => "Vol −",
        "XF86AudioMute" => "Mute",
        "XF86AudioMicMute" => "Mic mute",
        "XF86MonBrightnessUp" => "Bright +",
        "XF86MonBrightnessDown" => "Bright −",
        "XF86AudioPlay" => "Play",
        "XF86AudioPause" => "Pause",
        "XF86AudioNext" => "Next",
        "XF86AudioPrev" => "Prev",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    if let Some(x) = k.strip_prefix("XF86") {
        return x.to_string();
    }
    if k.chars().count() == 1 {
        return k.to_uppercase();
    }
    k.to_string()
}

/// Merge combos that share their modifiers: H, J, K, L → "H J K L"; 1…9, 0 → "1 … 0".
fn compress(list: &[Vec<String>]) -> Vec<Vec<String>> {
    let mut prefixes: Vec<Vec<String>> = vec![];
    let mut lasts: HashMap<Vec<String>, Vec<String>> = HashMap::new();
    for c in list {
        let Some((last, pre)) = c.split_last() else { continue };
        let pre = pre.to_vec();
        if !lasts.contains_key(&pre) {
            prefixes.push(pre.clone());
        }
        lasts.entry(pre).or_default().push(last.clone());
    }
    prefixes
        .into_iter()
        .flat_map(|pre| {
            let ls = &lasts[&pre];
            joined_lasts(ls).into_iter().map(move |l| {
                let mut c = pre.clone();
                c.push(l);
                c
            })
        })
        .collect()
}

/// The last keys of one modifier prefix, as one or more chips.
fn joined_lasts(ls: &[String]) -> Vec<String> {
    if ls.len() == 1 {
        return ls.to_vec();
    }
    let has = |set: &[&str]| set.iter().all(|k| ls.iter().any(|l| l == k));
    let mut out = vec![];
    let mut used: Vec<&str> = vec![];
    if has(&["H", "J", "K", "L"]) {
        out.push("H J K L".to_string());
        used.extend(["H", "J", "K", "L"]);
    }
    if has(&["←", "↓", "↑", "→"]) {
        out.push("← ↓ ↑ →".to_string());
        used.extend(["←", "↓", "↑", "→"]);
    }
    let digits: Vec<&String> = ls.iter().filter(|l| l.len() == 1 && l.chars().all(|c| c.is_ascii_digit())).collect();
    if digits.len() >= 3 {
        let all = (0..10).all(|d| digits.iter().any(|l| **l == d.to_string()));
        out.push(if all { "1 … 0".to_string() } else { digits.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ") });
        used.extend(digits.iter().map(|s| s.as_str()));
    }
    let rest: Vec<&str> = ls.iter().map(|s| s.as_str()).filter(|l| !used.contains(l)).collect();
    if !rest.is_empty() {
        out.push(rest.join(" / "));
    }
    out
}

/// What a binding's command does, in plain words, and which group it belongs in.
pub fn describe(cmd: &str, vars: &[(String, String)]) -> (String, String) {
    let c = cmd.trim();
    let g = |g: &str, d: &str| (g.to_string(), d.to_string());
    if let Some(e) = c.strip_prefix("exec ") {
        let e: Vec<&str> = e.split_whitespace().filter(|w| !w.starts_with("--no-startup-id")).collect();
        let e = e.join(" ");
        return describe_exec(&e, vars);
    }
    let w: Vec<&str> = c.split_whitespace().collect();
    match w.as_slice() {
        ["kill", ..] => g("Windows", "Close window"),
        ["focus", "left" | "right" | "up" | "down"] => g("Windows", "Focus window"),
        ["move", "left" | "right" | "up" | "down", ..] => g("Windows", "Move window"),
        ["split", "h" | "horizontal"] => g("Windows", "Next window opens beside"),
        ["split", "v" | "vertical"] => g("Windows", "Next window opens below"),
        ["split", "toggle"] => g("Windows", "Toggle split direction"),
        ["fullscreen", ..] => g("Windows", "Fullscreen"),
        ["layout", "stacking"] => g("Windows", "Stacked layout"),
        ["layout", "tabbed"] => g("Windows", "Tabbed layout"),
        ["layout", "toggle", "split"] | ["layout", "toggle"] => g("Windows", "Split layout (toggle)"),
        ["floating", "toggle"] => g("Windows", "Float / tile window"),
        ["focus", "mode_toggle"] => g("Windows", "Focus floating ↔ tiled"),
        ["focus", "parent"] => g("Windows", "Focus parent container"),
        ["focus", "child"] => g("Windows", "Focus child container"),
        ["sticky", ..] => g("Windows", "Sticky window"),
        ["scratchpad", "show"] => g("Windows", "Show scratchpad"),
        ["move", "scratchpad"] => g("Windows", "Move to scratchpad"),
        ["move", "workspace", "to", "output", ..] => g("Workspaces", "Move workspace to monitor"),
        ["move", "container" | "window", "to", "workspace", ..] | ["move", "workspace", ..] => g("Workspaces", "Move window to workspace"),
        ["workspace", "next" | "next_on_output"] => g("Workspaces", "Next workspace"),
        ["workspace", "prev" | "prev_on_output"] => g("Workspaces", "Previous workspace"),
        ["workspace", "back_and_forth"] => g("Workspaces", "Last workspace"),
        ["workspace", ..] => g("Workspaces", "Go to workspace"),
        ["reload"] => g("System", "Reload i3 config"),
        ["restart"] => g("System", "Restart i3 (keeps windows)"),
        ["exit"] => g("System", "Log out"),
        ["mode", m] if m.trim_matches('"') == "default" => g("Windows", "Leave the mode"),
        ["mode", m] => ("Windows".into(), format!("{} mode", title_case(m.trim_matches('"')))),
        ["resize", "grow", "width", ..] => g("Windows", "Wider"),
        ["resize", "shrink", "width", ..] => g("Windows", "Narrower"),
        ["resize", "grow", "height", ..] => g("Windows", "Taller"),
        ["resize", "shrink", "height", ..] => g("Windows", "Shorter"),
        _ => ("Other".into(), subst(c, vars)),
    }
}

fn describe_exec(e: &str, vars: &[(String, String)]) -> (String, String) {
    let g = |g: &str, d: &str| (g.to_string(), d.to_string());
    let w: Vec<&str> = e.split_whitespace().collect();
    let term = vars.iter().find(|(k, _)| k == "$term").map(|(_, v)| v.as_str());
    if w.first() == Some(&"$term") || (term.is_some() && w.first().copied() == term) {
        return g("Apps", "Terminal");
    }
    if let Some(i) = w.iter().position(|x| *x == "dusk-pick") {
        let kind = w.get(i + 1).copied().unwrap_or("");
        let mode = w.iter().position(|x| *x == "--mode").and_then(|j| w.get(j + 1)).copied();
        return match kind {
            "apps" | "launcher" | "run" => g("Apps", "App launcher"),
            "clock" | "calendar" | "cal" => g("Apps", "Clock & calendar"),
            "quick" | "qs" | "control" => g("Apps", "Quick settings"),
            "clip" | "clipboard" => g("Apps", "Clipboard history"),
            "emoji" => g("Apps", "Emoji"),
            "windows" | "switch" => g("Windows", "Switch windows"),
            "wifi" => g("Apps", "Wi-Fi"),
            "bluetooth" | "bt" => g("Apps", "Bluetooth"),
            "audio" | "sound" => g("Apps", "Sound output"),
            "power" => g("System", "Power menu"),
            "close" => g("Windows", "Close window"),
            "shelf" => g("Files", "Shelf: files you're carrying"),
            "day" => g("Apps", "Your day: screen time"),
            "now" | "timer" => g("Apps", "Now: timers, reminders, what's running"),
            "tray" | "background" => g("Apps", "Apps in the background (tray)"),
            "packages" | "pkg" | "install" => g("Apps", "Packages"),
            "updates" | "update" => g("System", "Updates"),
            "vault" | "passwords" | "pass" => g("Apps", "Passwords"),
            "ctx" | "context" | "contexts" => g("Apps", "Contexts and sessions (start, end, switch)"),
            "monitor" | "system" | "top" | "sys" => g("System", "System monitor"),
            "storage" | "disk" | "clean" | "cleaner" => g("System", "Storage (clean up, big files)"),
            "notes" | "notifications" | "history" => g("Apps", "Notification history"),
            "keys" | "shortcuts" | "help" => g("System", "Keyboard shortcuts (this)"),
            "color" | "colour" | "picker" | "eyedropper" => g("Screenshots", "Eyedropper (copy a colour)"),
            "screenshot" | "shot" => match mode {
                Some("area" | "region" | "select") => g("Screenshots", "Screenshot an area"),
                Some("screen" | "full" | "desktop") => g("Screenshots", "Screenshot the screen"),
                Some("color" | "colour" | "picker" | "eyedropper") => g("Screenshots", "Eyedropper (copy a colour)"),
                Some(n) => ("Screenshots".into(), format!("Screenshot in {} s", n.trim_end_matches('s'))),
                None => g("Screenshots", "Screenshot panel"),
            },
            k => ("Apps".into(), format!("dusk-pick {k}")),
        };
    }
    if w.contains(&"dusk-notify") && w.contains(&"focus") {
        return ("Apps".into(), "Notifications: answer the one on screen, or the history".into());
    }
    if w.contains(&"dusk-notes") {
        return ("Apps".into(), "Notes: show or hide (today's class while a session runs)".into());
    }
    if w.contains(&"dusk-music") {
        return g("Apps", "Music (plays on when it's closed)");
    }
    if w.contains(&"dusk-remote") {
        return g("Apps", "Remote: your other PCs' screens");
    }
    if let Some(i) = w.iter().position(|x| *x == "dusk-osd") {
        let what = w[i + 1..].join(" ");
        let d = match what.as_str() {
            "volume up" => "Volume up",
            "volume down" => "Volume down",
            "volume mute" => "Mute",
            "mic mute" => "Microphone mute",
            "brightness up" => "Brightness up",
            "brightness down" => "Brightness down",
            "media play-pause" => "Play / pause",
            "media next" => "Next track",
            "media previous" => "Previous track",
            _ => "",
        };
        if !d.is_empty() {
            return g("Hardware keys", d);
        }
    }
    match w.as_slice() {
        ["dusk"] | ["dusk", "settings"] => return g("System", "Dusk settings"),
        ["dusk", "kb", "next"] => return g("System", "Next keyboard language"),
        ["loginctl", "lock-session", ..] | ["dusk-lock", ..] | ["i3lock", ..] => return g("System", "Lock screen"),
        ["playerctl", "play-pause", ..] => return g("Hardware keys", "Play / pause"),
        ["playerctl", "next", ..] => return g("Hardware keys", "Next track"),
        ["playerctl", "previous", ..] => return g("Hardware keys", "Previous track"),
        _ => {}
    }
    let shown = subst(e, vars);
    let shown = if shown.chars().count() > 40 { format!("{}…", shown.chars().take(39).collect::<String>()) } else { shown };
    ("Apps".into(), shown)
}

/// Does this row match a search (description or keys, any case)?
pub fn matches(r: &Row, q: &str) -> bool {
    let q = q.to_lowercase();
    r.desc.to_lowercase().contains(&q) || r.keys.iter().flatten().any(|k| k.to_lowercase().contains(&q))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = r#"
set $mod Mod4
set $term kitty
set $ws1 "1"
set $ws10 "10"
bindsym $mod+Return exec $term
bindsym $mod+d exec --no-startup-id dusk-pick apps
bindsym $mod+space exec --no-startup-id dusk-pick apps
bindsym Print exec --no-startup-id dusk-pick screenshot
bindsym $mod+Shift+s exec --no-startup-id dusk-pick screenshot --mode area
bindsym Shift+Print exec --no-startup-id dusk-pick screenshot --mode area
bindsym XF86AudioRaiseVolume exec --no-startup-id dusk-osd volume up
bindsym XF86AudioPlay exec --no-startup-id dusk-osd media play-pause
bindsym $mod+h focus left
bindsym $mod+j focus down
bindsym $mod+k focus up
bindsym $mod+l focus right
bindsym $mod+Left focus left
bindsym $mod+Down focus down
bindsym $mod+Up focus up
bindsym $mod+Right focus right
bindsym $mod+1 workspace number $ws1
bindsym $mod+2 workspace number 2
bindsym $mod+3 workspace number 3
bindsym $mod+4 workspace number 4
bindsym $mod+5 workspace number 5
bindsym $mod+6 workspace number 6
bindsym $mod+7 workspace number 7
bindsym $mod+8 workspace number 8
bindsym $mod+9 workspace number 9
bindsym $mod+0 workspace number $ws10
bindsym --release $mod+Shift+c reload
bindsym Mod1+Tab exec --no-startup-id dusk-pick windows
bindsym $mod+Tab exec --no-startup-id dusk-pick windows
mode "resize" {
    bindsym h resize shrink width 10 px or 10 ppt
    bindsym Left resize shrink width 10 px or 10 ppt
    bindsym Escape mode "default"
}
bindsym $mod+r mode "resize"
bindsym $mod+x exec --no-startup-id firefox --private-window
"#;

    fn row<'a>(g: &'a [Group], title: &str, desc: &str) -> &'a Row {
        let grp = g.iter().find(|x| x.title == title).unwrap_or_else(|| panic!("no group {title}: {g:?}"));
        grp.rows.iter().find(|r| r.desc == desc).unwrap_or_else(|| panic!("no row {desc} in {grp:?}"))
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn groups_and_merging() {
        let g = parse(CONF);
        assert_eq!(row(&g, "Apps", "Terminal").keys, vec![s(&["Super", "Enter"])]);
        assert_eq!(row(&g, "Apps", "App launcher").keys, vec![s(&["Super", "D / Space"])]);
        assert_eq!(row(&g, "Screenshots", "Screenshot panel").keys, vec![s(&["Print"])]);
        assert_eq!(row(&g, "Screenshots", "Screenshot an area").keys, vec![s(&["Super", "Shift", "S"]), s(&["Shift", "Print"])]);
        assert_eq!(row(&g, "Hardware keys", "Volume up").keys, vec![s(&["Vol +"])]);
        assert_eq!(row(&g, "Hardware keys", "Play / pause").keys, vec![s(&["Play"])]);
        assert_eq!(row(&g, "Windows", "Focus window").keys, vec![s(&["Super", "H J K L"]), s(&["Super", "← ↓ ↑ →"])]);
        assert_eq!(row(&g, "Workspaces", "Go to workspace").keys, vec![s(&["Super", "1 … 0"])]);
        assert_eq!(row(&g, "System", "Reload i3 config").keys, vec![s(&["Super", "Shift", "C"])]);
        assert_eq!(row(&g, "Windows", "Switch windows").keys, vec![s(&["Alt", "Tab"]), s(&["Super", "Tab"])]);
        assert_eq!(row(&g, "Windows", "Resize mode").keys, vec![s(&["Super", "R"])]);
        assert_eq!(row(&g, "Resize mode", "Narrower").keys, vec![s(&["H / ←"])]);
        assert_eq!(row(&g, "Resize mode", "Leave the mode").keys, vec![s(&["Esc"])]);
        assert_eq!(row(&g, "Apps", "firefox --private-window").keys, vec![s(&["Super", "X"])]);
        // fixed order, modes after
        let titles: Vec<&str> = g.iter().map(|x| x.title.as_str()).collect();
        assert_eq!(titles, ["Apps", "Screenshots", "Windows", "Workspaces", "Hardware keys", "System", "Resize mode"]);
    }

    #[test]
    fn alt_as_mod_and_search() {
        let g = parse("set $mod Mod1\nbindsym $mod+q kill\nbindsym $mod+period exec dusk-pick emoji\n");
        let r = row(&g, "Windows", "Close window");
        assert_eq!(r.keys, vec![s(&["Alt", "Q"])]);
        assert!(matches(r, "close"));
        assert!(matches(r, "alt"));
        assert!(!matches(r, "emoji"));
        assert_eq!(row(&g, "Apps", "Emoji").keys, vec![s(&["Alt", "."])]);
    }

    #[test]
    fn junk_is_ignored() {
        assert!(parse("bindsym\nbindsym $mod+q\n# bindsym x kill\n}\n}\n").is_empty());
    }
}
