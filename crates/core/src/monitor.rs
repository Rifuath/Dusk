//! System monitor numbers (`dusk-pick monitor`): CPU, memory, GPU and network, for the whole
//! computer and for each app. Everything comes from /proc and sysfs as you (no root):
//! - CPU and memory per app: /proc/<pid>/stat and smaps_rollup, grouped by program;
//! - GPU (Intel, AMD…): each app's engine time in /proc/<pid>/fdinfo (DRM client stats);
//!   the NVIDIA card is only asked (nvidia-smi) while it's awake, never woken for it;
//! - network: /proc/net/dev for the total, `ss` for each app's TCP connections (QUIC / UDP
//!   traffic can't be told apart per app without root, so it only counts in the total).
//! Only measured while the monitor is open.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// What's measured, as an index into `App::uses`.
pub const CPU: usize = 0;
pub const MEM: usize = 1;
pub const GPU: usize = 2;
pub const NET: usize = 3;

/// An app (all its processes together) and how much it uses.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct App {
    pub name: String,
    /// CPU and GPU: percent of all of it; memory: bytes; network: bytes per second.
    pub uses: [f64; 4],
    pub pids: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Sample {
    /// Every app, in no order.
    pub apps: Vec<App>,
    pub cpu: f64,
    /// Each thread of the CPU, percent.
    pub threads: Vec<f64>,
    /// °C
    pub temp: Option<u32>,
    pub load: f64,
    /// What the battery gives, watts (None: plugged in).
    pub watts: Option<f64>,
    pub mem_used: u64,
    pub mem_total: u64,
    /// In nobody's use; what's neither used nor free is cache.
    pub mem_free: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    /// The built-in GPU's busiest engine, percent (None: no stats here).
    pub gpu: Option<f64>,
    /// Its engines that draw, and those for video.
    pub gpu_draw: f64,
    pub gpu_video: f64,
    /// The NVIDIA card: None = there isn't one; Some(None) = asleep; Some(Some(%)) = in use.
    pub nvidia: Option<Option<f64>>,
    pub rx: f64,
    pub tx: f64,
    /// Down and up since the computer started.
    pub net_total: u64,
}

struct Proc {
    ticks: u64,
}

/// Adding up what a process shares takes the kernel a while (some 50 ms for all of them).
const MEM_EVERY: Duration = Duration::from_millis(2500);

pub struct Sampler {
    at: Instant,
    /// (idle, total) of the whole CPU, then of each thread
    cpu: Vec<(u64, u64)>,
    procs: HashMap<u32, Proc>,
    /// (device, client id) -> engine nanoseconds by engine name
    gpu: HashMap<(String, String), (u32, HashMap<String, u64>)>,
    /// pid -> its DRM fds (looked for once per process)
    drm_fds: HashMap<u32, Vec<String>>,
    net: (u64, u64),
    socks: HashMap<String, u64>,
    names: HashMap<u32, String>,
    /// pid -> its memory, looked up again every `MEM_EVERY`
    mem: HashMap<u32, u64>,
    mem_at: Instant,
    nv_at: Option<Instant>,
    nv_last: Option<f64>,
    tck: f64,
    ncpu: f64,
    page: u64,
}

/// What an app is called: its program's file name ("firefox": all of Firefox's processes
/// together), or the process's own name when the file is named like a version ("2.1.339")
/// or can't be read (someone else's, the kernel's).
fn app_name(pid: u32) -> String {
    let comm = || std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim().to_string()).unwrap_or_default();
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|e| e.file_name().map(|n| n.to_string_lossy().into_owned()));
    pick_name(exe.as_deref(), comm)
}

fn pick_name(exe: Option<&str>, comm: impl FnOnce() -> String) -> String {
    match exe {
        // deleted after an update: "firefox (deleted)"
        Some(n) if !n.starts_with(|c: char| c.is_ascii_digit()) => n.trim_end_matches(" (deleted)").to_string(),
        _ => comm(),
    }
}

fn pids() -> Vec<u32> {
    std::fs::read_dir("/proc").map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect()).unwrap_or_default()
}

/// (idle, total) jiffies from the "cpu" lines of /proc/stat: all of it, then each thread.
fn cpu_times() -> Vec<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    s.lines()
        .take_while(|l| l.starts_with("cpu"))
        .map(|l| {
            let v: Vec<u64> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
            let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
            (idle, v.iter().take(8).sum())
        })
        .collect()
}

/// utime + stime of a process (fields 14 and 15, after the name in parentheses), and whether
/// it's a thread of the kernel (a flag in field 9).
fn proc_ticks(pid: u32) -> Option<(u64, bool)> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    let flags: u64 = f.get(6)?.parse().ok()?;
    Some((f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?, flags & 0x0020_0000 != 0))
}

/// A process's memory, with what it shares (libraries, a browser's processes among themselves)
/// divided by how many share it. The kernel only says that of your own processes; of the
/// others, what's theirs alone.
fn proc_mem(pid: u32, page: u64) -> Option<u64> {
    std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok().and_then(|s| parse_pss(&s)).or_else(|| {
        let s = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let mut f = s.split_whitespace().skip(1).map_while(|x| x.parse::<u64>().ok());
        let (resident, shared) = (f.next()?, f.next()?);
        Some(resident.saturating_sub(shared) * page)
    })
}

fn parse_pss(rollup: &str) -> Option<u64> {
    Some(rollup.lines().find_map(|l| l.strip_prefix("Pss:"))?.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

fn meminfo(out: &mut Sample) {
    let s = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(0) * 1024;
    out.mem_total = get("MemTotal:");
    out.mem_used = out.mem_total.saturating_sub(get("MemAvailable:"));
    out.mem_free = get("MemFree:");
    out.swap_total = get("SwapTotal:");
    out.swap_used = out.swap_total.saturating_sub(get("SwapFree:"));
}

/// Bytes received and sent on every interface but loopback.
fn net_bytes() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
    let mut rx = 0;
    let mut tx = 0;
    for l in s.lines().skip(2) {
        let Some((name, rest)) = l.split_once(':') else { continue };
        if name.trim() == "lo" {
            continue;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        rx += f.first().copied().unwrap_or(0);
        tx += f.get(8).copied().unwrap_or(0);
    }
    (rx, tx)
}

/// Each TCP connection's bytes so far, and whose it is: (connection, bytes, pid).
pub fn parse_ss(text: &str) -> Vec<(String, u64, u32)> {
    let mut out = vec![];
    let mut cur: Option<(String, u32)> = None;
    for l in text.lines() {
        if !l.starts_with(char::is_whitespace) {
            // ESTAB 0 0 local remote users:(("name",pid=123,fd=4))
            let f: Vec<&str> = l.split_whitespace().collect();
            let pid = l.split("pid=").nth(1).and_then(|x| x.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok());
            cur = match (f.get(3), f.get(4), pid) {
                (Some(a), Some(b), Some(pid)) => Some((format!("{a} {b}"), pid)),
                _ => None,
            };
        } else if let Some((key, pid)) = cur.take() {
            let num = |k: &str| l.split_whitespace().find_map(|w| w.strip_prefix(k)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            out.push((key, num("bytes_acked:") + num("bytes_received:"), pid));
        }
    }
    out
}

/// DRM client stats of one fd: (device, client id, engine -> ns).
pub fn parse_fdinfo(text: &str) -> Option<(String, String, HashMap<String, u64>)> {
    let mut dev = None;
    let mut id = None;
    let mut eng = HashMap::new();
    for l in text.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        match k {
            "drm-pdev" => dev = Some(v.to_string()),
            "drm-client-id" => id = Some(v.to_string()),
            _ => {
                if let Some(e) = k.strip_prefix("drm-engine-") {
                    if let Some(ns) = v.strip_suffix(" ns").and_then(|n| n.trim().parse().ok()) {
                        eng.insert(e.to_string(), ns);
                    }
                }
            }
        }
    }
    Some((dev?, id?, eng)).filter(|x| !x.2.is_empty())
}

/// Engines that play or record video ("video" on Intel, "dec" and "enc" on AMD).
fn for_video(engine: &str) -> bool {
    ["video", "dec", "enc", "jpeg", "vcn"].iter().any(|k| engine.starts_with(k))
}

/// The NVIDIA card: None without one; Some(false) while it sleeps.
fn nvidia_awake() -> Option<bool> {
    for e in std::fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let d = e.path().join("device");
        if std::fs::read_to_string(d.join("vendor")).is_ok_and(|v| v.trim() == "0x10de") && e.file_name().to_string_lossy().starts_with("card") && !e.file_name().to_string_lossy().contains('-') {
            return Some(std::fs::read_to_string(d.join("power/runtime_status")).map(|s| s.trim() == "active").unwrap_or(true));
        }
    }
    None
}

/// Add `v` of measure `m` to an app.
fn count(by: &mut HashMap<String, App>, name: &str, pid: u32, m: usize, v: f64) {
    let a = by.entry(name.to_string()).or_insert_with(|| App { name: name.to_string(), ..Default::default() });
    a.uses[m] += v;
    if !a.pids.contains(&pid) {
        a.pids.push(pid);
    }
}

impl Sampler {
    /// Take the first readings, which the next sample compares with. Only memory can be told
    /// from them already.
    pub fn start() -> (Sampler, Sample) {
        // SAFETY: plain sysconf queries.
        let (tck, ncpu, page) = unsafe { (libc::sysconf(libc::_SC_CLK_TCK) as f64, libc::sysconf(libc::_SC_NPROCESSORS_ONLN) as f64, libc::sysconf(libc::_SC_PAGESIZE) as u64) };
        let mut s = Sampler {
            at: Instant::now(),
            cpu: cpu_times(),
            procs: HashMap::new(),
            gpu: HashMap::new(),
            drm_fds: HashMap::new(),
            net: net_bytes(),
            socks: HashMap::new(),
            names: HashMap::new(),
            mem: HashMap::new(),
            mem_at: Instant::now(),
            nv_at: None,
            nv_last: None,
            tck: tck.max(1.0),
            ncpu: ncpu.max(1.0),
            page: page.max(1),
        };
        let first = s.sample();
        (s, first)
    }

    fn name(&mut self, pid: u32) -> String {
        self.names.entry(pid).or_insert_with(|| app_name(pid)).clone()
    }

    /// Everything since the last call.
    pub fn sample(&mut self) -> Sample {
        let dt = self.at.elapsed().as_secs_f64().max(0.05);
        self.at = Instant::now();
        let mut out = Sample::default();

        // ---- CPU
        let c = cpu_times();
        let mut busy = c.iter().zip(&self.cpu).map(|(new, old)| {
            let (idle, all) = (new.0.saturating_sub(old.0), new.1.saturating_sub(old.1));
            if all == 0 { 0.0 } else { (100.0 * (1.0 - idle as f64 / all as f64)).max(0.0) }
        });
        out.cpu = busy.next().unwrap_or(0.0);
        out.threads = busy.collect();
        self.cpu = c;
        out.temp = crate::msi::cpu_temp();
        out.load = std::fs::read_to_string("/proc/loadavg").ok().and_then(|t| t.split_whitespace().next()?.parse().ok()).unwrap_or(0.0);
        out.watts = crate::sys::battery_watts();
        let all = pids();
        let mut by: HashMap<String, App> = HashMap::new();
        let mut procs = HashMap::new();
        if self.mem_at.elapsed() >= MEM_EVERY {
            self.mem.clear();
            self.mem_at = Instant::now();
        }
        for &pid in &all {
            let Some((t, kernel)) = proc_ticks(pid) else { continue };
            let name = if kernel { "kernel".to_string() } else { self.name(pid) };
            if let Some(old) = self.procs.get(&pid) {
                let pct = t.saturating_sub(old.ticks) as f64 / self.tck / dt * 100.0 / self.ncpu;
                count(&mut by, &name, pid, CPU, pct);
            }
            let mem = *self.mem.entry(pid).or_insert_with(|| proc_mem(pid, self.page).unwrap_or(0));
            count(&mut by, &name, pid, MEM, mem as f64);
            procs.insert(pid, Proc { ticks: t });
        }
        self.names.retain(|p, _| procs.contains_key(p));
        self.mem.retain(|p, _| procs.contains_key(p));
        self.drm_fds.retain(|p, _| procs.contains_key(p));
        self.procs = procs;
        meminfo(&mut out);

        // ---- GPU: every app's DRM engine time
        let mut gpu_now: HashMap<(String, String), (u32, HashMap<String, u64>)> = HashMap::new();
        for &pid in &all {
            let fds = self.drm_fds.entry(pid).or_insert_with(|| {
                std::fs::read_dir(format!("/proc/{pid}/fd"))
                    .map(|rd| rd.flatten().filter(|e| std::fs::read_link(e.path()).is_ok_and(|l| l.starts_with("/dev/dri"))).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                    .unwrap_or_default()
            });
            for fd in fds.iter() {
                let Ok(t) = std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")) else { continue };
                if let Some((dev, id, eng)) = parse_fdinfo(&t) {
                    gpu_now.entry((dev, id)).or_insert((pid, eng));
                }
            }
        }
        if !gpu_now.is_empty() {
            let mut engines: HashMap<String, u64> = HashMap::new();
            for (k, (pid, eng)) in &gpu_now {
                let Some((_, old)) = self.gpu.get(k) else { continue };
                let mut busiest = 0u64;
                for (e, ns) in eng {
                    let d = ns.saturating_sub(old.get(e).copied().unwrap_or(*ns));
                    *engines.entry(e.clone()).or_default() += d;
                    busiest = busiest.max(d);
                }
                let name = self.names.get(pid).cloned().unwrap_or_else(|| app_name(*pid));
                count(&mut by, &name, *pid, GPU, busiest as f64 / (dt * 1e9) * 100.0);
            }
            let busiest = |of: &dyn Fn(&str) -> bool| (engines.iter().filter(|(e, _)| of(e)).map(|(_, ns)| *ns).max().unwrap_or(0) as f64 / (dt * 1e9) * 100.0).min(100.0);
            out.gpu = Some(busiest(&|_| true));
            out.gpu_draw = busiest(&|e| !for_video(e));
            out.gpu_video = busiest(&for_video);
        }
        self.gpu = gpu_now;
        // NVIDIA, only while awake, every 2 s at most (nvidia-smi is slow)
        out.nvidia = nvidia_awake().map(|awake| {
            if !awake {
                return None;
            }
            if self.nv_at.is_none_or(|t| t.elapsed().as_secs_f64() >= 2.0) {
                self.nv_at = Some(Instant::now());
                self.nv_last = crate::sys::output("nvidia-smi", &["--query-gpu=utilization.gpu", "--format=csv,noheader,nounits"]).trim().parse().ok();
            }
            self.nv_last
        });

        // ---- network
        let n = net_bytes();
        out.rx = n.0.saturating_sub(self.net.0) as f64 / dt;
        out.tx = n.1.saturating_sub(self.net.1) as f64 / dt;
        self.net = n;
        out.net_total = n.0 + n.1;
        let ss = std::process::Command::new("ss").args(["-tinpH"]).stderr(std::process::Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut socks = HashMap::new();
        for (key, bytes, pid) in parse_ss(&ss) {
            if let Some(old) = self.socks.get(&key) {
                let rate = bytes.saturating_sub(*old) as f64 / dt;
                let name = self.names.get(&pid).cloned().unwrap_or_else(|| app_name(pid));
                count(&mut by, &name, pid, NET, rate);
            }
            socks.insert(key, bytes);
        }
        self.socks = socks;
        // a process that ended but wasn't collected yet uses nothing at all
        out.apps = by.into_values().filter(|a| a.uses.iter().any(|v| *v > 0.0)).collect();
        out
    }
}

/// Programs the monitor won't end: the desktop itself.
pub fn essential(name: &str) -> bool {
    matches!(name, "kernel" | "Xorg" | "X" | "i3" | "picom" | "systemd" | "dbus-broker" | "dbus-daemon" | "pipewire" | "wireplumber" | "pipewire-pulse" | "NetworkManager" | "greetd" | "login" | "sudo" | "polkitd") || name.starts_with("dusk")
}

/// A process and when it started: its number can come back as another program.
pub type Asked = (u32, u64);

/// When a running process started (field 22), in ticks since the computer did. None: it's gone,
/// or ended and only waits to be collected.
fn started(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let f: Vec<&str> = s[s.rfind(')')? + 2..].split_whitespace().collect();
    if matches!(*f.first()?, "Z" | "X") { None } else { f.get(19)?.parse().ok() }
}

/// Ask an app to quit (SIGTERM to each of its processes that's yours). Returns those asked.
pub fn end(app: &App) -> Vec<Asked> {
    let me = unsafe { libc::getuid() };
    let mine = |pid: &u32| std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == me);
    let asked: Vec<Asked> = app.pids.iter().filter(|p| mine(p)).filter_map(|&p| Some((p, started(p)?))).collect();
    // SAFETY: kill(2) on a pid we just checked is ours.
    asked.into_iter().filter(|a| unsafe { libc::kill(a.0 as i32, libc::SIGTERM) } == 0).collect()
}

/// Is any of them still running?
pub fn still_there(asked: &[Asked]) -> bool {
    asked.iter().any(|a| started(a.0) == Some(a.1))
}

/// End those that are still running, ready or not (SIGKILL). Never a program that got the
/// number of one of them since.
pub fn force(asked: &[Asked]) {
    for a in asked.iter().filter(|a| started(a.0) == Some(a.1)) {
        // SAFETY: kill(2) on a process we asked before, and that's still the same one.
        unsafe { libc::kill(a.0 as i32, libc::SIGKILL) };
    }
}

/// "1.2 MB/s", "40 KB/s", "0 B/s".
pub fn rate(b: f64) -> String {
    if b < 1000.0 {
        format!("{b:.0} B/s")
    } else {
        format!("{}/s", crate::storage::human(b as u64))
    }
}

/// Is there anything to show for the GPU (a DRM device)?
pub fn has_gpu() -> bool {
    Path::new("/dev/dri").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ss_and_fdinfo() {
        let ss = "ESTAB 0      0      [::1]:42286      [2607:6bc0::10]:443 users:((\"firefox\",pid=62691,fd=14))\n\t cubic bytes_sent:1600490 bytes_acked:1600491 bytes_received:38301 segs_out:1445\nESTAB 0 0 1.2.3.4:5 6.7.8.9:443 users:((\"curl\",pid=7,fd=3))\n\t cubic bytes_acked:10 bytes_received:5\n";
        let v = parse_ss(ss);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], ("[::1]:42286 [2607:6bc0::10]:443".to_string(), 1600491 + 38301, 62691));
        assert_eq!(v[1].1, 15);
        let fi = "pos:\t0\ndrm-driver:\ti915\ndrm-client-id:\t65\ndrm-pdev:\t0000:00:02.0\ndrm-engine-render:\t1997515184 ns\ndrm-engine-copy:\t0 ns\n";
        let (dev, id, eng) = parse_fdinfo(fi).unwrap();
        assert_eq!((dev.as_str(), id.as_str(), eng["render"]), ("0000:00:02.0", "65", 1997515184));
        assert!(parse_fdinfo("pos:\t0\n").is_none());
        assert_eq!(parse_pss("55e-7ff ---p 00000000 00:00 0 [rollup]\nRss:  5120 kB\nPss:  2048 kB\nPss_Anon:  12 kB\n"), Some(2048 * 1024));
        assert_eq!(parse_pss(""), None); // a kernel thread
        assert_eq!(pick_name(Some("firefox"), || "Isolated Web Co".into()), "firefox");
        assert_eq!(pick_name(Some("2.1.339"), || "claude".into()), "claude");
        assert_eq!(pick_name(None, || "kworker/0:1".into()), "kworker/0:1");
    }

    /// With programs of its own: one that quits when asked, one that doesn't.
    #[test]
    fn asks_then_forces_the_same_process() {
        use std::os::unix::process::CommandExt;
        let run = |deaf: bool| {
            let mut c = std::process::Command::new("sleep");
            c.arg("60");
            if deaf {
                // SAFETY: signal(2) is allowed between fork and exec; "ignore" outlives the exec
                unsafe { c.pre_exec(|| { libc::signal(libc::SIGTERM, libc::SIG_IGN); Ok(()) }) };
            }
            c.spawn().unwrap()
        };
        let gone = |a: &[Asked]| (0..100).any(|_| { std::thread::sleep(Duration::from_millis(10)); !still_there(a) });
        let app = |pid: u32| App { name: "sleep".into(), pids: vec![pid], ..Default::default() };

        let mut nice = run(false);
        let asked = end(&app(nice.id()));
        assert_eq!(asked.len(), 1);
        assert!(gone(&asked), "gone, though nobody collected it yet");
        nice.wait().unwrap();

        let mut deaf = run(true);
        let asked = end(&app(deaf.id()));
        std::thread::sleep(Duration::from_millis(100));
        assert!(still_there(&asked));
        // the same number, another start: another program
        force(&[(asked[0].0, asked[0].1 + 1)]);
        std::thread::sleep(Duration::from_millis(100));
        assert!(still_there(&asked));
        force(&asked);
        assert!(gone(&asked));
        deaf.wait().unwrap();
        // someone else's is never asked
        assert!(end(&app(1)).is_empty());
    }

    #[test]
    fn samples_add_up() {
        let (mut s, first) = Sampler::start();
        assert!(first.mem_total > 0 && first.apps.iter().any(|a| a.uses[MEM] > 0.0), "memory is known at once");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let x = s.sample();
        assert!((0.0..=100.0).contains(&x.cpu));
        assert!(x.mem_total > 0 && x.mem_used <= x.mem_total);
        assert_eq!(x.threads.len(), s.ncpu as usize);
        assert!(x.mem_free < x.mem_total && x.swap_used <= x.swap_total);
        let me = x.apps.iter().find(|a| a.pids.contains(&std::process::id())).expect("this test is an app too");
        assert!(me.uses[MEM] > 0.0);
        // each process belongs to one app
        let mut pids: Vec<u32> = x.apps.iter().flat_map(|a| a.pids.clone()).collect();
        let n = pids.len();
        pids.sort_unstable();
        pids.dedup();
        assert_eq!(pids.len(), n);
        assert!(for_video("video-enhance") && for_video("dec") && !for_video("render"));
        assert!(essential("Xorg") && essential("dusk-bar") && !essential("firefox"));
    }
}
