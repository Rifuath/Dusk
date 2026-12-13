//! What the player shows of a track: its cover, and how loud it is from start to end (the wave you
//! click to go somewhere). ffmpeg, which mpv needs anyway, reads both out of the file, in the
//! background. Without them there's an icon and a plain bar.

use crate::library;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Weak};

/// The cover's side, in px.
pub const COVER: u16 = 200;
/// How many bars the wave has.
pub const BARS: usize = 84;

/// Samples a second of the wave: plenty to see how loud it is.
const RATE: usize = 2000;

enum Found {
    Cover(Vec<u8>),
    Wave(Vec<u8>),
}

#[derive(Default)]
pub struct Art {
    of: String,
    pub cover: Option<cairo::ImageSurface>,
    /// `BARS` heights, 0 to 255; empty when it isn't known (yet).
    pub wave: Vec<u8>,
    rx: Option<Receiver<Found>>,
    /// Dropped with this: nobody wants the rest any more.
    _wanted: Arc<()>,
}

impl Art {
    /// Show what's known of the track at `path`. True: there's something new to draw.
    pub fn follow(&mut self, path: &str) -> bool {
        if self.of != path {
            let (tx, rx) = channel();
            let wanted = Arc::new(());
            // (radio and web pages have no file to read)
            let file = (!path.is_empty() && !path.contains("://")).then(|| PathBuf::from(path));
            if let Some(f) = file {
                let w = Arc::downgrade(&wanted);
                std::thread::spawn(move || {
                    if let Some(png) = cover(&f, &w) {
                        let _ = tx.send(Found::Cover(png));
                    }
                    if let Some(v) = wave(&f, &w) {
                        let _ = tx.send(Found::Wave(v));
                    }
                });
            }
            *self = Art { of: path.into(), rx: Some(rx), _wanted: wanted, ..Art::default() };
            return true;
        }
        let mut new = false;
        while let Some(f) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match f {
                Found::Cover(png) => self.cover = cairo::ImageSurface::create_from_png(&mut &png[..]).ok(),
                Found::Wave(v) => self.wave = v,
            }
            new = true;
        }
        new
    }
}

/// Run ffmpeg on a file and hand over what it writes, until it's done or not wanted any more.
fn ffmpeg(before: &[&str], file: &Path, after: &[&str], wanted: &Weak<()>, mut each: impl FnMut(&[u8])) -> Option<()> {
    // (`file:`, so a name with a colon in it isn't taken for an address)
    let mut input = std::ffi::OsString::from("file:");
    input.push(file);
    let mut c = Command::new("nice");
    c.args(["ffmpeg", "-nostdin", "-v", "error"]).args(before).arg("-i").arg(input).args(after).arg("-");
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let mut buf = vec![0; 64 * 1024];
    while wanted.strong_count() > 0 {
        match out.read(&mut buf) {
            Ok(n) if n > 0 => each(&buf[..n]),
            _ => return child.wait().ok()?.success().then_some(()),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// The picture in the file (of a video, one a few seconds in), or the one lying next to it. As a PNG.
fn cover(file: &Path, wanted: &Weak<()>) -> Option<Vec<u8>> {
    let square = format!("scale={COVER}:{COVER}:force_original_aspect_ratio=increase,crop={COVER}:{COVER}");
    let read = |f: &Path, before: &[&str]| {
        let mut png = vec![];
        ffmpeg(before, f, &["-map", "0:v:0", "-frames:v", "1", "-vf", &square, "-c:v", "png", "-f", "image2pipe"], wanted, |b| png.extend_from_slice(b))?;
        (!png.is_empty()).then_some(png)
    };
    read(file, if library::is_video(file) { &["-ss", "5"] } else { &[] }).or_else(|| {
        let names = ["cover.jpg", "cover.png", "folder.jpg", "folder.png", "front.jpg"];
        let beside = std::fs::read_dir(file.parent()?).ok()?.flatten().find(|e| names.contains(&e.file_name().to_string_lossy().to_lowercase().as_str()))?;
        read(&beside.path(), &[])
    })
}

/// How loud the file is from start to end. Kept in ~/.cache/dusk/waves: an hour of music takes
/// seconds to read.
fn wave(file: &Path, wanted: &Weak<()>) -> Option<Vec<u8>> {
    let m = std::fs::metadata(file).ok()?;
    let mut h = std::hash::DefaultHasher::new();
    (file, m.len(), m.modified().ok()).hash(&mut h);
    let dir = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".cache")).join("dusk/waves");
    let kept = dir.join(format!("{:016x}", h.finish()));
    if let Some(v) = std::fs::read(&kept).ok().filter(|v| v.len() == BARS) {
        return Some(v);
    }
    // the loudness of each tenth of a second
    let (mut parts, mut sum, mut n, mut odd) = (vec![], 0.0f64, 0, None);
    ffmpeg(&[], file, &["-map", "0:a:0", "-ac", "1", "-ar", &RATE.to_string(), "-f", "s16le"], wanted, |b| {
        for &x in b {
            let Some(lo) = odd.take() else {
                odd = Some(x);
                continue;
            };
            sum += (i16::from_le_bytes([lo, x]) as f64).powi(2);
            n += 1;
            if n == RATE / 10 {
                parts.push((sum / n as f64).sqrt());
                (sum, n) = (0.0, 0);
            }
        }
    })?;
    let v = bars(&parts)?;
    let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(kept, &v));
    Some(v)
}

/// `BARS` heights out of any number of loudnesses, the loudest one full.
fn bars(parts: &[f64]) -> Option<Vec<u8>> {
    if parts.is_empty() {
        return None;
    }
    let mean: Vec<f64> = (0..BARS)
        .map(|i| {
            let from = i * parts.len() / BARS;
            let p = &parts[from..((i + 1) * parts.len() / BARS).max(from + 1)];
            p.iter().sum::<f64>() / p.len() as f64
        })
        .collect();
    let top = mean.iter().copied().fold(1.0, f64::max);
    Some(mean.iter().map(|v| (v / top * 255.0) as u8).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waves() {
        assert_eq!(bars(&[]), None);
        // silence stays flat, a track shorter than the bars still fills them
        assert_eq!(bars(&[0.0; 500]), Some(vec![0; BARS]));
        let v = bars(&[100.0, 50.0]).unwrap();
        assert_eq!((v.len(), v[0], v[BARS - 1]), (BARS, 255, 127));
    }

    #[test]
    fn reading_a_file() {
        let f = std::env::temp_dir().join(format!("dusk-music-art-{}: a.wav", std::process::id()));
        // a second of silence, then a second of sound
        let made = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=d=2,volume=0:enable='lt(t,1)'"]).arg(format!("file:{}", f.display())).status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let wanted = Arc::new(());
        let w = Arc::downgrade(&wanted);
        let mut n = 0;
        ffmpeg(&[], &f, &["-map", "0:a:0", "-ac", "1", "-ar", "2000", "-f", "s16le"], &w, |b| n += b.len()).unwrap();
        assert!((7900..8100).contains(&n), "{n}");
        assert_eq!(cover(&f, &w), None);
        drop(wanted);
        assert_eq!(ffmpeg(&[], &f, &["-f", "s16le"], &w, |_| {}), None);
        let _ = std::fs::remove_file(f);
    }
}
