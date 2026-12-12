//! Which app opens which kind of file: read and set the way every desktop app and `xdg-open` do
//! (the freedesktop "MIME applications" files, `~/.config/mimeapps.list` for your own choices).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// File types people think of as one thing, set together.
pub struct Kind {
    pub group: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// The types, the most usual first: an app that can open that one is offered for the kind.
    /// Several names in one string are the same type (programs don't agree on what to call it).
    pub types: &'static [&'static str],
}

const fn kind(group: &'static str, name: &'static str, desc: &'static str, types: &'static [&'static str]) -> Kind {
    Kind { group, name, desc, types }
}

const NET: &str = "Internet";
const DOCS: &str = "Documents";
const MEDIA: &str = "Pictures, video and music";
const TEXT: &str = "Text and code";
const FILES: &str = "Files and folders";

/// Every kind, in groups (kinds of one group are next to each other).
pub const KINDS: &[Kind] = &[
    kind(NET, "Web browser", "Links and web pages", &["x-scheme-handler/http", "x-scheme-handler/https", "text/html", "application/xhtml+xml"]),
    kind(NET, "Email", "Email addresses you click", &["x-scheme-handler/mailto", "message/rfc822"]),
    kind(NET, "Torrents", "Torrent files and magnet links", &["application/x-bittorrent", "x-scheme-handler/magnet"]),
    kind(DOCS, "PDF", "", &["application/pdf application/x-pdf"]),
    kind(
        DOCS,
        "Word documents",
        "DOCX, DOC, ODT, RTF",
        &[
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/msword",
            "application/vnd.ms-word.document.macroEnabled.12",
            "application/vnd.oasis.opendocument.text",
            "application/rtf text/rtf",
        ],
    ),
    kind(
        DOCS,
        "Spreadsheets",
        "XLSX, XLS, ODS, CSV",
        &[
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "application/vnd.ms-excel",
            "application/vnd.ms-excel.sheet.macroEnabled.12",
            "application/vnd.ms-excel.sheet.binary.macroEnabled.12",
            "application/vnd.oasis.opendocument.spreadsheet",
            "text/csv",
            "text/tab-separated-values",
        ],
    ),
    kind(
        DOCS,
        "Presentations",
        "PPTX, PPT, ODP",
        &[
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "application/vnd.ms-powerpoint",
            "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
            "application/vnd.oasis.opendocument.presentation",
        ],
    ),
    kind(DOCS, "E-books", "EPUB, MOBI", &["application/epub+zip", "application/x-mobipocket-ebook"]),
    kind(
        MEDIA,
        "Pictures",
        "PNG, JPEG, GIF, WebP and others",
        &["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp image/x-ms-bmp", "image/tiff", "image/avif", "image/heif image/heic", "image/jxl"],
    ),
    kind(MEDIA, "Vector drawings", "SVG", &["image/svg+xml", "image/svg+xml-compressed"]),
    kind(
        MEDIA,
        "Video",
        "MP4, MKV, WebM, MOV and others",
        &[
            "video/mp4 video/x-m4v",
            "video/x-matroska video/matroska",
            "video/webm",
            "video/quicktime",
            "video/x-msvideo video/vnd.avi video/avi",
            "video/mpeg",
            "video/ogg",
            "video/x-ms-wmv",
            "video/x-flv",
            "video/3gpp",
            "video/mp2t",
        ],
    ),
    kind(
        MEDIA,
        "Music",
        "MP3, FLAC, M4A, OGG and others",
        &[
            "audio/mpeg audio/mp3",
            "audio/flac audio/x-flac",
            "audio/mp4 audio/x-m4a",
            "audio/aac",
            "audio/ogg audio/x-vorbis+ogg",
            "audio/opus audio/x-opus+ogg",
            "audio/x-wav audio/wav audio/vnd.wave",
            "audio/x-ms-wma",
            "audio/x-aiff audio/aiff",
        ],
    ),
    kind(TEXT, "Text files", "TXT, Markdown, logs", &["text/plain", "text/markdown text/x-markdown", "text/x-log"]),
    kind(
        TEXT,
        "Source code",
        "C, Python, Rust, scripts, JSON and others",
        &[
            "text/x-csrc text/x-c",
            "text/x-chdr",
            "text/x-c++src text/x-c++",
            "text/x-c++hdr",
            "text/rust",
            "text/x-python text/x-script.python",
            "text/x-java",
            "text/x-go",
            "text/x-lua",
            "text/css",
            "text/javascript application/javascript",
            "text/x-makefile",
            "text/x-tex",
            "application/x-shellscript text/x-shellscript",
            "application/json",
            "application/toml",
            "application/yaml application/x-yaml",
            "application/xml text/xml",
        ],
    ),
    kind(FILES, "Folders", "Opened from other apps", &["inode/directory"]),
    kind(
        FILES,
        "Archives",
        "ZIP, 7z, RAR, TAR and others",
        &[
            "application/zip application/x-zip-compressed",
            "application/x-7z-compressed",
            "application/vnd.rar application/x-rar",
            "application/x-tar",
            "application/gzip application/x-gzip",
            "application/x-compressed-tar",
            "application/x-bzip2 application/x-bzip",
            "application/x-bzip2-compressed-tar application/x-bzip-compressed-tar",
            "application/x-xz",
            "application/x-xz-compressed-tar",
            "application/zstd",
            "application/x-zstd-compressed-tar",
        ],
    ),
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct App {
    /// "firefox.desktop"
    pub id: String,
    pub name: String,
    pub icon: String,
    types: Vec<String>,
    /// It's in app menus (helpers like "kitty URL Launcher" aren't).
    pub shown: bool,
    pub terminal: bool,
    /// It can be given a file or a link.
    pub takes_files: bool,
}

impl App {
    /// It says it can open `ty`.
    fn claims(&self, ty: &str) -> bool {
        self.types.iter().any(|t| t == ty || t.strip_suffix('*').is_some_and(|p| p.ends_with('/') && ty.starts_with(p)))
    }

    /// It can open this entry of [`Kind::types`], under any of its names. All text and code is
    /// plain text too.
    fn opens(&self, k: &Kind, names: &str) -> bool {
        names.split(' ').any(|t| self.claims(t)) || (k.group == TEXT && self.claims("text/plain"))
    }

    /// It's a natural choice for the kind.
    pub fn suits(&self, k: &Kind) -> bool {
        self.opens(k, k.types[0])
    }
}

/// Where the files are (most important first).
#[derive(Debug, Clone)]
struct Dirs {
    /// `~/.config`, then the system's.
    config: Vec<PathBuf>,
    /// `…/applications`
    apps: Vec<PathBuf>,
    /// Names of the running desktop, lower case ("i3").
    desktops: Vec<String>,
}

impl Dirs {
    fn real() -> Dirs {
        let list = |var: &str, default: &str| -> Vec<PathBuf> {
            let s = std::env::var(var).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| default.into());
            s.split(':').filter(|s| !s.is_empty()).map(PathBuf::from).collect()
        };
        let mut config = vec![crate::config::config_dir()];
        config.extend(list("XDG_CONFIG_DIRS", "/etc/xdg"));
        let mut data = vec![std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::config::home().join(".local/share"))];
        data.extend(list("XDG_DATA_DIRS", "/usr/local/share:/usr/share"));
        let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        Dirs {
            config,
            apps: data.into_iter().map(|d| d.join("applications")).collect(),
            desktops: desktops.split(':').filter(|s| !s.is_empty()).map(|s| s.to_lowercase()).collect(),
        }
    }

    /// The files with choices in `dir`: the desktop's own first, then the general one.
    fn lists(&self, dir: &Path) -> Vec<PathBuf> {
        self.desktops.iter().map(|d| format!("{d}-mimeapps.list")).chain(["mimeapps.list".to_string()]).map(|f| dir.join(f)).collect()
    }
}

/// The installed apps and what opens what, as of now.
pub struct Handlers {
    dirs: Dirs,
    /// By name.
    pub apps: Vec<App>,
    /// Chosen apps (yours and the system's), per type.
    chosen: HashMap<String, String>,
    /// Types you chose an app for yourself.
    own: HashSet<String>,
    /// What's used for the rest: the first app registered for the type.
    registered: HashMap<String, String>,
}

impl Handlers {
    pub fn load() -> Handlers {
        Handlers::load_from(Dirs::real())
    }

    fn load_from(dirs: Dirs) -> Handlers {
        let mut apps = read_apps(&dirs);
        apps.sort_by_key(|a| a.name.to_lowercase());
        let known: HashSet<&str> = apps.iter().map(|a| a.id.as_str()).collect();
        let first = |v: &str| v.split(';').map(str::trim).find(|id| known.contains(id)).map(str::to_string);
        let (mut chosen, mut own, mut registered) = (HashMap::new(), HashSet::new(), HashMap::new());
        for (i, d) in dirs.config.iter().chain(&dirs.apps).enumerate() {
            for f in dirs.lists(d) {
                let Ok(text) = std::fs::read_to_string(f) else { continue };
                for (ty, v) in entries(&text, DEFAULTS) {
                    let Some(id) = first(v) else { continue };
                    if i == 0 {
                        own.insert(ty.to_string());
                    }
                    chosen.entry(ty.to_string()).or_insert(id);
                }
            }
        }
        for d in &dirs.apps {
            let Ok(text) = std::fs::read_to_string(d.join("mimeinfo.cache")) else { continue };
            for (ty, v) in entries(&text, "[MIME Cache]") {
                if let Some(id) = first(v) {
                    registered.entry(ty.to_string()).or_insert(id);
                }
            }
        }
        Handlers { dirs, apps, chosen, own, registered }
    }

    fn app(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// What opens `ty` now.
    fn opens_with(&self, ty: &str) -> Option<&App> {
        let id = self.chosen.get(ty).or_else(|| self.registered.get(ty));
        match id {
            Some(id) => self.app(id),
            None if ty.starts_with("text/") && ty != "text/plain" => self.opens_with("text/plain"),
            None => None,
        }
    }

    /// What opens the kind (its most usual type).
    pub fn current(&self, k: &Kind) -> Option<&App> {
        k.types[0].split(' ').find_map(|t| self.opens_with(t))
    }

    /// Other apps that some types of the kind open in.
    pub fn strays(&self, k: &Kind) -> Vec<&App> {
        let main = self.current(k).map(|a| &a.id);
        let mut out: Vec<&App> = vec![];
        for names in k.types {
            if let Some(a) = names.split(' ').find_map(|t| self.opens_with(t)) {
                if Some(&a.id) != main && !out.contains(&a) {
                    out.push(a);
                }
            }
        }
        out
    }

    /// You chose the app for this kind (it isn't just what the system came up with).
    pub fn is_own(&self, k: &Kind) -> bool {
        k.types[0].split(' ').any(|t| self.own.contains(t))
    }

    /// Open the kind with app `id` from now on; None: leave it to the system again. Types the
    /// app can't open stay with what they had, unless it says it opens none of this (then you
    /// know better).
    pub fn choose(&mut self, k: &Kind, id: Option<&str>) -> Result<(), String> {
        let app = match id {
            Some(id) => Some(self.app(id).ok_or("that app isn't installed any more")?),
            None => None,
        };
        let suits = app.is_some_and(|a| a.suits(k));
        let types: Vec<&str> = k.types.iter().filter(|n| !suits || app.is_some_and(|a| a.opens(k, n))).flat_map(|n| n.split(' ')).collect();
        let files = self.dirs.lists(&self.dirs.config[0]);
        let (main, special) = files.split_last().expect("there's always mimeapps.list");
        // your choices go in the general file, so they mustn't be overruled by the desktop's own
        for f in special.iter().filter(|f| f.exists()) {
            edit(f, |t| types.iter().fold(t, |t, ty| update(&t, DEFAULTS, ty, |_| vec![])))?;
        }
        edit(main, |mut text| {
            for ty in &types {
                text = update(&text, DEFAULTS, ty, |_| app.map(|a| a.id.clone()).into_iter().collect());
                let Some(a) = app else { continue };
                text = update(&text, "[Removed Associations]", ty, |v| v.into_iter().filter(|x| *x != a.id).collect());
                if !a.claims(ty) {
                    text = update(&text, "[Added Associations]", ty, |mut v| {
                        if !v.contains(&a.id) {
                            v.insert(0, a.id.clone());
                        }
                        v
                    });
                }
            }
            text
        })?;
        *self = Handlers::load_from(self.dirs.clone());
        Ok(())
    }
}

const DEFAULTS: &str = "[Default Applications]";

/// `key=value` lines of a section.
fn entries<'a>(text: &'a str, section: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    let mut inside = false;
    text.lines().filter_map(move |l| {
        let l = l.trim();
        if l.starts_with('[') {
            inside = l == section;
            return None;
        }
        if !inside || l.starts_with('#') {
            return None;
        }
        l.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
    })
}

/// `text` with the list of `key` in `section` changed by `f` (empty: the line goes). Everything
/// else stays as it is.
fn update(text: &str, section: &str, key: &str, f: impl FnOnce(Vec<String>) -> Vec<String>) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let is_key = |l: &str| l.split_once('=').is_some_and(|(k, _)| k.trim() == key);
    let start = lines.iter().position(|l| l.trim() == section);
    let range = start.map(|s| {
        let end = lines[s + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |n| s + 1 + n);
        s + 1..end
    });
    let at = range.clone().and_then(|mut r| r.find(|&i| is_key(&lines[i])));
    let old = at.and_then(|i| lines[i].split_once('=')).map(|(_, v)| v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect());
    let new = f(old.unwrap_or_default());
    let line = (!new.is_empty()).then(|| format!("{key}={};", new.join(";")));
    match (at, range, line) {
        (Some(i), _, Some(l)) => lines[i] = l,
        (Some(i), _, None) => {
            lines.remove(i);
        }
        (None, Some(mut r), Some(l)) => {
            while r.end > r.start && lines[r.end - 1].trim().is_empty() {
                r.end -= 1;
            }
            lines.insert(r.end, l);
        }
        (None, None, Some(l)) => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.extend([section.to_string(), l]);
        }
        (None, _, None) => return text.to_string(),
    }
    lines.join("\n") + "\n"
}

/// Change a file in one step (a half-written one is never seen; a link stays a link).
fn edit(path: &Path, f: impl FnOnce(String) -> String) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let old = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(err(e)),
    };
    let new = f(old.clone());
    if new == old {
        return Ok(());
    }
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(d) = real.parent() {
        std::fs::create_dir_all(d).map_err(err)?;
    }
    let tmp = real.with_extension(format!("list.{}", std::process::id()));
    std::fs::write(&tmp, new).and_then(|_| std::fs::rename(&tmp, &real)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(e)
    })
}

fn read_apps(dirs: &Dirs) -> Vec<App> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for dir in &dirs.apps {
        let mut files = vec![];
        desktop_files(dir, "", 0, &mut files);
        for (id, path) in files {
            // earlier folders (yours) win, also when they hide the app
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else { continue };
            out.extend(parse_app(&id, &text, &dirs.desktops));
        }
    }
    out
}

/// The .desktop files under `dir` with their ids (`kde/okular.desktop` is `kde-okular.desktop`).
fn desktop_files(dir: &Path, prefix: &str, depth: u32, out: &mut Vec<(String, PathBuf)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, name) = (e.path(), e.file_name().to_string_lossy().to_string());
        if name.ends_with(".desktop") {
            out.push((format!("{prefix}{name}"), path));
        } else if depth < 3 && path.is_dir() {
            desktop_files(&path, &format!("{prefix}{name}-"), depth + 1, out);
        }
    }
}

/// None: not an app, deleted, or its program isn't there.
fn parse_app(id: &str, text: &str, desktops: &[String]) -> Option<App> {
    let keys: HashMap<&str, &str> = entries(text, "[Desktop Entry]").collect();
    let get = |k: &str| keys.get(k).copied().unwrap_or("");
    if get("Type") != "Application" || get("Hidden") == "true" || get("Name").is_empty() || get("Exec").is_empty() {
        return None;
    }
    let program = get("TryExec");
    let found = |p: &str| if p.starts_with('/') { Path::new(p).exists() } else { std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| d.join(p).exists()) };
    if !program.is_empty() && !found(program) {
        return None;
    }
    let here = |k: &str| get(k).split(';').any(|d| desktops.contains(&d.to_lowercase()));
    let exec = get("Exec");
    Some(App {
        id: id.to_string(),
        name: get("Name").to_string(),
        icon: get("Icon").to_string(),
        types: get("MimeType").split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
        shown: get("NoDisplay") != "true" && !here("NotShowIn") && (get("OnlyShowIn").is_empty() || here("OnlyShowIn")),
        terminal: get("Terminal") == "true",
        takes_files: ["%f", "%F", "%u", "%U"].iter().any(|c| exec.contains(c)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(name: &str) -> &'static Kind {
        KINDS.iter().find(|k| k.name == name).unwrap()
    }

    /// A pretend home and system in a temp folder.
    fn world(name: &str) -> (PathBuf, Dirs) {
        let root = std::env::temp_dir().join(format!("dusk-mime-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (conf, apps) = (root.join("config"), root.join("apps"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(apps.join("kde")).unwrap();
        let app = |f: &str, name: &str, types: &str, more: &str| {
            std::fs::write(apps.join(f), format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x %U\nMimeType={types}\n{more}\n[Desktop Action new]\nName=Other\n")).unwrap();
        };
        app("view.desktop", "View", "image/png;image/jpeg;", "");
        app("draw.desktop", "Draw", "image/png;image/jpeg;image/avif;", "");
        app("edit.desktop", "Edit", "text/plain;", "Terminal=true");
        app("helper.desktop", "Helper", "image/*;", "NoDisplay=true");
        app("gone.desktop", "Gone", "image/png;", "TryExec=/nonexistent/gone");
        app("kde/ark.desktop", "Ark", "", "");
        std::fs::write(apps.join("mimeinfo.cache"), "[MIME Cache]\nimage/png=gone.desktop;draw.desktop;view.desktop;\nimage/jpeg=draw.desktop;\nimage/avif=draw.desktop;\ntext/plain=edit.desktop;\n").unwrap();
        (root, Dirs { config: vec![conf], apps: vec![apps], desktops: vec!["i3".into()] })
    }

    #[test]
    fn choose_and_take_back() {
        let (root, dirs) = world("choose");
        let list = dirs.config[0].join("mimeapps.list");
        std::fs::write(&list, "# mine\n[Default Applications]\nx-scheme-handler/claude-cli=c.desktop\n\n[Added Associations]\nimage/png=view.desktop;\n").unwrap();
        std::fs::write(dirs.config[0].join("i3-mimeapps.list"), "[Default Applications]\nimage/png=draw.desktop\n").unwrap();
        let before = std::fs::read_to_string(&list).unwrap();
        let mut h = Handlers::load_from(dirs.clone());
        let pics = k("Pictures");
        assert_eq!(h.current(pics).unwrap().name, "Draw");
        h.choose(pics, Some("view.desktop")).unwrap();
        assert_eq!(h.current(pics).unwrap().name, "View", "also over the desktop's own file");
        assert!(h.is_own(pics));
        // View can't open AVIF, so that stays where it was
        assert_eq!(h.strays(pics).iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Draw"]);
        let text = std::fs::read_to_string(&list).unwrap();
        assert!(text.starts_with("# mine\n[Default Applications]\nx-scheme-handler/claude-cli=c.desktop\nimage/png=view.desktop;\n"), "{text}");
        assert!(!text.contains("avif"));
        h.choose(pics, None).unwrap();
        assert!(!h.is_own(pics));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), before, "and the file is as it was");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_app_that_says_nothing_gets_it_all() {
        let (root, dirs) = world("other");
        let mut h = Handlers::load_from(dirs.clone());
        let zips = k("Archives");
        assert!(h.current(zips).is_none());
        h.choose(zips, Some("kde-ark.desktop")).unwrap();
        assert_eq!(h.current(zips).unwrap().name, "Ark");
        assert!(h.strays(zips).is_empty());
        let text = std::fs::read_to_string(dirs.config[0].join("mimeapps.list")).unwrap();
        assert!(entries(&text, "[Added Associations]").any(|e| e == ("application/zstd", "kde-ark.desktop;")), "{text}");
        assert!(h.choose(zips, Some("nope.desktop")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn who_is_offered() {
        let (root, dirs) = world("offer");
        let h = Handlers::load_from(dirs);
        let names = |kind: &str| h.apps.iter().filter(|a| a.shown && a.suits(k(kind))).map(|a| a.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("Pictures"), ["Draw", "View"], "not the helper, nor the app that's gone");
        assert_eq!(names("Source code"), ["Edit"], "code is text");
        assert!(names("PDF").is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn kinds_are_tidy() {
        let mut groups: Vec<&str> = KINDS.iter().map(|k| k.group).collect();
        groups.dedup();
        assert_eq!(groups.len(), 5, "each group's kinds are together");
        let mut seen = HashSet::new();
        for ty in KINDS.iter().flat_map(|k| k.types).flat_map(|n| n.split(' ')) {
            assert!(ty.contains('/') && seen.insert(ty), "{ty} is in two kinds");
        }
    }

    /// The same answers as xdg-mime, on this computer: DUSK_MIME=1 cargo test -p dusk-core like_xdg
    #[test]
    fn like_xdg_mime() {
        if std::env::var("DUSK_MIME").is_err() {
            return;
        }
        let h = Handlers::load();
        for ty in KINDS.iter().flat_map(|k| k.types).flat_map(|n| n.split(' ')) {
            let out = std::process::Command::new("xdg-mime").args(["query", "default", ty]).output().unwrap();
            let theirs = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let ours = h.opens_with(ty).map(|a| a.id.clone()).unwrap_or_default();
            println!("{} {ty}: {ours} / {theirs}", if ours == theirs { "  " } else { "!!" });
        }
    }
}
