//! Removable drives (USB sticks, SD cards, phones in storage mode): what's plugged in and
//! where it's mounted, from sysfs and /proc/self/mounts. The bar shows one icon per drive;
//! the main bar also notifies when one is plugged in, mounted and unmounted.
//!
//! Mounting and ejecting go through `udisksctl` (udisks2), which lets you do it without a
//! password; without it the icon still shows drives you mount yourself. With
//! `panels.auto_mount` the main bar mounts a drive as soon as it's plugged in (and at login).

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// "sdb1" (or "sdb" for a stick with no partition table).
    pub name: String,
    pub label: String,
    pub mount: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// "sdb"
    pub dev: String,
    /// "SanDisk Ultra" (vendor + model) or the label of its first partition.
    pub name: String,
    pub parts: Vec<Part>,
}

impl Drive {
    /// What to call it: the label of a mounted (or any) partition, else the model.
    pub fn label(&self) -> String {
        let p = self.parts.iter().find(|p| p.mount.is_some()).or(self.parts.first());
        match p {
            Some(p) if !p.label.is_empty() => p.label.clone(),
            _ => self.name.clone(),
        }
    }

    pub fn mount(&self) -> Option<&str> {
        self.parts.iter().find_map(|p| p.mount.as_deref())
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default().trim().to_string()
}

/// `/proc/self/mounts` writes spaces and such as octal escapes (`\040`).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// device name ("sdb1") → mount point, from the text of /proc/self/mounts.
pub fn parse_mounts(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let dev = f.next()?.strip_prefix("/dev/")?.to_string();
            Some((dev, unescape(f.next()?)))
        })
        .collect()
}

/// Filesystem labels by device name, from /dev/disk/by-label.
fn labels() -> Vec<(String, String)> {
    let Ok(rd) = std::fs::read_dir("/dev/disk/by-label") else { return vec![] };
    rd.flatten()
        .filter_map(|e| {
            let target = std::fs::read_link(e.path()).ok()?;
            let dev = target.file_name()?.to_string_lossy().into_owned();
            Some((dev, unescape(&e.file_name().to_string_lossy().replace("\\x20", " "))))
        })
        .collect()
}

/// Is this disk removable media (USB, SD card)?
fn removable(dev: &str) -> bool {
    let sys = Path::new("/sys/block").join(dev);
    if read(&sys.join("size")) == "0" || dev.starts_with("loop") || dev.starts_with("zram") || dev.starts_with("dm-") {
        return false; // empty card reader, or not a real disk
    }
    let real = std::fs::canonicalize(&sys).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    read(&sys.join("removable")) == "1" || real.contains("/usb") || dev.starts_with("mmcblk")
}

/// Removable drives plugged in right now.
pub fn scan() -> Vec<Drive> {
    let Ok(rd) = std::fs::read_dir("/sys/block") else { return vec![] };
    let mounts = parse_mounts(&std::fs::read_to_string("/proc/self/mounts").unwrap_or_default());
    let labels = labels();
    let mount_of = |n: &str| mounts.iter().find(|(d, _)| d == n).map(|(_, m)| m.clone());
    let label_of = |n: &str| labels.iter().find(|(d, _)| d == n).map(|(_, l)| l.clone()).unwrap_or_default();
    let mut out = vec![];
    let mut devs: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    devs.sort();
    for dev in devs {
        if !removable(&dev) {
            continue;
        }
        let sys = Path::new("/sys/block").join(&dev);
        // partitions are subdirectories named after the disk ("sdb1", "mmcblk0p1")
        let mut parts: Vec<Part> = std::fs::read_dir(&sys)
            .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(&dev) && n != &dev).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .map(|n| Part { label: label_of(&n), mount: mount_of(&n), name: n })
            .collect();
        parts.sort_by(|a, b| a.name.cmp(&b.name));
        if parts.is_empty() {
            parts.push(Part { label: label_of(&dev), mount: mount_of(&dev), name: dev.clone() });
        }
        let vendor = read(&sys.join("device/vendor"));
        let model = read(&sys.join("device/model"));
        let name = match format!("{vendor} {model}").trim() {
            "" => "USB drive".to_string(),
            s => s.to_string(),
        };
        out.push(Drive { dev, name, parts });
    }
    out
}

/// Mount every unmounted partition of a drive (udisksctl, no password for removable media),
/// waiting for each. Partitions it can't mount (no filesystem, no udisks) are left as they are.
pub fn mount_all(d: &Drive) {
    for p in d.parts.iter().filter(|p| p.mount.is_none()) {
        let _ = std::process::Command::new("udisksctl")
            .args(["mount", "--no-user-interaction", "-b", &format!("/dev/{}", p.name)])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// Notifications for what changed between two scans (plugged in, mounted, unmounted).
pub fn changes(before: &[Drive], now: &[Drive]) -> Vec<(String, String)> {
    let mut out = vec![];
    for d in now {
        match before.iter().find(|b| b.dev == d.dev) {
            None => out.push(match d.mount() {
                Some(m) => (format!("{} connected", d.label()), format!("Mounted at {m}{}. Click it on the bar to open, right-click to eject.", space(m).map(|s| format!(" ({s})")).unwrap_or_default())),
                None => (format!("{} connected", d.label()), "Click it on the bar to open it, right-click to eject.".to_string()),
            }),
            Some(b) => match (b.mount(), d.mount()) {
                (None, Some(m)) => out.push((format!("{} mounted", d.label()), format!("At {m}{}", space(m).map(|s| format!(" · {s}")).unwrap_or_default()))),
                (Some(_), None) => out.push((format!("{} unmounted", b.label()), "Safe to unplug.".to_string())),
                _ => {}
            },
        }
    }
    out
}

/// Free / total space of a mount point, "12.4 GB free of 29.8 GB".
pub fn space(mount: &str) -> Option<String> {
    let c = std::ffi::CString::new(mount).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a valid C string and s a valid statvfs to fill.
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let gb = |blocks: u64| blocks as f64 * s.f_frsize as f64 / 1e9;
    Some(format!("{:.1} GB free of {:.1} GB", gb(s.f_bavail as u64), gb(s.f_blocks as u64)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_are_parsed() {
        let m = parse_mounts("proc /proc proc rw 0 0\n/dev/sdb1 /run/media/me/MY\\040STICK vfat rw 0 0\n/dev/nvme0n1p2 / ext4 rw 0 0\n");
        assert_eq!(m, vec![("sdb1".into(), "/run/media/me/MY STICK".into()), ("nvme0n1p2".into(), "/".into())]);
    }

    #[test]
    fn changes_are_named() {
        let part = |m: Option<&str>| Part { name: "sdb1".into(), label: "STICK".into(), mount: m.map(Into::into) };
        let d = |m: Option<&str>| Drive { dev: "sdb".into(), name: "SanDisk".into(), parts: vec![part(m)] };
        assert_eq!(changes(&[], &[d(None)])[0].0, "STICK connected");
        assert_eq!(changes(&[d(None)], &[d(Some("/mnt"))])[0].0, "STICK mounted");
        assert_eq!(changes(&[d(Some("/mnt"))], &[d(None)])[0].0, "STICK unmounted");
        assert!(changes(&[d(None)], &[]).is_empty());
    }
}
