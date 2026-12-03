//! Turn a video (mp4, webm, mkv…) or an oversized GIF into a light wallpaper GIF with ffmpeg:
//! scaled to the screen, capped to the wallpaper frame rate and to a short loop, with a
//! shared palette. The result lands in ~/.local/share/dusk/wallpapers.

use super::job::Job;
use super::{App, Msg};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

/// GIFs bigger than this get the "make lighter" suggestion.
pub const HEAVY_GIF_BYTES: u64 = 20 * 1024 * 1024;
/// Longest loop we make, in seconds. Longer clips cost start-up time and memory for nothing.
const MAX_SECONDS: u32 = 20;

const VIDEO_EXT: &[&str] = &["mp4", "m4v", "webm", "mkv", "mov", "avi", "gifv"];

fn ext(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

pub fn is_video(p: &Path) -> bool {
    VIDEO_EXT.contains(&ext(p).as_str())
}

pub fn is_image(p: &Path) -> bool {
    matches!(ext(p).as_str(), "gif" | "png" | "jpg" | "jpeg")
}

/// Why this file should be converted, if it should.
pub fn advice(p: &Path) -> Option<String> {
    if !p.is_file() {
        return None;
    }
    if is_video(p) {
        return Some("Videos can't be used directly — convert it to a light GIF:".into());
    }
    if ext(p) == "gif" {
        let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        if size > HEAVY_GIF_BYTES {
            return Some(format!("This GIF is {} MB — a lighter copy starts faster and uses less memory:", size / (1024 * 1024)));
        }
    }
    None
}

pub fn have_ffmpeg() -> bool {
    std::process::Command::new("ffmpeg").arg("-version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

pub fn out_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".local/share")).join("dusk/wallpapers")
}

/// Output file for `src`: <stem>-wall.gif (never overwrites the source).
fn out_path(src: &Path) -> PathBuf {
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("wallpaper");
    out_dir().join(format!("{stem}-wall.gif"))
}

/// ffmpeg arguments. Width is the screen width (frames are pre-scaled to the screen anyway,
/// so more pixels would only slow start-up); fps is the wallpaper's max_fps.
fn args(src: &Path, out: &Path, width: u16, fps: u32) -> Vec<String> {
    let w = width.clamp(320, 1920);
    let fps = fps.clamp(1, 30);
    let vf = format!(
        "fps={fps},scale={w}:-2:flags=lanczos,split[a][b];[a]palettegen=max_colors=192:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle"
    );
    [
        "-hide_banner", "-v", "error", "-stats", "-y",
        "-t", &MAX_SECONDS.to_string(),
        "-i", src.to_str().unwrap_or_default(),
        "-an", "-vf", &vf, "-loop", "0",
        out.to_str().unwrap_or_default(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub fn start(app: &mut App, src: PathBuf, tx: Sender<Msg>) {
    let out = out_path(&src);
    let a = args(&src, &out, app.screen_w, app.cfg.wallpaper.max_fps);
    let ctl = Job::default();
    app.conv_ctl = ctl.clone();
    app.conv_job = true;
    app.conv_line = "Starting ffmpeg…".into();
    app.status = ("Converting wallpaper…".into(), false);
    std::thread::spawn(move || {
        let r = run(&a, &out, &tx, &ctl);
        let _ = tx.send(Msg::ConvDone(r.map(|_| out)));
    });
}

fn run(args: &[String], out: &Path, tx: &Sender<Msg>, ctl: &Job) -> Result<(), String> {
    use std::io::Read;
    std::fs::create_dir_all(out_dir()).map_err(|e| e.to_string())?;
    // write to a temp name so a half-done file never becomes the wallpaper
    let tmp = out.with_extension("part.gif");
    let mut a = args.to_vec();
    *a.last_mut().unwrap() = tmp.display().to_string();
    let mut child = ctl
        .spawn(std::process::Command::new("ffmpeg").args(&a).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()))
        .map_err(|e| ctl.err(format!("can't run ffmpeg: {e}")))?;
    // ffmpeg redraws its progress line with \r: read raw bytes and report each line
    let mut err = child.stderr.take().unwrap();
    let mut buf = [0u8; 512];
    let mut line = Vec::new();
    let mut last_err = String::new();
    while let Ok(n) = err.read(&mut buf) {
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            if b == b'\r' || b == b'\n' {
                let l = String::from_utf8_lossy(&line).trim().to_string();
                if !l.is_empty() {
                    if !l.starts_with("frame=") {
                        last_err = l.clone();
                    }
                    let _ = tx.send(Msg::ConvLog(l));
                }
                line.clear();
            } else {
                line.push(b);
            }
        }
    }
    let st = child.wait();
    ctl.done();
    let ok = matches!(&st, Ok(s) if s.success()) && !ctl.cancelled();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err(ctl.err(if last_err.is_empty() { "ffmpeg failed".to_string() } else { last_err }));
    }
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_args() {
        let a = args(Path::new("/v/clip.mp4"), Path::new("/o/clip-wall.gif"), 2560, 15);
        let vf = &a[a.iter().position(|x| x == "-vf").unwrap() + 1];
        assert!(vf.starts_with("fps=15,scale=1920:-2"));
        assert_eq!(a.last().unwrap(), "/o/clip-wall.gif");
        assert!(a.contains(&"-t".to_string()));
    }

    #[test]
    fn kinds() {
        assert!(is_video(Path::new("a.MP4")));
        assert!(!is_video(Path::new("a.gif")));
        assert!(is_image(Path::new("a.jpeg")));
    }
}
