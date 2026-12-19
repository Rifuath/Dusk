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
    /// A formula in the text, with its `$`s.
    Math,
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
    } else if let Some((_, done)) = task(text) {
        if done {
            spans.push(Span { start: ind, end: ind + 6, style: Style::Mark });
            spans.push(Span { start: ind + 6, end: text.len(), style: Style::Done });
            return (kind, spans);
        }
        spans.push(Span { start: ind, end: ind + 6, style: Style::Todo });
        body = ind + 6;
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

/// A task: where its `- [ ] ` starts (it's 6 long), and whether it's ticked.
/// A list item marked with `-`, `*` or `+` (not a task): where its mark is.
pub fn bullet(line: &str) -> Option<usize> {
    let t = line.trim_start();
    (task(line).is_none() && (t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ "))).then(|| line.len() - t.len())
}

pub fn task(line: &str) -> Option<(usize, bool)> {
    let t = line.trim_start();
    let b = t.as_bytes();
    let is = b.len() >= 6 && matches!(b[0], b'-' | b'*' | b'+') && b[1..3] == *b" [" && b[4..6] == *b"] ";
    (is && matches!(b[3], b' ' | b'x' | b'X')).then(|| (line.len() - t.len(), b[3] != b' '))
}

/// The styles inside a piece of text that isn't a whole line (a table's cell).
pub fn spans(text: &str) -> Vec<Span> {
    let mut v = vec![];
    inline(text, 0, &mut v);
    v
}

/// A line's text without its marks ("## A **b**" is "A b"); formulas keep theirs.
pub fn plain(line: &str) -> String {
    // (a ticked task is one struck-through span: look at it as an open one)
    if let Some((_, true)) = task(line) {
        return crate::vim::toggle_task(line).map(|l| plain(&l)).unwrap_or_default();
    }
    let mut out = String::new();
    let mut at = 0;
    for s in self::line(line, false).1.iter().filter(|s| matches!(s.style, Style::Mark | Style::Todo)) {
        out.push_str(&line[at..s.start]);
        at = s.end;
    }
    out.push_str(&line[at..]);
    out.trim().to_string()
}

/// `$x$` or `$$x$$` at the start of `rest`: how long it is. Like Pandoc: no space inside the
/// `$`s and no digit after, so "$5 and $10" is money.
fn math_len(rest: &str) -> Option<usize> {
    let d = if rest.starts_with("$$") { 2 } else { 1 };
    let b = rest.as_bytes();
    let mut i = d;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'$' => {
                let inner = &rest[d..i];
                let ok = !inner.is_empty() && (d == 2 || inner.trim().len() == inner.len());
                return (ok && rest[i..].starts_with(&"$$"[..d]) && !b.get(i + d).is_some_and(u8::is_ascii_digit)).then_some(i + d);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Formulas on lines of their own, outside code: `$$ … $$`, on one line or over several.
/// (first line, last line, the LaTeX).
pub fn math_blocks(lines: &[String], fenced: &[bool]) -> Vec<(usize, usize, String)> {
    let mut out = vec![];
    let mut r = 0;
    while r < lines.len() {
        let t = lines[r].trim();
        if let Some(first) = t.strip_prefix("$$").filter(|_| !fenced[r]) {
            if let Some(tex) = first.strip_suffix("$$") {
                if !tex.trim().is_empty() && !tex.contains("$$") {
                    out.push((r, r, tex.trim().to_string()));
                }
            } else if !first.contains("$$") {
                let end = (r + 1..lines.len()).take_while(|&i| !fenced[i]).find(|&i| lines[i].trim_end().ends_with("$$"));
                if let Some(e) = end {
                    let last = lines[e].trim_end();
                    let mut tex = vec![first];
                    tex.extend(lines[r + 1..e].iter().map(String::as_str));
                    tex.push(&last[..last.len() - 2]);
                    let tex = tex.join("\n").trim().to_string();
                    if !tex.is_empty() && !tex.contains("$$") {
                        out.push((r, e, tex));
                    }
                    r = e;
                }
            }
        }
        r += 1;
    }
    out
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
        // \$ is a dollar; $x^2$ a formula
        if rest.starts_with("\\$") {
            i += 2;
            continue;
        }
        if b[i] == b'$' {
            if let Some(n) = math_len(rest) {
                out.push(Span { start: i, end: i + n, style: Style::Math });
                i += n;
                continue;
            }
        }
        // [[a note's name]]
        if let Some(n) = rest.strip_prefix("[[").and_then(|r| r.find("]]")).filter(|n| *n > 0) {
            out.push(Span { start: i, end: i + 2, style: Style::Mark });
            out.push(Span { start: i + 2, end: i + 2 + n, style: Style::Link });
            out.push(Span { start: i + 2 + n, end: i + 4 + n, style: Style::Mark });
            i += n + 4;
            continue;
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
        // get(..10): a "1…" has no char boundary at byte 10 (slicing it crashed Notes)
        if let Some(d) = rest.get(..10).filter(|_| b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit())) {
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
    // [[a note's name]]: as it's written, for the caller to look up
    if line[..s.start].ends_with("[[") {
        return Some(format!("[[{t}]]"));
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
    fn note_links() {
        assert_eq!(styled("see [[Big O]] too"), [("[[", Style::Mark), ("Big O", Style::Link), ("]]", Style::Mark)]);
        assert_eq!(link_at("see [[Big O]] too", 7).as_deref(), Some("[[Big O]]"));
        assert!(styled("[[]] and [[ open").is_empty());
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
        styled("steps 1…10 and 12345678…"); // a digit near a wide char: no crash
        assert!(!s.iter().any(|(t, _)| t.contains("case")));
    }

    #[test]
    fn tasks_and_plain_text() {
        assert_eq!(task("  * [X] a"), Some((2, true)));
        assert_eq!(task("- [ ] é"), Some((0, false)));
        assert_eq!(task("- [ ]"), None);
        assert_eq!(task("- é] ab"), None);
        assert_eq!(plain("## A **b** [c](d)"), "A b c");
        assert_eq!(plain("- [ ] do $x_1$"), "do $x_1$");
        assert_eq!(plain("1. one"), "one");
    }

    #[test]
    fn formulas() {
        assert_eq!(styled("so $x_1^2$, $$y$$"), vec![("$x_1^2$", Style::Math), ("$$y$$", Style::Math)]);
        assert_eq!(styled("$5 and $10"), vec![]);
        assert_eq!(styled("$5 é$10"), vec![]);
        assert_eq!(styled("a \\$x$ b"), vec![]);
        assert_eq!(styled("`$x$`"), vec![("`$x$`", Style::Code)]);
        let l: Vec<String> = "$$ a $$\ntext\n$$\nb\nc$$\n$$ open\n\n$x$".lines().map(String::from).collect();
        assert_eq!(math_blocks(&l, &[false; 8]), vec![(0, 0, "a".into()), (2, 4, "b\nc".into())]);
        assert_eq!(math_blocks(&l, &[true; 8]), vec![]);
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
