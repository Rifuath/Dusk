//! Markdown styling for the editor. The text is shown as it is (the marks stay, dimmed), so a
//! column in the buffer is a column on screen; this only says which bytes look how.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `#`, `**`, `-`, `>`, link brackets: dimmed.
    Mark,
    Bold,
    Italic,
    Code,
    Link,
    Tag,
    /// A ticked task's text.
    Done,
    /// An open task's box.
    Todo,
    /// A date someone wrote ("2026-12-20").
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Heading(u8),
    Quote,
    /// Inside ``` … ``` (and the fence lines themselves).
    Code,
    /// `---`
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

/// How a line looks. `fenced`: the line is inside a ``` block (see `fences`).
pub fn line(text: &str, fenced: bool) -> (Kind, Vec<Span>) {
    let t = text.trim_start();
    let ind = text.len() - t.len();
    if fenced || t.starts_with("```") {
        return (Kind::Code, vec![]);
    }
    if !t.is_empty() && t.chars().all(|c| c == '-' || c == '*' || c == '_' || c == ' ') && t.chars().filter(|c| !c.is_whitespace()).count() >= 3 {
        return (Kind::Rule, vec![Span { start: 0, end: text.len(), style: Style::Mark }]);
    }
    let mut spans = vec![];
    let mut kind = Kind::Text;
    let mut body = ind;
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
        kind = Kind::Heading(hashes as u8);
        spans.push(Span { start: ind, end: ind + hashes + 1, style: Style::Mark });
        body = ind + hashes + 1;
    } else if t.starts_with("> ") || t == ">" {
        kind = Kind::Quote;
        spans.push(Span { start: ind, end: ind + 1, style: Style::Mark });
        body = ind + 1;
    } else if let Some(rest) = t.strip_prefix("- [ ] ").or_else(|| t.strip_prefix("* [ ] ")) {
        spans.push(Span { start: ind, end: ind + 6, style: Style::Todo });
        let _ = rest;
        body = ind + 6;
    } else if t.starts_with("- [x] ") || t.starts_with("- [X] ") {
        spans.push(Span { start: ind, end: ind + 6, style: Style::Mark });
        spans.push(Span { start: ind + 6, end: text.len(), style: Style::Done });
        return (kind, spans);
    } else if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
        spans.push(Span { start: ind, end: ind + 1, style: Style::Mark });
        body = ind + 2;
    } else {
        let d = t.chars().take_while(char::is_ascii_digit).count();
        if d > 0 && t[d..].starts_with(". ") {
            spans.push(Span { start: ind, end: ind + d + 1, style: Style::Mark });
            body = ind + d + 2;
        }
    }
    inline(text, body, &mut spans);
    (kind, spans)
}

fn inline(text: &str, from: usize, out: &mut Vec<Span>) {
    let b = text.as_bytes();
    let mut i = from;
    let next_char = |i: usize| i + text[i..].chars().next().map_or(1, char::len_utf8);
    while i < b.len() {
        let rest = &text[i..];
        // `code`
        if b[i] == b'`' {
            if let Some(e) = rest[1..].find('`') {
                let end = i + 1 + e + 1;
                out.push(Span { start: i, end, style: Style::Code });
                i = end;
                continue;
            }
        }
        // ![alt](path) and [text](url)
        if b[i] == b'[' || (b[i] == b'!' && rest.starts_with("![")) {
            let open = if b[i] == b'!' { i + 1 } else { i };
            if let Some(close) = text[open..].find("](").map(|k| open + k) {
                if let Some(end) = text[close..].find(')').map(|k| close + k + 1) {
                    out.push(Span { start: i, end: open + 1, style: Style::Mark });
                    out.push(Span { start: open + 1, end: close, style: Style::Link });
                    out.push(Span { start: close, end, style: Style::Mark });
                    i = end;
                    continue;
                }
            }
        }
        // a bare link
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = i + rest.find(|c: char| c.is_whitespace() || c == ')' || c == '>').unwrap_or(rest.len());
            out.push(Span { start: i, end, style: Style::Link });
            i = end;
            continue;
        }
        // **bold** and __bold__
        if rest.starts_with("**") || rest.starts_with("__") {
            let m = &rest[..2];
            if let Some(e) = rest[2..].find(m).filter(|e| *e > 0) {
                let end = i + 2 + e + 2;
                out.push(Span { start: i, end: i + 2, style: Style::Mark });
                out.push(Span { start: i + 2, end: end - 2, style: Style::Bold });
                out.push(Span { start: end - 2, end, style: Style::Mark });
                i = end;
                continue;
            }
        }
        // *italic* and _italic_ (a _ inside a word isn't)
        if (b[i] == b'*' || b[i] == b'_') && (i == 0 || !text[..i].ends_with(|c: char| c.is_alphanumeric())) && rest.len() > 1 && !rest[1..].starts_with(' ') {
            let m = b[i] as char;
            if let Some(e) = rest[1..].find(m).filter(|e| *e > 0) {
                let end = i + 1 + e + 1;
                out.push(Span { start: i, end: i + 1, style: Style::Mark });
                out.push(Span { start: i + 1, end: end - 1, style: Style::Italic });
                out.push(Span { start: end - 1, end, style: Style::Mark });
                i = end;
                continue;
            }
        }
        // #tags
        if b[i] == b'#' && (i == 0 || text[..i].ends_with(|c: char| c.is_whitespace() || c == '(')) {
            let len = rest[1..].find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '/'))).unwrap_or(rest.len() - 1);
            if rest[1..1 + len].chars().any(char::is_alphabetic) {
                out.push(Span { start: i, end: i + 1 + len, style: Style::Tag });
                i += 1 + len;
                continue;
            }
        }
        // 2026-12-20
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit()) && rest.len() >= 10 {
            let d = &rest[..10];
            if chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok() && rest.as_bytes().get(10).is_none_or(|c| !c.is_ascii_digit()) {
                out.push(Span { start: i, end: i + 10, style: Style::Date });
                i += 10;
                continue;
            }
        }
        i = next_char(i);
    }
}

/// For each line, whether it's inside a ``` block.
pub fn fences(lines: &[String]) -> Vec<bool> {
    let mut inside = false;
    lines
        .iter()
        .map(|l| {
            if l.trim_start().starts_with("```") {
                inside = !inside;
                true
            } else {
                inside
            }
        })
        .collect()
}

/// A picture on a line of its own: `![alt](path)` or `![[path]]`.
pub fn image(line: &str) -> Option<&str> {
    let t = line.trim();
    if let Some(p) = t.strip_prefix("![[").and_then(|r| r.strip_suffix("]]")) {
        return Some(p.split('|').next().unwrap_or(p).trim());
    }
    let r = t.strip_prefix("![")?;
    let close = r.find("](")?;
    let p = r[close + 2..].strip_suffix(')')?;
    // "path "title""
    let p = p.split(" \"").next().unwrap_or(p).trim().trim_start_matches('<').trim_end_matches('>');
    (!p.is_empty() && !p.starts_with("http")).then_some(p)
}

/// The link under a byte offset of the line (for `gx`).
pub fn link_at(line: &str, at: usize) -> Option<String> {
    let mut spans = vec![];
    inline(line, 0, &mut spans);
    let s = spans.iter().find(|s| s.style == Style::Link && at >= s.start.saturating_sub(2) && at <= s.end + 1)?;
    let t = &line[s.start..s.end];
    if t.starts_with("http") {
        return Some(t.to_string());
    }
    // [text](url): the url is after it
    let after = &line[s.end..];
    let u = after.strip_prefix("](")?;
    Some(u[..u.find(')')?].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(text: &str) -> Vec<(&str, Style)> {
        line(text, false).1.iter().map(|s| (&text[s.start..s.end], s.style)).collect()
    }

    #[test]
    fn headings_lists_tasks() {
        assert_eq!(line("## Two", false).0, Kind::Heading(2));
        assert_eq!(line("#tag", false).0, Kind::Text);
        assert_eq!(styled("- [x] done"), vec![("- [x] ", Style::Mark), ("done", Style::Done)]);
        assert_eq!(styled("- [ ] todo")[0], ("- [ ] ", Style::Todo));
        assert_eq!(line("---", false).0, Kind::Rule);
        assert_eq!(line("anything", true).0, Kind::Code);
    }

    #[test]
    fn inline_styles() {
        let s = styled("a **b** *c* `d` #e [f](g) https://x.y 2026-12-20 snake_case_word");
        assert!(s.contains(&("b", Style::Bold)));
        assert!(s.contains(&("c", Style::Italic)));
        assert!(s.contains(&("`d`", Style::Code)));
        assert!(s.contains(&("#e", Style::Tag)));
        assert!(s.contains(&("f", Style::Link)));
        assert!(s.contains(&("https://x.y", Style::Link)));
        assert!(s.contains(&("2026-12-20", Style::Date)));
        assert!(!s.iter().any(|(t, _)| t.contains("case")));
    }

    #[test]
    fn pictures_and_links() {
        assert_eq!(image("![board](Screenshots/a b.png)"), Some("Screenshots/a b.png"));
        assert_eq!(image("![[pic.jpg|300]]"), Some("pic.jpg"));
        assert_eq!(image("text ![x](y.png)"), None);
        assert_eq!(image("![x](https://web/y.png)"), None);
        assert_eq!(link_at("see [docs](https://d.io) now", 6), Some("https://d.io".into()));
        assert_eq!(link_at("go https://a.b/c ok", 5), Some("https://a.b/c".into()));
        assert_eq!(link_at("plain", 1), None);
    }
}
