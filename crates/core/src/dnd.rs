//! Files dragged between windows (XDND v5): the Settings window and the bar take them (`Dnd`), the
//! shelf hands them out (`Drag`).

use crate::x::x11rb::connection::Connection;
use crate::x::x11rb::protocol::xproto::*;
use crate::x::x11rb::protocol::Event;
use crate::x::x11rb::wrapper::ConnectionExt as _;
use crate::x::{x11rb, Res, Xc};
use crate::notes::{percent, unpercent};
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware,
        XdndEnter,
        XdndPosition,
        XdndStatus,
        XdndLeave,
        XdndDrop,
        XdndFinished,
        XdndSelection,
        XdndActionCopy,
        TARGETS,
        URI_LIST: b"text/uri-list",
        DUSK_DROP,
    }
}

fn send(xc: &Xc, to: Window, kind: Atom, data: [u32; 5]) {
    let ev = ClientMessageEvent::new(32, to, kind, data);
    let _ = xc.conn.send_event(false, to, EventMask::NO_EVENT, ev);
    let _ = xc.conn.flush();
}

pub struct Dnd {
    a: Atoms,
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
        let d = Dnd { a: Atoms::new(&xc.conn)?.reply()?, source: None, over: false };
        // Advertise XDND version 5.
        xc.conn.change_property(PropMode::REPLACE, win, d.a.XdndAware, AtomEnum::ATOM, 32, 1, &5u32.to_ne_bytes())?;
        Ok(d)
    }

    pub fn is_dnd(&self, t: Atom) -> bool {
        [self.a.XdndEnter, self.a.XdndPosition, self.a.XdndLeave, self.a.XdndDrop].contains(&t)
    }

    pub fn client_message(&mut self, xc: &Xc, win: Window, e: &ClientMessageEvent) -> DndEvent {
        let d = e.data.as_data32();
        let t = e.type_;
        if t == self.a.XdndEnter {
            self.source = Some(d[0]);
            self.over = true;
            DndEvent::Redraw
        } else if t == self.a.XdndPosition {
            self.source = Some(d[0]);
            // accept, empty rectangle = keep sending positions, we copy
            send(xc, d[0], self.a.XdndStatus, [win, 1, 0, 0, self.a.XdndActionCopy]);
            if !self.over {
                self.over = true;
                return DndEvent::Redraw;
            }
            DndEvent::None
        } else if t == self.a.XdndLeave {
            self.source = None;
            self.over = false;
            DndEvent::Redraw
        } else if t == self.a.XdndDrop {
            self.source = Some(d[0]);
            self.over = false;
            let _ = xc.conn.convert_selection(win, self.a.XdndSelection, self.a.URI_LIST, self.a.DUSK_DROP, d[2]);
            let _ = xc.conn.flush();
            DndEvent::Redraw
        } else {
            DndEvent::None
        }
    }

    /// The dropped data arrived (reply to our convert_selection).
    pub fn selection_notify(&mut self, xc: &Xc, win: Window, e: &SelectionNotifyEvent) -> DndEvent {
        if e.selection != self.a.XdndSelection {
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
            send(xc, src, self.a.XdndFinished, [win, ok, if ok == 1 { self.a.XdndActionCopy } else { 0 }, 0, 0]);
        }
        if paths.is_empty() {
            DndEvent::Redraw
        } else {
            DndEvent::Dropped(paths)
        }
    }
}

/// What a drag needs to know after an event.
#[derive(Debug, PartialEq)]
pub enum DragEvent {
    None,
    /// The window under the pointer takes the files, or doesn't any more (`takes`): repaint.
    Redraw,
    /// Let go where nothing takes them.
    Refused,
    /// The app they were dropped on is done with them.
    Done,
}

/// Files being dragged out of a window of ours. They're offered as a copy: what becomes of them is
/// up to the app that takes them.
// shortcut: no XdndProxy (another window answering for the one under the pointer); add it if an app
// that takes files from elsewhere doesn't take them from here
pub struct Drag {
    a: Atoms,
    win: Window,
    list: String,
    /// The window under the pointer that knows about drops.
    pub to: Option<Window>,
    /// It takes these files.
    pub takes: bool,
    /// It hasn't answered the last position yet; the newest one since then waits here.
    asked: bool,
    next: Option<[u32; 2]>,
    /// The button was let go, at this time.
    let_go: Option<u32>,
    /// The files were handed over.
    pub dropped: bool,
}

impl Drag {
    /// `win` offers the files for as long as it lives.
    pub fn new(xc: &Xc, win: Window, paths: &[PathBuf]) -> Res<Drag> {
        let a = Atoms::new(&xc.conn)?.reply()?;
        xc.conn.set_selection_owner(win, a.XdndSelection, x11rb::CURRENT_TIME)?;
        Ok(Drag { a, win, list: uri_list(paths), to: None, takes: false, asked: false, next: None, let_go: None, dropped: false })
    }

    /// The window at this place that knows about drops, and its version of XDND.
    fn under(&self, xc: &Xc, x: i16, y: i16) -> Res<Option<(Window, u32)>> {
        let mut w = xc.root;
        loop {
            w = xc.conn.translate_coordinates(xc.root, w, x, y)?.reply()?.child;
            if w == x11rb::NONE {
                return Ok(None);
            }
            let v = xc.conn.get_property(false, w, self.a.XdndAware, AtomEnum::ANY, 0, 1)?.reply()?;
            if let Some(v) = v.value32().and_then(|mut v| v.next()) {
                return Ok(Some((w, v.min(5))));
            }
        }
    }

    /// The pointer is here now (on the whole screen).
    pub fn motion(&mut self, xc: &Xc, x: i16, y: i16, time: u32) -> DragEvent {
        // a window that closes meanwhile is an error: nothing there
        let under = self.under(xc, x, y).unwrap_or(None);
        let mut ev = DragEvent::None;
        if under.map(|u| u.0) != self.to {
            self.leave(xc);
            if self.takes {
                ev = DragEvent::Redraw;
            }
            (self.takes, self.asked, self.next) = (false, false, None);
            self.to = under.map(|u| u.0);
            if let Some((w, v)) = under {
                send(xc, w, self.a.XdndEnter, [self.win, v << 24, self.a.URI_LIST, 0, 0]);
            }
        }
        self.next = Some([((x as u16 as u32) << 16) | y as u16 as u32, time]);
        self.ask(xc);
        ev
    }

    /// Tell the app the newest position, unless it still has to answer the one before.
    fn ask(&mut self, xc: &Xc) {
        if self.asked {
            return;
        }
        if let (Some(to), Some([at, time])) = (self.to, self.next.take()) {
            send(xc, to, self.a.XdndPosition, [self.win, 0, at, time, self.a.XdndActionCopy]);
            self.asked = true;
        }
    }

    /// The button was let go.
    pub fn release(&mut self, xc: &Xc, time: u32) -> DragEvent {
        self.let_go = Some(time);
        self.settle(xc)
    }

    /// Let go and answered: hand the files over, or not.
    fn settle(&mut self, xc: &Xc) -> DragEvent {
        let Some(time) = self.let_go.filter(|_| !self.asked && !self.dropped) else { return DragEvent::None };
        match self.to.filter(|_| self.takes) {
            Some(to) => {
                send(xc, to, self.a.XdndDrop, [self.win, 0, time, 0, 0]);
                self.dropped = true;
                DragEvent::None
            }
            None => {
                self.leave(xc);
                DragEvent::Refused
            }
        }
    }

    /// Not here after all.
    pub fn leave(&self, xc: &Xc) {
        if let Some(to) = self.to.filter(|_| !self.dropped) {
            send(xc, to, self.a.XdndLeave, [self.win, 0, 0, 0, 0]);
        }
    }

    /// Answers from the app under the pointer, and its questions for the files.
    pub fn event(&mut self, xc: &Xc, e: &Event) -> DragEvent {
        match e {
            Event::ClientMessage(e) if e.format == 32 && Some(e.data.as_data32()[0]) == self.to => {
                if e.type_ == self.a.XdndFinished && self.dropped {
                    return DragEvent::Done;
                }
                if e.type_ != self.a.XdndStatus {
                    return DragEvent::None;
                }
                let takes = e.data.as_data32()[1] & 1 != 0;
                let changed = std::mem::replace(&mut self.takes, takes) != takes;
                self.asked = false;
                self.ask(xc);
                match self.settle(xc) {
                    DragEvent::None if changed => DragEvent::Redraw,
                    ev => ev,
                }
            }
            Event::SelectionRequest(e) if e.selection == self.a.XdndSelection => {
                let _ = self.answer(xc, e);
                DragEvent::None
            }
            _ => DragEvent::None,
        }
    }

    fn answer(&self, xc: &Xc, e: &SelectionRequestEvent) -> Res<()> {
        let prop = if e.property == x11rb::NONE { e.target } else { e.property };
        let known = if e.target == self.a.URI_LIST {
            xc.conn.change_property8(PropMode::REPLACE, e.requestor, prop, e.target, self.list.as_bytes())?;
            true
        } else if e.target == self.a.TARGETS {
            xc.conn.change_property32(PropMode::REPLACE, e.requestor, prop, AtomEnum::ATOM, &[self.a.TARGETS, self.a.URI_LIST])?;
            true
        } else {
            false
        };
        let ev = SelectionNotifyEvent { response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: e.time, requestor: e.requestor, selection: e.selection, target: e.target, property: if known { prop } else { x11rb::NONE } };
        xc.conn.send_event(false, e.requestor, EventMask::NO_EVENT, ev)?;
        xc.conn.flush()?;
        Ok(())
    }
}

/// A file's address: `file:///home/me/My%20Fonts/a.ttf`.
pub fn uri(p: &Path) -> String {
    format!("file://{}", percent(p.as_os_str().as_bytes()))
}

fn uri_list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| uri(p) + "\r\n").collect()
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

    #[test]
    fn dragged_files_arrive_as_they_left() {
        let bytes = OsString::from_vec(b"/tmp/not utf8 \xff".to_vec());
        let v: Vec<PathBuf> = vec!["/home/me/Essay draft.pdf".into(), "/tmp/50% \u{e9}t\u{e9} #1?.png".into(), "/tmp/two\nlines".into(), bytes.into()];
        let list = super::uri_list(&v);
        assert!(list.is_ascii() && list.lines().count() == v.len());
        assert_eq!(parse_uri_list(&list), v);
    }
}
