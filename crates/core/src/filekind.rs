//! What kind of file something is, from its extension: shared by LocalSend (which sorts what
//! it receives) and sessions (which sort what you download during a class).

use std::path::Path;

pub const PICTURES: &[&str] =
    &["jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "bmp", "tif", "tiff", "svg", "ico", "raw", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "jxl"];
pub const VIDEOS: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "3gp", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts"];
pub const MUSIC: &[&str] = &["mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "wma", "alac", "aiff", "mid", "midi", "amr", "aif", "m4b", "mka", "oga", "weba", "ape", "wv", "tta", "tak", "mpc", "mp2", "ac3", "dts", "dsf", "dff", "au", "caf", "spx"];
pub const DOCUMENTS: &[&str] =
    &["pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "epub", "mobi", "json", "xml", "html", "htm", "tex", "log", "vcf", "ics"];
pub const ARCHIVES: &[&str] = &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "iso"];
pub const APPS: &[&str] = &["apk", "apks", "xapk", "aab", "appimage", "deb", "rpm", "exe", "msi", "flatpakref"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Video,
    Music,
    Document,
    Archive,
    App,
}

pub fn ext(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The kind, from the extension (None: anything else).
pub fn of(name: &str) -> Option<Kind> {
    let e = ext(name);
    [(PICTURES, Kind::Picture), (VIDEOS, Kind::Video), (MUSIC, Kind::Music), (DOCUMENTS, Kind::Document), (ARCHIVES, Kind::Archive), (APPS, Kind::App)]
        .into_iter()
        .find(|(list, _)| list.contains(&e.as_str()))
        .map(|(_, k)| k)
}
