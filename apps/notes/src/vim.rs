//! The editor: a text buffer with vim's keys. No drawing here (see main.rs), so it's easy to
//! test.
//!
//! Normal: h j k l, w b e, W B E, 0 ^ $, gg G (with a count: that line), { }, f t F T ; ,
//! x X r ~ J, d c y with any motion or iw aw (dd cc yy), D C Y s S, > < (>> <<), p P, o O,
//! i a I A, u Ctrl+R, v V (then a motion and d c y x > <), / ? n N, : commands, Ctrl+D Ctrl+U,
//! counts (3dd, 5j). Enter on a “- [ ]” line ticks it. Visual: Ctrl+C copies, like y.
//! Insert: typing, Enter (carries on a list), Backspace, Delete, Tab, Ctrl+W, Ctrl+U, arrows,
//! Esc. In a table Tab goes to the next cell and Enter starts a row, and it's kept lined up.

use crate::{md, table};


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Visual,
    VisualLine,
    /// Typing after `:`
    Command,
    /// Typing after `/` or `?`
    Search,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum K {
    Ch(char),
    Ctrl(char),
    Enter,
    Esc,
    Back,
    Del,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PgUp,
    PgDn,
}

/// What the app should do after a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    /// The text changed (save soon).
    Changed,
    Save,
    Quit,
    SaveQuit,
    /// A `:` command the editor doesn't know (the app's: `:sum`, `:ask …`).
    Cmd(String),
    /// Copy this to the system clipboard too.
    Copy(String),
    /// Ctrl+V: paste from the system clipboard.
    Paste,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Reg {
    text: String,
    linewise: bool,
}

#[derive(Clone)]
struct Snap {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

pub struct Ed {
    pub lines: Vec<String>,
    /// The text column, in characters (as drawn): typing past it, or a sentence past half of
    /// it, starts a new line.
    pub width: usize,
    pub row: usize,
    /// In characters.
    pub col: usize,
    pub mode: Mode,
    /// What's typed after : / ?
    pub cmdline: String,
    /// Where visual mode started.
    pub anchor: (usize, usize),
    /// A short message for the status line ("Pattern not found").
    pub message: Option<String>,
    /// Lines on screen (Ctrl+D / Ctrl+U move half of it).
    pub page: usize,
    want: usize,
    pending: String,
    count: String,
    reg: Reg,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    search: String,
    search_back: bool,
    last_find: Option<(char, char)>,
    /// A count was typed before the current command (for gg / G).
    count_was: bool,
    /// What the last delete or change took, for the app to put on the clipboard.
    pub last_copy: Option<String>,
}

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Space,
    Word,
    Punct,
}

fn class(c: char, big: bool) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// A motion's result: where to, and how an operator takes it.
#[derive(Clone, Copy)]
struct Mv {
    to: (usize, usize),
    linewise: bool,
    inclusive: bool,
}

impl Ed {
    pub fn new(text: &str) -> Ed {
        let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
        if lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        Ed {
            lines,
            row: 0,
            col: 0,
            mode: Mode::Normal,
            cmdline: String::new(),
            width: 72,
            anchor: (0, 0),
            message: None,
            page: 30,
            want: 0,
            pending: String::new(),
            count: String::new(),
            reg: Reg::default(),
            undo: vec![],
            redo: vec![],
            search: String::new(),
            search_back: false,
            last_find: None,
            count_was: false,
            last_copy: None,
        }
    }

    pub fn text(&self) -> String {
        let mut s = self.lines.join("\n");
        s.push('\n');
        s
    }

    fn len(&self, r: usize) -> usize {
        self.lines[r].chars().count()
    }

    /// The last column the cursor may sit on in normal mode.
    fn max_col(&self, r: usize) -> usize {
        let n = self.len(r);
        if self.mode == Mode::Insert {
            n
        } else {
            n.saturating_sub(1)
        }
    }

    fn clamp(&mut self) {
        self.row = self.row.min(self.lines.len() - 1);
        self.col = self.col.min(self.max_col(self.row));
    }

    /// Remember how it is now, for `u`.
    pub fn snap(&mut self) {
        self.undo.push(Snap { lines: self.lines.clone(), row: self.row, col: self.col });
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn set_line(&mut self, r: usize, cs: &[char]) {
        self.lines[r] = cs.iter().collect();
    }

    /// The pending keys, shown in the status line ("2d").
    pub fn pending(&self) -> String {
        format!("{}{}", self.count, self.pending)
    }

    /// The visual selection, ordered: ((r1, c1), (r2, c2)) inclusive.
    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        match self.mode {
            Mode::Visual | Mode::VisualLine => {
                let (a, b) = (self.anchor, (self.row, self.col));
                Some(if a <= b { (a, b) } else { (b, a) })
            }
            _ => None,
        }
    }

    pub fn key(&mut self, k: K) -> Effect {
        self.message = None;
        let fx = match self.mode {
            Mode::Insert => self.insert_key(k),
            Mode::Command | Mode::Search => self.line_key(k),
            _ => self.normal_key(k),
        };
        if self.mode != Mode::Insert {
            self.clamp();
        }
        fx
    }

    // ------------------------------------------------------------------ insert

    fn insert_key(&mut self, k: K) -> Effect {
        let r = self.row;
        let mut cs = chars(&self.lines[r]);
        match k {
            K::Esc => {
                self.mode = Mode::Normal;
                self.col = self.col.saturating_sub(1);
                self.want = self.col;
                return Effect::Changed;
            }
            K::Ch(c) => {
                cs.insert(self.col, c);
                self.set_line(r, &cs);
                self.col += 1;
                if c == ' ' && self.col == cs.len() {
                    self.wrap();
                }
            }
            K::Tab if self.in_table() => self.table_key(false),
            K::Enter if self.in_table() => self.table_key(true),
            K::Tab => {
                // in a list: indent the item; else two spaces
                if list_marker(&self.lines[r]).is_some() {
                    self.lines[r].insert_str(0, "  ");
                } else {
                    cs.splice(self.col..self.col, [' ', ' ']);
                    self.set_line(r, &cs);
                }
                self.col += 2;
            }
            K::Enter => {
                let line: String = cs.iter().collect();
                // an empty list item ends the list
                if let Some(m) = list_marker(&line) {
                    if line.trim() == m.trim() || line.trim_end() == m.trim_end() {
                        self.lines[r] = String::new();
                        self.col = 0;
                        return Effect::Changed;
                    }
                }
                let rest: String = cs[self.col..].iter().collect();
                let head: String = cs[..self.col].iter().collect();
                let carry = list_marker(&head).map(next_marker).unwrap_or_default();
                self.lines[r] = head;
                let ncol = carry.chars().count();
                self.lines.insert(r + 1, format!("{carry}{rest}"));
                self.row += 1;
                self.col = ncol;
            }
            K::Back => {
                if self.col > 0 {
                    cs.remove(self.col - 1);
                    self.set_line(r, &cs);
                    self.col -= 1;
                } else if r > 0 {
                    let line = self.lines.remove(r);
                    self.row -= 1;
                    self.col = self.len(self.row);
                    self.lines[self.row].push_str(&line);
                }
            }
            K::Del => {
                if self.col < cs.len() {
                    cs.remove(self.col);
                    self.set_line(r, &cs);
                } else if r + 1 < self.lines.len() {
                    let next = self.lines.remove(r + 1);
                    self.lines[r].push_str(&next);
                }
            }
            K::Ctrl('w') => {
                let mut c = self.col;
                while c > 0 && cs[c - 1].is_whitespace() {
                    c -= 1;
                }
                let k = if c > 0 { class(cs[c - 1], false) } else { Class::Space };
                while c > 0 && class(cs[c - 1], false) == k && k != Class::Space {
                    c -= 1;
                }
                cs.drain(c..self.col);
                self.set_line(r, &cs);
                self.col = c;
            }
            K::Ctrl('u') => {
                cs.drain(..self.col);
                self.set_line(r, &cs);
                self.col = 0;
            }
            K::Ctrl('v') => return Effect::Paste,
            K::Left => self.col = self.col.saturating_sub(1),
            K::Right => self.col = (self.col + 1).min(cs.len()),
            K::Up if r > 0 => {
                self.row -= 1;
                self.col = self.col.min(self.len(self.row));
            }
            K::Down if r + 1 < self.lines.len() => {
                self.row += 1;
                self.col = self.col.min(self.len(self.row));
            }
            K::Home => self.col = 0,
            K::End => self.col = cs.len(),
            _ => return Effect::None,
        }
        Effect::Changed
    }

    /// Typing at the end of a long line: a sentence's end past half the text column, or any word
    /// past all of it, goes on to a new line (lists carry on under their text, quotes stay quotes).
    /// Headings, tables, formulas and code are left as they are.
    fn wrap(&mut self) {
        let r = self.row;
        if !plain(&self.lines[r], md::fences(&self.lines)[r]) {
            return;
        }
        let before = words_before(&self.lines, r, self.width);
        let Some((head, carry, rest, _)) = split(&self.lines[r], self.width, before) else { return };
        // the space just typed stays, to type on after the word that went down
        let next = if rest.is_empty() { carry } else { format!("{carry}{rest} ") };
        self.col = next.chars().count();
        self.lines[r] = head;
        self.lines.insert(r + 1, next);
        self.row += 1;
    }

    /// Break every too-long line of `first..=last` the way typing does (`wrap`): pasted text,
    /// and a note as it opens. True: something changed. `snap`: let `u` undo it on its own.
    pub fn reflow(&mut self, first: usize, last: usize, snap: bool) -> bool {
        let last = last.min(self.lines.len() - 1);
        let fences = md::fences(&self.lines);
        let mut out = Vec::new();
        // the paragraph's words so far, for the break after 200
        let mut before = words_before(&self.lines, first, self.width);
        for r in first..=last {
            let mut line = self.lines[r].clone();
            if !plain(&line, fences[r]) || line.trim().is_empty() || md_item(&line) {
                before = 0;
            }
            if plain(&line, fences[r]) {
                while let Some((head, carry, rest, sentence)) = split(&line, self.width, before).filter(|s| !s.2.is_empty()) {
                    before = if sentence { 0 } else { before + words(&head) };
                    out.push(head);
                    line = carry + &rest;
                }
            }
            before += words(&line);
            if self.lines.get(r + 1).is_some_and(|next| broke(&line, next, self.width)) {
                before = 0;
            }
            out.push(line);
        }
        if out.len() == last - first + 1 {
            return false;
        }
        if snap {
            self.snap();
        }
        // the cursor on the last line keeps its place from the line's end (the end of a paste)
        let from_end = (self.row == last).then(|| self.len(last).saturating_sub(self.col));
        let n = out.len();
        self.lines.splice(first..=last, out);
        if let Some(e) = from_end {
            self.row = first + n - 1;
            self.col = self.len(self.row).saturating_sub(e);
        } else if self.row > last {
            self.row += n - (last - first + 1);
        } else if self.row >= first {
            self.row = first;
        }
        self.clamp();
        true
    }

    fn in_table(&self) -> bool {
        table::is_row(&self.lines[self.row]) && table::cells(&self.lines[self.row]).len() > 1 && !md::fences(&self.lines)[self.row]
    }

    /// Put these lines in place of `first..=last`.
    pub fn replace(&mut self, first: usize, last: usize, with: Vec<String>) {
        self.snap();
        self.lines.splice(first..=last, with);
        self.clamp();
    }

    /// Line the table around the cursor up. False: there's none.
    pub fn tidy_table(&mut self) -> bool {
        let Some((a, b)) = table::around(&self.lines, self.row).filter(|_| self.in_table()) else { return false };
        let t = table::tidy(&self.lines[a..=b]);
        self.replace(a, b, t);
        true
    }

    /// Tab (the next cell, a new row after the last one) or Enter (a new row under this one; on
    /// an empty last row, out of the table).
    fn table_key(&mut self, enter: bool) {
        let Some((a, b)) = table::around(&self.lines, self.row) else { return };
        let at = byte_at(&self.lines[self.row], self.col);
        let here = table::cells(&self.lines[self.row]);
        let cell = here.iter().rposition(|c| c.0 <= at).unwrap_or(0);
        let empty = here.iter().all(|c| c.0 == c.1);
        if enter && empty && self.row == b && b > a + 1 {
            self.lines[b].clear();
            self.col = 0;
            return;
        }
        let had_rule = b > a && table::aligns(&self.lines[a + 1]).is_some();
        let mut rows = table::tidy(&self.lines[a..=b]);
        // (the line under the header may be new, and is never stopped at)
        let mut i = self.row - a + (!had_rule && self.row > a) as usize;
        let n = table::cells(&rows[0]).len();
        let mut c = cell + 1;
        if enter || c >= n {
            c = 0;
            i += 1;
            if i == 1 {
                i = 2;
            }
            if enter || i >= rows.len() {
                rows.insert(i, format!("|{}", "  |".repeat(n)));
                rows = table::tidy(&rows);
            }
        }
        self.lines.splice(a..=b, rows);
        self.row = a + i;
        let l = &self.lines[self.row];
        self.col = l[..table::cells(l)[c].1].chars().count();
    }

    /// `:todo`: make the line a task, or plain again.
    pub fn toggle_todo(&mut self) {
        let l = self.lines[self.row].clone();
        let ind = l.len() - l.trim_start().len();
        let (head, body) = l.split_at(ind);
        let new = match (md::task(&l), list_marker(&l)) {
            (Some(_), _) => format!("{head}{}", &body[6..]),
            (_, Some(m)) if m.trim_start() != "> " => format!("{head}- [ ] {}", &l[m.len()..]),
            _ => format!("{head}- [ ] {body}"),
        };
        self.replace(self.row, self.row, vec![new]);
    }

    /// Tick or untick the task on line `r` (a click on its box).
    pub fn tick(&mut self, r: usize) {
        if let Some(t) = self.lines.get(r).and_then(|l| toggle_task(l)) {
            self.snap();
            self.lines[r] = t;
        }
    }

    /// Put text in at the cursor as if typed (pasting from the clipboard).
    pub fn insert_text(&mut self, text: &str) {
        if self.mode != Mode::Insert {
            self.snap();
        }
        let mut cs = chars(&self.lines[self.row]);
        let at = if self.mode == Mode::Insert { self.col } else { (self.col + 1).min(cs.len()) };
        let tail: Vec<char> = cs.split_off(at);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        cs.extend(first.chars());
        let mut row = self.row;
        let mut col = cs.len();
        self.set_line(row, &cs);
        for p in parts {
            row += 1;
            self.lines.insert(row, p.to_string());
            col = p.chars().count();
        }
        self.lines[row].push_str(&tail.iter().collect::<String>());
        let first = self.row;
        self.row = row;
        self.col = if self.mode == Mode::Insert { col } else { col.saturating_sub(1) };
        self.reflow(first, row, false);
    }

    // ------------------------------------------------------------------ : / ?

    fn line_key(&mut self, k: K) -> Effect {
        match k {
            K::Esc => {
                self.mode = Mode::Normal;
                self.cmdline.clear();
            }
            K::Back if self.cmdline.is_empty() => self.mode = Mode::Normal,
            K::Back => {
                self.cmdline.pop();
            }
            K::Ctrl('u') => self.cmdline.clear(),
            K::Ch(c) => self.cmdline.push(c),
            K::Enter => {
                let line = std::mem::take(&mut self.cmdline);
                let was = self.mode;
                self.mode = Mode::Normal;
                if was == Mode::Search {
                    if !line.is_empty() {
                        self.search = line;
                    }
                    self.find_next(self.search_back);
                    return Effect::None;
                }
                return self.ex(line.trim());
            }
            _ => {}
        }
        Effect::None
    }

    fn ex(&mut self, cmd: &str) -> Effect {
        match cmd {
            "" => Effect::None,
            "w" => Effect::Save,
            "q" | "q!" => Effect::Quit,
            "wq" | "x" => Effect::SaveQuit,
            n if n.chars().all(|c| c.is_ascii_digit()) => {
                self.row = n.parse::<usize>().unwrap_or(1).saturating_sub(1).min(self.lines.len() - 1);
                self.first_non_blank();
                Effect::None
            }
            other => Effect::Cmd(other.to_string()),
        }
    }

    /// % : the bracket that pairs with the first one at or after the cursor on its line.
    fn pair(&self) -> Option<(usize, usize)> {
        const OPEN: &str = "([{";
        const CLOSE: &str = ")]}";
        let cs = chars(&self.lines[self.row]);
        let c0 = (self.col..cs.len()).find(|&i| OPEN.contains(cs[i]) || CLOSE.contains(cs[i]))?;
        let b = cs[c0];
        let fwd = OPEN.contains(b);
        let other = if fwd { CLOSE.chars().nth(OPEN.find(b)?)? } else { OPEN.chars().nth(CLOSE.find(b)?)? };
        let mut depth = 0usize;
        let (mut r, mut c) = (self.row, c0);
        loop {
            let line = chars(&self.lines[r]);
            if let Some(&x) = line.get(c) {
                if x == b {
                    depth += 1;
                } else if x == other {
                    depth -= 1;
                    if depth == 0 {
                        return Some((r, c));
                    }
                }
            }
            // the next character, across lines
            if fwd {
                if c + 1 < line.len() {
                    c += 1;
                } else {
                    r += 1;
                    if r >= self.lines.len() {
                        return None;
                    }
                    c = 0;
                }
            } else if c > 0 {
                c -= 1;
            } else {
                r = r.checked_sub(1)?;
                c = self.len(r).saturating_sub(1);
            }
        }
    }

    fn find_next(&mut self, back: bool) {
        if self.search.is_empty() {
            return;
        }
        let needle = self.search.to_lowercase();
        let smart = self.search.chars().any(char::is_uppercase);
        let hay = |s: &str| if smart { s.to_string() } else { s.to_lowercase() };
        let needle = if smart { self.search.clone() } else { needle };
        let n = self.lines.len();
        for step in 0..=n {
            let r = if back { (self.row + n * 2 - step) % n } else { (self.row + step) % n };
            let line = hay(&self.lines[r]);
            let cs: Vec<(usize, char)> = line.char_indices().collect();
            let found: Vec<usize> = line.match_indices(&needle).map(|(b, _)| cs.iter().position(|(bi, _)| *bi == b).unwrap_or(0)).collect();
            let pick = if back {
                found.into_iter().rev().find(|c| step > 0 || *c < self.col)
            } else {
                found.into_iter().find(|c| step > 0 || *c > self.col)
            };
            if let Some(c) = pick {
                self.row = r;
                self.col = c;
                self.want = c;
                return;
            }
        }
        self.message = Some(format!("Not found: {}", self.search));
    }

    // ------------------------------------------------------------------ normal and visual

    fn first_non_blank(&mut self) {
        self.col = self.lines[self.row].chars().take_while(|c| c.is_whitespace()).count();
        self.want = self.col;
    }

    fn take_count(&mut self) -> usize {
        let n = self.count.parse::<usize>().unwrap_or(1).max(1);
        self.count.clear();
        n
    }

    /// The next word start (`w`), across lines.
    fn word_fwd(&self, (r, c): (usize, usize), big: bool) -> (usize, usize) {
        let cs = chars(&self.lines[r]);
        let mut c = c;
        if c < cs.len() {
            let k = class(cs[c], big);
            while c < cs.len() && class(cs[c], big) == k && k != Class::Space {
                c += 1;
            }
        }
        while c < cs.len() && cs[c].is_whitespace() {
            c += 1;
        }
        if c < cs.len() || r + 1 >= self.lines.len() {
            return (r, c.min(cs.len()));
        }
        // the next line's first word (an empty line counts as a word)
        let mut r = r + 1;
        loop {
            let cs = chars(&self.lines[r]);
            let c = cs.iter().take_while(|c| c.is_whitespace()).count();
            if c < cs.len() || cs.is_empty() || r + 1 >= self.lines.len() {
                return (r, c);
            }
            r += 1;
        }
    }

    fn word_end(&self, (r, c): (usize, usize), big: bool) -> (usize, usize) {
        let (mut r, mut c) = (r, c + 1);
        loop {
            let cs = chars(&self.lines[r]);
            while c < cs.len() && cs[c].is_whitespace() {
                c += 1;
            }
            if c < cs.len() {
                let k = class(cs[c], big);
                while c + 1 < cs.len() && class(cs[c + 1], big) == k {
                    c += 1;
                }
                return (r, c);
            }
            if r + 1 >= self.lines.len() {
                return (r, cs.len().saturating_sub(1));
            }
            r += 1;
            c = 0;
        }
    }

    fn word_back(&self, (r, c): (usize, usize), big: bool) -> (usize, usize) {
        let (mut r, mut c) = (r, c);
        loop {
            let cs = chars(&self.lines[r]);
            while c > 0 && cs[c - 1].is_whitespace() {
                c -= 1;
            }
            if c > 0 {
                let k = class(cs[c - 1], big);
                while c > 0 && class(cs[c - 1], big) == k {
                    c -= 1;
                }
                return (r, c);
            }
            if r == 0 {
                return (0, 0);
            }
            r -= 1;
            c = self.len(r);
            if c == 0 {
                return (r, 0);
            }
        }
    }

    fn para(&self, fwd: bool) -> usize {
        let blank = |r: usize| self.lines[r].trim().is_empty();
        let mut r = self.row;
        if fwd {
            while r + 1 < self.lines.len() && blank(r) {
                r += 1;
            }
            while r + 1 < self.lines.len() && !blank(r) {
                r += 1;
            }
        } else {
            while r > 0 && blank(r) {
                r -= 1;
            }
            while r > 0 && !blank(r) {
                r -= 1;
            }
        }
        r
    }

    /// f t F T on this line. `again` (; ,): t and T skip the letter right next to the cursor,
    /// like vim, so they don't get stuck.
    fn find_char(&self, kind: char, ch: char, again: bool) -> Option<usize> {
        let cs = chars(&self.lines[self.row]);
        let c = self.col;
        let skip = again as usize;
        match kind {
            'f' => (c + 1..cs.len()).find(|&i| cs[i] == ch),
            't' => (c + 1 + skip..cs.len()).find(|&i| cs[i] == ch).map(|i| i - 1),
            'F' => (0..c).rev().find(|&i| cs[i] == ch),
            'T' => (0..c.saturating_sub(skip)).rev().find(|&i| cs[i] == ch).map(|i| i + 1),
            _ => None,
        }
    }

    /// A motion key (with `n` repeats). None: not a motion (or waiting for more keys).
    fn motion(&mut self, k: &K, n: usize) -> Option<Mv> {
        let (r, c) = (self.row, self.col);
        let last = self.lines.len() - 1;
        let ch = |m: (usize, usize)| Mv { to: m, linewise: false, inclusive: false };
        let line = |r: usize| Mv { to: (r, self.col), linewise: true, inclusive: false };
        // the second key of f t F T, g
        if let Some(p) = self.pending.chars().last().filter(|p| "ftFT".contains(*p)) {
            if let K::Ch(x) = k {
                self.pending.pop();
                self.last_find = Some((p, *x));
                let mut at = None;
                for _ in 0..n {
                    let save = self.col;
                    match self.find_char(p, *x, false) {
                        Some(i) => {
                            self.col = i;
                            at = Some(i);
                        }
                        None => {
                            self.col = save;
                            break;
                        }
                    }
                }
                self.col = c;
                // (F and T are exclusive in vim: dFx keeps the character under the cursor)
                return at.map(|i| Mv { to: (r, i), linewise: false, inclusive: matches!(p, 'f' | 't') });
            }
            self.pending.pop();
            return None;
        }
        if self.pending.ends_with('g') {
            self.pending.pop();
            return match k {
                K::Ch('g') => Some(line(if self.count_given() { n - 1 } else { 0 }.min(last))),
                K::Ch('e') => Some(Mv { to: self.word_back((r, c), false), linewise: false, inclusive: true }),
                _ => None,
            };
        }
        Some(match k {
            K::Ch('h') | K::Left | K::Back => ch((r, c.saturating_sub(n))),
            K::Ch('l') | K::Right | K::Ch(' ') => ch((r, (c + n).min(self.len(r)))),
            K::Ch('j') | K::Down | K::Ctrl('n') => line((r + n).min(last)),
            K::Ch('k') | K::Up | K::Ctrl('p') => line(r.saturating_sub(n)),
            K::Ch('0') | K::Home => ch((r, 0)),
            K::Ch('^') => ch((r, self.lines[r].chars().take_while(|c| c.is_whitespace()).count())),
            K::Ch('$') | K::End => Mv { to: ((r + n - 1).min(last), self.len((r + n - 1).min(last)).saturating_sub(1)), linewise: false, inclusive: true },
            K::Ch(w @ ('w' | 'W')) => {
                let mut p = (r, c);
                for _ in 0..n {
                    p = self.word_fwd(p, *w == 'W');
                }
                ch(p)
            }
            K::Ch(e @ ('e' | 'E')) => {
                let mut p = (r, c);
                for _ in 0..n {
                    p = self.word_end(p, *e == 'E');
                }
                Mv { to: p, linewise: false, inclusive: true }
            }
            K::Ch(b @ ('b' | 'B')) => {
                let mut p = (r, c);
                for _ in 0..n {
                    p = self.word_back(p, *b == 'B');
                }
                ch(p)
            }
            K::Ch('G') => line(if self.count_given() { n - 1 } else { last }.min(last)),
            K::Ch('%') => Mv { to: self.pair()?, linewise: false, inclusive: true },
            K::Ch('}') => ch((self.para(true), 0)),
            K::Ch('{') => ch((self.para(false), 0)),
            K::Ch(';') | K::Ch(',') => {
                let (p, x) = self.last_find?;
                let p = if *k == K::Ch(',') {
                    match p {
                        'f' => 'F',
                        'F' => 'f',
                        't' => 'T',
                        _ => 't',
                    }
                } else {
                    p
                };
                let i = self.find_char(p, x, true)?;
                Mv { to: (r, i), linewise: false, inclusive: true }
            }
            K::Ctrl('d') | K::PgDn => line((r + self.page / 2).min(last)),
            K::Ctrl('u') | K::PgUp => line(r.saturating_sub(self.page / 2)),
            K::Ch(p @ ('f' | 't' | 'F' | 'T' | 'g')) => {
                self.pending.push(*p);
                return None;
            }
            _ => return None,
        })
    }

    fn count_given(&self) -> bool {
        self.count_was
    }

    /// The range of `iw` / `aw` at the cursor (inclusive columns).
    fn word_object(&self, around: bool) -> Option<(usize, usize)> {
        let cs = chars(&self.lines[self.row]);
        if cs.is_empty() {
            return None;
        }
        let c = self.col.min(cs.len() - 1);
        let k = class(cs[c], false);
        let (mut a, mut b) = (c, c);
        while a > 0 && class(cs[a - 1], false) == k {
            a -= 1;
        }
        while b + 1 < cs.len() && class(cs[b + 1], false) == k {
            b += 1;
        }
        if around {
            if b + 1 < cs.len() && cs[b + 1].is_whitespace() {
                while b + 1 < cs.len() && cs[b + 1].is_whitespace() {
                    b += 1;
                }
            } else {
                while a > 0 && cs[a - 1].is_whitespace() {
                    a -= 1;
                }
            }
        }
        Some((a, b))
    }

    /// Text between two points (charwise; `to` exclusive).
    fn take_range(&mut self, from: (usize, usize), to: (usize, usize), delete: bool) -> String {
        let (a, b) = if from <= to { (from, to) } else { (to, from) };
        let mut out = String::new();
        if a.0 == b.0 {
            let cs = chars(&self.lines[a.0]);
            let e = b.1.min(cs.len());
            let s = a.1.min(e);
            out.extend(&cs[s..e]);
            if delete {
                let mut cs = cs;
                cs.drain(s..e);
                self.set_line(a.0, &cs);
            }
        } else {
            let first = chars(&self.lines[a.0]);
            let lastl = chars(&self.lines[b.0]);
            out.extend(&first[a.1.min(first.len())..]);
            for r in a.0 + 1..b.0 {
                out.push('\n');
                out.push_str(&self.lines[r]);
            }
            out.push('\n');
            out.extend(&lastl[..b.1.min(lastl.len())]);
            if delete {
                let mut joined: Vec<char> = first[..a.1.min(first.len())].to_vec();
                joined.extend(&lastl[b.1.min(lastl.len())..]);
                self.lines.drain(a.0 + 1..=b.0);
                self.set_line(a.0, &joined);
            }
        }
        if delete {
            self.row = a.0;
            self.col = a.1;
        }
        out
    }

    fn take_lines(&mut self, r1: usize, r2: usize, delete: bool) -> String {
        let (r1, r2) = (r1.min(r2), r1.max(r2));
        let text = self.lines[r1..=r2].join("\n");
        if delete {
            self.lines.drain(r1..=r2);
            if self.lines.is_empty() {
                self.lines.push(String::new());
            }
            self.row = r1.min(self.lines.len() - 1);
            self.first_non_blank();
        }
        text
    }

    fn indent(&mut self, r1: usize, r2: usize, more: bool) {
        for r in r1.min(r2)..=r1.max(r2) {
            if more {
                if !self.lines[r].is_empty() {
                    self.lines[r].insert_str(0, "  ");
                }
            } else {
                let n = self.lines[r].chars().take(2).take_while(|c| *c == ' ').count();
                self.lines[r].drain(..n);
            }
        }
        self.row = r1.min(r2);
        self.first_non_blank();
    }

    /// Run operator `op` (d c y > <) over a motion's range.
    fn operate(&mut self, op: char, m: Mv) -> Effect {
        let here = (self.row, self.col);
        if op != 'y' {
            self.snap();
        }
        let fx;
        if m.linewise {
            let (r1, r2) = (here.0, m.to.0);
            match op {
                '>' | '<' => {
                    self.indent(r1, r2, op == '>');
                    return Effect::Changed;
                }
                _ => {}
            }
            let text = self.take_lines(r1, r2, op != 'y');
            self.reg = Reg { text: text.clone(), linewise: true };
            if op == 'c' {
                let at = r1.min(r2).min(self.lines.len());
                self.lines.insert(at, String::new());
                self.row = at;
                self.col = 0;
                self.mode = Mode::Insert;
            } else if op == 'y' {
                self.row = r1.min(r2);
            }
            fx = Effect::Copy(text);
        } else {
            let (mut here, mut to) = (here, m.to);
            // inclusive: the far end's character goes too, whichever way the motion went (% back)
            if m.inclusive && to >= here {
                to.1 += 1;
            } else if m.inclusive {
                here.1 += 1;
            }
            // `cw` on a word acts like `ce`
            let text = self.take_range(here, to, op != 'y');
            self.reg = Reg { text: text.clone(), linewise: false };
            match op {
                'c' => self.mode = Mode::Insert,
                'y' => {
                    let (a, _) = if here <= to { (here, to) } else { (to, here) };
                    self.row = a.0;
                    self.col = a.1;
                }
                '>' | '<' => self.indent(here.0, m.to.0, op == '>'),
                _ => {}
            }
            fx = Effect::Copy(text);
        }
        if op == 'y' {
            fx
        } else {
            // the app saves, and copies (a delete fills the clipboard too, like vim's register)
            match fx {
                Effect::Copy(t) if op == 'd' || op == 'c' => {
                    self.last_copy = Some(t);
                    Effect::Changed
                }
                _ => Effect::Changed,
            }
        }
    }

    fn put(&mut self, before: bool) {
        if self.reg.text.is_empty() && !self.reg.linewise {
            return;
        }
        self.snap();
        if self.reg.linewise {
            let at = if before { self.row } else { self.row + 1 };
            for (i, l) in self.reg.text.split('\n').enumerate() {
                self.lines.insert(at + i, l.to_string());
            }
            self.row = at;
            self.first_non_blank();
            let n = self.reg.text.split('\n').count();
            self.reflow(at, at + n - 1, false);
        } else {
            let len = self.len(self.row);
            let at = if before || len == 0 { self.col } else { self.col + 1 };
            let mut cs = chars(&self.lines[self.row]);
            let tail = cs.split_off(at.min(len));
            let text = self.reg.text.clone();
            let mut parts = text.split('\n').peekable();
            cs.extend(parts.next().unwrap_or("").chars());
            let mut row = self.row;
            let mut end = cs.len();
            self.set_line(row, &cs);
            for p in parts {
                row += 1;
                self.lines.insert(row, p.to_string());
                end = p.chars().count();
            }
            self.lines[row].push_str(&tail.iter().collect::<String>());
            let first = self.row;
            self.row = row;
            self.col = end.saturating_sub(1);
            self.reflow(first, row, false);
        }
    }

    fn normal_key(&mut self, k: K) -> Effect {
        // a count
        if let K::Ch(d @ '0'..='9') = k {
            if (d != '0' || !self.count.is_empty()) && !self.pending.ends_with(['f', 't', 'F', 'T', 'r']) {
                self.count.push(d);
                return Effect::None;
            }
        }
        self.count_was = !self.count.is_empty();
        let n = self.take_count();
        let visual = matches!(self.mode, Mode::Visual | Mode::VisualLine);

        // r<c>
        if self.pending == "r" {
            self.pending.clear();
            if let K::Ch(x) = k {
                let mut cs = chars(&self.lines[self.row]);
                if self.col + n <= cs.len() {
                    self.snap();
                    for i in 0..n {
                        cs[self.col + i] = x;
                    }
                    self.set_line(self.row, &cs);
                    self.col += n - 1;
                    return Effect::Changed;
                }
            }
            return Effect::None;
        }

        // an operator waiting for its motion: d c y > <
        if let Some(op) = self.pending.chars().next().filter(|c| "dcy<>".contains(*c)) {
            let rest = self.pending[1..].to_string();
            // dd cc yy >> <<
            if rest.is_empty() && k == K::Ch(op) {
                self.pending.clear();
                let last = (self.row + n - 1).min(self.lines.len() - 1);
                return self.operate(op, Mv { to: (last, 0), linewise: true, inclusive: false });
            }
            // iw aw
            if rest == "i" || rest == "a" {
                self.pending.clear();
                if k == K::Ch('w') {
                    if let Some((a, b)) = self.word_object(rest == "a") {
                        self.col = a;
                        return self.operate(op, Mv { to: (self.row, b), linewise: false, inclusive: true });
                    }
                }
                return Effect::None;
            }
            if rest.is_empty() && matches!(k, K::Ch('i' | 'a')) {
                if let K::Ch(c) = k {
                    self.pending.push(c);
                }
                return Effect::None;
            }
            if k == K::Esc {
                self.pending.clear();
                return Effect::None;
            }
            // the motion (keeping the operator in front while f / t / g wait for theirs)
            self.pending = rest;
            let m = self.motion(&k, n);
            match m {
                Some(mut m) => {
                    self.pending.clear();
                    // cw changes to the end of the word, like vim
                    if op == 'c' && matches!(k, K::Ch('w' | 'W')) {
                        let cs = chars(&self.lines[self.row]);
                        if self.col < cs.len() && !cs[self.col].is_whitespace() {
                            m = Mv { to: self.word_end_from_cursor(k == K::Ch('W'), n), linewise: false, inclusive: true };
                        }
                    }
                    // dw at the end of a line stops at the line's end
                    if !m.linewise && m.to.0 > self.row && matches!(k, K::Ch('w' | 'W')) {
                        m.to = (self.row, self.len(self.row));
                    }
                    return self.operate(op, m);
                }
                None => {
                    if self.pending.is_empty() {
                        self.pending.clear();
                    } else {
                        self.pending.insert(0, op);
                    }
                    return Effect::None;
                }
            }
        }

        // a motion
        if !matches!(k, K::Ch('d' | 'c' | 'y' | '<' | '>' | 'x' | 'X' | 'i' | 'a' | 'p' | 'P' | 'o' | 'O' | 'r' | '~' | 'J' | 'u' | 's' | 'S' | 'D' | 'C' | 'Y' | 'A' | 'I' | 'v' | 'V' | ':' | '/' | '?' | 'n' | 'N'))
            || !self.pending.is_empty()
        {
            if let Some(m) = self.motion(&k, n) {
                self.row = m.to.0;
                if m.linewise {
                    let max = self.max_col(self.row);
                    self.col = self.want.min(max);
                } else {
                    self.col = m.to.1;
                    self.want = self.col;
                }
                return Effect::None;
            }
            if !self.pending.is_empty() {
                return Effect::None;
            }
        }

        if visual {
            return self.visual_key(k);
        }

        let r = self.row;
        match k {
            K::Ch('i') => self.start_insert(self.col),
            K::Ch('a') => self.start_insert((self.col + 1).min(self.len(r))),
            K::Ch('I') => {
                let c = self.lines[r].chars().take_while(|c| c.is_whitespace()).count();
                self.start_insert(c)
            }
            K::Ch('A') => self.start_insert(self.len(r)),
            K::Ch(o @ ('o' | 'O')) => {
                self.snap();
                let carry = list_marker(&self.lines[r]).map(|m| if o == 'o' { next_marker(m) } else { m.to_string() }).unwrap_or_default();
                let at = if o == 'o' { r + 1 } else { r };
                self.lines.insert(at, carry.clone());
                self.row = at;
                self.mode = Mode::Insert;
                self.col = carry.chars().count();
                Effect::Changed
            }
            K::Ch('x') | K::Del => {
                let mut cs = chars(&self.lines[r]);
                if cs.is_empty() {
                    return Effect::None;
                }
                self.snap();
                let e = (self.col + n).min(cs.len());
                let gone: String = cs.drain(self.col..e).collect();
                self.reg = Reg { text: gone, linewise: false };
                self.set_line(r, &cs);
                Effect::Changed
            }
            K::Ch('X') if self.col > 0 => {
                self.snap();
                let mut cs = chars(&self.lines[r]);
                let s = self.col.saturating_sub(n);
                let gone: String = cs.drain(s..self.col).collect();
                self.reg = Reg { text: gone, linewise: false };
                self.set_line(r, &cs);
                self.col = s;
                Effect::Changed
            }
            K::Ch('D') | K::Ch('C') => {
                let m = Mv { to: (r, self.len(r)), linewise: false, inclusive: false };
                self.operate(if k == K::Ch('D') { 'd' } else { 'c' }, m)
            }
            K::Ch('s') => {
                self.snap();
                let mut cs = chars(&self.lines[r]);
                let e = (self.col + n).min(cs.len());
                cs.drain(self.col.min(e)..e);
                self.set_line(r, &cs);
                self.mode = Mode::Insert;
                Effect::Changed
            }
            K::Ch('S') => {
                self.pending.clear();
                self.operate('c', Mv { to: ((r + n - 1).min(self.lines.len() - 1), 0), linewise: true, inclusive: false })
            }
            K::Ch('Y') => self.operate('y', Mv { to: ((r + n - 1).min(self.lines.len() - 1), 0), linewise: true, inclusive: false }),
            K::Ch(op @ ('d' | 'c' | 'y' | '<' | '>')) => {
                self.pending = op.to_string();
                if n > 1 {
                    self.count = n.to_string();
                }
                Effect::None
            }
            K::Ch('r') => {
                self.pending = "r".into();
                if n > 1 {
                    self.count = n.to_string();
                }
                Effect::None
            }
            K::Ch('p') | K::Ch('P') => {
                for _ in 0..n {
                    self.put(k == K::Ch('P'));
                }
                Effect::Changed
            }
            K::Ctrl('v') => Effect::Paste,
            K::Ch('~') => {
                let mut cs = chars(&self.lines[r]);
                if cs.is_empty() {
                    return Effect::None;
                }
                self.snap();
                for i in self.col..(self.col + n).min(cs.len()) {
                    let c = cs[i];
                    cs[i] = if c.is_uppercase() { c.to_lowercase().next().unwrap_or(c) } else { c.to_uppercase().next().unwrap_or(c) };
                }
                self.col = (self.col + n).min(cs.len() - 1);
                self.set_line(r, &cs);
                Effect::Changed
            }
            K::Ch('J') if r + 1 < self.lines.len() => {
                self.snap();
                for _ in 0..n.max(1) {
                    if self.row + 1 >= self.lines.len() {
                        break;
                    }
                    let next = self.lines.remove(self.row + 1);
                    let cur = self.lines[self.row].trim_end().to_string();
                    let next = next.trim_start();
                    self.col = cur.chars().count();
                    self.lines[self.row] = if next.is_empty() { cur } else { format!("{cur} {next}") };
                }
                Effect::Changed
            }
            K::Ch('u') => {
                if let Some(s) = self.undo.pop() {
                    self.redo.push(Snap { lines: self.lines.clone(), row: self.row, col: self.col });
                    self.lines = s.lines;
                    self.row = s.row;
                    self.col = s.col;
                    Effect::Changed
                } else {
                    self.message = Some("Nothing to undo".into());
                    Effect::None
                }
            }
            K::Ctrl('r') => {
                if let Some(s) = self.redo.pop() {
                    self.undo.push(Snap { lines: self.lines.clone(), row: self.row, col: self.col });
                    self.lines = s.lines;
                    self.row = s.row;
                    self.col = s.col;
                    Effect::Changed
                } else {
                    Effect::None
                }
            }
            K::Ch('v') => {
                self.mode = Mode::Visual;
                self.anchor = (self.row, self.col);
                Effect::None
            }
            K::Ch('V') => {
                self.mode = Mode::VisualLine;
                self.anchor = (self.row, self.col);
                Effect::None
            }
            K::Ch(':') => {
                self.mode = Mode::Command;
                self.cmdline.clear();
                Effect::None
            }
            K::Ch(s @ ('/' | '?')) => {
                self.mode = Mode::Search;
                self.search_back = s == '?';
                self.cmdline.clear();
                Effect::None
            }
            K::Ch('n') => {
                self.find_next(self.search_back);
                Effect::None
            }
            // * #: the word under the cursor, on or back
            K::Ch(s @ ('*' | '#')) => {
                let cs = chars(&self.lines[r]);
                let word = |c: &char| c.is_alphanumeric() || *c == '_';
                let at = (self.col..cs.len()).find(|&i| word(&cs[i]));
                if let Some(a) = at {
                    let from = (0..=a).rev().take_while(|&i| word(&cs[i])).last().unwrap_or(a);
                    let to = (a..cs.len()).take_while(|&i| word(&cs[i])).last().unwrap_or(a);
                    self.search = cs[from..=to].iter().collect();
                    self.search_back = s == '#';
                    self.col = from;
                    self.find_next(self.search_back);
                }
                Effect::None
            }
            K::Ch('N') => {
                self.find_next(!self.search_back);
                Effect::None
            }
            // Enter on a task ticks it
            K::Enter => {
                if let Some(t) = toggle_task(&self.lines[r]) {
                    self.snap();
                    self.lines[r] = t;
                    return Effect::Changed;
                }
                if r + 1 < self.lines.len() {
                    self.row += 1;
                    self.first_non_blank();
                }
                Effect::None
            }
            K::Esc => {
                self.pending.clear();
                self.count.clear();
                Effect::None
            }
            _ => Effect::None,
        }
    }

    fn word_end_from_cursor(&self, big: bool, n: usize) -> (usize, usize) {
        let cs = chars(&self.lines[self.row]);
        let mut p = (self.row, self.col);
        for i in 0..n {
            // on the last letter of a word already: `ce` there is that letter
            let at_end = i == 0 && (p.1 + 1 >= cs.len() || class(cs[p.1 + 1], big) != class(cs[p.1], big));
            if !at_end {
                p = self.word_end(p, big);
            }
            if i + 1 < n {
                p = self.word_end(p, big);
            }
        }
        p
    }

    fn visual_key(&mut self, k: K) -> Effect {
        let Some((a, b)) = self.selection() else { return Effect::None };
        let linewise = self.mode == Mode::VisualLine;
        let op = match k {
            K::Esc | K::Ch('v') if self.mode == Mode::Visual => {
                self.mode = Mode::Normal;
                return Effect::None;
            }
            K::Esc | K::Ch('V') if linewise => {
                self.mode = Mode::Normal;
                return Effect::None;
            }
            K::Ch('v') => {
                self.mode = Mode::Visual;
                return Effect::None;
            }
            K::Ch('V') => {
                self.mode = Mode::VisualLine;
                return Effect::None;
            }
            K::Ch('o') => {
                let here = (self.row, self.col);
                (self.row, self.col) = self.anchor;
                self.anchor = here;
                return Effect::None;
            }
            K::Ch('d' | 'x') | K::Del => 'd',
            K::Ch('c' | 's') => 'c',
            K::Ch('y') | K::Ctrl('c') => 'y',
            K::Ch('>') => '>',
            K::Ch('<') => '<',
            K::Ch(':') => {
                self.mode = Mode::Command;
                return Effect::None;
            }
            _ => return Effect::None,
        };
        self.mode = Mode::Normal;
        self.row = a.0;
        self.col = a.1;
        let m = if linewise { Mv { to: (b.0, 0), linewise: true, inclusive: false } } else { Mv { to: b, linewise: false, inclusive: true } };
        self.operate(op, m)
    }

    fn start_insert(&mut self, col: usize) -> Effect {
        self.snap();
        self.mode = Mode::Insert;
        self.col = col;
        Effect::None
    }
}

/// "- ", "* ", "- [ ] ", "1. " (with its indent) at the start of a line.
pub fn list_marker(line: &str) -> Option<&str> {
    let ind = line.len() - line.trim_start().len();
    let rest = &line[ind..];
    if md::task(line).is_some() {
        return Some(&line[..ind + 6]);
    }
    for m in ["- ", "* ", "+ ", "> "] {
        if rest.starts_with(m) {
            return Some(&line[..ind + m.len()]);
        }
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && rest[digits..].starts_with(". ") {
        return Some(&line[..ind + digits + 2]);
    }
    None
}

/// The marker for the next item: a ticked task becomes an open one, 1. becomes 2.
pub fn next_marker(m: &str) -> String {
    let ind = m.len() - m.trim_start().len();
    let rest = m.trim_start();
    if md::task(m).is_some() {
        return format!("{}{} [ ] ", &m[..ind], &rest[..1]);
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if let Ok(n) = digits.parse::<u64>() {
        return format!("{}{}. ", &m[..ind], n + 1);
    }
    m.to_string()
}

/// "- [ ] x" ⇄ "- [x] x"
pub fn toggle_task(line: &str) -> Option<String> {
    let (ind, done) = md::task(line)?;
    Some(format!("{}[{}] {}", &line[..ind + 2], if done { ' ' } else { 'x' }, &line[ind + 6..]))
}

fn byte_at(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map_or(line.len(), |(b, _)| b)
}

/// Headings, tables, formulas and code are never broken.
fn plain(line: &str, fenced: bool) -> bool {
    let t = line.trim_start();
    !(t.starts_with(['#', '|']) || t.starts_with("```") || t.starts_with("$$") || fenced)
}

/// A paragraph breaks after the first sentence that ends past this many words.
const WORDS: usize = 200;

/// Where a line breaks: before the word that would go past `width` columns, or after the first
/// sentence that ends once its paragraph has `WORDS` words (`before`: the paragraph's words on
/// the lines over it). (the line, what the next one starts with so a list or quote carries on,
/// the rest: empty when the sentence ends the line, whether it broke at a sentence). None: no break.
fn split(line: &str, width: usize, before: usize) -> Option<(String, String, String, bool)> {
    let t = line.trim_start();
    let marker = list_marker(line).map_or(line.len() - t.len(), str::len);
    let body = line.trim_end();
    let mut fits = None;
    let mut cut = None;
    let mut sentence = false;
    // never inside a link, code, bold…: it would stop being one
    let spans = md::line(body, false).1;
    // every space after a word, and the line's end
    for i in body.match_indices(' ').map(|(i, _)| i).filter(|&i| !spans.iter().any(|s| s.start < i && i < s.end)).chain([body.len()]).filter(|&i| i > marker) {
        let head = body[..i].trim_end();
        let n = shown_len(head);
        if n > width {
            cut = fits;
            break;
        }
        // "e.g." and "..." aren't the end of a sentence
        let last = head.rsplit(' ').next().unwrap_or("");
        if before + words(head) >= WORDS && ends_sentence(head) && last.matches(['.', '!', '?']).count() == 1 {
            (cut, sentence) = (Some(i), true);
            break;
        }
        fits = Some(i);
    }
    let i = cut?;
    let carry = match list_marker(line) {
        Some(m) if m.trim_start().starts_with('>') => m.to_string(),
        Some(m) => " ".repeat(m.chars().count()),
        None => line[..line.len() - t.len()].to_string(),
    };
    Some((body[..i].trim_end().to_string(), carry, body[i..].trim_start().to_string(), sentence))
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end().ends_with(['.', '!', '?'])
}

/// The words of a line, a list's mark not counted.
fn words(line: &str) -> usize {
    let t = line.trim_start();
    list_marker(line).map_or(t, |m| &line[m.len()..]).split_whitespace().count()
}

/// A list item's first line (each item counts its words on its own).
fn md_item(line: &str) -> bool {
    list_marker(line).is_some_and(|m| !m.trim_start().starts_with('>'))
}

/// The line ended at a sentence, not at the margin: the next line's first word would have fit.
fn broke(line: &str, next: &str, width: usize) -> bool {
    let first = next.split_whitespace().next().map_or(0, |w| w.chars().count());
    ends_sentence(line) && (next.trim().is_empty() || shown_len(line.trim_end()) + 1 + first <= width)
}

/// The words of the paragraph on the lines over `r`: back to a blank line, a heading, table or
/// code, a list item's start, or a line that broke at a sentence.
fn words_before(lines: &[String], r: usize, width: usize) -> usize {
    if md_item(&lines[r]) {
        return 0;
    }
    let fences = md::fences(lines);
    let mut n = 0;
    for k in (0..r).rev() {
        let l = &lines[k];
        if l.trim().is_empty() || !plain(l, fences[k]) || broke(l, &lines[k + 1], width) {
            break;
        }
        n += words(l);
        if md_item(l) {
            break;
        }
    }
    n
}

/// How many characters a line takes once the cursor leaves it: the ** and * around bold and
/// italic words aren't drawn then (as the line is drawn in main.rs `line_layout`).
fn shown_len(line: &str) -> usize {
    let (_, spans) = md::line(line, false);
    let styled = |m: &md::Span| spans.iter().any(|s| matches!(s.style, md::Style::Bold | md::Style::Italic) && (m.end == s.start || m.start == s.end));
    let hidden: usize = spans.iter().filter(|m| m.style == md::Style::Mark && styled(m)).map(|m| line[m.start..m.end].chars().count()).sum();
    line.chars().count() - hidden
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> Ed {
        Ed::new(text)
    }

    fn keys(e: &mut Ed, s: &str) {
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            let k = match c {
                '\u{1b}' => K::Esc,
                '\n' => K::Enter,
                '\u{8}' => K::Back,
                '^' if it.peek().is_some_and(|n| n.is_ascii_lowercase()) => K::Ctrl(it.next().unwrap()),
                c => K::Ch(c),
            };
            e.key(k);
        }
    }

    #[test]
    fn pairs_and_words() {
        let mut e = ed("f(a, [b]) x\n{\n  y\n}");
        keys(&mut e, "%");
        assert_eq!((e.row, e.col), (0, 8));
        keys(&mut e, "%");
        assert_eq!((e.row, e.col), (0, 1));
        keys(&mut e, "j0%");
        assert_eq!((e.row, e.col), (3, 0));
        keys(&mut e, "gg$*");
        assert_eq!((e.row, e.col), (0, 10), "only one x: stays");
        let mut e = ed("cat dog\nbig cat");
        keys(&mut e, "*");
        assert_eq!((e.row, e.col), (1, 4));
        keys(&mut e, "#");
        assert_eq!((e.row, e.col), (0, 0));
        let mut e = ed("a (b c) d");
        keys(&mut e, "fbd%");
        assert_eq!(e.lines[0], "a  c) d", "back to ( and the b too, like vim");
        let mut e = ed("a (b c) d");
        keys(&mut e, "$dFa");
        assert_eq!(e.lines[0], "d", "F is exclusive");
        let mut e = ed("a (b c) d");
        keys(&mut e, "0d%");
        assert_eq!(e.lines[0], " d");
    }

    #[test]
    fn bold_marks_dont_count_toward_the_margin() {
        // 73 characters, 4 of them ** that aren't drawn off the cursor's line: 69 fit in 72
        let mut e = ed("");
        keys(&mut e, &format!("i**{}** {} ", "a".repeat(30), "b".repeat(38)));
        assert_eq!(e.lines.len(), 1, "{:?}", e.lines);
    }

    #[test]
    fn pasted_and_old_long_lines_break_like_typed_ones() {
        let para = |n: usize| "one two three four five six seven eight nine ten. ".repeat(n / 10).trim_end().to_string();
        // the lines that end at a sentence, not at the margin, and the words up to each
        let breaks = |e: &Ed| {
            let mut n = 0;
            let mut at = vec![];
            for (k, l) in e.lines.iter().enumerate() {
                n += words(l);
                if e.lines.get(k + 1).is_some_and(|next| !next.trim().is_empty() && !md_item(next) && broke(l, next, e.width)) {
                    at.push(n);
                }
            }
            at
        };
        // pasted: 250 words break once, at the sentence that ends at word 200
        let mut e = ed("");
        keys(&mut e, "i");
        e.insert_text(&para(250));
        assert_eq!(breaks(&e), [200], "{:?}", e.lines);
        assert!(e.lines.iter().all(|l| l.chars().count() <= 72));
        assert_eq!((e.row, e.col), (e.lines.len() - 1, e.len(e.lines.len() - 1)), "the cursor stays at the end of the paste");
        // 150 words: only the margin
        let mut e = ed("");
        keys(&mut e, "i");
        e.insert_text(&para(150));
        assert_eq!(breaks(&e), [0usize; 0]);
        // a note as it opens: broken, and one u brings it back
        let mut e = ed(&format!("{}\n\nshort", para(250)));
        assert!(e.reflow(0, usize::MAX, true));
        assert_eq!(breaks(&e), [200]);
        keys(&mut e, "u");
        assert_eq!(e.lines.len(), 3);
        // each list item counts on its own: 150 and 100 don't make 200
        let mut e = ed(&format!("- {}\n- {}", para(150), para(100)));
        e.reflow(0, usize::MAX, false);
        assert_eq!(breaks(&e), [0usize; 0], "{:?}", e.lines);
        // code, and a link's words, are left whole
        let mut e = ed(&format!("```\n{}\n```", para(250)));
        assert!(!e.reflow(0, usize::MAX, true));
        let link = format!("[{}](x)", "word ".repeat(16).trim_end());
        let mut e = ed(&link);
        assert!(!e.reflow(0, usize::MAX, true), "{:?}", e.lines);
    }

    #[test]
    fn long_lines_go_on_to_the_next() {
        // typed: the margin, and the sentence that ends at word 200
        let mut e = ed("");
        keys(&mut e, &format!("i{} ", "one two three four five six seven eight nine ten. ".repeat(25).trim_end()));
        let mut n = 0;
        let at = e.lines.iter().position(|l| {
            n += words(l);
            n == 200
        });
        let k = at.expect("a line ends at word 200");
        assert!(broke(&e.lines[k], &e.lines[k + 1], e.width) && e.lines.iter().all(|l| l.chars().count() <= 72), "{:?}", e.lines);
        // a short sentence doesn't end its line any more
        let mut e = ed("");
        keys(&mut e, "iThis sentence is long enough to end its line here. And on.");
        assert_eq!(e.lines.len(), 1);
        let mut e = ed("");
        keys(&mut e, "i- a list item that keeps on going and going, e.g. like this one does ");
        keys(&mut e, "and still more words until it is past seventy two ");
        assert!(e.lines[0].chars().count() <= 72 && e.lines[1].starts_with("  ") && !e.lines[1].starts_with("  -"), "{:?}", e.lines);
        let mut e = ed("");
        keys(&mut e, &format!("i## {} ", "word ".repeat(30)));
        assert_eq!(e.lines.len(), 1, "headings aren't broken");
    }

    #[test]
    fn moving_around() {
        let mut e = ed("hello world foo\nsecond line\n\nfourth");
        keys(&mut e, "w");
        assert_eq!((e.row, e.col), (0, 6));
        keys(&mut e, "e");
        assert_eq!((e.row, e.col), (0, 10));
        keys(&mut e, "$");
        assert_eq!((e.row, e.col), (0, 14));
        keys(&mut e, "w");
        assert_eq!((e.row, e.col), (1, 0));
        keys(&mut e, "b");
        assert_eq!((e.row, e.col), (0, 12));
        keys(&mut e, "G");
        assert_eq!(e.row, 3);
        keys(&mut e, "gg");
        assert_eq!(e.row, 0);
        keys(&mut e, "2G");
        assert_eq!(e.row, 1);
        keys(&mut e, "}");
        assert_eq!(e.row, 2);
        keys(&mut e, "gg0fw");
        assert_eq!(e.col, 6);
        keys(&mut e, "0to");
        assert_eq!(e.col, 3);
        keys(&mut e, ";");
        assert_eq!(e.col, 6);
        keys(&mut e, "3l");
        assert_eq!(e.col, 9);
        // j keeps the wanted column
        let mut e = ed("abcdef\nab\nabcdef");
        keys(&mut e, "4ljj");
        assert_eq!((e.row, e.col), (2, 4));
    }

    #[test]
    fn deleting_changing_yanking() {
        let mut e = ed("one two three\nfour\nfive");
        keys(&mut e, "dw");
        assert_eq!(e.lines[0], "two three");
        keys(&mut e, "cwTWO\u{1b}");
        assert_eq!(e.lines[0], "TWO three");
        keys(&mut e, "j");
        keys(&mut e, "dd");
        assert_eq!(e.lines, vec!["TWO three", "five"]);
        keys(&mut e, "P");
        assert_eq!(e.lines, vec!["TWO three", "four", "five"]);
        keys(&mut e, "gg2dd");
        assert_eq!(e.lines, vec!["five"]);
        keys(&mut e, "u");
        assert_eq!(e.lines, vec!["TWO three", "four", "five"]);
        keys(&mut e, "^r");
        assert_eq!(e.lines, vec!["five"]);
        keys(&mut e, "u");
        let mut e = ed("alpha beta gamma");
        keys(&mut e, "wdiw");
        assert_eq!(e.lines[0], "alpha  gamma");
        let mut e = ed("alpha beta gamma");
        keys(&mut e, "wdaw");
        assert_eq!(e.lines[0], "alpha gamma");
        keys(&mut e, "0yiwwP");
        assert_eq!(e.lines[0], "alpha alphagamma");
        let mut e = ed("abc def");
        keys(&mut e, "D");
        assert_eq!(e.lines[0], "");
        let mut e = ed("abc def");
        keys(&mut e, "wCxyz\u{1b}");
        assert_eq!(e.lines[0], "abc xyz");
        let mut e = ed("abcdef");
        keys(&mut e, "3x");
        assert_eq!(e.lines[0], "def");
        keys(&mut e, "rX");
        assert_eq!(e.lines[0], "Xef");
        keys(&mut e, "~");
        assert_eq!(e.lines[0], "xef");
        let mut e = ed("a\nb");
        keys(&mut e, "J");
        assert_eq!(e.lines, vec!["a b"]);
        let mut e = ed("x y z");
        keys(&mut e, "dt ");
        assert_eq!(e.lines[0], " y z");
        keys(&mut e, "df ");
        assert_eq!(e.lines[0], "z");
    }

    #[test]
    fn inserting() {
        let mut e = ed("");
        keys(&mut e, "ihello\u{1b}");
        assert_eq!(e.lines[0], "hello");
        assert_eq!(e.col, 4);
        keys(&mut e, "A world\nnext\u{1b}");
        assert_eq!(e.lines, vec!["hello world", "next"]);
        keys(&mut e, "Oabove\u{1b}");
        assert_eq!(e.lines, vec!["hello world", "above", "next"]);
        keys(&mut e, "Ix \u{1b}");
        assert_eq!(e.lines[1], "x above");
        keys(&mut e, "A two words^w\u{1b}");
        assert_eq!(e.lines[1], "x above two ");
        // Backspace at the start joins
        let mut e = ed("ab\ncd");
        keys(&mut e, "ji\u{8}\u{1b}");
        assert_eq!(e.lines, vec!["abcd"]);
    }

    #[test]
    fn lists_carry_on() {
        let mut e = ed("- first");
        // Enter on an empty item ends the list on that line
        keys(&mut e, "A\nsecond\n\nafter\u{1b}");
        assert_eq!(e.lines, vec!["- first", "- second", "after"]);
        let mut e = ed("1. one");
        keys(&mut e, "A\ntwo\u{1b}");
        assert_eq!(e.lines, vec!["1. one", "2. two"]);
        let mut e = ed("- [x] done");
        keys(&mut e, "otodo\u{1b}");
        assert_eq!(e.lines, vec!["- [x] done", "- [ ] todo"]);
        keys(&mut e, "\n");
        assert_eq!(e.lines[1], "- [x] todo");
        keys(&mut e, "\n");
        assert_eq!(e.lines[1], "- [ ] todo");
    }

    #[test]
    fn visual_and_indent() {
        let mut e = ed("one two three");
        keys(&mut e, "wvey");
        assert_eq!(e.reg.text, "two");
        keys(&mut e, "0vlld");
        assert_eq!(e.lines[0], " two three");
        let mut e = ed("a\nb\nc");
        keys(&mut e, "Vjd");
        assert_eq!(e.lines, vec!["c"]);
        let mut e = ed("a\nb");
        keys(&mut e, ">>j>>");
        assert_eq!(e.lines, vec!["  a", "  b"]);
        keys(&mut e, "<<");
        assert_eq!(e.lines, vec!["  a", "b"]);
        let mut e = ed("a\nb\nc");
        keys(&mut e, "Vj>");
        assert_eq!(e.lines, vec!["  a", "  b", "c"]);
    }

    #[test]
    fn commands_and_search() {
        let mut e = ed("alpha\nbeta\ngamma beta");
        keys(&mut e, "/beta\n");
        assert_eq!((e.row, e.col), (1, 0));
        keys(&mut e, "n");
        assert_eq!((e.row, e.col), (2, 6));
        keys(&mut e, "n");
        assert_eq!((e.row, e.col), (1, 0));
        keys(&mut e, "N");
        assert_eq!((e.row, e.col), (2, 6));
        assert_eq!(e.key(K::Ch(':')), Effect::None);
        for c in "sum".chars() {
            e.key(K::Ch(c));
        }
        assert_eq!(e.key(K::Enter), Effect::Cmd("sum".into()));
        keys(&mut e, ":1\n");
        assert_eq!(e.row, 0);
        for (cmd, fx) in [("w", Effect::Save), ("q", Effect::Quit), ("wq", Effect::SaveQuit)] {
            e.key(K::Ch(':'));
            for c in cmd.chars() {
                e.key(K::Ch(c));
            }
            assert_eq!(e.key(K::Enter), fx);
        }
    }

    #[test]
    fn copying_a_selection() {
        let mut e = ed("one two\nthree");
        keys(&mut e, "wve");
        assert_eq!(e.key(K::Ctrl('c')), Effect::Copy("two".into()));
        assert_eq!((e.mode, e.col), (Mode::Normal, 4));
    }

    #[test]
    fn typing_a_table() {
        let mut e = ed("");
        // Enter after the header makes the line under it, and a row
        keys(&mut e, "i| name | n |\nab");
        e.key(K::Tab);
        keys(&mut e, "12");
        e.key(K::Tab);
        assert_eq!(e.lines, vec!["| name | n   |", "| ---- | --- |", "| ab   | 12  |", "|      |     |"]);
        assert_eq!((e.row, e.col), (3, 2));
        // Tab from the header's last cell skips the line under it
        (e.row, e.col) = (0, 10);
        e.key(K::Tab);
        assert_eq!((e.row, e.col), (2, 4));
        // Enter on the empty last row leaves the table
        (e.row, e.col) = (3, 2);
        keys(&mut e, "\nafter\u{1b}");
        assert_eq!(e.lines[3], "after");
        // not a table: in code, or bars in a sentence
        let mut e = ed("```\n| a | b |\n```");
        keys(&mut e, "jA\n\u{1b}");
        assert_eq!(e.lines, vec!["```", "| a | b |", "", "```"]);
        let mut e = ed("|x| is");
        keys(&mut e, "A\n\u{1b}");
        assert_eq!(e.lines, vec!["|x| is", ""]);
        let mut e = ed("|a|bcd|\n|-|-|\n|é|2|");
        assert!(e.tidy_table());
        assert_eq!(e.lines, vec!["| a   | bcd |", "| --- | --- |", "| é   | 2   |"]);
        keys(&mut e, "u");
        assert_eq!(e.lines[0], "|a|bcd|");
    }

    #[test]
    fn todo() {
        for (was, is) in [("a", "- [ ] a"), ("  - b", "  - [ ] b"), ("- [x] c", "c"), ("2. d", "- [ ] d"), ("", "- [ ] ")] {
            let mut e = ed(was);
            e.toggle_todo();
            assert_eq!(e.lines[0], is);
        }
    }

    #[test]
    fn pasting_text_from_outside() {
        let mut e = ed("ab");
        keys(&mut e, "a");
        e.insert_text("XY\nZ");
        assert_eq!(e.lines, vec!["aXY", "Zb"]);
        assert_eq!((e.row, e.col), (1, 1));
    }

    #[test]
    fn markers() {
        assert_eq!(list_marker("  - item"), Some("  - "));
        assert_eq!(list_marker("12. x"), Some("12. "));
        assert_eq!(list_marker("plain"), None);
        assert_eq!(next_marker("3. "), "4. ");
        assert_eq!(toggle_task("  - [ ] a"), Some("  - [x] a".into()));
        assert_eq!(toggle_task("* [X] a"), Some("* [ ] a".into()));
        assert_eq!(toggle_task("- a"), None);
        assert_eq!(next_marker("* [x] "), "* [ ] ");
    }
}
