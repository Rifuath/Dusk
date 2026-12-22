//! System monitor numbers (`dusk-pick monitor`): CPU, memory, GPU and network, each with the
//! apps using most of it. Everything comes from /proc and sysfs as you (no root):
//! - CPU and memory per app: /proc/<pid>/stat and smaps_rollup, grouped by program;
//! - GPU (Intel, AMD…): each app's engine time in /proc/<pid>/fdinfo (DRM client stats);
//!   the NVIDIA card is only asked (nvidia-smi) while it's awake, never woken for it;
//! - network: /proc/net/dev for the total, `ss` for each app's TCP connections (QUIC / UDP
//!   traffic can't be told apart per app without root, so it only counts in the total).
//! Only measured while the monitor is open.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// An app (all its processes together) and how much it uses.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub name: String,
    /// CPU and GPU: percent; memory: bytes; network: bytes per second.
    pub value: f64,
    pub pids: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct Sample {
    pub cpu: f64,
    pub cpu_top: Vec<App>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub mem_top: Vec<App>,
    /// The built-in GPU's busiest engine, percent (None: no stats here).
    pub gpu: Option<f64>,
    pub gpu_top: Vec<App>,
    /// The NVIDIA card: None = there isn't one; Some(None) = asleep; Some(Some(%)) = in use.
    pub nvidia: Option<Option<f64>>,
    pub rx: f64,
    pub tx: f64,
    pub net_top: Vec<App>,
}

struct Proc {
    ticks: u64,
}

/// Adding up what a process shares takes the kernel a while (some 50 ms for all of them).
const MEM_EVERY: Duration = Duration::from_millis(2500);

pub struct Sampler {
    at: Instant,
    cpu: (u64, u64),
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

/// (idle, total) jiffies from the "cpu" line of /proc/stat.
fn cpu_times() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    let v: Vec<u64> = s.lines().next().unwrap_or("").split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
    (idle, v.iter().take(8).sum())
}

/// utime + stime of a process (fields 14 and 15, after the name in parentheses).
fn proc_ticks(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &s[s.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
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

fn meminfo() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| s.lines().find(|l| l.starts_with(k)).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(0) * 1024;
    let total = get("MemTotal:");
    (total.saturating_sub(get("MemAvailable:")), total)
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

/// The top `n` of `by` (name -> value, pids).
fn top(by: HashMap<String, (f64, Vec<u32>)>, n: usize, min: f64) -> Vec<App> {
    let mut v: Vec<App> = by.into_iter().filter(|(_, (x, _))| *x > min).map(|(name, (value, pids))| App { name, value, pids }).collect();
    v.sort_by(|a, b| b.value.total_cmp(&a.value).then_with(|| a.name.cmp(&b.name)));
    v.truncate(n);
    v
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    /// Take the first readings (the first sample compares against these).
    pub fn new() -> Sampler {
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
        let _ = s.sample();
        s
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
        let (di, dtot) = (c.0.saturating_sub(self.cpu.0), c.1.saturating_sub(self.cpu.1));
        out.cpu = if dtot == 0 { 0.0 } else { 100.0 * (1.0 - di as f64 / dtot as f64) };
        self.cpu = c;
        let all = pids();
        let mut cpu_by: HashMap<String, (f64, Vec<u32>)> = HashMap::new();
        let mut mem_by: HashMap<String, (f64, Vec<u32>)> = HashMap::new();
        let mut procs = HashMap::new();
        if self.mem_at.elapsed() >= MEM_EVERY {
            self.mem.clear();
            self.mem_at = Instant::now();
        }
        for &pid in &all {
            let Some(t) = proc_ticks(pid) else { continue };
            let name = self.name(pid);
            if let Some(old) = self.procs.get(&pid) {
                let pct = t.saturating_sub(old.ticks) as f64 / self.tck / dt * 100.0 / self.ncpu;
                let e = cpu_by.entry(name.clone()).or_default();
                e.0 += pct;
                e.1.push(pid);
            }
            let mem = *self.mem.entry(pid).or_insert_with(|| proc_mem(pid, self.page).unwrap_or(0));
            if mem > 0 {
                let e = mem_by.entry(name).or_default();
                e.0 += mem as f64;
                e.1.push(pid);
            }
            procs.insert(pid, Proc { ticks: t });
        }
        self.names.retain(|p, _| procs.contains_key(p));
        self.mem.retain(|p, _| procs.contains_key(p));
        self.drm_fds.retain(|p, _| procs.contains_key(p));
        self.procs = procs;
        out.cpu_top = top(cpu_by, 3, 0.05);
        (out.mem_used, out.mem_total) = meminfo();
        out.mem_top = top(mem_by, 3, 0.0);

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
            let mut gpu_by: HashMap<String, (f64, Vec<u32>)> = HashMap::new();
            for (k, (pid, eng)) in &gpu_now {
                let Some((_, old)) = self.gpu.get(k) else { continue };
                let mut busiest = 0u64;
                for (e, ns) in eng {
                    let d = ns.saturating_sub(old.get(e).copied().unwrap_or(*ns));
                    *engines.entry(e.clone()).or_default() += d;
                    busiest = busiest.max(d);
                }
                let name = self.names.get(pid).cloned().unwrap_or_else(|| app_name(*pid));
                let e = gpu_by.entry(name).or_default();
                e.0 += busiest as f64 / (dt * 1e9) * 100.0;
                e.1.push(*pid);
            }
            out.gpu = Some((engines.values().copied().max().unwrap_or(0) as f64 / (dt * 1e9) * 100.0).min(100.0));
            out.gpu_top = top(gpu_by, 3, 0.05);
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
        let ss = std::process::Command::new("ss").args(["-tinpH"]).stderr(std::process::Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let mut socks = HashMap::new();
        let mut net_by: HashMap<String, (f64, Vec<u32>)> = HashMap::new();
        for (key, bytes, pid) in parse_ss(&ss) {
            if let Some(old) = self.socks.get(&key) {
                let rate = bytes.saturating_sub(*old) as f64 / dt;
                let name = self.names.get(&pid).cloned().unwrap_or_else(|| app_name(pid));
                let e = net_by.entry(name).or_default();
                e.0 += rate;
                if !e.1.contains(&pid) {
                    e.1.push(pid);
                }
            }
            socks.insert(key, bytes);
        }
        self.socks = socks;
        out.net_top = top(net_by, 3, 100.0);
        out
    }
}

/// Programs the monitor won't end: the desktop itself.
pub fn essential(name: &str) -> bool {
    matches!(name, "Xorg" | "X" | "i3" | "picom" | "systemd" | "dbus-broker" | "dbus-daemon" | "pipewire" | "wireplumber" | "pipewire-pulse" | "NetworkManager" | "greetd" | "login" | "sudo" | "polkitd") || name.starts_with("dusk") || name.starts_with("kworker")
}

/// Ask an app to quit (SIGTERM to each of its processes that's yours).
pub fn end(app: &App) -> usize {
    let me = unsafe { libc::getuid() };
    let mut n = 0;
    for &pid in &app.pids {
        let mine = std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| std::os::unix::fs::MetadataExt::uid(&m) == me);
        // SAFETY: kill(2) on a pid we just checked is ours.
        if mine && unsafe { libc::kill(pid as i32, libc::SIGTERM) } == 0 {
            n += 1;
        }
    }
    n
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

    #[test]
    fn samples_add_up() {
        let mut s = Sampler::new();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let x = s.sample();
        assert!((0.0..=100.0).contains(&x.cpu));
        assert!(x.mem_total > 0 && x.mem_used <= x.mem_total);
        assert!(x.cpu_top.len() <= 3 && x.mem_top.len() == 3);
        assert!(essential("Xorg") && essential("dusk-bar") && !essential("firefox"));
    }
}
