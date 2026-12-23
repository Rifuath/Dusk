//! Touchpad and mouse settings, applied to every libinput pointer with `xinput`.
//! Runs at login and on every i3 restart (`dusk input` from the i3 config), and when a device is
//! added (the bar's pad.rs).

use crate::config::{MouseConfig, TouchpadConfig};
use crate::sys::output;
use std::process::{Command, Stdio};

const TAP: &str = "libinput Tapping Enabled";
const TAP_MAP: &str = "libinput Tapping Button Mapping Enabled";
const CLICK: &str = "libinput Click Method Enabled";
const DWT: &str = "libinput Disable While Typing Enabled";
const NATURAL: &str = "libinput Natural Scrolling Enabled";
const SCROLL: &str = "libinput Scrolling Pixel Distance";
const SPEED: &str = "libinput Accel Speed";

#[derive(Debug, PartialEq)]
pub enum Kind {
    Touchpad,
    Mouse,
}

/// Ids and names of the slave pointers in `xinput list` output (XTEST helpers skipped).
pub fn pointers(list: &str) -> Vec<(u32, String)> {
    list.lines()
        .filter(|l| l.contains("slave  pointer") && !l.contains("XTEST"))
        .filter_map(|l| {
            let (name, rest) = l.split_once("id=")?;
            let id = rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
            let name = name.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string();
            Some((id, name))
        })
        .collect()
}

fn has(props: &str, name: &str) -> bool {
    props.lines().any(|l| l.trim_start().starts_with(&format!("{name} (")))
}

/// Touchpads can tap; anything else libinput can speed up is a mouse (or trackpoint).
pub fn kind(props: &str) -> Option<Kind> {
    if has(props, TAP) {
        Some(Kind::Touchpad)
    } else if has(props, SPEED) {
        Some(Kind::Mouse)
    } else {
        None
    }
}

fn b(v: bool) -> String {
    if v { "1" } else { "0" }.into()
}

fn speed(v: f64) -> String {
    format!("{:.2}", v.clamp(-1.0, 1.0))
}

/// How far two fingers move for one step of the wheel, in the driver's pixels: 15 at normal
/// speed, and it takes 10 (150 %) to 50 (30 %).
fn scroll_distance(v: f64) -> String {
    format!("{}", (15.0 / v).clamp(10.0, 50.0).round())
}

/// The (property, values) to set on one device, given its `xinput list-props` output.
pub fn plan(props: &str, tp: &TouchpadConfig, mouse: &MouseConfig) -> Vec<(&'static str, Vec<String>)> {
    let mut out = vec![];
    match kind(props) {
        Some(Kind::Touchpad) => {
            out.push((TAP, vec![b(tp.tap_to_click)]));
            let lmr = tp.tap_buttons == "lmr";
            out.push((TAP_MAP, vec![b(!lmr), b(lmr)]));
            // (button areas, clickfinger)
            let fingers = tp.right_click == "fingers";
            out.push((CLICK, vec![b(!fingers), b(fingers)]));
            out.push((DWT, vec![b(tp.disable_while_typing)]));
            out.push((NATURAL, vec![b(tp.natural_scroll)]));
            out.push((SCROLL, vec![scroll_distance(tp.scroll_speed)]));
            out.push((SPEED, vec![speed(tp.speed)]));
        }
        Some(Kind::Mouse) => {
            out.push((NATURAL, vec![b(mouse.natural_scroll)]));
            out.push((SPEED, vec![speed(mouse.speed)]));
        }
        None => {}
    }
    out.retain(|(p, _)| has(props, p));
    out
}

/// Ids of the touchpads next to a keyboard, where a palm can rest: the ones the driver itself
/// turns off while you type (a separate touchpad has no such setting).
pub fn built_in_touchpads() -> Vec<u16> {
    let ids = pointers(&output("xinput", &["list"])).into_iter().map(|(id, _)| id);
    ids.filter(|id| has(&output("xinput", &["list-props", &id.to_string()]), DWT)).filter_map(|id| id.try_into().ok()).collect()
}

/// Apply the settings to every connected pointer. Returns one line per device touched.
pub fn apply(tp: &TouchpadConfig, mouse: &MouseConfig) -> Vec<String> {
    let mut log = vec![];
    for (id, name) in pointers(&output("xinput", &["list"])) {
        let ids = id.to_string();
        let props = output("xinput", &["list-props", &ids]);
        let Some(k) = kind(&props) else { continue };
        for (prop, vals) in plan(&props, tp, mouse) {
            let _ = Command::new("xinput").args(["set-prop", &ids, prop]).args(&vals).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        log.push(format!("{}: {name}", if k == Kind::Touchpad { "touchpad" } else { "mouse" }));
    }
    log
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "⎡ Virtual core pointer                    \tid=2\t[master pointer  (3)]
⎜   ↳ Virtual core XTEST pointer              \tid=4\t[slave  pointer  (2)]
⎜   ↳ SynPS/2 Synaptics TouchPad              \tid=12\t[slave  pointer  (2)]
⎜   ↳ Logitech USB Optical Mouse              \tid=9\t[slave  pointer  (2)]
⎣ Virtual core keyboard                   \tid=3\t[master keyboard (2)]
    ↳ AT Translated Set 2 keyboard            \tid=11\t[slave  keyboard (3)]";

    const PAD: &str = "Device 'SynPS/2 Synaptics TouchPad':
\tDevice Enabled (170):\t1
\tlibinput Tapping Enabled (305):\t0
\tlibinput Tapping Enabled Default (306):\t0
\tlibinput Tapping Button Mapping Enabled (309):\t1, 0
\tlibinput Natural Scrolling Enabled (316):\t0
\tlibinput Click Method Enabled (360):\t1, 0
\tlibinput Scrolling Pixel Distance (346):\t15
\tlibinput Disable While Typing Enabled (330):\t1
\tlibinput Accel Speed (322):\t0.000000";

    const MOUSE: &str = "Device 'Logitech USB Optical Mouse':
\tlibinput Natural Scrolling Enabled (316):\t0
\tlibinput Accel Speed (322):\t0.000000";

    #[test]
    fn finds_pointers() {
        assert_eq!(pointers(LIST), vec![(12, "SynPS/2 Synaptics TouchPad".to_string()), (9, "Logitech USB Optical Mouse".to_string())]);
    }

    #[test]
    fn touchpad_defaults() {
        assert_eq!(kind(PAD), Some(Kind::Touchpad));
        let p = plan(PAD, &TouchpadConfig::default(), &MouseConfig::default());
        let get = |n: &str| p.iter().find(|(k, _)| *k == n).map(|(_, v)| v.join(" "));
        assert_eq!(get(TAP).as_deref(), Some("1"));
        assert_eq!(get(TAP_MAP).as_deref(), Some("1 0")); // 1 = left, 2 = right, 3 = middle
        assert_eq!(get(CLICK).as_deref(), Some("1 0")); // the corner
        assert_eq!(get(DWT).as_deref(), Some("1"));
        assert_eq!(get(SCROLL).as_deref(), Some("15"));
        assert_eq!(get(SPEED).as_deref(), Some("0.00"));
    }

    /// Each step of the setting scrolls differently, faster is a shorter way, and nothing goes
    /// past what the driver takes.
    #[test]
    fn scroll_speed_steps() {
        let d: Vec<u32> = (3..=15).map(|t| scroll_distance(t as f64 / 10.0).parse().unwrap()).collect();
        assert!(d.windows(2).all(|w| w[0] > w[1]), "{d:?}");
        assert_eq!((d[0], d[7], d[12]), (50, 15, 10));
        assert_eq!([scroll_distance(0.0), scroll_distance(9.0)], ["50", "10"]);
    }

    #[test]
    fn right_click_with_two_fingers() {
        let p = plan(PAD, &TouchpadConfig { right_click: "fingers".into(), ..Default::default() }, &MouseConfig::default());
        assert!(p.contains(&(CLICK, vec!["0".to_string(), "1".to_string()])));
    }

    #[test]
    fn mouse_skips_touchpad_props() {
        assert_eq!(kind(MOUSE), Some(Kind::Mouse));
        let m = MouseConfig { natural_scroll: true, speed: 3.0 };
        let p = plan(MOUSE, &TouchpadConfig::default(), &m);
        assert_eq!(p, vec![(NATURAL, vec!["1".to_string()]), (SPEED, vec!["1.00".to_string()])]);
    }
}
