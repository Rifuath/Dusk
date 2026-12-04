//! Where a received file goes: `~/Downloads/<Pictures|Videos|Music|Documents|Archives|Apps|Other>`,
//! with " (1)", " (2)" … added when the name is taken.

use std::path::{Path, PathBuf};

const PICTURES: &[&str] =
    &["jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "bmp", "tif", "tiff", "svg", "ico", "raw", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "jxl"];
const VIDEOS: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "3gp", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts"];
const MUSIC: &[&str] = &["mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "wma", "alac", "aiff", "mid", "midi", "amr"];
const DOCUMENTS: &[&str] =
    &["pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "epub", "mobi", "json", "xml", "html", "htm", "tex", "log", "vcf", "ics"];
const ARCHIVES: &[&str] = &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "iso"];
const APPS: &[&str] = &["apk", "apks", "xapk", "aab", "appimage", "deb", "rpm", "exe", "msi", "flatpakref"];

fn ext(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The subfolder for a file, from its extension (or, failing that, its MIME type).
pub fn category(name: &str, mime: &str) -> &'static str {
    let e = ext(name);
    let e = e.as_str();
    for (list, dir) in [(PICTURES, "Pictures"), (VIDEOS, "Videos"), (MUSIC, "Music"), (DOCUMENTS, "Documents"), (ARCHIVES, "Archives"), (APPS, "Apps")] {
        if list.contains(&e) {
            return dir;
        }
    }
    match mime.split('/').next().unwrap_or("") {
        "image" => "Pictures",
        "video" => "Videos",
        "audio" => "Music",
        "text" => "Documents",
        _ if mime == "application/pdf" => "Documents",
        _ if mime == "application/vnd.android.package-archive" => "Apps",
        _ => "Other",
    }
}

/// A MIME type for a file we send.
pub fn mime(name: &str) -> &'static str {
    match ext(name).as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" => "text/plain",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "zip" => "application/zip",
        "apk" => "application/vnd.android.package-archive",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

/// Only the file's own name: no folders, no "..", nothing hidden by a leading dot trick.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() {
        "file".into()
    } else {
        clean.chars().take(200).collect()
    }
}

/// `dir/name`, or `dir/name (1).ext`, `(2)` … when taken.
pub fn unique(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() && !part(&p).exists() {
        return p;
    }
    let path = Path::new(name);
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.into());
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists() && !part(p).exists()).unwrap_or(p)
}

/// The name a file has while it's still arriving.
pub fn part(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// Where a received file goes (the subfolder is created).
pub fn destination(root: &Path, file_name: &str, mime: &str) -> PathBuf {
    let dir = root.join(category(file_name, mime));
    let _ = std::fs::create_dir_all(&dir);
    unique(&dir, &safe_name(file_name))
}

/// "3 photos", "1 video", "2 files" — for notifications.
pub fn describe(cats: &[&str]) -> String {
    let n = cats.len();
    let first = cats.first().copied().unwrap_or("Other");
    let word = if cats.iter().all(|c| *c == first) {
        match first {
            "Pictures" => ["photo", "photos"],
            "Videos" => ["video", "videos"],
            "Music" => ["song", "songs"],
            "Documents" => ["document", "documents"],
            "Archives" => ["archive", "archives"],
            "Apps" => ["app", "apps"],
            _ => ["file", "files"],
        }
    } else {
        ["file", "files"]
    };
    format!("{n} {}", word[(n != 1) as usize])
}

/// "820 KB", "12.4 MB", "1.2 GB".
pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..=999 => format!("{bytes} B"),
        1000..=999_999 => format!("{:.0} KB", b / 1e3),
        1_000_000..=999_999_999 => format!("{:.1} MB", b / 1e6),
        _ => format!("{:.1} GB", b / 1e9),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_sorted() {
        assert_eq!(category("IMG_2041.HEIC", ""), "Pictures");
        assert_eq!(category("clip.mp4", ""), "Videos");
        assert_eq!(category("song.flac", ""), "Music");
        assert_eq!(category("report.pdf", ""), "Documents");
        assert_eq!(category("app.apk", ""), "Apps");
        assert_eq!(category("backup.zip", ""), "Archives");
        assert_eq!(category("noext", "image/png"), "Pictures");
        assert_eq!(category("thing.xyz", "application/octet-stream"), "Other");
    }

    #[test]
    fn names_are_safe_and_unique() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("DCIM/Camera/IMG_1.jpg"), "IMG_1.jpg");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        let dir = std::env::temp_dir().join(format!("dusk-send-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.jpg"), "x").unwrap();
        std::fs::write(dir.join("a (1).jpg"), "x").unwrap();
        assert_eq!(unique(&dir, "a.jpg"), dir.join("a (2).jpg"));
        assert_eq!(unique(&dir, "b.jpg"), dir.join("b.jpg"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn descriptions() {
        assert_eq!(describe(&["Pictures", "Pictures"]), "2 photos");
        assert_eq!(describe(&["Videos"]), "1 video");
        assert_eq!(describe(&["Pictures", "Music"]), "2 files");
        assert_eq!(human(300_000), "300 KB");
        assert_eq!(human(12_400_000), "12.4 MB");
    }
}
