//! The open note as a mind map (gm, :map, or m in the list): its headings and lists, drawn
//! around its title. Changing the map changes the note.

use super::*;
use dusk_notes::map::{self, Node, Place};

pub const KEYS: &[Keys] = &[
    ("Move", &[("h/j/k/l", "to a branch"), ("g", "to the middle"), ("⏎", "open its line"), ("+", "bigger"), ("-", "smaller"), ("0", "fit it again")]),
    ("Fold", &[("z", "fold or open it"), ("Z", "fold all or open all")]),
    ("Change it", &[("Tab", "a branch under it"), ("o", "one next to it"), ("i", "rename"), ("Space", "tick a task"), ("x x", "take it out"), ("u", "undo")]),
    ("Anywhere", &[("Ctrl+B", "list on or off"), ("?", "all keys"), ("Esc", "back to the note")]),
];

pub struct MapView {
    /// The lit branch's line in the note (None: the middle, when the note has no title).
    pub sel: Option<usize>,
    /// Being named: its text so far, and whether it's a new one.
    pub typing: Option<(String, bool)>,
    /// The point of the map in the middle of the window.
    cam: (f64, f64),
    /// Keep the lit branch on screen (until the map is dragged or scrolled).
    follow: bool,
    /// 0: as it fits.
    zoom: f64,
    /// As drawn last: where each one is, the scale, the middle of the window.
    at: Vec<Place>,
    scale: f64,
    mid: (f64, f64),
    drag: Option<(f64, f64)>,
    /// Folded branches, by their line (only while the map is open).
    /// shortcut: lines shift when branches are added above, so a fold can move to its neighbour; key by text if that bites.
    folded: Vec<Option<usize>>,
    /// x pressed once on this branch (by its line): x again takes it out.
    armed: Option<usize>,
}

impl MapView {
    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.cam = (self.cam.0 + dx / self.scale, self.cam.1 + dy / self.scale);
        self.follow = false;
    }
}

impl App {
    /// A branch of the mind map is being named.
    pub fn naming(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.typing.is_some())
    }

    pub(crate) fn nodes(&self) -> Vec<Node> {
        let Some(o) = &self.open else { return vec![] };
        let all = map::parse(&o.ed.lines, &o.path.file_stem().unwrap_or_default().to_string_lossy());
        map::fold(all, self.map.as_ref().map_or(&[], |m| &m.folded))
    }

    /// The lit one; the middle when its line isn't a branch any more.
    fn lit(&self, nodes: &[Node]) -> usize {
        let sel = self.map.as_ref().and_then(|m| m.sel);
        nodes.iter().position(|n| n.line == sel).unwrap_or(0)
    }

    pub fn open_map(&mut self) {
        let Some(o) = &mut self.open else { return };
        o.ed.key(K::Esc);
        self.map = Some(MapView { sel: None, typing: None, cam: (0.0, 0.0), follow: true, zoom: 0.0, at: vec![], scale: 1.0, mid: (0.0, 0.0), drag: None, folded: vec![], armed: None });
        self.focus = Focus::Editor;
        // it opens fully folded: the main branches show, and z opens one level at a time
        let nodes = self.nodes();
        if let Some(m) = &mut self.map {
            m.folded = nodes.iter().skip(1).filter(|n| !n.kids.is_empty()).map(|n| n.line).collect();
        }
        // where the cursor is in the note: the last branch that starts before it, or the main
        // branch it's folded under
        let row = self.open.as_ref().map_or(0, |o| o.ed.row);
        let at = nodes.iter().rposition(|n| n.line.is_some_and(|l| l <= row)).map(|mut i| {
            while i != 0 && nodes[i].parent != 0 {
                i = nodes[i].parent;
            }
            nodes[i].line
        });
        self.light(at.flatten());
    }

    fn light(&mut self, line: Option<usize>) {
        if let Some(m) = &mut self.map {
            m.sel = line;
            m.follow = true;
        }
    }

    fn name(&mut self, text: String, new: bool) {
        if let Some(m) = &mut self.map {
            m.typing = Some((text, new));
            m.follow = true;
        }
    }

    /// Done naming. An empty new one is taken out again.
    fn named(&mut self, keep: bool) {
        let nodes = self.nodes();
        let at = self.lit(&nodes);
        let Some((text, new)) = self.map.as_mut().and_then(|m| m.typing.take()) else { return };
        let Some(o) = &mut self.open else { return };
        let text = text.trim();
        if keep && !text.is_empty() {
            if !new {
                o.ed.snap();
            }
            map::rename(&mut o.ed.lines, &nodes[at], text);
            if nodes[at].line.is_none() {
                self.light(Some(0));
            }
        } else if new {
            o.ed.key(K::Ch('u'));
            self.light(nodes[nodes[at].parent].line);
        }
        self.save();
    }

    fn add_branch(&mut self, beside: bool) {
        // a new one under a folded branch opens it, so you see where it went
        if let (false, Some(m)) = (beside, &mut self.map) {
            let sel = m.sel;
            m.folded.retain(|l| *l != sel);
        }
        let nodes = self.nodes();
        let at = self.lit(&nodes);
        let Some(o) = &mut self.open else { return };
        o.ed.snap();
        let r = map::add(&mut o.ed.lines, &nodes, at, beside);
        self.light(Some(r));
        self.name(String::new(), true);
    }

    pub fn map_key(&mut self, key: Key, ctrl: bool) {
        let Some(m) = &mut self.map else { return };
        if let Some((text, _)) = &mut m.typing {
            match key {
                Key::Enter => self.named(true),
                Key::Tab => {
                    let empty = text.trim().is_empty();
                    self.named(true);
                    if !empty {
                        self.add_branch(false);
                    }
                }
                Key::Escape => self.named(false),
                Key::Char('[' | 'c') if ctrl => self.named(false),
                Key::Char('u') if ctrl => text.clear(),
                Key::Backspace => drop(text.pop()),
                Key::Char(c) if !ctrl => text.push(c),
                _ => {}
            }
            return;
        }
        let nodes = self.nodes();
        let at = self.lit(&nodes);
        let Some(m) = &mut self.map else { return };
        // taking a branch out needs x twice: anything else lets it be
        let armed = m.armed.take().filter(|_| key == Key::Char('x') || key == Key::Delete);
        let way = match key {
            Key::Char(c @ ('h' | 'j' | 'k' | 'l')) if !ctrl => Some(c),
            Key::Left => Some('h'),
            Key::Down => Some('j'),
            Key::Up => Some('k'),
            Key::Right => Some('l'),
            _ => None,
        };
        // (two keys at once can come before the map is drawn again)
        if let Some(c) = way.filter(|_| m.at.len() == nodes.len()) {
            let to = map::step(&nodes, &m.at, at, c);
            self.light(nodes[to].line);
            return;
        }
        match key {
            Key::Char('g') | Key::Home => self.light(nodes[0].line),
            Key::Char('+' | '=') => m.zoom = (m.scale * 1.2).min(2.0),
            Key::Char('-') => m.zoom = (m.scale / 1.2).max(0.3),
            Key::Char('0') => {
                m.zoom = 0.0;
                m.follow = true;
            }
            Key::Tab | Key::Char('a') => self.add_branch(false),
            Key::Char('o') => self.add_branch(true),
            Key::Char('z') if !nodes[at].kids.is_empty() || nodes[at].hidden > 0 => {
                let l = nodes[at].line;
                if m.folded.contains(&l) {
                    m.folded.retain(|x| *x != l);
                } else {
                    m.folded.push(l);
                }
            }
            // all folded or none: the main branches fold, so the map shows its outline
            Key::Char('Z') => {
                m.folded = if m.folded.is_empty() { nodes[0].kids.iter().map(|k| nodes[*k].line).collect() } else { vec![] };
                if !m.folded.is_empty() {
                    let main = nodes[at].line.filter(|_| at != 0 && nodes[at].parent != 0).and_then(|_| {
                        let mut i = at;
                        while nodes[i].parent != 0 {
                            i = nodes[i].parent;
                        }
                        nodes[i].line
                    });
                    if main.is_some() {
                        m.sel = main; // the lit one went under a fold: light its main branch
                    }
                }
            }
            Key::Char('i') => {
                if let Some(o) = &self.open {
                    let text = map::source(&o.ed.lines, &nodes[at]);
                    self.name(text, false);
                }
            }
            Key::Char(' ') => {
                if let (Some(o), Some(l), Some(_)) = (&mut self.open, nodes[at].line, nodes[at].task) {
                    o.ed.tick(l);
                    self.save();
                }
            }
            Key::Char('x') | Key::Delete if at != 0 && armed != nodes[at].line => {
                m.armed = nodes[at].line;
                // with what's under it, folded away or not
                let under = map::parse(self.open.as_ref().map_or(&[][..], |o| &o.ed.lines), "").iter().filter(|n| n.line.is_some_and(|l| l > nodes[at].line.unwrap_or(0) && l < nodes[at].end)).count();
                let what = if under > 0 { format!(" and the {under} under it") } else { String::new() };
                self.say(format!("x again takes out “{}”{what}", nodes[at].text), false);
            }
            Key::Char('x') | Key::Delete if at != 0 => {
                if let Some(o) = &mut self.open {
                    o.ed.snap();
                    map::remove(&mut o.ed.lines, &nodes[at]);
                }
                self.light(nodes[nodes[at].parent].line);
                self.save();
                self.say(format!("Took out “{}”. u brings it back", nodes[at].text), false);
            }
            Key::Char('u' | 'r') if ctrl == (key == Key::Char('r')) => {
                if let Some(o) = &mut self.open {
                    o.ed.key(if ctrl { K::Ctrl('r') } else { K::Ch('u') });
                    if let Some(t) = o.ed.message.clone() {
                        self.say(t, false);
                    }
                }
                self.save();
            }
            Key::Enter => self.leave_map(nodes[at].line),
            Key::Escape | Key::Char('q' | 'm') => self.leave_map(None),
            Key::Char('[' | 'c') if ctrl => self.leave_map(None),
            Key::Char('?') => self.want_help = true,
            _ => {}
        }
    }

    /// Back to the note, at this line.
    fn leave_map(&mut self, line: Option<usize>) {
        self.map = None;
        if let Some(o) = &mut self.open {
            if let Some(l) = line {
                o.ed.row = l;
                o.ed.col = 0;
            }
            o.ed.key(K::Esc);
        }
    }

    /// A click lights a branch; on the lit one it opens its line.
    pub fn map_click(&mut self, x: f64, y: f64) {
        self.named(true);
        let nodes = self.nodes();
        let lit = self.lit(&nodes);
        let Some(m) = &mut self.map else { return };
        m.drag = Some((x, y));
        if m.at.len() != nodes.len() {
            return;
        }
        let (px, py) = ((x - m.mid.0) / m.scale + m.cam.0, (y - m.mid.1) / m.scale + m.cam.1);
        match m.at.iter().position(|p| (px - p.x).abs() <= p.w / 2.0 && (py - p.y).abs() <= p.h / 2.0) {
            Some(i) if i == lit => self.leave_map(nodes[i].line),
            Some(i) => m.sel = nodes[i].line,
            None => {}
        }
    }

    pub fn map_drag(&mut self, x: f64, y: f64) {
        let Some(m) = &mut self.map else { return };
        if let Some((ox, oy)) = m.drag.replace((x, y)) {
            m.pan(ox - x, oy - y);
        }
    }
}

/// Room around a branch's text.
const PAD: (f64, f64) = (12.0, 8.0);

pub fn draw(cr: &Context, app: &mut App, (x0, y0, w, h): (f64, f64, f64, f64)) {
    let nodes = app.nodes();
    let lit = app.lit(&nodes);
    let Some(mut m) = app.map.take() else { return };
    let (k, p) = (&app.k, &app.pal);
    let colours = [p.blue, p.green, p.peach, p.mauve, p.teal, p.yellow, p.pink, p.sapphire];

    let texts: Vec<(Text, Option<bool>)> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let typed = m.typing.as_ref().filter(|_| i == lit).map(|t| t.0.as_str());
            let c = if i == 0 { p.crust } else if n.task == Some(true) { p.overlay2 } else { p.text };
            let main = i == 0 || n.parent == 0;
            let font = if i == 0 { app.font.sized(1.111) } else { app.font.sized(1.0) };
            (piece(cr, app, &font, typed.unwrap_or(&n.text), 280.0, c, main || i == lit), n.task.filter(|_| typed.is_none()))
        })
        .collect();
    let small = app.font.sized(0.9);
    let badge = |i: usize| (nodes[i].hidden > 0).then(|| format!("+{}", nodes[i].hidden));
    let sizes: Vec<(f64, f64)> = texts
        .iter()
        .enumerate()
        .map(|(i, (t, task))| (t.size().0.max(24.0) + PAD.0 * 2.0 + if task.is_some() { 26.0 } else { 0.0 } + badge(i).map_or(0.0, |b| small.measure(cr, &b).0 + 10.0), (t.size().1 + PAD.1 * 2.0).max(34.0)))
        .collect();
    let at = map::layout(&nodes, &sizes);

    // all of it when it fits, else as much as can be read, around the lit one
    let edge = |f: &dyn Fn(&Place) -> f64| at.iter().map(f).fold(f64::MIN, f64::max);
    let (l, r, t, b) = (-edge(&|p| p.w / 2.0 - p.x), edge(&|p| p.x + p.w / 2.0), -edge(&|p| p.h / 2.0 - p.y), edge(&|p| p.y + p.h / 2.0));
    let (rw, rh) = ((w - 48.0).max(1.0), (h - 32.0).max(1.0));
    m.scale = if m.zoom > 0.0 { m.zoom } else { (rw / (r - l)).min(rh / (b - t)).clamp(0.75, 1.0) };
    let z = m.scale;
    if m.follow {
        let one = |cam: f64, lo: f64, hi: f64, room: f64, c: f64, size: f64| {
            if hi - lo <= room {
                return (lo + hi) / 2.0;
            }
            let reach = ((room - size) / 2.0 - 24.0).max(0.0);
            cam.clamp(c - reach, c + reach)
        };
        let o = at[lit];
        m.cam = (one(m.cam.0, l, r, rw / z, o.x, o.w), one(m.cam.1, t, b, rh / z, o.y, o.h));
    }
    m.mid = (x0 + w / 2.0, y0 + h / 2.0);

    let _ = cr.save();
    cr.rectangle(x0, y0, w, h);
    cr.clip();
    // (whole pixels, so letters and formulas stay sharp)
    cr.translate((m.mid.0 - m.cam.0 * z).round(), (m.mid.1 - m.cam.1 * z).round());
    cr.scale(z, z);
    for (i, n) in nodes.iter().enumerate().skip(1) {
        let (a, b) = (at[n.parent], at[i]);
        let s = b.side as f64;
        let (ax, bx) = (a.x + s * a.w / 2.0, b.x - s * b.w / 2.0);
        let mx = (ax + bx) / 2.0;
        x::set(cr, colours[b.branch % colours.len()].mix(p.base, 0.35));
        cr.set_line_width(if n.parent == 0 { 2.5 } else { 1.5 });
        cr.move_to(ax, a.y);
        cr.curve_to(mx, a.y, mx, b.y, bx, b.y);
        let _ = cr.stroke();
    }
    for (i, (text, task)) in texts.iter().enumerate() {
        let o = at[i];
        let c = colours[o.branch % colours.len()];
        let (bx, by) = ((o.x - o.w / 2.0).round(), (o.y - o.h / 2.0).round());
        let fill = if i == 0 { p.accent } else if i == lit { p.surface0 } else if nodes[i].parent == 0 { c.mix(p.base, 0.8) } else { k.card };
        x::fill_rounded(cr, bx, by, o.w, o.h, 8.0, fill);
        if i == lit {
            // (the middle is solid: its ring stands apart)
            if i == 0 { k.ring(cr, bx, by, o.w, o.h, 8.0) } else { k.edge(cr, bx, by, o.w, o.h, 8.0, c, 2.0) }
        }
        let mut tx = bx + PAD.0;
        if let Some(done) = task {
            k.tick(cr, tx, (o.y - 9.0).round(), *done);
            tx += 26.0;
        }
        let ty = (o.y - text.size().1 / 2.0).round();
        text.draw(cr, tx, ty);
        // folded: how many it hides, at its right end
        if let Some(b) = badge(i) {
            let bw = small.measure(cr, &b).0;
            small.draw(cr, &b, bx + o.w - PAD.0 - bw, o.y, if i == 0 { p.crust } else { c });
        }
        if let Some((typed, _)) = m.typing.as_ref().filter(|_| i == lit) {
            let pos = text.l.index_to_pos(typed.len() as i32);
            let s = pango::SCALE as f64;
            x::set(cr, if i == 0 { p.crust } else { p.accent });
            cr.rectangle(tx + pos.x() as f64 / s, ty + pos.y() as f64 / s, 2.0, pos.height() as f64 / s);
            let _ = cr.fill();
        }
    }
    let _ = cr.restore();
    m.at = at;
    app.map = Some(m);
    app.hits.push((x0, y0, w, h, Hit::Map));
}
