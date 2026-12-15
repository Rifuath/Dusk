//! Files dropped onto a window (XDND v5): the Settings window and the bar take them.

use crate::x::x11rb::connection::Connection;
use crate::x::x11rb::protocol::xproto::*;
use crate::x::{x11rb, Res, Xc};
use crate::notes::unpercent;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;

pub struct Dnd {
    aware: Atom,
    enter: Atom,
    position: Atom,
    status: Atom,
    leave: Atom,
    drop: Atom,
    finished: Atom,
    selection: Atom,
    action_copy: Atom,
    uri_list: Atom,
    prop: Atom,
    /// Window of the app being dragged from, while a drag is over us.
    source: Option<Window>,
    /// True while something is hovering over the window (draws the drop overlay).
    pub over: bool,
}

/// What an X event meant for drag and drop.
pub enum DndEvent {
    /// Not a drag-and-drop event.
    None,
    /// Hover state changed — repaint.
    Redraw,
    /// Files were dropped.
    Dropped(Vec<PathBuf>),
}

impl Dnd {
    pub fn new(xc: &Xc, win: Window) -> Res<Dnd> {
        let intern = |n: &str| -> Res<Atom> { Ok(xc.conn.intern_atom(false, n.as_bytes())?.reply()?.atom) };
        let d = Dnd {
            aware: intern("XdndAware")?,
            enter: intern("XdndEnter")?,
            position: intern("XdndPosition")?,
            status: intern("XdndStatus")?,
            leave: intern("XdndLeave")?,
            drop: intern("XdndDrop")?,
            finished: intern("XdndFinished")?,
            selection: intern("XdndSelection")?,
            action_copy: intern("XdndActionCopy")?,
            uri_list: intern("text/uri-list")?,
            prop: intern("DUSK_DROP")?,
            source: None,
            over: false,
        };
        // Advertise XDND version 5.
        xc.conn.change_property(PropMode::REPLACE, win, d.aware, AtomEnum::ATOM, 32, 1, &5u32.to_ne_bytes())?;
        Ok(d)
    }

    pub fn is_dnd(&self, t: Atom) -> bool {
        [self.enter, self.position, self.leave, self.drop].contains(&t)
    }

    fn send(&self, xc: &Xc, to: Window, kind: Atom, data: [u32; 5]) {
        let ev = ClientMessageEvent::new(32, to, kind, data);
        let _ = xc.conn.send_event(false, to, EventMask::NO_EVENT, ev);
        let _ = xc.conn.flush();
    }

    pub fn client_message(&mut self, xc: &Xc, win: Window, e: &ClientMessageEvent) -> DndEvent {
        let d = e.data.as_data32();
        let t = e.type_;
        if t == self.enter {
            self.source = Some(d[0]);
            self.over = true;
            DndEvent::Redraw
        } else if t == self.position {
            self.source = Some(d[0]);
            // accept, empty rectangle = keep sending positions, we copy
            self.send(xc, d[0], self.status, [win, 1, 0, 0, self.action_copy]);
            if !self.over {
                self.over = true;
                return DndEvent::Redraw;
            }
            DndEvent::None
        } else if t == self.leave {
            self.source = None;
            self.over = false;
            DndEvent::Redraw
        } else if t == self.drop {
            self.source = Some(d[0]);
            self.over = false;
            let _ = xc.conn.convert_selection(win, self.selection, self.uri_list, self.prop, d[2]);
            let _ = xc.conn.flush();
            DndEvent::Redraw
        } else {
            DndEvent::None
        }
    }

    /// The dropped data arrived (reply to our convert_selection).
    pub fn selection_notify(&mut self, xc: &Xc, win: Window, e: &SelectionNotifyEvent) -> DndEvent {
        if e.selection != self.selection {
            return DndEvent::None;
        }
        let mut paths = vec![];
        if e.property != x11rb::NONE {
            if let Ok(Ok(r)) = xc.conn.get_property(true, win, e.property, AtomEnum::ANY, 0, 1 << 20).map(|c| c.reply()) {
                paths = parse_uri_list(&String::from_utf8_lossy(&r.value));
            }
        }
        if let Some(src) = self.source.take() {
            let ok = !paths.is_empty() as u32;
            self.send(xc, src, self.finished, [win, ok, if ok == 1 { self.action_copy } else { 0 }, 0, 0]);
        }
        if paths.is_empty() {
            DndEvent::Redraw
        } else {
            DndEvent::Dropped(paths)
        }
    }
}

fn parse_uri_list(s: &str) -> Vec<PathBuf> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let rest = l.strip_prefix("file://")?;
            // file://host/path → skip the host part
            let path = &rest[rest.find('/')?..];
            Some(PathBuf::from(OsString::from_vec(unpercent(path))))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_list() {
        let v = parse_uri_list("# comment\r\nfile:///home/me/My%20Fonts/a.ttf\r\nfile://host/tmp/b.zip\r\nhttp://x/y\r\n");
        assert_eq!(v, vec![PathBuf::from("/home/me/My Fonts/a.ttf"), PathBuf::from("/tmp/b.zip")]);
    }
}
