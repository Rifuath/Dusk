//! Settings search: rank entries (a setting's label and description, or a page) against what
//! was typed. Plain std, so it's easy to test.

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Index into the page list.
    pub page: usize,
    pub page_label: String,
    pub label: String,
    pub desc: String,
    /// The control to focus when chosen (none = just open the page).
    pub id: Option<u64>,
    pub is_page: bool,
}

/// How well an entry matches (lower is better); None = it doesn't.
pub fn rank(e: &Entry, query: &str) -> Option<u8> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return e.is_page.then_some(0);
    }
    let label = e.label.to_lowercase();
    let all = format!("{} {} {}", label, e.desc.to_lowercase(), e.page_label.to_lowercase());
    if !q.split_whitespace().all(|w| all.contains(w)) {
        return None;
    }
    Some(if label.starts_with(&q) {
        0
    } else if label.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
        1
    } else if label.contains(&q) {
        2
    } else if e.is_page {
        3
    } else {
        4
    })
}

/// Indices of the matching entries, best first (ties keep their order).
pub fn search(entries: &[Entry], query: &str) -> Vec<usize> {
    let mut hits: Vec<(u8, usize)> = entries.iter().enumerate().filter_map(|(i, e)| rank(e, query).map(|r| (r, i))).collect();
    hits.sort_by_key(|&(r, i)| (r, i));
    hits.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(page: &str, label: &str, desc: &str) -> Entry {
        Entry { page: 0, page_label: page.into(), label: label.into(), desc: desc.into(), id: Some(1), is_page: false }
    }

    fn list() -> Vec<Entry> {
        vec![
            Entry { is_page: true, id: None, ..e("Appearance", "Appearance", "") },
            e("Appearance", "Accent colour", "Highlights"),
            e("Appearance", "Window border", ""),
            e("Lock screen", "Lock after idle", "0 = never lock automatically"),
            Entry { is_page: true, id: None, ..e("Lock screen", "Lock screen", "") },
            e("Night & power", "Dim before locking", "The screen fades 10 s first"),
            e("Top bar", "Clock format", "now: 10:00"),
        ]
    }

    #[test]
    fn empty_query_lists_pages() {
        assert_eq!(search(&list(), ""), [0, 4]);
    }

    #[test]
    fn best_first() {
        let l = list();
        // "lock": label starts with it, then the page, then a word inside a label… "Clock" only matches inside
        let r = search(&l, "lock");
        assert_eq!(r[0], 3); // Lock after idle
        assert_eq!(r[1], 4); // Lock screen (page, starts with too — ties keep order)
        assert!(r.contains(&5)); // "Dim before locking": word starts with "lock"
        assert!(r.contains(&6)); // "Clock format" contains it
        let pos = |i| r.iter().position(|&x| x == i).unwrap();
        assert!(pos(5) < pos(6));
    }

    #[test]
    fn words_anywhere() {
        let l = list();
        assert_eq!(search(&l, "never idle"), [3]);
        assert_eq!(search(&l, "border window"), [2]);
        assert_eq!(search(&l, "highlights"), [1]); // description
        assert!(search(&l, "zebra").is_empty());
        // the page name counts too
        assert!(search(&l, "accent appearance").contains(&1));
    }
}
