//! Watches for touchpads and mice being added, and gives them your settings. One you plug in
//! needs them, and so does your own touchpad after a system update: that makes X add every
//! device again, with the driver's defaults.

use dusk_core::x::x11rb::connection::Connection;
use dusk_core::x::x11rb::protocol::xinput::{self, ConnectionExt as _, HierarchyMask, XIEventMask};
use dusk_core::x::x11rb::protocol::Event;
use dusk_core::x::{Res, Xc};
use dusk_core::Config;
use std::time::Duration;

/// Every device, in XInput's numbering.
const ALL: u16 = 0;

/// The main bar only.
pub fn spawn() {
    std::thread::spawn(|| {
        if let Err(e) = watch() {
            eprintln!("dusk-bar: touchpads and mice aren't watched: {e}");
        }
    });
}

fn watch() -> Res<()> {
    let xc = Xc::connect()?;
    xc.conn.xinput_xi_query_version(2, 2)?.reply()?;
    let mask = xinput::EventMask { deviceid: ALL, mask: vec![XIEventMask::HIERARCHY] };
    xc.conn.xinput_xi_select_events(xc.root, &[mask])?.check()?;
    loop {
        if let Event::XinputHierarchy(e) = xc.conn.wait_for_event()? {
            if e.flags.contains(HierarchyMask::SLAVE_ADDED) {
                // an update adds them one after the other: once, when they're all there
                std::thread::sleep(Duration::from_millis(300));
                while xc.conn.poll_for_event()?.is_some() {}
                let cfg = Config::load();
                dusk_core::input::apply(&cfg.touchpad, &cfg.mouse);
            }
        }
    }
}
