//! Markdown tables: `| a | b |` rows, with `| --- | --: |` under the first.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A line that can be a row: between two bars ("|x| is the size of x" isn't).
pub fn is_row(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3 && t.starts_with('|') && t.ends_with('|') && !t.ends_with("\\|")
}

/// Where each cell's text is (bytes, spaces around it left out). `\|` is a bar in the text.
pub fn cells(line: &str) -> Vec<(usize, usize)> {
    let b = line.as_bytes();
    let bars: Vec<usize> = (0..b.len()).filter(|&i| b[i] == b'|' && (i == 0 || b[i - 1] != b'\\')).collect();
    bars.windows(2)
        .map(|w| {
            let s = &line[w[0] + 1..w[1]];
            let start = w[0] + 1 + (s.len() - s.trim_start().len());
            // an empty cell: after its first space
            if s.trim().is_empty() { ((w[0] + 2).min(w[1]), (w[0] + 2).min(w[1])) } else { (start, start + s.trim().len()) }
        })
        .collect()
}

/// The line under the header: how each column is aligned.
pub fn aligns(line: &str) -> Option<Vec<Align>> {
    if !is_row(line) {
        return None;
    }
    cells(line)
        .into_iter()
        .map(|(a, b)| {
            let t = &line[a..b];
            let dashes = t.trim_start_matches(':').trim_end_matches(':');
            if dashes.is_empty() || !dashes.bytes().all(|c| c == b'-') {
                return None;
            }
            Some(match (t.starts_with(':'), t.ends_with(':')) {
                (true, true) => Align::Center,
                (false, true) => Align::Right,
                _ => Align::Left,
            })
        })
        .collect()
}

/// The rows around line `r` that belong together: (first, last).
pub fn around(lines: &[String], r: usize) -> Option<(usize, usize)> {
    if !is_row(&lines[r]) {
        return None;
    }
    let first = (0..r).rev().take_while(|&i| is_row(&lines[i])).last().unwrap_or(r);
    let last = (r + 1..lines.len()).take_while(|&i| is_row(&lines[i])).last().unwrap_or(r);
    Some((first, last))
}

/// Every whole table (a header and the line under it), outside code: (first, last).
pub fn tables(lines: &[String], fenced: &[bool]) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut r = 0;
    while r < lines.len() {
        match around(lines, r).filter(|_| !fenced[r]) {
            Some((_, last)) => {
                if last > r && aligns(&lines[r + 1]).is_some() {
                    out.push((r, last));
                }
                r = last + 1;
            }
            None => r += 1,
        }
    }
    out
}

/// The same rows with their bars under each other, the line under the header added if it's
/// missing, and every row as many cells as the widest.
// shortcut: counts letters, so wide (CJK) ones don't line up; unicode-width if that's needed
pub fn tidy(rows: &[String]) -> Vec<String> {
    let mut al = rows.get(1).and_then(|l| aligns(l));
    let body: Vec<Vec<&str>> = rows.iter().enumerate().filter(|(i, _)| *i != 1 || al.is_none()).map(|(_, l)| cells(l).into_iter().map(|(a, b)| &l[a..b]).collect()).collect();
    let n = body.iter().map(Vec::len).max().unwrap_or(0);
    let al = al.get_or_insert_with(Vec::new);
    al.resize(n, Align::Left);
    let len = |s: &str| s.chars().count();
    let w: Vec<usize> = (0..n).map(|c| body.iter().filter_map(|r| r.get(c)).map(|t| len(t)).max().unwrap_or(0).max(3)).collect();
    let mut out: Vec<String> = body
        .iter()
        .map(|r| {
            let row: Vec<String> = (0..n)
                .map(|c| {
                    let t = r.get(c).copied().unwrap_or("");
                    let pad = w[c] - len(t);
                    let left = match al[c] {
                        Align::Left => 0,
                        Align::Center => pad / 2,
                        Align::Right => pad,
                    };
                    format!("{}{t}{}", " ".repeat(left), " ".repeat(pad - left))
                })
                .collect();
            format!("| {} |", row.join(" | "))
        })
        .collect();
    let rule: Vec<String> = (0..n)
        .map(|c| match al[c] {
            Align::Left => "-".repeat(w[c]),
            Align::Center => format!(":{}:", "-".repeat(w[c] - 2)),
            Align::Right => format!("{}:", "-".repeat(w[c] - 1)),
        })
        .collect();
    out.insert(1, format!("| {} |", rule.join(" | ")));
    out
}

/// An empty table to fill in: "3x2" is three columns, two rows under the header.
pub fn new_table(size: &str) -> Option<Vec<String>> {
    let (c, r) = if size.is_empty() { (3, 2) } else { size.split_once(['x', '×']).and_then(|(c, r)| Some((c.trim().parse().ok()?, r.trim().parse().ok()?)))? };
    if !(1..=20).contains(&c) || !(1..=100).contains(&r) {
        return None;
    }
    let row = format!("|{}", "  |".repeat(c));
    Some(tidy(&vec![row; r + 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    #[test]
    fn finding() {
        let l = v("a\n| a | b |\n|---|--:|\n| 1 | 2 |\n\n| x |\n|y| is a size\n| q | r |\n| 1 | 2 |");
        assert_eq!(tables(&l, &[false; 9]), vec![(1, 3)]);
        assert_eq!(tables(&l, &[true; 9]), vec![]);
        assert_eq!(aligns("|:-:|--:|---|"), Some(vec![Align::Center, Align::Right, Align::Left]));
        assert_eq!(aligns("| a | - |"), None);
        let t = r"| é\|b |  |";
        let c = cells(t);
        assert_eq!((&t[c[0].0..c[0].1], &t[c[1].0..c[1].1]), (r"é\|b", ""));
    }

    #[test]
    fn tidying() {
        assert_eq!(tidy(&v("| name | é |\n| - | -: |\n| a | 12345 | x |")), v("| name |     é |     |\n| ---- | ----: | --- |\n| a    | 12345 | x   |"));
        assert_eq!(tidy(&v("| a | b |")), v("| a   | b   |\n| --- | --- |"));
        assert_eq!(new_table("2x1").unwrap(), v("|     |     |\n| --- | --- |\n|     |     |"));
        assert!(new_table("0x4").is_none() && new_table("x").is_none() && new_table("2").is_none());
    }
}
