//! dusk-wall — animated GIF wallpaper that tries hard to do nothing.
//!
//! How it stays cheap:
//! * GIF frames are decoded one at a time (huge files never sit in memory) and the kept ones
//!   are scaled **once** at start-up and stored as X pixmaps. Showing a frame is
//!   then just "swap the root background + repaint the visible bits" — no decoding, no scaling.
//! * The frame rate is capped (`max_fps`, default 12) by merging frames, not by speeding up.
//! * Animation stops completely (zero wake-ups) while:
//!     - the visible workspace has windows on it (`pause_when_covered`)
//!     - running on battery (`pause_on_battery`)
//!     - the monitor is blanked by DPMS
//! * Static images (png/jpg/single-frame gif) are set once and the process exits.
//!
//!   dusk-wall [PATH]        (PATH overrides `wallpaper.path` in config.toml)

use dusk_core::i3::{self, I3};
use dusk_core::x::{self, Res, Xc};
use dusk_core::{sys, Config, Rgb};
use image::AnimationDecoder;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::dpms::ConnectionExt as _;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;

struct Frame {
    pixmap: Pixmap,
    delay: Duration,
}

enum Msg {
    Covered(bool),
    Battery(bool),
    Blanked(bool),
}

fn main() {
    // i3 starts this with nowhere to print to: what goes wrong is kept in
    // $XDG_RUNTIME_DIR/dusk/wall.log, and a failure right at login (X still settling) gets
    // one more try a moment later
    let mut r = std::panic::catch_unwind(run).unwrap_or_else(|_| Err("crashed".into()));
    if let Err(e) = &r {
        note(&format!("{e}; trying again"));
        std::thread::sleep(std::time::Duration::from_secs(2));
        r = std::panic::catch_unwind(run).unwrap_or_else(|_| Err("crashed".into()));
    }
    if let Err(e) = r {
        note(&e.to_string());
        eprintln!("dusk-wall: {e}");
        std::process::exit(1);
    }
}

fn note(line: &str) {
    use std::io::Write;
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("dusk");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("wall.log")) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{secs} dusk-wall: {line}");
    }
}

fn run() -> Res<()> {
    let cfg = Config::load();
    let wc = cfg.wallpaper.clone();
    let path = std::env::args().nth(1).map(PathBuf::from).or(wc.path.clone()).map(expand);
    sys::replace_previous_instance("dusk-wall");

    let xc = Arc::new(Xc::connect()?);
    let base = cfg.palette().base;
    let (sw, sh) = (xc.screen_w, xc.screen_h);
    let monitors = xc.monitors();

    // ---- plan: which GIF frames to keep (from frame timings only — no pixels decoded)
    let delays = match &path {
        Some(p) if is_gif(p) => gif_delays(p).map_err(|e| format!("{}: {e}", p.display()))?,
        _ => vec![],
    };
    if delays.len() <= 1 {
        // Static: one pixmap, kept by the server after we exit.
        let img = match &path {
            Some(p) => Some(image::open(p).map_err(|e| format!("{}: {e}", p.display()))?.to_rgba8()),
            None => None,
        };
        let pm = render_frame(&xc, img.as_ref(), sw, sh, &monitors, base, &wc.mode)?;
        xc.conn.set_close_down_mode(CloseDown::RETAIN_PERMANENT)?;
        set_root(&xc, pm, Root::Replace)?;
        xc.conn.flush()?;
        note(&format!("set {}", path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "plain colour".into())));
        // At login something can clear the desktop's picture just after (picom then draws
        // black): keep an eye on it for a while and put it back.
        for t in 1..=15 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let now = xc.conn.get_property(false, xc.root, xc.atoms._XROOTPMAP_ID, AtomEnum::PIXMAP, 0, 1)?.reply()?;
            let ours = now.value32().and_then(|mut v| v.next()) == Some(pm);
            if !ours {
                // someone else set a picture on purpose (feh, nitrogen…): theirs wins
                if now.value_len > 0 {
                    note(&format!("another picture was set after {t} s; leaving it"));
                    break;
                }
                note(&format!("the picture was cleared after {t} s; set again"));
                set_root(&xc, pm, Root::Frame)?;
                xc.conn.flush()?;
            }
        }
        return Ok(());
    }
    let frame_bytes = sw as u64 * sh as u64 * 4;
    let budget = wc.budget_mb as u64 * 1024 * 1024;
    let plan = plan_frames(&delays, wc.max_fps, (budget / frame_bytes.max(1)).max(2) as usize);
    if plan.len() < delays.len() {
        eprintln!("dusk-wall: using {} of {} frames (max_fps / budget_mb)", plan.len(), delays.len());
    }

    // ---- decode one frame at a time; scale + upload only the kept ones. Peak memory is a
    // single decoded frame, however big the GIF is. The first frame goes up immediately.
    let path = path.expect("animated implies a path");
    let mut shown: Vec<Frame> = Vec::with_capacity(plan.len());
    {
        let f = std::io::BufReader::new(std::fs::File::open(&path)?);
        let dec = image::codecs::gif::GifDecoder::new(f)?;
        let mut want = plan.iter().peekable();
        for (i, fr) in dec.into_frames().enumerate() {
            let Some(&&(idx, delay)) = want.peek() else { break };
            if i != idx {
                continue;
            }
            want.next();
            let img = fr?.into_buffer();
            let pixmap = render_frame(&xc, Some(&img), sw, sh, &monitors, base, &wc.mode)?;
            shown.push(Frame { pixmap, delay });
            if shown.len() == 1 {
                set_root(&xc, pixmap, Root::Replace)?;
                xc.conn.flush()?;
            }
        }
    }
    if shown.is_empty() {
        return Err("no frames decoded".into());
    }

    // ---- watchers
    let (tx, rx) = channel::<Msg>();
    if wc.pause_when_covered {
        watch_i3(tx.clone());
    }
    if wc.pause_on_battery {
        watch_slow(tx.clone(), xc.clone(), true);
    } else {
        watch_slow(tx.clone(), xc.clone(), false);
    }

    let (mut covered, mut battery, mut blanked) = (false, false, false);
    let mut i = 0usize;
    let mut next = Instant::now() + shown[0].delay;
    loop {
        let playing = !(covered || battery || blanked);
        let msg = if playing {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            // Fully asleep until something changes.
            match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => break,
            }
        };
        match msg {
            Some(Msg::Covered(c)) => covered = c,
            Some(Msg::Battery(b)) => battery = b,
            Some(Msg::Blanked(b)) => blanked = b,
            None => {
                i = (i + 1) % shown.len();
                set_root(&xc, shown[i].pixmap, Root::Frame)?;
                xc.conn.flush()?;
                next += shown[i].delay;
                let now = Instant::now();
                if next < now {
                    next = now + shown[i].delay; // we fell behind (e.g. suspend) — don't race
                }
            }
        }
        if msg_resumed(playing, !(covered || battery || blanked)) {
            next = Instant::now() + shown[i].delay;
        }
    }
    Ok(())
}

fn msg_resumed(was: bool, now: bool) -> bool {
    !was && now
}

fn expand(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix("~/") {
        return dusk_core::config::home().join(rest);
    }
    p
}

fn is_gif(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("gif")).unwrap_or(false)
}

/// Every frame's delay, read without LZW-decoding any pixels (fast even for huge GIFs).
fn gif_delays(p: &Path) -> Result<Vec<Duration>, Box<dyn std::error::Error>> {
    let mut opts = gif::DecodeOptions::new();
    opts.skip_frame_decoding(true);
    opts.set_memory_limit(gif::MemoryLimit::Unlimited);
    let mut d = opts.read_info(std::io::BufReader::new(std::fs::File::open(p)?))?;
    let mut out = vec![];
    while let Some(f) = d.read_next_frame()? {
        let mut ms = f.delay as u64 * 10;
        if ms < 20 {
            ms = 100; // same rule browsers use for "0" delays
        }
        out.push(Duration::from_millis(ms));
    }
    Ok(out)
}

/// Keep a frame only when at least `gap` has passed since the last kept one;
/// the kept frame inherits the time of the frames it absorbed, so speed is preserved.
/// Returns (source frame index, display time).
fn merge(delays: &[Duration], gap: Duration) -> Vec<(usize, Duration)> {
    let mut out: Vec<(usize, Duration)> = vec![];
    for (i, d) in delays.iter().enumerate() {
        match out.last_mut() {
            Some(last) if last.1 < gap => last.1 += *d,
            _ => out.push((i, *d)),
        }
    }
    out
}

/// Frames to keep: no faster than `max_fps`, and at most `max_frames` (memory budget) —
/// widening the gap until it fits. Playback speed is unchanged either way.
fn plan_frames(delays: &[Duration], max_fps: u32, max_frames: usize) -> Vec<(usize, Duration)> {
    let mut gap = Duration::from_millis(1000 / max_fps.max(1) as u64);
    let mut plan = merge(delays, gap);
    while plan.len() > max_frames && plan.len() > 2 {
        gap *= 2;
        plan = merge(delays, gap);
    }
    plan
}

/// Scale one image onto every monitor (cover/contain) into a new screen-sized pixmap.
fn render_frame(xc: &Xc, img: Option<&image::RgbaImage>, sw: u16, sh: u16, mons: &[x::Rect], bg: Rgb, mode: &str) -> Res<Pixmap> {
    let surf = x::new_surface(sw, sh);
    {
        let cr = cairo::Context::new(&surf)?;
        x::set(&cr, bg);
        cr.paint()?;
        if let Some(img) = img {
            let src = to_cairo(img, bg)?;
            let (iw, ih) = (img.width() as f64, img.height() as f64);
            for m in mons {
                let (mw, mh) = (m.w as f64, m.h as f64);
                let s = if mode == "contain" { (mw / iw).min(mh / ih) } else { (mw / iw).max(mh / ih) };
                cr.save()?;
                cr.rectangle(m.x as f64, m.y as f64, mw, mh);
                cr.clip();
                cr.translate(m.x as f64 + (mw - iw * s) / 2.0, m.y as f64 + (mh - ih * s) / 2.0);
                cr.scale(s, s);
                cr.set_source_surface(&src, 0.0, 0.0)?;
                // Pixel art stays crisp when scaled by whole numbers.
                let filter = if s >= 2.0 && (s - s.round()).abs() < 0.01 { cairo::Filter::Nearest } else { cairo::Filter::Good };
                cr.source().set_filter(filter);
                cr.paint()?;
                cr.restore()?;
            }
        }
    }
    let pm = xc.conn.generate_id()?;
    xc.conn.create_pixmap(xc.depth, pm, xc.root, sw, sh)?;
    let gc = xc.conn.generate_id()?;
    xc.conn.create_gc(gc, pm, &CreateGCAux::new())?;
    xc.put_surface(pm, gc, &surf, 0, 0)?;
    xc.conn.free_gc(gc)?;
    Ok(pm)
}

/// RGBA → cairo RGB24, pre-blended over the background colour.
fn to_cairo(img: &image::RgbaImage, bg: Rgb) -> Res<cairo::ImageSurface> {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut s = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h)?;
    let stride = s.stride() as usize;
    {
        let mut data = s.data()?;
        for (y, row) in img.rows().enumerate() {
            let line = &mut data[y * stride..y * stride + w as usize * 4];
            for (x, px) in row.enumerate() {
                let a = px[3] as u32;
                let bl = |c: u8, b: u8| ((c as u32 * a + b as u32 * (255 - a)) / 255) as u8;
                line[x * 4] = bl(px[2], bg.2);
                line[x * 4 + 1] = bl(px[1], bg.1);
                line[x * 4 + 2] = bl(px[0], bg.0);
                line[x * 4 + 3] = 255;
            }
        }
    }
    Ok(s)
}

#[derive(Clone, Copy, PartialEq)]
enum Root {
    /// First picture we show: also free the pixmap a previous wallpaper setter left behind.
    Replace,
    /// Next frame of our own animation (never kill anything — the old pixmap is ours).
    Frame,
}

/// Show `pm` as the desktop. Besides the root window background (what you see without a
/// compositor) this always updates `_XROOTPMAP_ID`: picom paints the desktop from that
/// property, so without it the wallpaper is black whenever picom runs.
fn set_root(xc: &Xc, pm: Pixmap, how: Root) -> Res<()> {
    let a = &xc.atoms;
    if how == Root::Replace {
        if let Ok(r) = xc.conn.get_property(false, xc.root, a.ESETROOT_PMAP_ID, AtomEnum::PIXMAP, 0, 1)?.reply() {
            if let Some(old) = r.value32().and_then(|mut v| v.next()) {
                if old != pm && old != 0 {
                    let _ = xc.conn.kill_client(old);
                }
            }
        }
    }
    xc.conn.change_window_attributes(xc.root, &ChangeWindowAttributesAux::new().background_pixmap(pm))?;
    xc.conn.clear_area(false, xc.root, 0, 0, 0, 0)?;
    xc.conn.change_property32(PropMode::REPLACE, xc.root, a._XROOTPMAP_ID, AtomEnum::PIXMAP, &[pm])?;
    xc.conn.change_property32(PropMode::REPLACE, xc.root, a.ESETROOT_PMAP_ID, AtomEnum::PIXMAP, &[pm])?;
    Ok(())
}

/// i3 events → "is the wallpaper hidden by windows on every visible workspace?"
fn watch_i3(tx: Sender<Msg>) {
    std::thread::spawn(move || loop {
        if let (Ok(mut q), Ok(mut ev)) = (I3::connect(), I3::connect()) {
            let check = |q: &mut I3| -> Option<bool> {
                let vis: Vec<String> = q.workspaces().ok()?.into_iter().filter(|w| w.visible).map(|w| w.name).collect();
                Some(i3::visible_workspace_has_windows(&q.tree().ok()?, &vis))
            };
            let mut last = None;
            if let Some(c) = check(&mut q) {
                last = Some(c);
                let _ = tx.send(Msg::Covered(c));
            }
            if ev.subscribe(&["workspace", "window"]).unwrap_or(false) {
                while let Ok((kind, v)) = ev.recv() {
                    // Ignore title/mark/urgent noise; only things that change what's on screen.
                    if kind & 0x7f == 3 {
                        let c = v.get("change").and_then(|c| c.as_str()).unwrap_or("");
                        if !matches!(c, "new" | "close" | "move" | "floating" | "fullscreen_mode") {
                            continue;
                        }
                    }
                    if let Some(c) = check(&mut q) {
                        if Some(c) != last {
                            last = Some(c);
                            if tx.send(Msg::Covered(c)).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    });
}

/// Battery and DPMS: cheap checks every 10 s (two sysfs reads + one X round trip).
fn watch_slow(tx: Sender<Msg>, xc: Arc<Xc>, battery: bool) {
    std::thread::spawn(move || {
        let (mut lb, mut ld) = (None, None);
        loop {
            if battery {
                let b = sys::on_battery();
                if Some(b) != lb {
                    lb = Some(b);
                    if tx.send(Msg::Battery(b)).is_err() {
                        return;
                    }
                }
            }
            let blank = xc
                .conn
                .dpms_info()
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.state && r.power_level != x11rb::protocol::dpms::DPMSMode::ON)
                .unwrap_or(false);
            if Some(blank) != ld {
                ld = Some(blank);
                if tx.send(Msg::Blanked(blank)).is_err() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(10));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_keeps_speed() {
        let raw = vec![Duration::from_millis(20); 6];
        let m = merge(&raw, Duration::from_millis(50));
        let total: Duration = m.iter().map(|x| x.1).sum();
        assert_eq!(total, Duration::from_millis(120));
        assert_eq!(m.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 3]);
    }

    #[test]
    fn plan_respects_budget() {
        let raw = vec![Duration::from_millis(40); 1000]; // 40 s at 25 fps
        let p = plan_frames(&raw, 15, 24);
        assert!(p.len() <= 24 && p.len() > 2);
        let total: Duration = p.iter().map(|x| x.1).sum();
        assert_eq!(total, Duration::from_secs(40));
    }
}
