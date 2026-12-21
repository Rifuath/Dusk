//! `dusk mounts --user NAME`: mount the other internal disks and partitions at startup, never
//! Windows. Run as root by `dusk-mounts.service` (in the background: nothing waits for it).
//!
//! What it mounts: a partition on an internal disk (not removable, not hot-plugged: those are
//! the bar's) with a filesystem we know, not mounted yet and not in /etc/fstab. What it never
//! touches, by partition type: EFI, Microsoft reserved, Windows recovery, swap, BIOS boot,
//! /boot and Linux roots. And Windows itself: an NTFS partition is mounted read-only once to
//! look for Windows/System32, and the answer is kept by UUID in /var/lib/dusk/mounts, so later
//! boots don't look again. A partition that won't mount (Windows Fast Startup leaves NTFS
//! locked) is listed in /run/dusk-mounts, and the bar says so at login.

use std::path::{Path, PathBuf};
use std::process::Command;

const CACHE: &str = "/var/lib/dusk/mounts";
pub const FAILED: &str = "/run/dusk-mounts";

/// Partition types never mounted (GPT GUIDs, and MBR ids for EFI, swap, recovery).
const NEVER: [&str; 11] = [
    "c12a7328-f81f-11d2-ba4b-00a0c93ec93b", // EFI System
    "e3c9e316-0b5c-4db8-817d-f92df00215ae", // Microsoft reserved
    "de94bba4-06d1-4d40-a16a-bfd50179d6ac", // Windows recovery
    "0657fd6d-a4ab-43c4-84e5-0933c84b4f4f", // Linux swap
    "21686148-6449-6e6f-744e-656564454649", // BIOS boot
    "bc13c2ff-59e6-4262-a352-b275fd6f7172", // /boot (XBOOTLDR)
    "4f68bce3-e8cd-4db1-96e7-fbcaf984b709", // Linux root (x86-64)
    "b921b045-1df0-41c3-af44-4c6f280d3fae", // Linux root (aarch64)
    "0xef",
    "0x82",
    "0x27",
];
const FILESYSTEMS: [&str; 6] = ["ntfs", "exfat", "vfat", "ext4", "btrfs", "xfs"];

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub path: String,
    pub uuid: String,
    pub label: String,
    pub fstype: String,
}

/// One `lsblk -P` line ("KEY=\"value\" …") as pairs. lsblk writes `"` and odd bytes as \xNN.
fn pairs(line: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = line.trim();
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq].trim().to_string();
        let after = &rest[eq + 2..];
        let Some(end) = after.find('"') else { break };
        out.push((key, unhex(&after[..end])));
        rest = &after[end + 1..];
    }
    out
}

fn unhex(s: &str) -> String {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1] == b'x' {
            if let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16) {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The partitions worth mounting, from `lsblk -P -o PATH,UUID,LABEL,FSTYPE,PARTTYPE,RM,HOTPLUG,TYPE,MOUNTPOINT`
/// and the text of /etc/fstab.
pub fn candidates(lsblk: &str, fstab: &str) -> Vec<Part> {
    let in_fstab = |uuid: &str, path: &str| {
        fstab.lines().filter(|l| !l.trim_start().starts_with('#')).filter_map(|l| l.split_whitespace().next()).any(|d| d == format!("UUID={uuid}") || d == path)
    };
    lsblk
        .lines()
        .filter_map(|l| {
            let kv = pairs(l);
            let get = |k: &str| kv.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str()).unwrap_or("");
            let ok = get("TYPE") == "part"
                && get("RM") == "0"
                && get("HOTPLUG") == "0"
                && get("MOUNTPOINT").is_empty()
                && !get("UUID").is_empty()
                && FILESYSTEMS.contains(&get("FSTYPE"))
                && !NEVER.contains(&get("PARTTYPE").to_lowercase().as_str())
                && !in_fstab(get("UUID"), get("PATH"));
            ok.then(|| Part { path: get("PATH").into(), uuid: get("UUID").into(), label: get("LABEL").into(), fstype: get("FSTYPE").into() })
        })
        .collect()
}

/// `/mnt/<label>` (or the start of the UUID), made safe as one folder name.
pub fn mount_point(p: &Part, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let base: String = if p.label.trim().is_empty() { p.uuid.chars().take(8).collect() } else { p.label.trim().to_string() };
    let base: String = base.chars().map(|c| if c.is_alphanumeric() || "-_. ".contains(c) { c } else { '_' }).collect();
    let base = base.trim_start_matches('.').replace(' ', "-");
    let base = if base.is_empty() { "disk".to_string() } else { base };
    (1..)
        .map(|n| PathBuf::from("/mnt").join(if n == 1 { base.clone() } else { format!("{base}-{n}") }))
        .find(|d| !taken(d))
        .unwrap()
}

/// "uuid state" lines: state is `windows` (never mount) or `mount`.
pub fn cached(text: &str, uuid: &str) -> Option<String> {
    text.lines().find_map(|l| l.split_once(' ').filter(|(u, _)| *u == uuid).map(|(_, s)| s.trim().to_string()))
}

fn run(cmd: &str, args: &[&str], dry: bool) -> Result<(), String> {
    if dry {
        println!("  would run: {cmd} {}", args.join(" "));
        return Ok(());
    }
    let o = Command::new(cmd).args(args).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// Mount it read-only for a moment: is Windows installed on it? None if it won't mount.
fn holds_windows(p: &Part) -> Option<bool> {
    let dir = std::env::temp_dir().join(format!("dusk-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let d = dir.to_str()?;
    let r = run("mount", &["-t", "ntfs3", "-o", "ro", &p.path, d], false).ok().map(|_| {
        let w = dir.join("Windows/System32").is_dir();
        let _ = run("umount", &[d], false);
        w
    });
    let _ = std::fs::remove_dir(&dir);
    r
}

fn id_of(flag: &str, user: &str) -> Option<String> {
    let o = Command::new("id").args([flag, user]).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// The user's home, from /etc/passwd.
fn home_of(user: &str) -> Option<PathBuf> {
    std::fs::read_to_string("/etc/passwd").ok()?.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.len() > 5 && f[0] == user).map(|f| PathBuf::from(f[5]))
}

pub fn run_all(user: &str, dry: bool) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(h) = home_of(user) {
        if !dusk_core::Config::load_from(h.join(".config/dusk/config.toml")).panels.mount_internal {
            println!("Mount internal drives is off in Settings › System: nothing to do");
            return Ok(());
        }
    }
    let (uid, gid) = (id_of("-u", user).ok_or(format!("no user {user}"))?, id_of("-g", user).unwrap_or_default());
    let lsblk = Command::new("lsblk").args(["-P", "-n", "-o", "PATH,UUID,LABEL,FSTYPE,PARTTYPE,RM,HOTPLUG,TYPE,MOUNTPOINT"]).output()?;
    let parts = candidates(&String::from_utf8_lossy(&lsblk.stdout), &std::fs::read_to_string("/etc/fstab").unwrap_or_default());
    let mut cache = std::fs::read_to_string(CACHE).unwrap_or_default();
    let mut failed = String::new();
    for p in parts {
        let name = if p.label.is_empty() { p.path.clone() } else { p.label.clone() };
        if p.fstype == "ntfs" && cached(&cache, &p.uuid).is_none() {
            match holds_windows(&p) {
                Some(w) => cache.push_str(&format!("{} {}\n", p.uuid, if w { "windows" } else { "mount" })),
                None => {
                    println!("{name}: can't look inside it, left alone");
                    continue; // asked again next boot
                }
            }
        }
        if cached(&cache, &p.uuid).as_deref() == Some("windows") {
            println!("{name}: Windows, left alone");
            continue;
        }
        let dir = mount_point(&p, |d| d.exists() && std::fs::read_dir(d).map(|mut r| r.next().is_some()).unwrap_or(true));
        let ids = format!("uid={uid},gid={gid}");
        let (fs, opts) = match p.fstype.as_str() {
            "ntfs" => ("ntfs3", format!("{ids},windows_names")),
            "vfat" | "exfat" => (p.fstype.as_str(), ids),
            _ => (p.fstype.as_str(), "defaults".to_string()),
        };
        println!("{name} → {}", dir.display());
        if !dry {
            std::fs::create_dir_all(&dir)?;
        }
        if let Err(e) = run("mount", &["-t", fs, "-o", &opts, &p.path, dir.to_str().unwrap_or_default()], dry) {
            println!("  couldn't mount: {e}");
            let _ = std::fs::remove_dir(&dir);
            failed.push_str(&format!("{name}\t{e}\n"));
        }
    }
    if !dry {
        std::fs::create_dir_all("/var/lib/dusk")?;
        std::fs::write(CACHE, cache)?;
        std::fs::write(FAILED, failed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // this laptop: a second disk "Data", and Windows + Linux on the NVMe
    const LSBLK: &str = r#"PATH="/dev/sda" UUID="" LABEL="" FSTYPE="" PARTTYPE="" RM="0" HOTPLUG="0" TYPE="disk" MOUNTPOINT=""
PATH="/dev/sda1" UUID="" LABEL="" FSTYPE="" PARTTYPE="e3c9e316-0b5c-4db8-817d-f92df00215ae" RM="0" HOTPLUG="0" TYPE="part" MOUNTPOINT=""
PATH="/dev/sda2" UUID="30F6C717F6C6DBEA" LABEL="Data" FSTYPE="ntfs" PARTTYPE="ebd0a0a2-b9e5-4433-87c0-68b6b72699c7" RM="0" HOTPLUG="0" TYPE="part" MOUNTPOINT=""
PATH="/dev/zram0" UUID="fa0a" LABEL="zram0" FSTYPE="swap" PARTTYPE="" RM="0" HOTPLUG="0" TYPE="disk" MOUNTPOINT="[SWAP]"
PATH="/dev/nvme0n1p1" UUID="84DB-B082" LABEL="" FSTYPE="vfat" PARTTYPE="c12a7328-f81f-11d2-ba4b-00a0c93ec93b" RM="0" HOTPLUG="0" TYPE="part" MOUNTPOINT=""
PATH="/dev/nvme0n1p3" UUID="780E62F80E62AEB6" LABEL="" FSTYPE="ntfs" PARTTYPE="ebd0a0a2-b9e5-4433-87c0-68b6b72699c7" RM="0" HOTPLUG="0" TYPE="part" MOUNTPOINT=""
PATH="/dev/nvme0n1p4" UUID="AACCAD7ECCAD4583" LABEL="" FSTYPE="ntfs" PARTTYPE="de94bba4-06d1-4d40-a16a-bfd50179d6ac" RM="0" HOTPLUG="0" TYPE="part" MOUNTPOINT=""
PATH="/dev/nvme0n1p6" UUID="27c7" LABEL="" FSTYPE="ext4" PARTTYPE="4f68bce3-e8cd-4db1-96e7-fbcaf984b709" RM="0" HOTPLUG="0" TYPE="part" MOUNTPOINT="/"
PATH="/dev/sdb1" UUID="AB12" LABEL="STICK" FSTYPE="vfat" PARTTYPE="ebd0a0a2-b9e5-4433-87c0-68b6b72699c7" RM="1" HOTPLUG="1" TYPE="part" MOUNTPOINT=""
PATH="/dev/sdc1" UUID="CD34" LABEL="My\x20Files" FSTYPE="ext4" PARTTYPE="0fc63daf-8483-4772-8e79-3d69d8477de4" RM="0" HOTPLUG="0" TYPE="part" MOUNTPOINT="""#;

    #[test]
    fn picks_data_disks_and_never_system_partitions() {
        let got: Vec<String> = candidates(LSBLK, "").into_iter().map(|p| p.path).collect();
        // Data, the Windows NTFS (to be looked inside), the ext4 data disk; never EFI/reserved/recovery/root/the stick
        assert_eq!(got, ["/dev/sda2", "/dev/nvme0n1p3", "/dev/sdc1"]);
        let fstab = "# /dev/sda2\nUUID=30F6C717F6C6DBEA /data ntfs3 defaults 0 0\n/dev/sdc1 /x ext4 defaults 0 0\n";
        let got: Vec<String> = candidates(LSBLK, fstab).into_iter().map(|p| p.path).collect();
        assert_eq!(got, ["/dev/nvme0n1p3"]);
        assert_eq!(candidates(LSBLK, "")[2].label, "My Files");
    }

    #[test]
    fn mount_points_are_safe_and_unique() {
        let p = |label: &str| Part { path: "/dev/x".into(), uuid: "780E62F80E62AEB6".into(), label: label.into(), fstype: "ntfs".into() };
        let free = |_: &Path| false;
        assert_eq!(mount_point(&p("Data"), free), PathBuf::from("/mnt/Data"));
        assert_eq!(mount_point(&p("My Files"), free), PathBuf::from("/mnt/My-Files"));
        assert_eq!(mount_point(&p("../etc"), free), PathBuf::from("/mnt/_etc"));
        assert_eq!(mount_point(&p(""), free), PathBuf::from("/mnt/780E62F8"));
        assert_eq!(mount_point(&p("Data"), |d: &Path| d == Path::new("/mnt/Data")), PathBuf::from("/mnt/Data-2"));
    }

    #[test]
    fn cache_answers_by_uuid() {
        let c = "780E62F80E62AEB6 windows\n30F6C717F6C6DBEA mount\n";
        assert_eq!(cached(c, "780E62F80E62AEB6").as_deref(), Some("windows"));
        assert_eq!(cached(c, "30F6C717F6C6DBEA").as_deref(), Some("mount"));
        assert_eq!(cached(c, "nope"), None);
    }
}
