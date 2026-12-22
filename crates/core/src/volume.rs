//! Speaker volume, shared by everything that changes it (the media keys through dusk-osd,
//! scrolling on the bar, quick settings, the audio picker), so they all behave the same:
//!
//! - It goes up to 200 %, but stops once at 100 %: the first press there only warns (a lower
//!   double beep), and pressing again within a few seconds goes above. Who's waiting on that
//!   second press is remembered in a file, as each media key press is its own process.
//! - Every change plays a gear tone (`tone`), equally loud whatever the volume. Off with
//!   `panels.volume_sound = false`.

use crate::{pulse, sys, tone as gear, Config};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// The loudest it goes. Above `SAFE` PipeWire amplifies the signal, which can distort.
pub const MAX: u8 = 200;
pub const SAFE: u8 = 100;
pub const STEP: u8 = 5;
/// How long a press at 100 % waits for the press that goes above.
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// Tones closer together than this (a fast drag) are skipped.
const TICK_GAP: Duration = Duration::from_millis(25);
const TOOTH: f64 = 2.0;

/// What `wpctl` calls the default devices (it's used when `pulse` can't connect).
const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// The new (percent, muted).
    Level(u8, bool),
    /// Stopped at 100 %: press up again to go above.
    Held(u8, bool),
}

/// Default sink volume: (percent, muted).
pub fn get() -> Option<(u8, bool)> {
    sys::volume()
}

/// Where the next volume goes from `cur` (None = stop at 100 % and warn first).
pub fn next(cur: u8, up: bool, by: u8, confirmed: bool) -> Option<u8> {
    if !up {
        return Some(cur.saturating_sub(by));
    }
    if cur < SAFE {
        Some(cur.saturating_add(by).min(SAFE))
    } else if cur == SAFE && !confirmed {
        None
    } else {
        // set higher elsewhere (pavucontrol)? don't pull it down on "up"
        Some(cur.saturating_add(by).min(MAX).max(cur))
    }
}

/// One step up or down (`by` percent), with the stop at 100 % and the tone.
pub fn step(up: bool, by: u8) -> Option<Step> {
    let (cur, muted) = get()?;
    if up && muted && !pulse::mute(false, Some(false)) {
        sys::run_ok("wpctl", &["set-mute", SINK, "0"]);
    }
    let muted = muted && !up;
    match next(cur, up, by, armed()) {
        None => {
            let _ = std::fs::write(arm_file(), "");
            slider_sound(None);
            Some(Step::Held(cur, muted))
        }
        Some(v) => {
            if v <= SAFE {
                let _ = std::fs::remove_file(arm_file());
            }
            if v != cur {
                set(v as f64);
            }
            click(v as f64);
            Some(Step::Level(v, muted))
        }
    }
}

/// Set an exact volume (sliders); never above `MAX`. The tone is `click` or `drag`.
pub fn set(v: f64) {
    let v = v.min(MAX as f64);
    if !pulse::set(v) {
        sys::run_ok("wpctl", &["set-volume", SINK, &format!("{v:.1}%")]);
    }
}

/// Mute or unmute the speaker (or the microphone).
pub fn toggle_mute(mic: bool) {
    if !pulse::mute(mic, None) {
        sys::run_ok("wpctl", &["set-mute", if mic { SOURCE } else { SINK }, "toggle"]);
    }
}

/// A press at 100 % is waiting for the one that goes above.
pub fn armed() -> bool {
    std::fs::metadata(arm_file()).and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or(Duration::MAX) < CONFIRM_FOR)
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

fn arm_file() -> PathBuf {
    runtime_dir().join("dusk-volume-boost")
}

/// The gear tone of a step, at `pct` on its slider. (Volume plays it by itself when it changes.)
pub fn click(pct: f64) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|(t, _)| t.elapsed() >= TICK_GAP) {
        *last = Some((Instant::now(), pct));
        slider_sound(Some(pct));
    }
}

/// The same while the mouse drags the slider: one tooth of the ratchet every `TOOTH` percent.
pub fn drag(pct: f64) {
    let last = *LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|(_, at)| (pct - at).abs() >= TOOTH) {
        click(pct);
    }
}

/// When the last tone played, and where on its slider.
static LAST: Mutex<Option<(Instant, f64)>> = Mutex::new(None);

/// Play a gear tone once, to choose one in Settings.
pub fn try_tone(name: &str) {
    if let Some((v, false)) = pulse::level(false) {
        pulse::play(&at_gain(&gear::tick(name, 0.5), gear::gain(v)));
    }
}

/// A step's tone (at this percent), or the two beeps at 100 % (None): as loud at any volume.
fn slider_sound(step: Option<f64>) {
    let cfg = Config::load().panels;
    // muted or at 0 %: nothing can be heard
    let Some((v, false)) = pulse::level(false).filter(|(v, _)| cfg.volume_sound && *v > 0.0) else { return };
    let gain = gear::gain(v);
    match (step, own_sound(&cfg.click_sound)) {
        (Some(_), Some(file)) => play_file(&file, gain),
        (Some(pct), None) => {
            pulse::play(&at_gain(&gear::tick(&cfg.click_tone, pct / 100.0), gain));
        }
        (None, _) => {
            pulse::play(&at_gain(&warn(), gain));
        }
    }
}

fn at_gain(v: &[f32], gain: f64) -> Vec<f32> {
    v.iter().map(|x| x * gain as f32).collect()
}

#[derive(Clone, Copy)]
enum Sound {
    Ring,
    Note,
    Alert,
}

/// A timer or reminder is due (also with the slider sounds off).
pub fn ring() {
    play(Sound::Ring);
}

/// A notification popped up (Settings → Sound › Notification sound).
pub fn note_sound() {
    play(Sound::Note);
}

/// A notification says something went wrong: with the same switch and level.
pub fn alert_sound() {
    play(Sound::Alert);
}

/// The hint (for `notify-send -h`) that makes a notification sound like that.
pub const ERROR_HINT: &str = "string:sound-name:dialog-error";

/// Play a chime in the background: a ring at the volume you have (up to `SAFE`: it's loud enough
/// there), a notification at its own.
fn play(s: Sound) {
    let cfg = Config::load().panels;
    let own = match s {
        Sound::Ring => None,
        Sound::Note | Sound::Alert if !cfg.notify_sound => return,
        Sound::Note => own_sound(&cfg.notify_sound_file),
        Sound::Alert => None,
    };
    let Some(file) = own.or_else(|| sound_file(s)) else { return };
    // muted / 0 %: nothing can be heard
    let now = get();
    if matches!(now, Some((_, true)) | Some((0, _))) {
        return;
    }
    let level = match s {
        Sound::Ring => SAFE,
        Sound::Note | Sound::Alert => cfg.notify_volume,
    };
    let gain = gear::gain_to(level as f64, now.map_or(0.0, |(v, _)| v as f64));
    if gain > 0.0 {
        play_file(&file, gain);
    }
}

/// Play a sound file in the background, turned down to `gain` (0–1).
fn play_file(file: &Path, gain: f64) {
    let pw_play = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("pw-play").is_file()));
    let mut c = if pw_play {
        let mut c = Command::new("pw-play");
        c.arg(format!("--volume={gain:.4}"));
        c
    } else {
        // (PulseAudio's scale: cubic, 65536 is full)
        let mut c = Command::new("paplay");
        c.arg(format!("--volume={}", (gain.cbrt() * 65536.0) as u32));
        c
    };
    if let Ok(mut c) = c.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        // reap it; a short-lived caller just leaves it to init
        std::thread::spawn(move || c.wait());
    }
}

/// A sound file you chose ("~/" allowed), if it's there.
fn own_sound(path: &str) -> Option<PathBuf> {
    let p = path.trim();
    if p.is_empty() {
        return None;
    }
    let p = match p.strip_prefix("~/") {
        Some(r) => crate::config::home().join(r),
        None => PathBuf::from(p),
    };
    p.is_file().then_some(p)
}

/// The sound as a WAV in the cache, written the first time.
fn sound_file(s: Sound) -> Option<PathBuf> {
    let name = match s {
        Sound::Ring => "ring-1.wav",
        Sound::Note => "note-1.wav",
        Sound::Alert => "alert-1.wav",
    };
    let path = sys::cache_dir().join(name);
    if !path.exists() {
        std::fs::create_dir_all(sys::cache_dir()).ok()?;
        let bytes = match s {
            Sound::Ring => wav(&chime()),
            Sound::Note => wav(&ding()),
            Sound::Alert => wav(&alert()),
        };
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes).ok()?;
        std::fs::rename(&tmp, &path).ok()?;
    }
    Some(path)
}

const RATE: u32 = gear::RATE;

/// A tone of `ms` milliseconds gliding from `f0` to `f1` Hz, with a soft attack and an
/// exponential decay (`decay` seconds), at `amp` (0–1).
fn tone(ms: u32, f0: f64, f1: f64, decay: f64, amp: f64) -> Vec<f64> {
    let n = (RATE * ms / 1000) as usize;
    let mut phase = 0.0;
    (0..n)
        .map(|i| {
            let t = i as f64 / RATE as f64;
            let k = i as f64 / n as f64;
            phase += std::f64::consts::TAU * (f0 + (f1 - f0) * k) / RATE as f64;
            let env = (1.0 - (-t / 0.002).exp()) * (-t / decay).exp() * (1.0 - k).min(1.0);
            phase.sin() * env * amp
        })
        .collect()
}

/// Two low beeps: "this is the limit".
fn warn() -> Vec<f32> {
    let mut v = tone(90, 560.0, 540.0, 0.05, 0.8);
    v.extend(std::iter::repeat(0.0).take((RATE / 1000 * 50) as usize));
    v.extend(tone(90, 440.0, 420.0, 0.05, 0.8));
    v.iter().map(|x| *x as f32).collect()
}

/// Three rising notes, twice: "it's time".
fn chime() -> Vec<i16> {
    let three: Vec<f64> = [659.0, 784.0, 988.0].iter().flat_map(|f| tone(220, *f, *f, 0.12, 0.45)).collect();
    let mut v = three.clone();
    v.extend(std::iter::repeat(0.0).take((RATE / 1000 * 300) as usize));
    v.extend(three);
    pcm(&v)
}

/// Two soft rising notes: "something came in".
fn ding() -> Vec<i16> {
    let mut v = tone(120, 880.0, 880.0, 0.08, 0.3);
    v.extend(tone(180, 1175.0, 1175.0, 0.1, 0.3));
    pcm(&v)
}

/// Two soft falling notes: "something's wrong".
fn alert() -> Vec<i16> {
    let mut v = tone(150, 784.0, 784.0, 0.1, 0.4);
    v.extend(tone(280, 523.0, 523.0, 0.14, 0.45));
    pcm(&v)
}

fn pcm(v: &[f64]) -> Vec<i16> {
    v.iter().map(|x| (x.clamp(-1.0, 1.0) * i16::MAX as f64) as i16).collect()
}

/// 16-bit mono PCM WAV.
fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_once_at_100() {
        assert_eq!(next(95, true, 5, false), Some(100));
        assert_eq!(next(98, true, 5, false), Some(100)); // never skips past 100
        assert_eq!(next(100, true, 5, false), None); // warn first
        assert_eq!(next(100, true, 5, true), Some(105)); // then go on
        assert_eq!(next(120, true, 5, false), Some(125)); // already above: no more stops
        assert_eq!(next(198, true, 5, false), Some(200));
        assert_eq!(next(230, true, 5, false), Some(230)); // set higher elsewhere: left alone
        assert_eq!(next(105, false, 5, false), Some(100));
        assert_eq!(next(3, false, 5, false), Some(0));
    }

    #[test]
    fn wav_header() {
        for w in [wav(&chime()), wav(&ding()), wav(&alert())] {
            assert_eq!(&w[..4], b"RIFF");
            assert_eq!(&w[8..16], b"WAVEfmt ");
            assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
        }
    }
}

/// The default output's name ("bluez_output.…"), or None without one.
pub fn default_sink() -> Option<String> {
    Some(sys::output("pactl", &["get-default-sink"]).trim().to_string()).filter(|s| !s.is_empty())
}

/// An output's name by its pulse index ("Event 'new' on sink #2476" → "bluez_output.…").
pub fn sink_name(index: u64) -> Option<String> {
    let json = sys::output("pactl", &["-f", "json", "list", "short", "sinks"]);
    let v: Vec<serde_json::Value> = serde_json::from_str(&json).ok()?;
    v.iter().find(|s| s["index"].as_u64() == Some(index))?["name"].as_str().map(String::from)
}

/// The sink index in a `pactl subscribe` line about a new output.
pub fn new_sink_index(line: &str) -> Option<u64> {
    line.strip_prefix("Event 'new' on sink #")?.trim().parse().ok()
}

/// Headphones just appeared (`name`, a Bluetooth output): make them the default output if the
/// system didn't, then move everything playing to them. Like a phone does.
pub fn switch_to_new_headphones(name: &str) {
    // give WirePlumber a moment to pick them itself (and the device to settle: earbuds often
    // come up for music, then switch to call mode when an app uses the microphone)
    std::thread::sleep(Duration::from_millis(1500));
    if !sink_name_exists(name) {
        log(&format!("{name} appeared and went again: left alone"));
        return;
    }
    if default_sink().as_deref() != Some(name) {
        log(&format!("{name} connected but isn't the default: making it the default"));
        let _ = Command::new("pactl").args(["set-default-sink", name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    settle_on(name);
}

/// The default output became `name` (headphones): move everything to it once the change has
/// settled, then look again a little later, since some apps (a Google Meet call set to the
/// laptop speaker) put their sound back on the device they chose when the devices change.
/// Stops as soon as `name` isn't the default any more.
pub fn settle_on(name: &str) {
    for wait in [800, 2500, 3000] {
        std::thread::sleep(Duration::from_millis(wait));
        if default_sink().as_deref() != Some(name) {
            log(&format!("{name} isn't the default any more: stopped"));
            return;
        }
        follow_default();
    }
}

/// Is this output headphones the bar should switch to (Bluetooth for now)?
pub fn is_headphones(sink: &str) -> bool {
    sink.starts_with("bluez_output.")
}

/// A short record of what moved where and why (~/.cache/dusk/audio.log, kept small), to tell
/// what happened when the sound ends up somewhere unexpected.
pub fn log(line: &str) {
    use std::io::Write;
    let path = crate::config::home().join(".cache/dusk/audio.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 64 * 1024) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {line}", chrono::Local::now().format("%m-%d %H:%M:%S"));
    }
}

fn sink_name_exists(name: &str) -> bool {
    sys::output("pactl", &["list", "short", "sinks"]).lines().any(|l| l.split('\t').nth(1) == Some(name))
}

/// Streams playing somewhere other than `sink`: (pulse index, PipeWire id).
pub fn strays(sinks_json: &str, inputs_json: &str, sink: &str) -> Vec<(u64, Option<String>)> {
    let parse = |t: &str| serde_json::from_str::<Vec<serde_json::Value>>(t).unwrap_or_default();
    let Some(target) = parse(sinks_json).iter().find(|s| s["name"] == sink).and_then(|s| s["index"].as_u64()) else { return vec![] };
    parse(inputs_json)
        .iter()
        .filter(|i| i["sink"].as_u64().is_some_and(|s| s != target))
        .filter_map(|i| Some((i["index"].as_u64()?, i["properties"]["object.id"].as_str().map(String::from))))
        .collect()
}

/// Move every playing stream to the default output, like a phone does when headphones
/// connect. That includes streams an app pinned to a device (a Google Meet call set to the
/// laptop speaker): pulse won't move those, so they get a new target through PipeWire
/// instead. Returns how many were moved.
pub fn follow_default() -> usize {
    let Some(sink) = default_sink() else { return 0 };
    let sinks = sys::output("pactl", &["-f", "json", "list", "short", "sinks"]);
    let inputs = sys::output("pactl", &["-f", "json", "list", "sink-inputs"]);
    let quiet = |c: &mut Command| c.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let n = strays(&sinks, &inputs, &sink)
        .into_iter()
        .filter(|(idx, id)| quiet(Command::new("pactl").args(["move-sink-input", &idx.to_string(), &sink])) || id.as_ref().is_some_and(|id| quiet(Command::new("pw-metadata").args([id.as_str(), "target.object", &format!("\"{sink}\"")]))))
        .count();
    if n > 0 {
        log(&format!("moved {n} stream(s) to {sink}"));
    }
    n
}

/// What a step costs, new against old. It sets the volume and brightness to what they are, so
/// nothing changes: DUSK_TIMING=1 cargo test -p dusk-core timing -- --nocapture
#[cfg(test)]
mod timing {
    use crate::{light, pulse, sys};

    fn time(name: &str, n: u32, mut f: impl FnMut() -> bool) {
        let t = std::time::Instant::now();
        assert!((0..n).all(|_| f()), "{name} failed");
        println!("{:>8.3} ms  {name}", t.elapsed().as_secs_f64() * 1000.0 / n as f64);
    }

    #[test]
    fn timing() {
        if std::env::var_os("DUSK_TIMING").is_none() {
            return;
        }
        time("volume, first look (connects)", 1, || pulse::level(false).is_some());
        let (v, _) = pulse::level(false).expect("no speaker");
        time("volume, over the open connection", 200, || pulse::set(v));
        let pct = format!("{}%", v.round());
        time("volume, wpctl (before)", 20, || sys::run_ok("wpctl", &["set-volume", super::SINK, &pct]));
        assert!(pulse::set(v)); // exactly as it was
        assert_eq!(pulse::level(false).map(|l| l.0.round()), Some(v.round()));
        let Some(l) = light::get() else { return };
        time("brightness, first (connects)", 1, || light::set(l));
        time("brightness, over the open connection", 200, || light::set(l));
        let raw = sys::output("brightnessctl", &["get"]);
        time("brightness, brightnessctl (before)", 20, || sys::run_ok("brightnessctl", &["-q", "set", raw.trim()]));
        assert_eq!(light::get(), Some(l));
    }
}

#[cfg(test)]
mod follow_tests {
    #[test]
    fn finds_the_streams_elsewhere() {
        let sinks = r#"[{"index":58,"name":"alsa_output.pci"},{"index":2476,"name":"bluez_output.DC.1"}]"#;
        let inputs = r#"[{"index":2256,"sink":2476,"properties":{"object.id":"65"}},{"index":2355,"sink":58,"properties":{"object.id":"79","node.dont-reconnect":"true"}}]"#;
        assert_eq!(super::strays(sinks, inputs, "bluez_output.DC.1"), vec![(2355, Some("79".into()))]);
        assert_eq!(super::strays(sinks, inputs, "alsa_output.pci"), vec![(2256, Some("65".into()))]);
        assert!(super::strays(sinks, inputs, "gone").is_empty());
        assert_eq!(super::new_sink_index("Event 'new' on sink #2476"), Some(2476));
        assert_eq!(super::new_sink_index("Event 'change' on sink #2476"), None);
        assert_eq!(super::new_sink_index("Event 'new' on sink-input #12"), None);
    }
}
