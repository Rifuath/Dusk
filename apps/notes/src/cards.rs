//! Flashcards from notes, and when to see each one again.
//!
//! A card is a question with its answer, written in a note in any of these ways:
//!
//! ```text
//! - [ ] What is an integral?          (Claude's "Revise" section)
//!   - Answer: The area under a curve.
//!
//! Q: What is a derivative?
//! A: The slope of a curve.
//!
//! Newton's second law :: F = m·a
//! ```
//!
//! Spaced like a Leitner box: knowing a card moves it up a box and puts it off longer
//! (tomorrow, 3, 7, 14, 30, then 60 days); missing it puts it back in the first box.
//! What's known is kept in `~/.local/state/dusk/cards` (one line a card: id, box, due day).

use chrono::NaiveDate;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub note: PathBuf,
    /// The question's line in the note (0-based).
    pub line: usize,
    pub question: String,
    pub answer: String,
}

impl Card {
    pub fn id(&self) -> u64 {
        id_of(&self.question)
    }
}

/// A card's id: from its question (so it keeps its place when Claude writes the note again).
pub fn id_of(question: &str) -> u64 {
    // FNV-1a over the question in lower case with the spaces squeezed: stable between runs
    let norm = question.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in norm.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The cards in a note's text: (line, question, answer).
pub fn parse(text: &str) -> Vec<(usize, String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = vec![];
    let mut fenced = false;
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_start();
        if t.starts_with("```") {
            fenced = !fenced;
            i += 1;
            continue;
        }
        if fenced {
            i += 1;
            continue;
        }
        // - [ ] question, then an indented "- Answer: …" (more indented lines go with it)
        if let Some(q) = task(t) {
            let indent = l.len() - t.len();
            if let Some(next) = lines.get(i + 1) {
                let nt = next.trim_start();
                let deeper = next.len() - nt.len() > indent;
                let ans = nt.strip_prefix("- ").or_else(|| nt.strip_prefix("* ")).unwrap_or(nt);
                let ans = strip_label(ans, &["Answer:", "A:", "**Answer:**", "**A:**"]);
                if deeper {
                    if let Some(a) = ans {
                        let mut a = a.trim().to_string();
                        let mut j = i + 2;
                        while let Some(more) = lines.get(j) {
                            let mt = more.trim_start();
                            if mt.is_empty() || more.len() - mt.len() <= indent + 1 || mt.starts_with("- [") {
                                break;
                            }
                            a.push('\n');
                            a.push_str(mt);
                            j += 1;
                        }
                        if !q.is_empty() && !a.is_empty() {
                            out.push((i, q.to_string(), a));
                        }
                        i = j;
                        continue;
                    }
                }
            }
        }
        // Q: … then A: …
        if let Some(q) = strip_label(t, &["Q:", "**Q:**"]) {
            if let Some(a) = lines.get(i + 1).and_then(|n| strip_label(n.trim_start(), &["A:", "**A:**"])) {
                let (q, a) = (q.trim(), a.trim());
                if !q.is_empty() && !a.is_empty() {
                    out.push((i, q.to_string(), a.to_string()));
                }
                i += 2;
                continue;
            }
        }
        // question :: answer
        if let Some((q, a)) = t.split_once(" :: ") {
            let q = q.trim_start_matches(['-', '*', ' ']).trim();
            let a = a.trim();
            if !q.is_empty() && !a.is_empty() && !t.starts_with('#') {
                out.push((i, q.to_string(), a.to_string()));
            }
        }
        i += 1;
    }
    out
}

fn task(t: &str) -> Option<&str> {
    let rest = t.strip_prefix("- [").or_else(|| t.strip_prefix("* ["))?;
    let mut c = rest.chars();
    let mark = c.next()?;
    if !matches!(mark, ' ' | 'x' | 'X') {
        return None;
    }
    Some(c.as_str().strip_prefix("] ")?.trim())
}

fn strip_label<'a>(t: &'a str, labels: &[&str]) -> Option<&'a str> {
    labels.iter().find_map(|l| t.strip_prefix(l))
}

/// The cards in these notes.
pub fn from_notes<'a>(notes: impl IntoIterator<Item = &'a Path>) -> Vec<Card> {
    let mut out = vec![];
    for p in notes {
        let Ok(text) = std::fs::read_to_string(p) else { continue };
        for (line, question, answer) in parse(&text) {
            out.push(Card { note: p.to_path_buf(), line, question, answer });
        }
    }
    out
}

// ------------------------------------------------------------------ when to see them again

/// Days until a card in each box comes back.
const WAIT: [i64; 7] = [0, 1, 3, 7, 14, 30, 60];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    /// 0 = new or missed last time; up to 6.
    pub boxed: u8,
    pub due: NaiveDate,
}

#[derive(Default, Debug)]
pub struct Deck {
    pub seen: HashMap<u64, Seen>,
    path: Option<PathBuf>,
}

impl Deck {
    pub fn file() -> PathBuf {
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/state")).join("dusk/cards")
    }

    pub fn load() -> Deck {
        Self::load_from(&Self::file())
    }

    pub fn load_from(path: &Path) -> Deck {
        let mut seen = HashMap::new();
        for l in std::fs::read_to_string(path).unwrap_or_default().lines() {
            let mut w = l.split_whitespace();
            let (Some(id), Some(b), Some(d)) = (w.next(), w.next(), w.next()) else { continue };
            let (Ok(id), Ok(b), Ok(d)) = (u64::from_str_radix(id, 16), b.parse::<u8>(), NaiveDate::parse_from_str(d, "%Y-%m-%d")) else { continue };
            seen.insert(id, Seen { boxed: b.min(6), due: d });
        }
        Deck { seen, path: Some(path.to_path_buf()) }
    }

    pub fn save(&self) {
        let Some(p) = &self.path else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut lines: Vec<String> = self.seen.iter().map(|(id, s)| format!("{id:016x} {} {}", s.boxed, s.due.format("%Y-%m-%d"))).collect();
        lines.sort();
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, lines.join("\n") + "\n").is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }

    /// Is the card to be seen today? New cards are.
    pub fn due(&self, c: &Card, today: NaiveDate) -> bool {
        self.seen.get(&c.id()).is_none_or(|s| s.due <= today)
    }

    /// Never seen before.
    pub fn is_new(&self, c: &Card) -> bool {
        !self.seen.contains_key(&c.id())
    }

    /// You knew it (up a box, off for longer) or not (back to the first box, again tomorrow).
    pub fn answer(&mut self, c: &Card, knew: bool, today: NaiveDate) {
        let was = self.seen.get(&c.id()).map(|s| s.boxed).unwrap_or(0);
        let boxed = if knew { (was + 1).min(6) } else { 0 };
        let wait = if knew { WAIT[boxed as usize] } else { 1 };
        self.seen.insert(c.id(), Seen { boxed, due: today + chrono::Duration::days(wait) });
    }

    /// The day the next of these cards comes back, after today.
    pub fn next_due(&self, cards: &[Card], today: NaiveDate) -> Option<NaiveDate> {
        cards.iter().filter_map(|c| self.seen.get(&c.id())).map(|s| s.due).filter(|d| *d > today).min()
    }
}

/// The cards to go through now: the due ones, the ones missed before first, then new ones in
/// the order they're written.
pub fn due_now(cards: &[Card], deck: &Deck, today: NaiveDate) -> Vec<Card> {
    let mut v: Vec<&Card> = cards.iter().filter(|c| deck.due(c, today)).collect();
    // the same question twice (copied between notes): once
    let mut seen = std::collections::HashSet::new();
    v.retain(|c| seen.insert(c.id()));
    v.sort_by_key(|c| match deck.seen.get(&c.id()) {
        Some(s) => (0, s.boxed, s.due),
        None => (1, 0, today),
    });
    v.into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_way_of_writing_a_card() {
        let text = "# Week 3\n\
            ## Revise\n\
            - [ ] What is an integral?\n  - Answer: The area under a curve.\n\
            - [x] Who wrote it down first?\n  - Answer: Leibniz and Newton,\n    at about the same time.\n\
            - [ ] A task with no answer\n\
            \n\
            Q: What is a derivative?\nA: The slope of a curve.\n\
            Newton's second law :: F = m·a\n\
            ```\nnot :: a card\n```\n";
        let c = parse(text);
        assert_eq!(c.len(), 4, "{c:#?}");
        assert_eq!(c[0], (2, "What is an integral?".into(), "The area under a curve.".into()));
        assert_eq!(c[1].2, "Leibniz and Newton,\nat about the same time.");
        assert_eq!(c[2], (9, "What is a derivative?".into(), "The slope of a curve.".into()));
        assert_eq!(c[3].1, "Newton's second law");
        assert_eq!(c[3].2, "F = m·a");
    }

    #[test]
    fn spaced_out_and_kept() {
        let dir = std::env::temp_dir().join(format!("dusk-cards-{}", std::process::id()));
        let file = dir.join("cards");
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let card = |q: &str| Card { note: "n.md".into(), line: 0, question: q.into(), answer: "a".into() };
        let (a, b) = (card("one?"), card("two?"));
        let mut deck = Deck::load_from(&file);
        assert!(deck.due(&a, today) && deck.is_new(&a));
        deck.answer(&a, true, today);
        deck.answer(&b, false, today);
        assert!(!deck.due(&a, today) && !deck.due(&b, today));
        assert_eq!(deck.seen[&a.id()].due, today + chrono::Duration::days(1));
        assert_eq!(deck.next_due(&[a.clone(), b.clone()], today), Some(today + chrono::Duration::days(1)));
        // knowing it again: three days, then a week
        let tomorrow = today + chrono::Duration::days(1);
        deck.answer(&a, true, tomorrow);
        assert_eq!(deck.seen[&a.id()].due, tomorrow + chrono::Duration::days(3));
        deck.save();
        let again = Deck::load_from(&file);
        assert_eq!(again.seen, deck.seen);
        // the missed one first
        let order = due_now(&[a.clone(), card("new?"), b.clone()], &again, tomorrow + chrono::Duration::days(1));
        assert_eq!(order.iter().map(|c| c.question.as_str()).collect::<Vec<_>>(), vec!["two?", "new?"]);
        // the same question, spaced the same way
        assert_eq!(id_of("What  is it?"), id_of("what is it?"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
