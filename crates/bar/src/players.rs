//! What's playing, one thing at a time: when a player (Music, a browser, Spotify…) starts, the
//! others are paused. The bar shows that one, and `sys::player_file` names it for the media keys.
//!
//! It wakes only when a player says something changed, comes or goes. (`playerctl --follow` can't
//! do this: it says nothing when the player that played goes and the paused one is left.)

use crate::{Media, Msg};
use dusk_core::sys;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Duration;
use zbus::blocking::{connection::Builder, fdo::DBusProxy, MessageIterator};
use zbus::zvariant::OwnedValue;

struct Player {
    /// "mpv.instance-BKMAYjLE", "firefox.instance_1_42"
    name: String,
    playing: bool,
    label: String,
}

/// One line of `players`; None when nothing is on.
fn parse(line: &str) -> Option<Player> {
    let f: Vec<&str> = line.split('\t').map(str::trim).collect();
    let get = |i: usize| f.get(i).copied().unwrap_or("");
    let (name, status, artist, title) = (get(0), get(1), get(2), get(3));
    if name.is_empty() || !matches!(status, "Playing" | "Paused") || (artist.is_empty() && title.is_empty()) {
        return None;
    }
    let label = if artist.is_empty() { title.to_string() } else if title.is_empty() { artist.to_string() } else { format!("{artist} - {title}") };
    Some(Player { name: name.into(), playing: status == "Playing", label })
}

/// The players that have something on. Empty when playerctl isn't installed.
fn players() -> Vec<Player> {
    sys::output("playerctl", &["-a", "metadata", "--format", "{{playerInstance}}\t{{status}}\t{{artist}}\t{{title}}"]).lines().filter_map(parse).collect()
}

/// The player to show, and whether it just started: then the others have to pause. `before`:
/// the ones that played at the last look; `shown`: the one shown so far.
fn choose<'a>(now: &'a [Player], before: &[String], shown: &str) -> Option<(&'a Player, bool)> {
    let started = || now.iter().filter(|p| p.playing && !before.contains(&p.name));
    if let Some(p) = started().find(|p| p.name == shown).or_else(|| started().next()) {
        return Some((p, true));
    }
    now.iter().find(|p| p.name == shown).or_else(|| now.iter().find(|p| p.playing)).or(now.first()).map(|p| (p, false))
}

pub fn watch(tx: Sender<Msg>) {
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(sys::cache_dir());
        let mut shown = std::fs::read_to_string(sys::player_file()).unwrap_or_default();
        let mut before: Vec<String> = vec![];
        let mut look = || {
            let now = players();
            let top = choose(&now, &before, &shown);
            if let Some((p, started)) = top {
                if p.name != shown {
                    shown = p.name.clone();
                    let _ = std::fs::write(sys::player_file(), &shown);
                }
                for other in now.iter().filter(|o| started && o.playing && o.name != p.name) {
                    sys::run_ok("playerctl", &["-p", &other.name, "pause"]);
                }
            }
            before = now.iter().filter(|p| p.playing).map(|p| p.name.clone()).collect();
            tx.send(Msg::Media(top.map(|(p, _)| Media { playing: p.playing, label: p.label.clone() }))).is_ok()
        };
        loop {
            match changes() {
                Ok(messages) => {
                    if !look() {
                        return;
                    }
                    for m in messages.flatten() {
                        if matters(&m) && !look() {
                            return;
                        }
                    }
                }
                Err(e) => eprintln!("dusk-bar: players: {e}"),
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// What the players say on the session bus, and their coming and going.
fn changes() -> zbus::Result<MessageIterator> {
    // our own socket: see sys::bus_socket
    let conn = match sys::bus_socket(false) {
        Ok(s) => Builder::async_io_unix_stream(s).build()?,
        Err(_) => Builder::session()?.build()?,
    };
    let bus = DBusProxy::new(&conn)?;
    for rule in [
        "type='signal',path='/org/mpris/MediaPlayer2',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'",
        "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
    ] {
        bus.add_match_rule(zbus::MatchRule::try_from(rule)?)?;
    }
    Ok(MessageIterator::from(conn))
}

/// Not the volume, nor how far in it is.
fn matters(m: &zbus::Message) -> bool {
    match m.header().member().map(|n| n.as_str()) {
        Some("NameOwnerChanged") => true,
        Some("PropertiesChanged") => m
            .body()
            .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
            .is_ok_and(|(_, changed, gone)| ["PlaybackStatus", "Metadata", "CanPlay"].iter().any(|k| changed.contains_key(*k) || gone.iter().any(|g| g == k))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let p = parse("mpv\tPlaying\tMarconi Union\tWeightless").unwrap();
        assert_eq!((p.name.as_str(), p.playing, p.label.as_str()), ("mpv", true, "Marconi Union - Weightless"));
        // (the end of the output is trimmed, so the last fields can be missing)
        assert_eq!(parse("firefox.instance_1_42\tPaused\tSomeone").unwrap().label, "Someone");
        assert_eq!(parse("firefox.instance_1_42\tPaused\t\tA video").unwrap().label, "A video");
        assert!(parse("mpv\tStopped\tMarconi Union\tWeightless").is_none());
        assert!(parse("mpv\tPlaying").is_none());
        assert!(parse("").is_none());
    }

    #[test]
    fn one_at_a_time() {
        let look = |now: &[(&str, bool)], before: &[&str], shown: &str| {
            let now: Vec<Player> = now.iter().map(|(n, p)| Player { name: n.to_string(), playing: *p, label: "x".into() }).collect();
            let before: Vec<String> = before.iter().map(|b| b.to_string()).collect();
            choose(&now, &before, shown).map(|(p, started)| (p.name.clone(), started))
        };
        let is = |name: &str, started| Some((name.to_string(), started));
        // a video starts over the music
        assert_eq!(look(&[("firefox", true), ("mpv", true)], &["mpv"], "mpv"), is("firefox", true));
        // the music was paused for it: the video stays, and nobody is paused again
        assert_eq!(look(&[("firefox", true), ("mpv", false)], &["firefox", "mpv"], "firefox"), is("firefox", false));
        // it couldn't be paused: no fight
        assert_eq!(look(&[("firefox", true), ("mpv", true)], &["firefox", "mpv"], "firefox"), is("firefox", false));
        // you pause the video: still the one shown, for the play key
        assert_eq!(look(&[("firefox", false), ("mpv", false)], &["firefox"], "firefox"), is("firefox", false));
        // its tab closes: the music is what's left
        assert_eq!(look(&[("mpv", false)], &["firefox"], "firefox"), is("mpv", false));
        // the bar starts while the music plays and an old video is paused
        assert_eq!(look(&[("firefox", false), ("mpv", true)], &[], "mpv"), is("mpv", true));
        assert_eq!(look(&[("firefox", false), ("mpv", true)], &[], ""), is("mpv", true));
        assert_eq!(look(&[], &["mpv"], "mpv"), None);
    }

    /// Two real players (mpv, silent, no window) take turns, on a message bus and a cache of
    /// their own, never on the desktop's:
    /// DUSK_PLAYERS_TEST=1 XDG_CACHE_HOME=/some/dir dbus-run-session cargo test -p dusk-bar two_players
    #[test]
    fn two_players() {
        if std::env::var("DUSK_PLAYERS_TEST").is_err() {
            return;
        }
        let mpv = |title: &str| {
            let mut c = std::process::Command::new("mpv");
            c.args(["--no-config", "--no-terminal", "--ao=null", "--vid=no", "--script=/etc/mpv/scripts/mpris.so"]);
            c.args([&format!("--force-media-title={title}"), "av://lavfi:sine=frequency=200"]);
            sys::dies_with_parent(&mut c).spawn().unwrap()
        };
        // (each has a name of its own: "mpv.instance-BKMAYjLE")
        let find = |title: &str| players().into_iter().find(|p| p.label == title).unwrap();
        let play = |title: &str| {
            let p = find(title);
            (p.name, p.playing)
        };
        let (tx, rx) = std::sync::mpsc::channel();
        watch(tx);
        // waits for the bar to be told this: (playing, title), or that nothing is on
        let told = |want: Option<(bool, &str)>| loop {
            let Ok(Msg::Media(m)) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("never told {want:?}") };
            println!("{m:?}");
            if m.as_ref().map(|m| (m.playing, m.label.as_str())) == want {
                return;
            }
        };
        told(None);
        let mut one = mpv("One");
        told(Some((true, "One")));
        let mut two = mpv("Two");
        told(Some((true, "Two")));
        std::thread::sleep(Duration::from_millis(500));
        let ((first, on1), (second, on2)) = (play("One"), play("Two"));
        assert_eq!((on1, on2), (false, true));
        assert_eq!(sys::player(), format!("{second},%any"));
        // back to the first
        assert!(sys::run_ok("playerctl", &["-p", &first, "play"]));
        told(Some((true, "One")));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!((find("One").playing, find("Two").playing), (true, false));
        // the one playing is closed: the paused one is what's left
        one.kill().unwrap();
        one.wait().unwrap();
        told(Some((false, "Two")));
        assert_eq!(sys::player(), format!("{second},%any"));
        two.kill().unwrap();
        two.wait().unwrap();
        told(None);
    }
}
