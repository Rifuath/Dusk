//! A note as a mind map: its headings and lists are the branches. The note stays the only copy:
//! adding, renaming and removing branches edits its lines.

use crate::{md, vim};

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Its line in the note. None: the middle, when the note doesn't start with a # title.
    pub line: Option<usize>,
    /// The line after its last one (what's under it included, blank lines after it not).
    pub end: usize,
    pub text: String,
    /// A task, and whether it's ticked.
    pub task: Option<bool>,
    pub parent: usize,
    pub kids: Vec<usize>,
    /// 1 to 6 for headings, 100 and up for list items (by indent): smaller ones hold bigger ones.
    level: usize,
    /// Folded: how many branches it hides.
    pub hidden: usize,
}

/// The map; the first node is the middle.
pub fn parse(lines: &[String], title: &str) -> Vec<Node> {
    let fenced = md::fences(lines);
    let node = |line: Option<usize>, text: String, level: usize| Node { line, end: 0, text, task: None, parent: 0, kids: vec![], level, hidden: 0 };
    let mut v: Vec<Node> = vec![];
    for (r, l) in lines.iter().enumerate() {
        if fenced[r] {
            continue;
        }
        let level = match md::line(l, false).0 {
            md::Kind::Heading(n) => n as usize,
            md::Kind::Text => match vim::list_marker(l) {
                Some(m) if m.trim_start() != "> " => 100 + (l.len() - l.trim_start().len()),
                _ => continue,
            },
            _ => continue,
        };
        // the title first in the note is the middle
        if v.is_empty() {
            if level == 1 {
                v.push(node(Some(r), md::plain(l), 1));
                continue;
            }
            v.push(node(None, title.to_string(), 0));
        }
        let mut p = v.len() - 1;
        while p != 0 && v[p].level >= level {
            p = v[p].parent;
        }
        let i = v.len();
        v.push(Node { parent: p, task: md::task(l).map(|t| t.1), ..node(Some(r), md::plain(l), level) });
        v[p].kids.push(i);
    }
    if v.is_empty() {
        v.push(node(None, title.to_string(), 0));
    }
    // where each one's part of the note ends
    for i in 0..v.len() {
        let from = v[i].line.map_or(0, |l| l + 1);
        let next = v[i + 1..].iter().find(|n| i != 0 && n.level <= v[i].level).and_then(|n| n.line).unwrap_or(lines.len());
        // a list item only has what's further in: a table or text after the list isn't its
        let indent = |l: &str| l.len() - l.trim_start().len();
        let next = if v[i].level < 100 { next } else { (from..next).find(|&r| !lines[r].trim().is_empty() && 100 + indent(&lines[r]) <= v[i].level).unwrap_or(next) };
        v[i].end = (from..next).rev().find(|&r| !lines[r].trim().is_empty()).map_or(from, |r| r + 1);
    }
    v
}

/// The map without what's under the `folded` branches (by their line); each one counts what it hides.
pub fn fold(map: Vec<Node>, folded: &[Option<usize>]) -> Vec<Node> {
    if folded.is_empty() {
        return map;
    }
    // kids come after their parent: the nearest branch still shown above each one
    let mut owner: Vec<Option<usize>> = vec![None; map.len()];
    let mut hidden = vec![0; map.len()];
    for i in 1..map.len() {
        let p = map[i].parent;
        if owner[p].is_none() && !folded.contains(&map[p].line) {
            continue;
        }
        let o = owner[p].unwrap_or(p);
        owner[i] = Some(o);
        hidden[o] += 1;
    }
    let mut new = vec![0; map.len()];
    let mut out: Vec<Node> = vec![];
    for (i, n) in map.into_iter().enumerate() {
        if owner[i].is_none() {
            new[i] = out.len();
            out.push(Node { hidden: hidden[i], ..n });
        }
    }
    for n in &mut out {
        n.parent = new[n.parent];
        n.kids = if n.hidden > 0 { vec![] } else { n.kids.iter().map(|k| new[*k]).collect() };
    }
    out
}

/// What's in front of a branch's text on its line: "## ", "  - [ ] ".
fn prefix(line: &str) -> &str {
    if let Some(m) = vim::list_marker(line) {
        return m;
    }
    let t = line.trim_start();
    let n = t.bytes().take_while(|b| *b == b'#').count();
    &line[..(line.len() - t.len() + n + 1).min(line.len())]
}

/// A branch's text as it's written, to change it.
pub fn source(lines: &[String], n: &Node) -> String {
    n.line.map_or(n.text.clone(), |l| lines[l][prefix(&lines[l]).len()..].to_string())
}

/// Change a branch's text.
pub fn rename(lines: &mut Vec<String>, n: &Node, text: &str) {
    match n.line {
        Some(l) => lines[l] = format!("{}{text}", prefix(&lines[l])),
        None if lines.iter().all(|l| l.trim().is_empty()) => *lines = vec![format!("# {text}")],
        None => drop(lines.splice(0..0, [format!("# {text}"), String::new()])),
    }
}

/// A new empty branch under node `at` (its last), or with `beside`, right after it. Returns its line.
pub fn add(lines: &mut Vec<String>, map: &[Node], at: usize, beside: bool) -> usize {
    // next to `like`, or the first one of its parent
    let like = if beside && at != 0 { Some(at) } else { map[at].kids.last().copied() };
    let (head, row) = match like.and_then(|i| map[i].line.map(|l| (i, l))) {
        Some((i, l)) => (vim::next_marker(prefix(&lines[l])), map[i].end),
        None => {
            let h = match map[at].line.filter(|_| at != 0) {
                None => "## ".to_string(),
                Some(_) if map[at].level < 100 => "- ".to_string(),
                Some(l) => format!("{}- ", " ".repeat(prefix(&lines[l]).len() - prefix(&lines[l]).trim_start().len() + 2)),
            };
            (h, map[at].end)
        }
    };
    let row = row.min(lines.len());
    // a heading stands apart
    let gap = head.starts_with('#') && row > 0 && !lines[row - 1].trim().is_empty();
    if gap {
        lines.insert(row, String::new());
    }
    let row = row + gap as usize;
    lines.insert(row, head);
    if lines.get(row + 1).is_some_and(|l| l.trim_start().starts_with('#')) && lines[row].starts_with('#') {
        lines.insert(row + 1, String::new());
    }
    row
}

/// Take a branch out, with everything under it.
pub fn remove(lines: &mut Vec<String>, n: &Node) {
    let Some(l) = n.line else { return };
    lines.drain(l..n.end.min(lines.len()));
    if lines.is_empty() {
        lines.push(String::new());
    }
}

/// Where a node goes: its middle and size, the middle of the map at 0, 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// 1: on the right; -1: on the left; 0: the middle.
    pub side: i8,
    /// Which main branch it's on (its colour).
    pub branch: usize,
}

const GAP_X: f64 = 48.0;
const GAP_Y: f64 = 12.0;

/// Main branches go right and left in turn, so adding one doesn't move the others across.
pub fn layout(map: &[Node], sizes: &[(f64, f64)]) -> Vec<Place> {
    let mut out: Vec<Place> = sizes.iter().map(|s| Place { w: s.0, h: s.1, ..Default::default() }).collect();
    // how tall each one is with what's under it (kids come after their parent)
    let mut tall: Vec<f64> = sizes.iter().map(|s| s.1).collect();
    let sum = |tall: &[f64], kids: &[usize]| kids.iter().map(|k| tall[*k]).sum::<f64>() + GAP_Y * kids.len().saturating_sub(1) as f64;
    for i in (1..map.len()).rev() {
        tall[i] = sizes[i].1.max(sum(&tall, &map[i].kids));
    }
    // (a branch goes on the way its parent does)
    let mut put = |parent: usize, kids: &[usize], side: Option<i8>| {
        let p = out[parent];
        let side = side.unwrap_or(p.side);
        let mut y = p.y - sum(&tall, kids) / 2.0;
        for &k in kids {
            let o = &mut out[k];
            o.side = side;
            o.branch = if parent == 0 { map[0].kids.iter().position(|x| *x == k).unwrap_or(0) } else { p.branch };
            o.x = p.x + side as f64 * (p.w / 2.0 + GAP_X + o.w / 2.0);
            o.y = y + tall[k] / 2.0;
            y += tall[k] + GAP_Y;
        }
    };
    for (side, first) in [(1, 0), (-1, 1)] {
        let kids: Vec<usize> = map[0].kids.iter().copied().skip(first).step_by(2).collect();
        put(0, &kids, Some(side));
    }
    for i in 1..map.len() {
        put(i, &map[i].kids, None);
    }
    out
}

/// The node `h j k l` goes to.
pub fn step(map: &[Node], at: &[Place], from: usize, key: char) -> usize {
    let here = at[from];
    let near = |v: &mut dyn Iterator<Item = usize>| v.min_by(|a, b| (at[*a].y - here.y).abs().total_cmp(&(at[*b].y - here.y).abs()));
    let depth = |mut i: usize| {
        let mut d = 0;
        while i != 0 {
            i = map[i].parent;
            d += 1;
        }
        d
    };
    let way = if key == 'h' { -1 } else { 1 };
    match key {
        'h' | 'l' if from != 0 && here.side != way => map[from].parent,
        'h' | 'l' => near(&mut map[from].kids.iter().copied().filter(|k| at[*k].side == way)).unwrap_or(from),
        'j' | 'k' => {
            let d = depth(from);
            let sign = if key == 'j' { 1.0 } else { -1.0 };
            near(&mut (1..map.len()).filter(|&i| at[i].side == here.side && (at[i].y - here.y) * sign > 0.0 && depth(i) == d)).unwrap_or(from)
        }
        _ => from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "# Waves\nintro\n\n## Kinds\n- long\n  - sound\n- [x] *across*\n\n## Speed\nv = f λ\n```\n# not this\n```\n";

    fn v(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    fn tree(m: &[Node]) -> String {
        fn go(m: &[Node], i: usize) -> String {
            let kids: Vec<String> = m[i].kids.iter().map(|k| go(m, *k)).collect();
            if kids.is_empty() { m[i].text.clone() } else { format!("{}({})", m[i].text, kids.join(" ")) }
        }
        go(m, 0)
    }

    #[test]
    fn reading() {
        let m = parse(&v(NOTE), "x");
        assert_eq!(tree(&m), "Waves(Kinds(long(sound) across) Speed)");
        assert_eq!(m[4].task, Some(true));
        assert_eq!((m[1].line, m[1].end, m[2].end, m[5].end), (Some(3), 7, 6, 13));
        assert_eq!(tree(&parse(&v("- a\n## b\n# c"), "File")), "File(a b c)");
        assert_eq!(tree(&parse(&v("text"), "File")), "File");
    }

    #[test]
    fn changing() {
        let edit = |at: usize, beside: bool| {
            let mut l = v(NOTE);
            let m = parse(&l, "x");
            let r = add(&mut l, &m, at, beside);
            let n = parse(&l, "x").into_iter().find(|n| n.line == Some(r)).unwrap();
            rename(&mut l, &n, "new");
            (tree(&parse(&l, "x")), l[r].clone())
        };
        assert_eq!(edit(0, false), ("Waves(Kinds(long(sound) across) Speed new)".into(), "## new".into()));
        assert_eq!(edit(1, true), ("Waves(Kinds(long(sound) across) new Speed)".into(), "## new".into()));
        assert_eq!(edit(1, false), ("Waves(Kinds(long(sound) across new) Speed)".into(), "- [ ] new".into()));
        assert_eq!(edit(2, true), ("Waves(Kinds(long(sound) new across) Speed)".into(), "- new".into()));
        assert_eq!(edit(3, false), ("Waves(Kinds(long(sound(new)) across) Speed)".into(), "    - new".into()));
        assert_eq!(edit(5, false), ("Waves(Kinds(long(sound) across) Speed(new))".into(), "- new".into()));
        // only what's under it goes; an empty note gets a title
        let mut l = v(NOTE);
        let m = parse(&l, "x");
        remove(&mut l, &m[2]);
        assert_eq!(tree(&parse(&l, "x")), "Waves(Kinds(across) Speed)");
        // (a list item's: not the text after the list)
        let mut l = v("- a\n  more\n\n  - b\n\n| t | u |\ntext\n# c");
        let m = parse(&l, "x");
        remove(&mut l, &m[1]);
        assert_eq!(l, v("\n| t | u |\ntext\n# c"));
        let mut l = vec![String::new()];
        let m = parse(&l, "x");
        rename(&mut l, &m[0], "T");
        assert_eq!(l, ["# T"]);
        let mut l = vec!["- a".to_string()];
        let m = parse(&l, "x");
        rename(&mut l, &m[0], "T");
        assert_eq!(l, ["# T", "", "- a"]);
    }

    #[test]
    fn folding() {
        let m = parse(&v(NOTE), "x");
        // fold "Kinds": long, sound and across go; "Speed" moves up to 2 and keeps its parent
        let f = fold(m.clone(), &[m[1].line]);
        assert_eq!((f.len(), f[1].hidden, f[1].kids.len(), f[2].text.as_str(), f[2].parent), (3, 3, 0, "Speed", 0));
        assert_eq!(f[0].kids, [1, 2]);
        assert_eq!(fold(m.clone(), &[m[2].line])[2].hidden, 1, "long hides sound");
        assert_eq!(fold(m.clone(), &[]), m);
    }

    #[test]
    fn placing_and_moving() {
        let m = parse(&v(NOTE), "x");
        let at = layout(&m, &vec![(100.0, 30.0); m.len()]);
        for a in 0..m.len() {
            for b in 0..a {
                assert!((at[a].x - at[b].x).abs() >= 100.0 || (at[a].y - at[b].y).abs() >= 30.0, "{a} {b} overlap");
            }
        }
        assert_eq!((at[1].side, at[3].side, at[5].side, at[3].branch, at[5].branch), (1, 1, -1, 0, 1));
        let go = |from, key| step(&m, &at, from, key);
        assert_eq!((go(0, 'l'), go(0, 'h'), go(0, 'j')), (1, 5, 0));
        assert_eq!((go(1, 'h'), go(5, 'l'), go(5, 'h')), (0, 0, 5));
        assert_eq!((go(2, 'j'), go(4, 'k'), go(4, 'j'), go(2, 'l')), (4, 2, 4, 3));
    }
}
