//! Freedesktop icon themes: find an icon by name (following `Inherits=`), and load
//! PNG/SVG icons into cairo surfaces. Used by notifications and the Settings icon page.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Where icon themes live, user dirs first.
pub fn theme_dirs() -> Vec<PathBuf> {
    let home = crate::config::home();
    let mut v = vec![
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share")).join("icons"),
        home.join(".icons"),
    ];
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(|d| PathBuf::from(d).join("icons")));
    v
}

/// Directory of the theme called `name` (the one holding index.theme).
pub fn find_theme(name: &str) -> Option<PathBuf> {
    theme_dirs().into_iter().map(|d| d.join(name)).find(|d| d.join("index.theme").exists())
}

#[derive(Debug, Clone)]
pub struct ThemeInfo {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub inherits: Vec<String>,
    /// (subdir, nominal size, scalable)
    pub dirs: Vec<(String, u32, bool)>,
    pub is_cursor: bool,
    pub has_icons: bool,
}

pub fn read_theme(dir: &Path) -> Option<ThemeInfo> {
    let text = std::fs::read_to_string(dir.join("index.theme")).ok()?;
    let mut section = String::new();
    let mut name = None;
    let mut inherits = vec![];
    let mut subdirs: Vec<String> = vec![];
    let mut sizes: std::collections::HashMap<String, (u32, bool)> = Default::default();
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            section = l.trim_matches(|c| c == '[' || c == ']').to_string();
            continue;
        }
        let Some((k, v)) = l.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if section == "Icon Theme" {
            match k {
                "Name" => name = Some(v.to_string()),
                "Inherits" => inherits = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                "Directories" | "ScaledDirectories" => subdirs.extend(v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty())),
                _ => {}
            }
        } else if !section.is_empty() {
            let e = sizes.entry(section.clone()).or_insert((48, false));
            match k {
                "Size" => e.0 = v.parse().unwrap_or(48),
                "Type" => e.1 = v == "Scalable",
                _ => {}
            }
        }
    }
    let dirs: Vec<(String, u32, bool)> = subdirs.iter().map(|d| {
        let (s, sc) = sizes.get(d).copied().unwrap_or((48, false));
        (d.clone(), s, sc)
    }).collect();
    Some(ThemeInfo {
        id: dir.file_name()?.to_string_lossy().to_string(),
        name: name.unwrap_or_else(|| dir.file_name().unwrap().to_string_lossy().to_string()),
        path: dir.to_path_buf(),
        inherits,
        is_cursor: dir.join("cursors").is_dir(),
        has_icons: !dirs.is_empty(),
        dirs,
    })
}

/// All installed themes (first location wins for duplicate ids).
pub fn installed() -> Vec<ThemeInfo> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for base in theme_dirs() {
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for d in entries {
            let Some(id) = d.file_name().map(|s| s.to_string_lossy().to_string()) else { continue };
            if seen.contains(&id) {
                continue;
            }
            if let Some(t) = read_theme(&d) {
                seen.insert(id);
                out.push(t);
            }
        }
    }
    out
}

/// The icon theme GTK apps use (gtk-3.0 settings.ini), default "Adwaita".
pub fn current_theme() -> String {
    gtk_setting("gtk-icon-theme-name").unwrap_or_else(|| "Adwaita".into())
}

pub fn current_cursor() -> String {
    gtk_setting("gtk-cursor-theme-name").unwrap_or_else(|| "Adwaita".into())
}

fn gtk_setting(key: &str) -> Option<String> {
    let p = crate::config::config_dir().join("gtk-3.0/settings.ini");
    let s = std::fs::read_to_string(p).ok()?;
    s.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    })
}

/// Find `name` (e.g. "firefox", "folder") at roughly `size` px in `theme` or what it inherits.
/// Absolute paths are returned as-is if they exist.
pub fn lookup(name: &str, size: u32, theme: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') || name.starts_with("file://") {
        let p = PathBuf::from(name.trim_start_matches("file://"));
        return p.exists().then_some(p);
    }
    let mut queue = vec![theme.to_string()];
    let mut seen = HashSet::new();
    while let Some(t) = queue.first().cloned() {
        queue.remove(0);
        if !seen.insert(t.clone()) {
            continue;
        }
        if let Some(info) = find_theme(&t).and_then(|d| read_theme(&d)) {
            // best directory: scalable first, then closest size
            let mut dirs = info.dirs.clone();
            dirs.sort_by_key(|(_, s, sc)| if *sc { 0 } else { 1 + (*s as i64 - size as i64).unsigned_abs() as u32 });
            // a theme spreads over every base dir (only one holds index.theme), e.g. apps put
            // icons in ~/.local/share/icons/hicolor without an index
            let roots: Vec<PathBuf> = theme_dirs().into_iter().map(|b| b.join(&t)).filter(|r| r.is_dir()).collect();
            for (d, _, _) in &dirs {
                for root in &roots {
                    for ext in ["svg", "png"] {
                        let p = root.join(d).join(format!("{name}.{ext}"));
                        if p.exists() {
                            return Some(p);
                        }
                    }
                }
            }
            queue.extend(info.inherits.clone());
        }
        if queue.is_empty() && !seen.contains("hicolor") {
            queue.push("hicolor".into());
        }
    }
    for ext in ["svg", "png"] {
        let p = PathBuf::from(format!("/usr/share/pixmaps/{name}.{ext}"));
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Load an icon file (svg or png) into a `size`×`size` ARGB surface (in units: sharp at any size).
pub fn load(path: &Path, size: u32) -> Option<cairo::ImageSurface> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if ext == "svg" || ext == "svgz" {
        return load_svg(&std::fs::read(path).ok()?, size);
    }
    let mut f = std::fs::File::open(path).ok()?;
    let src = cairo::ImageSurface::create_from_png(&mut f).ok()?;
    let side = crate::x::px(size as f64);
    let out = crate::x::surface(cairo::Format::ARgb32, side, side);
    {
        let cr = cairo::Context::new(&out).ok()?;
        let s = (size as f64 / src.width() as f64).min(size as f64 / src.height() as f64);
        cr.scale(s, s);
        cr.set_source_surface(&src, 0.0, 0.0).ok()?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint().ok()?;
    }
    Some(out)
}

/// Draw an SVG into a `size`×`size` ARGB surface.
pub fn load_svg(data: &[u8], size: u32) -> Option<cairo::ImageSurface> {
    let size = crate::x::px(size as f64) as u32;
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).ok()?;
    let mut pm = resvg::tiny_skia::Pixmap::new(size, size)?;
    let ts = tree.size();
    let s = (size as f32 / ts.width()).min(size as f32 / ts.height());
    let tx = (size as f32 - ts.width() * s) / 2.0;
    let ty = (size as f32 - ts.height() * s) / 2.0;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_row(s, 0.0, 0.0, s, tx, ty), &mut pm.as_mut());
    let s = from_premultiplied_rgba(pm.data(), size, size)?;
    s.set_device_scale(crate::x::scale(), crate::x::scale());
    Some(s)
}

/// Draw an app's logo (a built-in SVG, in its own colours) `size` px big, centred on (cx, cy).
pub fn draw_logo(cr: &cairo::Context, svg: &'static str, cx: f64, cy: f64, size: u32) {
    thread_local! {
        static DRAWN: std::cell::RefCell<std::collections::HashMap<(*const u8, u32), Option<cairo::ImageSurface>>> = Default::default();
    }
    DRAWN.with_borrow_mut(|m| {
        let Some(s) = m.entry((svg.as_ptr(), size)).or_insert_with(|| load_svg(svg.as_bytes(), size)) else { return };
        let half = size as f64 / 2.0;
        let _ = cr.save();
        if cr.set_source_surface(&*s, (cx - half).round(), (cy - half).round()).is_ok() {
            let _ = cr.paint();
        }
        let _ = cr.restore();
    });
}

/// Premultiplied RGBA bytes (tiny-skia) → cairo ARGB32 (premultiplied BGRA in memory).
pub fn from_premultiplied_rgba(data: &[u8], w: u32, h: u32) -> Option<cairo::ImageSurface> {
    let mut s = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    let stride = s.stride() as usize;
    {
        let mut d = s.data().ok()?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let o = y * stride + x * 4;
                d[o] = data[i + 2];
                d[o + 1] = data[i + 1];
                d[o + 2] = data[i];
                d[o + 3] = data[i + 3];
            }
        }
    }
    Some(s)
}

/// Straight (non-premultiplied) RGB/RGBA rows → cairo ARGB32.
pub fn from_rgba_rows(data: &[u8], w: u32, h: u32, rowstride: usize, channels: usize) -> Option<cairo::ImageSurface> {
    let mut s = cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).ok()?;
    let stride = s.stride() as usize;
    {
        let mut d = s.data().ok()?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * rowstride + x * channels;
                if i + channels > data.len() {
                    return None;
                }
                let a = if channels == 4 { data[i + 3] as u32 } else { 255 };
                let pm = |c: u8| ((c as u32 * a + 127) / 255) as u8;
                let o = y * stride + x * 4;
                d[o] = pm(data[i + 2]);
                d[o + 1] = pm(data[i + 1]);
                d[o + 2] = pm(data[i]);
                d[o + 3] = a as u8;
            }
        }
    }
    Some(s)
}

/// Icon name from a .desktop file id ("firefox" → Icon= of firefox.desktop).
pub fn desktop_icon(desktop_id: &str) -> Option<String> {
    let id = desktop_id.trim_end_matches(".desktop");
    let home = crate::config::home();
    let mut dirs = vec![home.join(".local/share/applications")];
    dirs.extend(["/usr/local/share/applications", "/usr/share/applications"].map(PathBuf::from));
    for d in dirs {
        let p = d.join(format!("{id}.desktop"));
        if let Ok(s) = std::fs::read_to_string(&p) {
            return s.lines().find_map(|l| l.strip_prefix("Icon=").map(|v| v.trim().to_string()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_in_a_base_dir_without_index() {
        let t = std::env::temp_dir().join(format!("dusk-icons-{}", std::process::id()));
        let (user, sys) = (t.join("user"), t.join("sys"));
        std::fs::create_dir_all(sys.join("icons/hicolor")).unwrap();
        std::fs::write(sys.join("icons/hicolor/index.theme"), "[Icon Theme]\nName=Hicolor\nDirectories=48x48/apps\n\n[48x48/apps]\nSize=48\n").unwrap();
        std::fs::create_dir_all(user.join("icons/hicolor/48x48/apps")).unwrap();
        std::fs::write(user.join("icons/hicolor/48x48/apps/my.app.png"), b"").unwrap();
        std::env::set_var("XDG_DATA_HOME", &user);
        std::env::set_var("XDG_DATA_DIRS", &sys);
        let got = super::lookup("my.app", 48, "hicolor");
        std::fs::remove_dir_all(&t).ok();
        assert_eq!(got, Some(user.join("icons/hicolor/48x48/apps/my.app.png")));
    }
}
