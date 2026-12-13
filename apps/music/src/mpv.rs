//! The player: mpv in the background (a systemd user service, so it outlives the popup), told
//! what to do through its JSON socket. With the mpv-mpris plugin the bar, the lock screen, the
//! now playing card and the media keys work it too.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub type Res<T> = Result<T, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Loop {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Debug, Default)]
pub struct Now {
    /// The file or address playing ("" when nothing is).
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub at: f64,
    pub long: f64,
    pub paused: bool,
    pub speed: f64,
    pub volume: f64,
    /// The part that repeats: its start, its end.
    pub part: (Option<f64>, Option<f64>),
    pub queue: Vec<String>,
    /// Which one of the queue plays.
    pub pos: Option<usize>,
}

pub struct Mpv {
    r: BufReader<UnixStream>,
    id: u64,
}

fn socket() -> PathBuf {
    PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join("dusk-music.sock")
}

pub fn installed() -> bool {
    Path::new("/usr/bin/mpv").exists()
}

impl Mpv {
    fn on(s: UnixStream) -> std::io::Result<Mpv> {
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut m = Mpv { r: BufReader::new(s), id: 0 };
        let _ = m.ask(json!(["disable_event", "all"]));
        Ok(m)
    }

    /// The one that's running, if it is.
    pub fn running() -> Option<Mpv> {
        Mpv::on(UnixStream::connect(socket()).ok()?).ok()
    }

    /// The one that's running, or a new one.
    pub fn start() -> Res<Mpv> {
        if let Some(m) = Mpv::running() {
            return Ok(m);
        }
        if !installed() {
            return Err("mpv isn't installed".into());
        }
        // (a socket left by one that crashed)
        let _ = std::fs::remove_file(socket());
        let mut c = Command::new("systemd-run");
        c.args(["--user", "--collect", "--quiet", "--unit=dusk-music-player"]);
        // (mpv, and Music in the list of background apps: see tray.rs)
        c.arg(std::env::current_exe().map_err(|e| e.to_string())?).arg("player");
        c.args(["--no-config", "--no-terminal", "--idle=yes", "--vid=no", "--audio-display=no", "--ytdl-format=bestaudio/best", "--audio-client-name=Music", "--reset-on-next-file=ab-loop-a,ab-loop-b"]);
        // (every track as loud as the others, so the volume bar alone says how loud it is)
        c.arg("--af=lavfi=[loudnorm=I=-14:TP=-1:LRA=11]");
        c.arg(format!("--input-ipc-server={}", socket().display()));
        if let Some(p) = ["/usr/lib/mpv-mpris/mpris.so", "/etc/mpv/scripts/mpris.so"].into_iter().find(|p| Path::new(p).exists()) {
            c.arg(format!("--script={p}"));
        }
        let out = c.output().map_err(|e| format!("Couldn't start mpv: {e}"))?;
        if !out.status.success() {
            return Err(format!("Couldn't start mpv: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        for _ in 0..60 {
            if let Some(m) = Mpv::running() {
                return Ok(m);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("mpv started but doesn't answer".into())
    }

    /// One command, and its answer.
    pub fn ask(&mut self, command: Value) -> Res<Value> {
        self.id += 1;
        let gone = |e: std::io::Error| format!("The player stopped answering: {e}");
        let line = format!("{}\n", json!({ "command": command, "request_id": self.id }));
        self.r.get_mut().write_all(line.as_bytes()).map_err(gone)?;
        loop {
            let mut l = String::new();
            if self.r.read_line(&mut l).map_err(gone)? == 0 {
                return Err("The player closed".into());
            }
            // (events, and answers to one that timed out, come in between)
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            if v["request_id"] != json!(self.id) || v.get("event").is_some() {
                continue;
            }
            return match v["error"].as_str() {
                Some("success") => Ok(v["data"].clone()),
                e => Err(e.unwrap_or("no answer").to_string()),
            };
        }
    }

    pub fn set(&mut self, prop: &str, v: impl Into<Value>) -> Res<()> {
        self.ask(json!(["set_property", prop, v.into()])).map(drop)
    }

    /// A property that isn't there now (nothing plays) is Null; a player that's gone is an error.
    fn get(&mut self, prop: &str) -> Res<Value> {
        match self.ask(json!(["get_property", prop])) {
            Err(e) if e.starts_with("The player") => Err(e),
            r => Ok(r.unwrap_or(Value::Null)),
        }
    }

    pub fn now(&mut self) -> Res<Now> {
        let tag = |m: &Value, name: &str| {
            let o = m.as_object();
            o.and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))).and_then(|(_, v)| v.as_str()).unwrap_or("").trim().to_string()
        };
        let meta = self.get("metadata")?;
        let path = self.get("path")?.as_str().unwrap_or("").to_string();
        let mut title = tag(&meta, "title");
        if title.is_empty() && !path.is_empty() {
            title = if path.starts_with("http") { self.get("media-title")?.as_str().unwrap_or(&path).to_string() } else { name_of(&path) };
        }
        let list = self.get("playlist")?;
        let list: Vec<&Value> = list.as_array().into_iter().flatten().collect();
        Ok(Now {
            title,
            artist: tag(&meta, "artist"),
            album: tag(&meta, "album"),
            at: self.get("time-pos")?.as_f64().unwrap_or(0.0).max(0.0),
            long: self.get("duration")?.as_f64().unwrap_or(0.0),
            paused: self.get("pause")?.as_bool().unwrap_or(false),
            speed: self.get("speed")?.as_f64().unwrap_or(1.0),
            volume: self.get("volume")?.as_f64().unwrap_or(100.0),
            part: (self.get("ab-loop-a")?.as_f64(), self.get("ab-loop-b")?.as_f64()),
            pos: list.iter().position(|e| e["current"] == json!(true)),
            queue: list.iter().map(|e| e["filename"].as_str().unwrap_or("").to_string()).collect(),
            path,
        })
    }

    pub fn set_loop(&mut self, l: Loop) -> Res<()> {
        self.set("loop-file", if l == Loop::One { "inf" } else { "no" })?;
        self.set("loop-playlist", if l == Loop::All { "inf" } else { "no" })
    }

    /// Play the list in `m3u`, from this one on.
    pub fn play(&mut self, m3u: &Path, first: &str, shuffle: bool, l: Loop) -> Res<()> {
        // paused meanwhile, so the top of the list isn't heard first
        self.set("pause", true)?;
        self.ask(json!(["loadlist", m3u.to_string_lossy(), "replace"]))?;
        if shuffle {
            self.ask(json!(["playlist-shuffle"]))?;
        }
        let at = |m: &mut Mpv| -> Res<usize> { Ok(m.get("playlist")?.as_array().and_then(|l| l.iter().position(|e| e["filename"] == json!(first))).unwrap_or(0)) };
        let mut i = at(self)?;
        if shuffle && i > 0 {
            self.ask(json!(["playlist-move", i, 0]))?;
            i = 0;
        }
        self.set_loop(l)?;
        self.set("playlist-pos", i)?;
        self.set("pause", false)
    }

    pub fn add(&mut self, path: &str) -> Res<()> {
        self.ask(json!(["loadfile", path, "append-play"])).map(drop)
    }

    /// Quieter and quieter, then paused, with the volume as it was.
    pub fn fade_out(&mut self, over: Duration) -> Res<()> {
        let was = self.get("volume")?.as_f64().unwrap_or(100.0);
        if self.get("pause")? == json!(true) {
            return Ok(());
        }
        for i in (0..20).rev() {
            self.set("volume", was * i as f64 / 20.0)?;
            std::thread::sleep(over / 20);
        }
        self.set("pause", true)?;
        self.set("volume", was)
    }
}

/// A file's name without its ending; an address as it is.
pub fn name_of(path: &str) -> String {
    if path.contains("://") {
        return path.to_string();
    }
    Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Answers like mpv: keeps properties, a playlist, and every command it got.
    pub fn fake() -> (Mpv, Arc<Mutex<Vec<String>>>) {
        let (a, b) = UnixStream::pair().unwrap();
        let log = Arc::new(Mutex::new(vec![]));
        let seen = log.clone();
        std::thread::spawn(move || {
            let mut props = serde_json::Map::new();
            props.insert("volume".into(), json!(80.0));
            props.insert("pause".into(), json!(false));
            let mut out = b.try_clone().unwrap();
            for l in BufReader::new(b).lines().map_while(Result::ok) {
                let v: Value = serde_json::from_str(&l).unwrap();
                let c = v["command"].as_array().unwrap().clone();
                let s = |i: usize| c.get(i).and_then(Value::as_str).unwrap_or("").to_string();
                let mut data = Ok(Value::Null);
                match s(0).as_str() {
                    "get_property" => data = props.get(&s(1)).cloned().ok_or("property unavailable"),
                    "set_property" => {
                        props.insert(s(1), c[2].clone());
                        if s(1) == "playlist-pos" {
                            let i = c[2].as_u64().unwrap() as usize;
                            let list = props["playlist"].as_array_mut().unwrap();
                            list.iter_mut().enumerate().for_each(|(n, e)| e["current"] = json!(n == i));
                            let p = list[i]["filename"].clone();
                            props.insert("path".into(), p);
                        }
                    }
                    "loadlist" => {
                        let t = std::fs::read_to_string(s(1)).unwrap();
                        let l: Vec<Value> = t.lines().filter(|l| !l.starts_with('#')).map(|l| json!({ "filename": l })).collect();
                        props.insert("playlist".into(), json!(l));
                    }
                    "playlist-shuffle" => props["playlist"].as_array_mut().unwrap().reverse(),
                    "playlist-move" => {
                        let l = props["playlist"].as_array_mut().unwrap();
                        // as mpv: it goes in front of the one that's at the second place now
                        let (from, to) = (c[1].as_u64().unwrap() as usize, c[2].as_u64().unwrap() as usize);
                        let e = l.remove(from);
                        l.insert(if to > from { to - 1 } else { to }, e);
                    }
                    "playlist-remove" => drop(props["playlist"].as_array_mut().unwrap().remove(c[1].as_u64().unwrap() as usize)),
                    "loadfile" => props.entry("playlist").or_insert(json!([])).as_array_mut().unwrap().push(json!({ "filename": s(1) })),
                    _ => {}
                }
                seen.lock().unwrap().push(c.iter().map(|x| x.as_str().map_or(x.to_string(), String::from)).collect::<Vec<_>>().join(" "));
                let answer = match data {
                    Ok(d) => json!({ "data": d, "error": "success", "request_id": v["request_id"] }),
                    Err(e) => json!({ "error": e, "request_id": v["request_id"] }),
                };
                // an event first, as mpv may send one at any time
                let _ = writeln!(out, "{}\n{answer}", json!({ "event": "idle" }));
            }
        });
        (Mpv::on(a).unwrap(), log)
    }

    #[test]
    fn playing_a_list() {
        let f = std::env::temp_dir().join(format!("dusk-music-list-{}.m3u", std::process::id()));
        std::fs::write(&f, "#EXTM3U\n/m/a.mp3\n/m/b.flac\n/m/c.mkv\n").unwrap();
        let (mut m, log) = fake();
        assert_eq!(m.now().unwrap().pos, None);
        m.play(&f, "/m/b.flac", false, Loop::All).unwrap();
        let n = m.now().unwrap();
        assert_eq!((n.pos, n.title.as_str(), n.paused, n.volume), (Some(1), "b", false, 80.0));
        // shuffled: the chosen one first, the others after it
        m.play(&f, "/m/b.flac", true, Loop::One).unwrap();
        let n = m.now().unwrap();
        assert_eq!((n.pos, n.path.as_str(), n.queue.len()), (Some(0), "/m/b.flac", 3));
        assert!(log.lock().unwrap().contains(&"set_property loop-file inf".to_string()));
        // faded out: paused, and as loud as before next time
        m.fade_out(Duration::from_millis(20)).unwrap();
        let n = m.now().unwrap();
        assert!(n.paused && n.volume == 80.0);
        let _ = std::fs::remove_file(f);
    }

    #[test]
    fn a_player_that_goes_away() {
        let (a, b) = UnixStream::pair().unwrap();
        drop(b);
        assert!(Mpv::on(a).unwrap().now().is_err());
    }
}
