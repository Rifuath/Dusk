//! Counts your screen time for `dusk-pick day` (dusk_core::day keeps it): a look at each change of
//! window, and one a minute to see whether you're still there.

use dusk_core::day::{Recorder, NORMAL};
use dusk_core::i3::{self, I3};
use dusk_core::x::x11rb::protocol::screensaver::ConnectionExt as _;
use dusk_core::x::Xc;
use dusk_core::{ctx, now, sys, Config};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// No key or mouse for this long: you're away (unless something plays).
const AWAY: i64 = 5 * 60;

pub fn spawn(xc: Arc<Xc>) {
    let (tx, rx) = channel::<()>();
    std::thread::spawn(move || loop {
        if let Ok(mut ev) = I3::connect() {
            if ev.subscribe(&["window", "workspace"]).unwrap_or(false) {
                while let Ok((_, v)) = ev.recv() {
                    // (titles change all the time)
                    let change = v.get("change").and_then(|c| c.as_str()).unwrap_or("");
                    if matches!(change, "focus" | "close" | "move") && tx.send(()).is_err() {
                        return;
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    });
    std::thread::spawn(move || {
        let mut rec: Option<Recorder> = None;
        let mut minute: Option<Instant> = None;
        let mut away: Option<i64> = None;
        loop {
            let t = now::unix();
            let tick = minute.is_none_or(|m| m.elapsed() >= Duration::from_secs(59));
            if tick {
                minute = Some(Instant::now());
                if !Config::load().panels.screen_time {
                    rec = None;
                } else if rec.is_none() {
                    rec = Some(Recorder::new(t));
                }
            }
            if tick || away.is_some() {
                away = gone_since(&xc, t);
            }
            if let Some(r) = &mut rec {
                let app = if away.is_none() { focused_class() } else { None };
                let ctx = ctx::active().map(|a| a.context).unwrap_or_else(|| NORMAL.into());
                r.at(t, away.unwrap_or(t), app.as_deref().map(|a| (a, ctx.as_str())));
                if tick {
                    let _ = r.save();
                    r.tidy();
                }
            }
            match rx.recv_timeout(Duration::from_secs(60)) {
                Ok(()) => while rx.try_recv().is_ok() {},
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

fn focused_class() -> Option<String> {
    let tree = I3::connect().ok()?.tree().ok()?;
    i3::windows_mru(&tree).into_iter().map(|(w, _)| w).find(|w| w.focused).map(|w| w.class).filter(|c| !c.is_empty())
}

/// When you left, if you're away: the screen is locked, or nothing was touched for a while.
fn gone_since(xc: &Xc, t: i64) -> Option<i64> {
    let idle = xc.conn.screensaver_query_info(xc.root).ok()?.reply().ok()?.ms_since_user_input as i64 / 1000;
    if sys::locked() {
        return Some(t - idle);
    }
    // shortcut: music left playing counts until the screen locks, look at the fullscreen window if that bothers
    let there = idle < AWAY || sys::output("playerctl", &["-p", &sys::player(), "status"]) == "Playing";
    (!there).then_some(t - idle)
}

#[cfg(test)]
mod tests {
    /// DUSK_DAY_LIVE=1 cargo test -p dusk-bar live_look -- --nocapture (needs the desktop)
    #[test]
    fn live_look() {
        if std::env::var("DUSK_DAY_LIVE").is_err() {
            return;
        }
        let xc = std::sync::Arc::new(dusk_core::x::Xc::connect().unwrap());
        println!("in {:?}, away since {:?}", super::focused_class(), super::gone_since(&xc, super::now::unix()));
        super::spawn(xc);
        std::thread::sleep(std::time::Duration::from_secs(64));
        println!("{:?}", dusk_core::day::load(super::ctx::now().date()));
    }
}
