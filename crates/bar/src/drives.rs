//! Removable drives (USB sticks, SD cards, phones in storage mode): what's plugged in and
//! where it's mounted, from sysfs and /proc/self/mounts. The bar shows one icon per drive;
//! the main bar also notifies when one is plugged in, mounted and unmounted.
//!
//! Mounting and ejecting go through `udisksctl` (udisks2), which lets you do it without a
//! password; without it the icon still shows drives you mount yourself. With
//! `panels.auto_mount` the main bar mounts a drive as soon as it's plugged in (and at login).
//!
//! Phones and cameras aren't disks: they talk MTP or PTP over USB, so they're found in
//! /sys/bus/usb and opened with `gio mount` (gvfs-mtp, gvfs-gphoto2), under /run/user/$UID/gvfs.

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
    /// "sdb", or "mtp:SAMSUNG_SAMSUNG_Android_RFCT…" for a phone
    pub dev: String,
    /// "SanDisk Ultra" (vendor + model) or the label of its first partition.
    pub name: String,
    pub parts: Vec<Part>,
    pub kind: Kind,
    /// gvfs address of a phone or camera ("mtp://SAMSUNG_SAMSUNG_Android_RFCT…/"); None for disks.
    pub uri: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Disk,
    /// MTP (Android "File transfer")
    Phone,
    /// PTP (cameras, phones in photo mode)
    Camera,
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
        out.push(Drive { dev, name, parts, kind: Kind::Disk, uri: None });
    }
    // SAFETY: getuid can't fail.
    let gvfs = format!("/run/user/{}/gvfs", unsafe { libc::getuid() });
    out.extend(scan_usb(Path::new("/sys/bus/usb/devices"), Path::new("/run/udev/data"), Path::new(&gvfs)));
    out
}

/// Phones and cameras plugged in: USB devices with an imaging interface (class 06, which MTP
/// and PTP both use). gvfs names them by udev's ID_SERIAL ("SAMSUNG_SAMSUNG_Android_RFCT…").
fn scan_usb(usb: &Path, udev: &Path, gvfs: &Path) -> Vec<Drive> {
    let Ok(rd) = std::fs::read_dir(usb) else { return vec![] };
    let mut devs: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.contains(':') && !n.starts_with("usb")).collect();
    devs.sort();
    let mut out = vec![];
    for d in devs {
        let sys = usb.join(&d);
        let Ok(rd) = std::fs::read_dir(&sys) else { continue };
        let ifaces: Vec<_> = rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{d}:"))).map(|e| e.path()).collect();
        let Some(img) = ifaces.iter().find(|i| read(&i.join("bInterfaceClass")) == "06") else { continue };
        let (kind, scheme) = if read(&img.join("interface")).contains("MTP") { (Kind::Phone, "mtp") } else { (Kind::Camera, "gphoto2") };
        let (bus, num) = (read(&sys.join("busnum")).parse::<u32>().unwrap_or(0), read(&sys.join("devnum")).parse::<u32>().unwrap_or(0));
        // usb_device char nodes are major 189, minor (bus-1)*128 + (dev-1)
        let data = read(&udev.join(format!("c189:{}", (bus.max(1) - 1) * 128 + num.max(1) - 1)));
        let Some(serial) = data.lines().find_map(|l| l.strip_prefix("E:ID_SERIAL=")).map(str::to_string) else { continue };
        let dir = gvfs.join(format!("{scheme}:host={serial}"));
        let name = match read(&sys.join("product")).replace('_', " ").trim() {
            "" => if kind == Kind::Phone { "Phone".to_string() } else { "Camera".to_string() },
            s => s.to_string(),
        };
        let mount = dir.is_dir().then(|| dir.to_string_lossy().into_owned());
        out.push(Drive { dev: format!("{scheme}:{serial}"), name, parts: vec![Part { name: serial.clone(), label: String::new(), mount }], kind, uri: Some(format!("{scheme}://{serial}/")) });
    }
    out
}

/// Mount every unmounted partition of a drive (udisksctl, no password for removable media),
/// waiting for each. Partitions it can't mount (no filesystem, no udisks) are left as they are.
pub fn mount_all(d: &Drive) {
    if let Some(uri) = &d.uri {
        if d.mount().is_none() {
            let _ = std::process::Command::new("gio").args(["mount", uri]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        }
        return;
    }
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
                None if d.kind == Kind::Phone => (format!("{} connected", d.label()), "Unlock it and choose File transfer, then click it on the bar.".to_string()),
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
    // phones over MTP may not report a size
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 || s.f_blocks == 0 {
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
        let d = |m: Option<&str>| Drive { dev: "sdb".into(), name: "SanDisk".into(), parts: vec![part(m)], kind: Kind::Disk, uri: None };
        assert_eq!(changes(&[], &[d(None)])[0].0, "STICK connected");
        assert_eq!(changes(&[d(None)], &[d(Some("/mnt"))])[0].0, "STICK mounted");
        assert_eq!(changes(&[d(Some("/mnt"))], &[d(None)])[0].0, "STICK unmounted");
        assert!(changes(&[d(None)], &[]).is_empty());
    }

    #[test]
    fn phones_are_found() {
        let t = std::env::temp_dir().join(format!("dusk-usb-{}", std::process::id()));
        let w = |p: &str, s: &str| {
            let p = t.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        // a phone on File transfer, mounted; a camera, not mounted; a mouse
        for (d, bus, num, class, iface, serial) in [("1-1", "1", "6", "06", "MTP", "SAMSUNG_SAMSUNG_Android_X1"), ("1-2", "1", "7", "06", "", "Canon_EOS_Y2"), ("1-3", "1", "2", "03", "", "Mouse_Z3")] {
            w(&format!("usb/{d}/busnum"), bus);
            w(&format!("usb/{d}/devnum"), num);
            w(&format!("usb/{d}/product"), "SAMSUNG_Android");
            w(&format!("usb/{d}/{d}:1.0/bInterfaceClass"), class);
            w(&format!("usb/{d}/{d}:1.0/interface"), iface);
            w(&format!("udev/c189:{}", num.parse::<u32>().unwrap() - 1), &format!("E:ID_SERIAL={serial}\n"));
        }
        std::fs::create_dir_all(t.join("gvfs/mtp:host=SAMSUNG_SAMSUNG_Android_X1")).unwrap();
        let found = scan_usb(&t.join("usb"), &t.join("udev"), &t.join("gvfs"));
        let _ = std::fs::remove_dir_all(&t);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].kind, found[0].uri.as_deref(), found[0].label().as_str()), (Kind::Phone, Some("mtp://SAMSUNG_SAMSUNG_Android_X1/"), "SAMSUNG Android"));
        assert!(found[0].mount().unwrap().ends_with("gvfs/mtp:host=SAMSUNG_SAMSUNG_Android_X1"));
        assert_eq!((found[1].kind, found[1].uri.as_deref(), found[1].mount()), (Kind::Camera, Some("gphoto2://Canon_EOS_Y2/"), None));
        let locked = Drive { parts: vec![Part { mount: None, ..found[0].parts[0].clone() }], ..found[0].clone() };
        assert_eq!(changes(&[], &[locked])[0].1, "Unlock it and choose File transfer, then click it on the bar.");
    }
}
