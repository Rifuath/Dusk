//! One open connection to the sound server (PipeWire, over PulseAudio's protocol), kept for as
//! long as the program runs. A question takes ~0.1 ms on it; starting `wpctl` for the same took
//! ~9 ms, longer than a mouse takes to move on while it drags a slider.
//!
//! Everything answers None when there's no server or it doesn't reply; callers then use `wpctl`.

use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::{Context, FlagSet, State};
use libpulse_binding::def::BufferAttr;
use libpulse_binding::mainloop::standard::Mainloop;
use libpulse_binding::operation::{Operation, State as Op};
use libpulse_binding::proplist::Proplist;
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::{self, SeekMode, Stream};
use libpulse_binding::time::MicroSeconds;
use libpulse_binding::volume::{ChannelVolumes, Volume};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A server that takes longer than this is stuck: don't freeze the slider for it.
const PATIENCE: Duration = Duration::from_millis(500);

/// The tone's stream closes this long after the last one, so the sound card can sleep.
const REST: Duration = Duration::from_secs(1);

struct Pulse {
    // (dropped in this order: the stream uses the context, that the loop)
    tone: Option<Tone>,
    ctx: Context,
    ml: Mainloop,
    /// It stopped answering: connect again next time.
    stuck: bool,
}

/// The stream short tones play on: it stays open between them, so each starts at once.
struct Tone {
    out: Stream,
    /// When the last one started, and its samples.
    last: Option<(Instant, Vec<f32>)>,
}

// SAFETY: libpulse isn't tied to a thread, it only mustn't be used from two at once. The one
// connection lives inside `CONN`'s mutex and nothing of it (the Rc's below) ever leaves it.
unsafe impl Send for Pulse {}

static CONN: Mutex<Option<Pulse>> = Mutex::new(None);

impl Pulse {
    fn connect() -> Option<Pulse> {
        let ml = Mainloop::new()?;
        let mut ctx = Context::new(&ml, "Dusk")?;
        ctx.connect(None, FlagSet::NOAUTOSPAWN, None).ok()?;
        let mut p = Pulse { tone: None, ctx, ml, stuck: false };
        p.run(|p| p.ctx.get_state() == State::Ready || !p.ctx.get_state().is_good());
        p.ready().then_some(p)
    }

    fn ready(&self) -> bool {
        !self.stuck && self.ctx.get_state() == State::Ready
    }

    /// Handle the server's messages until `done`.
    fn run(&mut self, done: impl Fn(&Pulse) -> bool) {
        let end = Instant::now() + PATIENCE;
        while !done(self) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || self.ml.prepare(Some(MicroSeconds(left.as_micros() as u64))).is_err() || self.ml.poll().is_err() || self.ml.dispatch().is_err() {
                self.stuck = true;
                return;
            }
        }
    }

    fn wait<F: ?Sized>(&mut self, op: Operation<F>) {
        self.run(|p| op.get_state() != Op::Running || !p.ctx.get_state().is_good());
    }

    /// Send what's still on its way out.
    fn flush(&mut self) {
        self.run(|p| !p.ctx.is_pending() || !p.ctx.get_state().is_good());
    }

    fn open_tone(&mut self) -> Option<Tone> {
        let mut about = Proplist::new()?;
        // its loudness is set per tone: don't let the system remember one
        about.set_str("state.restore-props", "false").ok()?;
        let spec = Spec { format: Format::FLOAT32NE, rate: crate::tone::RATE, channels: 1 };
        let mut out = Stream::new_with_proplist(&mut self.ctx, "Slider tone", &spec, None, &mut about)?;
        // ~20 ms of buffer; no pre-buffering: silence until there's a tone, which starts at once
        let attr = BufferAttr { maxlength: u32::MAX, tlength: 4 * 1024, prebuf: 0, minreq: u32::MAX, fragsize: u32::MAX };
        let mut full = ChannelVolumes::default();
        full.set(1, Volume::NORMAL);
        out.connect_playback(None, Some(&attr), stream::FlagSet::ADJUST_LATENCY, Some(&full), None).ok()?;
        self.run(|_| !matches!(out.get_state(), stream::State::Unconnected | stream::State::Creating));
        (out.get_state() == stream::State::Ready).then_some(Tone { out, last: None })
    }

    fn play(&mut self, samples: &[f32]) -> Option<()> {
        if !self.tone.as_ref().is_some_and(|t| t.out.get_state() == stream::State::Ready) {
            self.tone = None;
            self.tone = self.open_tone();
        }
        let t = self.tone.as_mut()?;
        let mut mix = samples.to_vec();
        // it replaces what's left of the last one, so that goes into it
        if let Some((at, old)) = &t.last {
            let left = old.get((at.elapsed().as_secs_f64() * crate::tone::RATE as f64) as usize..).unwrap_or_default();
            mix.resize(mix.len().max(left.len()), 0.0);
            mix.iter_mut().zip(left).for_each(|(m, l)| *m = (*m + l).clamp(-1.0, 1.0));
        }
        let bytes: Vec<u8> = mix.iter().flat_map(|s| s.to_ne_bytes()).collect();
        t.out.write_copy(&bytes, 0, SeekMode::RelativeOnRead).ok()?;
        t.last = Some((Instant::now(), mix));
        self.flush();
        Some(())
    }

    /// The default speaker's (or microphone's) volume per channel, and whether it's muted.
    fn device(&mut self, mic: bool) -> Option<(ChannelVolumes, bool)> {
        let got = Rc::new(RefCell::new(None));
        let to = got.clone();
        let ask = self.ctx.introspect();
        if mic {
            let op = ask.get_source_info_by_name("@DEFAULT_SOURCE@", move |r| {
                if let ListResult::Item(i) = r {
                    *to.borrow_mut() = Some((i.volume, i.mute));
                }
            });
            self.wait(op);
        } else {
            let op = ask.get_sink_info_by_name("@DEFAULT_SINK@", move |r| {
                if let ListResult::Item(i) = r {
                    *to.borrow_mut() = Some((i.volume, i.mute));
                }
            });
            self.wait(op);
        }
        got.take()
    }
}

/// Do `f` on the connection, opening it first when needed (and again if the server restarted).
fn with<T>(f: impl Fn(&mut Pulse) -> Option<T>) -> Option<T> {
    let mut conn = CONN.lock().unwrap_or_else(|e| e.into_inner());
    for _ in 0..2 {
        if !conn.as_ref().is_some_and(Pulse::ready) {
            *conn = Pulse::connect();
        }
        let p = conn.as_mut()?;
        let r = f(p);
        // still connected: that's the answer, also when it's None (no such device)
        if r.is_some() || p.ready() {
            return r;
        }
    }
    None
}

/// The default speaker (or microphone): (percent, muted).
pub fn level(mic: bool) -> Option<(f64, bool)> {
    with(|p| p.device(mic)).map(|(v, muted)| (v.max().0 as f64 * 100.0 / Volume::NORMAL.0 as f64, muted))
}

/// Set the default speaker's volume; left and right keep their balance.
pub fn set(pct: f64) -> bool {
    with(|p| {
        let (mut v, _) = p.device(false)?;
        v.scale(Volume((pct.max(0.0) / 100.0 * Volume::NORMAL.0 as f64).round() as u32))?;
        let op = p.ctx.introspect().set_sink_volume_by_name("@DEFAULT_SINK@", &v, None);
        p.wait(op);
        p.ready().then_some(())
    })
    .is_some()
}

/// Mute or unmute the default speaker (or microphone); None: the other way round.
pub fn mute(mic: bool, on: Option<bool>) -> bool {
    with(|p| {
        let on = match on {
            Some(on) => on,
            None => !p.device(mic)?.1,
        };
        let mut ask = p.ctx.introspect();
        let op = if mic { ask.set_source_mute_by_name("@DEFAULT_SOURCE@", on, None) } else { ask.set_sink_mute_by_name("@DEFAULT_SINK@", on, None) };
        p.wait(op);
        p.ready().then_some(())
    })
    .is_some()
}

static RESTING: AtomicBool = AtomicBool::new(false);

/// Play a short tone (mono, `tone::RATE`), right away.
pub fn play(samples: &[f32]) -> bool {
    let ok = with(|p| p.play(samples)).is_some();
    if ok && !RESTING.swap(true, Ordering::AcqRel) {
        std::thread::spawn(|| loop {
            std::thread::sleep(REST);
            let mut conn = CONN.lock().unwrap_or_else(|e| e.into_inner());
            let Some(p) = conn.as_mut() else { break RESTING.store(false, Ordering::Release) };
            if p.tone.as_ref().and_then(|t| t.last.as_ref()).is_none_or(|(at, _)| at.elapsed() >= REST) {
                p.tone = None;
                p.flush();
                // (still under the lock: a tone that waits for it starts the next rest)
                break RESTING.store(false, Ordering::Release);
            }
        });
    }
    ok
}

/// Before the program ends: let the last tone finish.
pub fn finish() {
    let left = {
        let conn = CONN.lock().unwrap_or_else(|e| e.into_inner());
        let last = conn.as_ref().and_then(|p| p.tone.as_ref()).and_then(|t| t.last.as_ref());
        // its length, and what the sound card holds back
        last.map(|(at, v)| (Duration::from_secs_f64(v.len() as f64 / crate::tone::RATE as f64) + Duration::from_millis(40)).saturating_sub(at.elapsed()))
    };
    if let Some(left) = left {
        std::thread::sleep(left);
    }
}
