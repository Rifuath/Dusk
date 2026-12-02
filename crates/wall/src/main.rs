//! dusk-wall — animated GIF wallpaper that tries hard to do nothing.
//!
//! How it stays cheap:
//! * Every frame is scaled **once** at start-up and stored as an X pixmap. Showing a frame is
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
    if let Err(e) = run() {
        eprintln!("dusk-wall: {e}");
        std::process::exit(1);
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

    // ---- decode
    let raw = match &path {
        Some(p) => decode(p).map_err(|e| format!("{}: {e}", p.display()))?,
        None => vec![],
    };
    if raw.len() <= 1 {
        // Static: one pixmap, kept by the server after we exit.
        let pm = render_frame(&xc, raw.first().map(|f| &f.0), sw, sh, &monitors, base, &wc.mode)?;
        xc.conn.set_close_down_mode(CloseDown::RETAIN_PERMANENT)?;
        set_root(&xc, pm, true)?;
        xc.conn.flush()?;
        return Ok(());
    }

    // ---- merge frames to respect max_fps and the memory budget
    let frame_bytes = sw as u64 * sh as u64 * 4;
    let budget = wc.budget_mb as u64 * 1024 * 1024;
    let mut min_gap = Duration::from_millis(1000 / wc.max_fps.max(1) as u64);
    let mut frames = merge(&raw, min_gap);
    while frames.len() as u64 * frame_bytes > budget && frames.len() > 2 {
        min_gap *= 2;
        frames = merge(&raw, min_gap);
    }
    if frames.len() < raw.len() {
        eprintln!("dusk-wall: using {} of {} frames (max_fps / budget_mb)", frames.len(), raw.len());
    }

    let mut shown: Vec<Frame> = Vec::with_capacity(frames.len());
    for (img, delay) in &frames {
        let pixmap = render_frame(&xc, Some(img), sw, sh, &monitors, base, &wc.mode)?;
        shown.push(Frame { pixmap, delay: *delay });
    }
    drop(frames);
    drop(raw);
    set_root(&xc, shown[0].pixmap, false)?;
    xc.conn.flush()?;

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
                set_root(&xc, shown[i].pixmap, false)?;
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

/// Decode into (rgba, delay) pairs. GIF frames come back fully composited.
fn decode(p: &Path) -> Result<Vec<(image::RgbaImage, Duration)>, Box<dyn std::error::Error>> {
    let is_gif = p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("gif")).unwrap_or(false);
    if is_gif {
        let f = std::io::BufReader::new(std::fs::File::open(p)?);
        let dec = image::codecs::gif::GifDecoder::new(f)?;
        let mut out = vec![];
        for fr in dec.into_frames() {
            let fr = fr?;
            let (n, d) = fr.delay().numer_denom_ms();
            let mut ms = if d == 0 { 100 } else { n / d };
            if ms < 20 {
                ms = 100; // same rule browsers use for "0" delays
            }
            out.push((fr.into_buffer(), Duration::from_millis(ms as u64)));
        }
        Ok(out)
    } else {
        Ok(vec![(image::open(p)?.to_rgba8(), Duration::from_secs(1))])
    }
}

/// Keep a frame only when at least `gap` has passed since the last kept one;
/// the kept frame inherits the time of the frames it absorbed, so speed is preserved.
fn merge(raw: &[(image::RgbaImage, Duration)], gap: Duration) -> Vec<(image::RgbaImage, Duration)> {
    let mut out: Vec<(image::RgbaImage, Duration)> = vec![];
    for (img, d) in raw {
        match out.last_mut() {
            Some(last) if last.1 < gap => last.1 += *d,
            _ => out.push((img.clone(), *d)),
        }
    }
    out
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

fn set_root(xc: &Xc, pm: Pixmap, publish: bool) -> Res<()> {
    xc.conn.change_window_attributes(xc.root, &ChangeWindowAttributesAux::new().background_pixmap(pm))?;
    xc.conn.clear_area(false, xc.root, 0, 0, 0, 0)?;
    if publish {
        // Let terminals/compositors find it, and free whatever a previous setter left behind.
        let a = &xc.atoms;
        if let Ok(r) = xc.conn.get_property(false, xc.root, a.ESETROOT_PMAP_ID, AtomEnum::PIXMAP, 0, 1)?.reply() {
            if let Some(old) = r.value32().and_then(|mut v| v.next()) {
                if old != pm {
                    let _ = xc.conn.kill_client(old);
                }
            }
        }
        xc.conn.change_property32(PropMode::REPLACE, xc.root, a._XROOTPMAP_ID, AtomEnum::PIXMAP, &[pm])?;
        xc.conn.change_property32(PropMode::REPLACE, xc.root, a.ESETROOT_PMAP_ID, AtomEnum::PIXMAP, &[pm])?;
    }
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
        let f = |ms| (image::RgbaImage::new(1, 1), Duration::from_millis(ms));
        let raw = vec![f(20), f(20), f(20), f(20), f(20), f(20)];
        let m = merge(&raw, Duration::from_millis(50));
        let total: Duration = m.iter().map(|x| x.1).sum();
        assert_eq!(total, Duration::from_millis(120));
        assert_eq!(m.len(), 2);
    }
}
