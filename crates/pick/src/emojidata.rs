//! Emoji data and the picker's grid model (plain std, so it's easy to test).
//!
//! The list comes from Unicode's emoji-test.txt (package `unicode-emoji`); skin-tone variants
//! and the "Component" group are left out so the grid shows one of each. Without the file a
//! few dozen common ones are used.

pub const EMOJI_TEST: &str = "/usr/share/unicode/emoji/emoji-test.txt";

/// (group name in emoji-test.txt, tab glyph, title)
pub const GROUPS: [(&str, &str, &str); 9] = [
    ("Smileys & Emotion", "😀", "Smileys & emotion"),
    ("People & Body", "👋", "People & body"),
    ("Animals & Nature", "🐻", "Animals & nature"),
    ("Food & Drink", "🍔", "Food & drink"),
    ("Travel & Places", "🚗", "Travel & places"),
    ("Activities", "⚽", "Activities"),
    ("Objects", "💡", "Objects"),
    ("Symbols", "❤️", "Symbols"),
    ("Flags", "🏁", "Flags"),
];

const FALLBACK: &[(&str, &str, usize)] = &[
    ("😀", "grinning face", 0), ("😂", "face with tears of joy", 0), ("🙂", "slightly smiling face", 0), ("😉", "winking face", 0),
    ("😍", "smiling face with heart-eyes", 0), ("😎", "smiling face with sunglasses", 0), ("🤔", "thinking face", 0),
    ("😅", "grinning face with sweat", 0), ("😭", "loudly crying face", 0), ("😴", "sleeping face", 0), ("😡", "enraged face", 0),
    ("🥲", "smiling face with tear", 0), ("👍", "thumbs up", 1), ("👎", "thumbs down", 1), ("👋", "waving hand", 1),
    ("🙏", "folded hands", 1), ("👏", "clapping hands", 1), ("💪", "flexed biceps", 1), ("👀", "eyes", 1), ("🔥", "fire", 4),
    ("🌙", "crescent moon", 4), ("⭐", "star", 4), ("✨", "sparkles", 5), ("🎉", "party popper", 5), ("☕", "hot beverage", 3),
    ("🚀", "rocket", 4), ("💡", "light bulb", 6), ("📌", "pushpin", 6), ("💻", "laptop", 6), ("🎵", "musical note", 6),
    ("❤️", "red heart", 7), ("✅", "check mark button", 7), ("❌", "cross mark", 7), ("⚠️", "warning", 7),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Emoji {
    pub e: String,
    pub name: String,
    /// Index into GROUPS.
    pub group: usize,
}

pub fn load() -> Vec<Emoji> {
    let list = std::fs::read_to_string(EMOJI_TEST).map(|t| parse(&t)).unwrap_or_default();
    if !list.is_empty() {
        return list;
    }
    FALLBACK.iter().map(|(e, n, g)| Emoji { e: e.to_string(), name: n.to_string(), group: *g }).collect()
}

/// `1F600 ; fully-qualified # 😀 E1.0 grinning face`, under `# group: …` lines.
pub fn parse(text: &str) -> Vec<Emoji> {
    let mut out = vec![];
    let mut group: Option<usize> = None;
    for l in text.lines() {
        if let Some(g) = l.strip_prefix("# group: ") {
            group = GROUPS.iter().position(|(n, _, _)| *n == g.trim());
            continue;
        }
        let Some(g) = group else { continue };
        let Some((_, rest)) = l.split_once("; fully-qualified") else { continue };
        let Some((_, desc)) = rest.split_once('#') else { continue };
        let mut it = desc.trim().splitn(3, ' ');
        let (Some(e), Some(_ver), Some(name)) = (it.next(), it.next(), it.next()) else { continue };
        if name.contains("skin tone") {
            continue;
        }
        out.push(Emoji { e: e.to_string(), name: name.trim().to_string(), group: g });
    }
    out
}

/// Every word of the query is in the name (or the query is the emoji itself).
pub fn matches(em: &Emoji, q: &str) -> bool {
    let name = em.name.to_lowercase();
    let q = q.trim().to_lowercase();
    !q.is_empty() && (em.e == q || q.split_whitespace().all(|w| name.contains(w)))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// A section title; `group` is set for the Unicode groups (the tabs).
    Head { title: String, group: Option<usize> },
    /// One grid row: indices into the emoji list.
    Cells(Vec<usize>),
}

/// The grid: "Frequently used" first, then each group; or the search results.
pub fn lines(list: &[Emoji], recent: &[usize], query: &str, cols: usize) -> Vec<Line> {
    let mut out = vec![];
    let section = |out: &mut Vec<Line>, title: String, group: Option<usize>, idx: Vec<usize>| {
        if idx.is_empty() {
            return;
        }
        out.push(Line::Head { title, group });
        for row in idx.chunks(cols.max(1)) {
            out.push(Line::Cells(row.to_vec()));
        }
    };
    if !query.trim().is_empty() {
        let q = query.trim().to_lowercase();
        let mut hits: Vec<usize> = (0..list.len()).filter(|&i| matches(&list[i], &q)).collect();
        // names that start with the query first; frequently used before the rest
        hits.sort_by_key(|&i| (!list[i].name.to_lowercase().starts_with(&q), !recent.contains(&i)));
        let n = hits.len();
        section(&mut out, format!("{n} result{}", if n == 1 { "" } else { "s" }), None, hits);
        return out;
    }
    section(&mut out, "Frequently used".into(), None, recent.to_vec());
    for (g, (_, _, title)) in GROUPS.iter().enumerate() {
        let idx: Vec<usize> = (0..list.len()).filter(|&i| list[i].group == g).collect();
        section(&mut out, title.to_string(), Some(g), idx);
    }
    out
}

/// Index of the next (dir > 0) or previous grid row from `from`, if any.
pub fn row_step(lines: &[Line], from: usize, dir: isize) -> Option<usize> {
    let mut i = from as isize;
    loop {
        i += dir;
        if i < 0 || i as usize >= lines.len() {
            return None;
        }
        if matches!(lines[i as usize], Line::Cells(_)) {
            return Some(i as usize);
        }
    }
}

pub fn first_row(lines: &[Line]) -> Option<usize> {
    lines.iter().position(|l| matches!(l, Line::Cells(_)))
}

pub fn last_row(lines: &[Line]) -> Option<usize> {
    lines.iter().rposition(|l| matches!(l, Line::Cells(_)))
}

/// The tab (group) a grid row belongs to: the nearest heading above it.
pub fn group_of(lines: &[Line], row: usize) -> Option<usize> {
    lines[..=row.min(lines.len().saturating_sub(1))].iter().rev().find_map(|l| match l {
        Line::Head { group, .. } => Some(*group),
        _ => None,
    })?
}

/// First grid row of group `g`'s section.
pub fn row_of_group(lines: &[Line], g: usize) -> Option<usize> {
    let h = lines.iter().position(|l| matches!(l, Line::Head { group: Some(x), .. } if *x == g))?;
    row_step(lines, h, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST: &str = "\
# group: Smileys & Emotion
1F600 ; fully-qualified # 😀 E1.0 grinning face
1F603 ; fully-qualified # 😃 E0.6 grinning face with big eyes
263A ; unqualified # ☺ E0.6 smiling face
# group: People & Body
1F44B ; fully-qualified # 👋 E0.6 waving hand
1F44B 1F3FB ; fully-qualified # 👋🏻 E1.0 waving hand: light skin tone
# group: Component
1F3FB ; component # 🏻 E1.0 light skin tone
# group: Food & Drink
1F354 ; fully-qualified # 🍔 E0.6 hamburger
1F35F ; fully-qualified # 🍟 E0.6 french fries
1F355 ; fully-qualified # 🍕 E0.6 pizza
";

    #[test]
    fn parsing() {
        let l = parse(TEST);
        let names: Vec<&str> = l.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["grinning face", "grinning face with big eyes", "waving hand", "hamburger", "french fries", "pizza"]);
        assert_eq!(l[2].group, 1);
        assert_eq!(l[3].group, 3);
    }

    #[test]
    fn grid() {
        let l = parse(TEST);
        let g = lines(&l, &[5], "", 2);
        assert_eq!(g[0], Line::Head { title: "Frequently used".into(), group: None });
        assert_eq!(g[1], Line::Cells(vec![5]));
        assert_eq!(g[2], Line::Head { title: "Smileys & emotion".into(), group: Some(0) });
        assert_eq!(g[3], Line::Cells(vec![0, 1]));
        // food: 3 emoji in rows of 2
        let food = row_of_group(&g, 3).unwrap();
        assert_eq!(g[food], Line::Cells(vec![3, 4]));
        assert_eq!(g[food + 1], Line::Cells(vec![5]));
        assert_eq!(group_of(&g, food + 1), Some(3));
        assert_eq!(group_of(&g, 1), None);
        assert_eq!(row_step(&g, 3, 1), Some(5)); // skips the People heading
        assert_eq!(row_step(&g, 1, -1), None);
        assert_eq!(first_row(&g), Some(1));
        assert_eq!(last_row(&g), Some(food + 1));
    }

    #[test]
    fn search() {
        let l = parse(TEST);
        let g = lines(&l, &[], "grin", 9);
        assert_eq!(g[0], Line::Head { title: "2 results".into(), group: None });
        assert_eq!(g[1], Line::Cells(vec![0, 1]));
        // all words must match, any order
        assert!(matches(&l[1], "eyes GRINNING"));
        assert!(!matches(&l[1], "grinning cat"));
        // starts-with first
        let g = lines(&l, &[], "fr", 9);
        assert_eq!(g[1], Line::Cells(vec![4]));
        assert!(lines(&l, &[], "zzz", 9).is_empty());
    }
}
