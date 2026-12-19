//! Reading pacman's and yay's output as it comes: which stage they're in, how far along, and
//! whether they've stopped to ask something.

/// Remove colour and cursor escape codes.
pub fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            if it.peek() == Some(&'[') {
                it.next();
                // parameters, then one final letter
                for d in it.by_ref() {
                    if d.is_ascii_alphabetic() || d == '~' {
                        break;
                    }
                }
            } else if matches!(it.peek(), Some('(' | ')' | '*' | '+')) {
                // character-set switches: ESC ( B and friends (yay prints these)
                it.next();
                it.next();
            } else {
                it.next();
            }
            continue;
        }
        if c != '\x07' && (c >= ' ' || c == '\t') {
            out.push(c);
        }
    }
    out
}

/// What one line says about progress.
#[derive(Debug, PartialEq, Default)]
pub struct Update {
    pub stage: Option<&'static str>,
    pub percent: Option<f32>,
    pub speed: Option<String>,
    pub detail: Option<String>,
    /// One package's own progress: its name, and its percent when it says.
    pub item: Option<(String, Option<f32>)>,
}

/// "firefox-146.0.1-1-x86_64" → "firefox" (pacman may cut a long one short with "...").
fn pkg_name(file: &str) -> String {
    let f = file.trim_end_matches("...");
    let parts: Vec<&str> = f.rsplitn(4, '-').collect();
    if parts.len() == 4 { parts[3].to_string() } else { f.to_string() }
}

fn trailing_percent(l: &str) -> Option<f32> {
    let t = l.trim_end();
    let num = t.strip_suffix('%')?;
    let start = num.rfind(|c: char| !c.is_ascii_digit()).map(|i| i + 1).unwrap_or(0);
    num[start..].parse().ok()
}

/// "( 3/12)" → (3, 12)
fn counter(l: &str) -> Option<(f32, f32)> {
    let t = l.trim_start().strip_prefix('(')?;
    let (inner, _) = t.split_once(')')?;
    let (a, b) = inner.split_once('/')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// Read one line (pacman redraws progress bars with \r, so each redraw is a line too).
pub fn line(l: &str) -> Update {
    let l = l.trim_end();
    let low = l.to_lowercase();
    let mut u = Update::default();
    if l.trim().is_empty() {
        return u;
    }
    // ---- yay / makepkg building
    if low.starts_with("==> making package") || low.starts_with("==> starting build") || low.starts_with("==> starting package") || low.starts_with("==> retrieving sources") || low.starts_with("==> extracting sources") || low.starts_with("==> starting prepare") {
        u.stage = Some("build");
        u.detail = Some(l.trim_start_matches("==> ").to_string());
        if let Some(rest) = l.trim_start_matches("==> ").strip_prefix("Making package: ") {
            u.item = rest.split_whitespace().next().map(|n| (n.to_string(), None));
        }
        return u;
    }
    // ninja / cmake style build counters: "[ 42/310] Building CXX…" or "[ 37%] Building…"
    if let Some(rest) = l.strip_prefix('[') {
        if let Some((inner, after)) = rest.split_once(']') {
            if let Some((a, b)) = inner.split_once('/') {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<f32>(), b.trim().parse::<f32>()) {
                    if b > 0.0 {
                        return Update { stage: Some("build"), percent: Some(a / b * 100.0), detail: Some(after.trim().to_string()), ..Default::default() };
                    }
                }
            }
            if let Some(p) = inner.trim().strip_suffix('%').and_then(|p| p.trim().parse::<f32>().ok()) {
                return Update { stage: Some("build"), percent: Some(p), detail: Some(after.trim().to_string()), ..Default::default() };
            }
        }
    }
    // ---- git fetching an AUR package's source:
    // "Receiving objects:  22% (27362/120770), 887.22 MiB | 1.78 MiB/s"
    // "Resolving deltas:  45% (12000/26000)"
    for (what, label) in [("receiving objects:", "Getting the source code"), ("resolving deltas:", "Unpacking the source code"), ("updating files:", "Unpacking the source code")] {
        if let Some(rest) = low.trim_start().strip_prefix(what) {
            let pct = rest.trim_start().split('%').next().and_then(|p| p.trim().parse::<f32>().ok());
            let raw = l.trim_start()[what.len()..].to_string();
            let size = raw.split(',').nth(1).and_then(|s| s.split('|').next()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let speed = raw.split('|').nth(1).map(|s| s.trim().trim_end_matches(", done.").trim().to_string()).filter(|s| s.ends_with("/s"));
            return Update {
                stage: Some("source"),
                percent: pct,
                speed,
                detail: Some(match size {
                    Some(sz) => format!("{label} · {sz} so far"),
                    None => label.to_string(),
                }),
                ..Default::default()
            };
        }
    }
    // ---- pacman
    if low.contains("synchronizing package databases") || low.starts_with(":: synchronizing") {
        u.stage = Some("sync");
        u.detail = Some("Getting the package lists".into());
        return u;
    }
    if low.starts_with(":: retrieving packages") {
        u.stage = Some("download");
        u.detail = Some("Downloading".into());
        return u;
    }
    if low.starts_with(":: running post-transaction hooks") {
        u.stage = Some("hooks");
        u.detail = Some("Finishing up".into());
        return u;
    }
    if let Some((a, b)) = counter(l) {
        // "(1/3) checking keys in keyring  [####] 100%", "(2/3) installing firefox  [###] 50%"
        let what = l.split_once(')').map(|(_, w)| w).unwrap_or("").trim();
        let what = what.split("  ").next().unwrap_or(what).trim();
        let stage = if what.starts_with("installing") || what.starts_with("upgrading") || what.starts_with("reinstalling") || what.starts_with("downgrading") {
            "install"
        } else if what.starts_with("removing") {
            "remove"
        } else if what.contains("keys") || what.contains("integrity") || what.contains("loading package") || what.contains("conflicts") || what.contains("disk space") {
            "check"
        } else if what.contains("hook") || what.starts_with("arming") || what.starts_with("updating") || what.starts_with("reloading") || what.starts_with("creating") {
            "hooks"
        } else {
            "install"
        };
        // overall position in the list, nudged by this item's own percent
        let own = trailing_percent(l).unwrap_or(0.0) / 100.0;
        u.stage = Some(stage);
        u.percent = Some(((a - 1.0 + own) / b * 100.0).clamp(0.0, 100.0));
        u.detail = Some(capital(what));
        // "installing firefox" → this package, at its own percent
        if stage == "install" || stage == "remove" {
            if let Some(name) = what.split_whitespace().nth(1) {
                u.item = Some((name.to_string(), trailing_percent(l)));
            }
        }
        return u;
    }
    // download lines: " firefox-146.0.1-1-x86_64   68.2 MiB  12.3 MiB/s 00:05 [###---]  42%"
    if let Some(p) = trailing_percent(l) {
        let speed = l.split_whitespace().collect::<Vec<_>>().windows(2).find(|w| w[1].ends_with("/s")).map(|w| format!("{} {}", w[0], w[1]));
        if speed.is_some() || l.contains("MiB") || l.contains("KiB") {
            u.stage = Some("download");
            u.speed = speed;
            let name = l.split_whitespace().next().unwrap_or("");
            if name == "Total" {
                // the overall figure (pacman prints it when there's more than one file)
                u.percent = Some(p);
                u.detail = Some("All downloads".into());
            } else {
                // one file of several downloading at once: its own row, not the job's percent
                u.item = Some((pkg_name(name), Some(p)));
            }
            return u;
        }
    }
    // anything else worth showing (skip noise)
    if !low.starts_with("warning: ") || low.contains("error") {
        u.detail = Some(l.trim().chars().take(160).collect());
    }
    u
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// A question the program is waiting on.
#[derive(Debug, PartialEq)]
pub enum Ask {
    /// pacman's "go ahead?": asked with what it's about to do (see `proceed`).
    Proceed,
    YesNo { question: String, default_yes: bool },
    /// Pick one ("Enter a number (default=1):"), with the choices printed above.
    Choice { question: String, options: Vec<String>, default: usize },
    /// Something else that wants typing.
    Text { question: String },
}

/// The prompt line (no newline yet), with the lines before it for context.
pub fn ask(prompt: &str, before: &[String]) -> Option<Ask> {
    let p = prompt.trim();
    let low = p.to_lowercase();
    if p.is_empty() {
        return None;
    }
    if p.ends_with("[Y/n]") || p.ends_with("[y/N]") || p.ends_with("[Y/n]:") || p.ends_with("[y/N]:") {
        if low.contains("proceed with installation") || low.contains("do you want to remove these packages") || low.contains("proceed with download") || low.contains("proceed with install") {
            return Some(Ask::Proceed);
        }
        let q = p.trim_start_matches(":: ").trim_end_matches(':').trim_end_matches("[Y/n]").trim_end_matches("[y/N]").trim();
        return Some(Ask::YesNo { question: q.to_string(), default_yes: p.contains("[Y/n]") });
    }
    if low.starts_with("enter a number") {
        let default = p.split("default=").nth(1).and_then(|s| s.trim_end_matches([')', ':']).trim().parse::<usize>().ok()).unwrap_or(1);
        // "   1) jdk-openjdk  2) jre-openjdk  3) …" (maybe over several lines, with
        // ":: Repository extra" headers between)
        let mut options = vec![];
        let mut question = "Choose one".to_string();
        for l in before.iter().rev().take(12).collect::<Vec<_>>().into_iter().rev() {
            if let Some(rest) = l.trim().strip_prefix(":: There are ") {
                question = format!("Which one? {}", rest.trim_end_matches(':'));
            }
            let parts: Vec<&str> = l.split_whitespace().collect();
            let mut i = 0;
            while i < parts.len() {
                if let Some(n) = parts[i].strip_suffix(')').and_then(|n| n.parse::<usize>().ok()) {
                    if n == options.len() + 1 {
                        if let Some(name) = parts.get(i + 1) {
                            options.push(name.to_string());
                            i += 2;
                            continue;
                        }
                    }
                }
                i += 1;
            }
        }
        if !options.is_empty() {
            return Some(Ask::Choice { question, options, default });
        }
        return Some(Ask::Text { question: p.to_string() });
    }
    if p.ends_with(':') || p.ends_with('?') || p.ends_with('>') {
        let ctx = before.iter().rev().find(|l| !l.trim().is_empty()).map(|l| format!("{} ", l.trim())).unwrap_or_default();
        return Some(Ask::Text { question: format!("{ctx}{p}").trim().to_string() });
    }
    None
}

/// pacman's "go ahead?" in words, from the summary it printed above it: the question, and the
/// word for yes. "Install 10 packages? enchant, woff2 and 8 more. 38.64 MiB to download."
pub fn proceed(prompt: &str, before: &[String]) -> (String, &'static str) {
    let low = prompt.to_lowercase();
    let (verb, yes) = if low.contains("remove") {
        ("Uninstall", "Uninstall")
    } else if low.contains("download") && !low.contains("install") {
        ("Download", "Download")
    } else {
        ("Install", "Install")
    };
    // "Packages (10) enchant-2.8.21-1  woff2-1.0.3-1", over as many lines as it takes
    let mut names: Vec<&str> = vec![];
    let mut total = 0;
    if let Some(at) = before.iter().rposition(|l| l.starts_with("Packages (") || l.starts_with("Package (")) {
        total = before[at].split(['(', ')']).nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
        if before[at].starts_with("Packages (") {
            let first = before[at].split_once(')').map_or("", |(_, r)| r);
            for l in std::iter::once(first).chain(before[at + 1..].iter().map(String::as_str).take_while(|l| !l.trim().is_empty())) {
                // name-version-release
                names.extend(l.split_whitespace().filter_map(|w| w.rsplitn(3, '-').nth(2)));
            }
        }
    }
    let size = |label: &str| before.iter().rev().take(8).find_map(|l| l.strip_prefix(label)).map(|v| v.trim().to_string());
    let mut q = match (names.as_slice(), total) {
        ([one], _) => format!("{verb} {one}?"),
        (_, 0) => return (prompt.trim().trim_start_matches(":: ").trim_end_matches("[Y/n]").trim().to_string(), yes),
        ([], n) => format!("{verb} {n} packages?"),
        (many, n) => {
            let show = if many.len() <= 7 { many.len() } else { 6 };
            let more = n.max(many.len()) - show;
            format!("{verb} {n} packages? {}{}.", many[..show].join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
        }
    };
    if let Some(v) = size("Total Download Size:") {
        q += &format!(" {v} to download.");
    }
    if let Some(v) = size("Total Removed Size:") {
        q += &format!(" Frees {v}.");
    }
    (q, yes)
}

/// The most useful error line in a log.
pub fn error_of(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.iter().rev().find(|l| l.starts_with("error:") || l.starts_with("==> ERROR:") || l.starts_with(" -> ") && l.contains("rror")).map(|l| l.trim_start_matches("error:").trim_start_matches("==> ERROR:").trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_colour() {
        assert_eq!(strip("\x1b[1;32m==>\x1b[0m Making package: foo"), "==> Making package: foo");
    }

    #[test]
    fn stages() {
        let d = line(" firefox-146.0.1-1-x86_64   68.2 MiB  12.3 MiB/s 00:05 [######-----------]  42%");
        assert_eq!(d.stage, Some("download"));
        assert_eq!(d.percent, None);
        assert_eq!(d.item, Some(("firefox".into(), Some(42.0))));
        assert_eq!(d.speed.as_deref(), Some("12.3 MiB/s"));
        let t = line(" Total (  3/10)        120.5 MiB  12.3 MiB/s 00:05 [######-----------]  37%");
        assert_eq!((t.stage, t.percent, t.item), (Some("download"), Some(37.0), None));
        assert_eq!(pkg_name("libayatana-appindicator-0.6.1-1-x86_64"), "libayatana-appindicator");
        let i = line("(2/4) installing obs-studio                        [##########---------]  50%");
        assert_eq!(i.stage, Some("install"));
        assert_eq!(i.percent, Some(37.5));
        assert_eq!(i.detail.as_deref(), Some("Installing obs-studio"));
        assert_eq!(i.item, Some(("obs-studio".into(), Some(50.0))));
        assert_eq!(line("(1/1) checking keys in keyring   [####] 100%").stage, Some("check"));
        assert_eq!(line("(1/1) removing btop   [####] 100%").stage, Some("remove"));
        assert_eq!(line("==> Making package: yay-bin 13.1.0-1").stage, Some("build"));
        assert_eq!(line("==> Making package: yay-bin 13.1.0-1").item, Some(("yay-bin".into(), None)));
        let n = line("[ 42/300] Building CXX object foo.o");
        assert_eq!(n.stage, Some("build"));
        assert_eq!(n.percent, Some(14.0));
        assert_eq!(line(":: Running post-transaction hooks...").stage, Some("hooks"));
        assert_eq!(line(":: Synchronizing package databases...").stage, Some("sync"));
        let g = line("Receiving objects:  22% (27362/120770), 887.22 MiB | 1.78 MiB/s");
        assert_eq!((g.stage, g.percent, g.speed.as_deref()), (Some("source"), Some(22.0), Some("1.78 MiB/s")));
        assert_eq!(g.detail.as_deref(), Some("Getting the source code · 887.22 MiB so far"));
        assert_eq!(line("Resolving deltas:  45% (12000/26000)").percent, Some(45.0));
        // yay's "==>" lines carry ESC ( B (a character-set switch)
        assert_eq!(strip("\x1b(B==>\x1b(B Retrieving sources...\x1b(B"), "==> Retrieving sources...");
        assert_eq!(line(&strip("\x1b[1m\x1b[32m==>\x1b(B\x1b[m\x1b[1m Retrieving sources...\x1b(B\x1b[m")).stage, Some("build"));
    }

    #[test]
    fn questions() {
        assert_eq!(ask(":: Proceed with installation? [Y/n]", &[]), Some(Ask::Proceed));
        assert_eq!(ask(":: Do you want to remove these packages? [Y/n]", &[]), Some(Ask::Proceed));
        assert_eq!(ask(":: Import PGP key 1234, \"Someone\"? [Y/n]", &[]), Some(Ask::YesNo { question: "Import PGP key 1234, \"Someone\"?".into(), default_yes: true }));
        let before = vec![":: There are 3 providers available for java-runtime:".to_string(), ":: Repository extra".to_string(), "   1) jdk-openjdk  2) jdk17-openjdk  3) jre-openjdk".to_string(), "".to_string()];
        match ask("Enter a number (default=1): ", &before) {
            Some(Ask::Choice { options, default, question }) => {
                assert_eq!(options, vec!["jdk-openjdk", "jdk17-openjdk", "jre-openjdk"]);
                assert_eq!(default, 1);
                assert!(question.contains("java-runtime"));
            }
            other => panic!("{other:?}"),
        }
        assert!(ask("downloading...", &[]).is_none());
        assert_eq!(error_of("foo\nerror: target not found: nope\n"), Some("target not found: nope".into()));
    }

    #[test]
    fn go_ahead_says_what_it_does() {
        let v = |t: &str| t.lines().map(String::from).collect::<Vec<_>>();
        let b = v("looking for conflicting packages...\n\nPackages (10) enchant-2.8.21-1  harfbuzz-icu-15.2.0-1  hyphen-2.8.10-1  libavif-1.4.2-1  libmanette-0.2.13-2  libyuv-r2921+644251f25-1  woff2-1.0.3-1\n              xdg-dbus-proxy-0.1.9-1  libayatana-appindicator-0.6.1-1  webkit2gtk-4.1-2.54.4-1\n\nTotal Download Size:    38.64 MiB\nTotal Installed Size:  140.88 MiB\n");
        assert_eq!(proceed(":: Proceed with installation? [Y/n]", &b), ("Install 10 packages? enchant, harfbuzz-icu, hyphen, libavif, libmanette, libyuv and 4 more. 38.64 MiB to download.".into(), "Install"));
        let b = v("Packages (1) prism-download-manager-bin-1.3.2-1\n\nTotal Installed Size:  46.72 MiB\n");
        assert_eq!(proceed(":: Proceed with installation? [Y/n]", &b).0, "Install prism-download-manager-bin?");
        let b = v("Packages (2) foo-1:2.0-1  bar-1-3\n\nTotal Removed Size:  42.17 MiB\n");
        assert_eq!(proceed(":: Do you want to remove these packages? [Y/n]", &b), ("Uninstall 2 packages? foo, bar. Frees 42.17 MiB.".into(), "Uninstall"));
        // nothing to go by: pacman's own words
        assert_eq!(proceed(":: Proceed with installation? [Y/n]", &[]).0, "Proceed with installation?");
    }
}
