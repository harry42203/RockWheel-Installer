//! Linux: the disks udisks2 knows (rw_core::udisks, its GetManagedObjects
//! answer), as the file manager sees them. Nothing here opens a disk device.
//! The parsing is plain code, tested on every system.
//!
//! An iPod is a whole SCSI disk (`sdb`) on a drive whose vendor and model
//! say iPod, as macOS's MediaName does ("Apple iPod"): Apple's firmware and
//! RockWheel's USB mode both answer "Apple" and "iPod". The USB product ID
//! comes from sysfs, the music volume's serial from its FAT UUID.

use crate::state::{DiskFormat, IpodDisk};
use std::path::PathBuf;

/// udisks2's org.freedesktop.UDisks2.Block, the properties used here
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    /// `/dev/sdb`, `/dev/sdb2`
    pub device: String,
    pub size: u64,
    /// The drive's object path; None for "/"
    pub drive: Option<String>,
    /// `vfat`, `hfsplus`
    pub id_type: String,
    /// `FAT32`
    pub id_version: String,
    pub id_label: String,
    /// A FAT volume's serial number, `1A2B-3C4D`
    pub id_uuid: String,
}

/// org.freedesktop.UDisks2.Partition
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Partition {
    /// The whole disk's object path
    pub table: String,
    pub number: u32,
}

/// org.freedesktop.UDisks2.Drive
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drive {
    pub vendor: String,
    pub model: String,
    pub connection_bus: String,
    pub can_power_off: bool,
    pub ejectable: bool,
}

/// One object of udisks2's tree, with the interfaces read here
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Object {
    pub path: String,
    pub block: Option<Block>,
    pub partition: Option<Partition>,
    /// org.freedesktop.UDisks2.PartitionTable's Type: `dos`, `gpt`, and
    /// what libblkid calls an Apple partition map, `mac`
    pub table_type: Option<String>,
    /// org.freedesktop.UDisks2.Filesystem's MountPoints; Some (maybe
    /// empty) when the object has the interface
    pub mount_points: Option<Vec<PathBuf>>,
    pub drive: Option<Drive>,
}

/// install.sh's `*[iI][pP][oO][dD]*`, on the drive's vendor and model
pub fn looks_like_ipod(d: &Drive) -> bool {
    format!("{} {}", d.vendor, d.model).to_ascii_lowercase().contains("ipod")
}

/// A whole SCSI disk's kernel name: `sd` and one to three letters, the only
/// form taken (a USB disk is always one)
pub fn is_whole_disk_name(name: &str) -> bool {
    name.strip_prefix("sd")
        .is_some_and(|l| (1..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase()))
        || cfg!(test) && is_test_loop(name)
}

/// The tests' loop devices (`loop0`), taken in test builds only
fn is_test_loop(name: &str) -> bool {
    name.strip_prefix("loop").is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A partition of a whole disk: `sdb2` of `sdb` (`loop0p2` of `loop0`)
pub fn is_partition_of(partition: &str, disk: &str) -> bool {
    let digits = |n: &str| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit());
    is_whole_disk_name(disk)
        && partition.strip_prefix(disk).is_some_and(|r| {
            if is_test_loop(disk) {
                r.strip_prefix('p').is_some_and(digits)
            } else {
                digits(r)
            }
        })
}

/// `/dev/sdb` → `sdb`
pub fn kernel_name(device: &str) -> Option<&str> {
    device.strip_prefix("/dev/").filter(|n| !n.is_empty() && !n.contains('/'))
}

/// A FAT volume's UUID as libblkid gives it, `1A2B-3C4D`: the serial
/// number GetVolumeInformationW gives on Windows, 0x1A2B3C4D
pub fn fat_serial(uuid: &str) -> Option<u32> {
    let (hi, lo) = uuid.split_once('-')?;
    if hi.len() != 4 || lo.len() != 4 {
        return None;
    }
    let hi = u16::from_str_radix(hi, 16).ok()?;
    let lo = u16::from_str_radix(lo, 16).ok()?;
    Some((hi as u32) << 16 | lo as u32)
}

/// The whole disks in `objects` whose drive looks like an iPod, each with
/// its partitions, in the disks' order
pub fn ipod_disks(objects: &[Object]) -> Vec<(&Object, Vec<&Object>)> {
    let mut out: Vec<(&Object, Vec<&Object>)> = Vec::new();
    for o in objects {
        let (Some(b), None) = (&o.block, &o.partition) else { continue };
        if !kernel_name(&b.device).is_some_and(is_whole_disk_name) {
            continue;
        }
        let Some(drive) = b.drive.as_deref().and_then(|d| objects.iter().find(|x| x.path == d)).and_then(|x| x.drive.as_ref()) else {
            continue;
        };
        if !looks_like_ipod(drive) {
            continue;
        }
        let mut parts: Vec<&Object> = objects
            .iter()
            .filter(|p| p.block.is_some() && p.partition.as_ref().is_some_and(|x| x.table == o.path))
            .collect();
        parts.sort_by_key(|p| p.partition.as_ref().map_or(0, |x| x.number));
        out.push((o, parts));
    }
    out.sort_by(|a, b| a.0.path.cmp(&b.0.path));
    out
}

/// What a listed iPod disk is, without reading anything on it
pub fn candidate(disk: &Object, parts: &[&Object], free: impl Fn(&std::path::Path) -> Option<u64>) -> IpodDisk {
    let block = disk.block.clone().unwrap_or_default();
    fn ty<'a>(p: &&'a Object) -> &'a str {
        p.block.as_ref().map(|b| b.id_type.as_str()).unwrap_or("")
    }
    let mounted = |p: &&&Object| p.mount_points.as_ref().is_some_and(|m| !m.is_empty());
    let hfs = parts.iter().find(|p| ty(p) == "hfsplus" || ty(p) == "hfs");
    let fat = parts.iter().find(|p| ty(p) == "vfat" && p.block.as_ref().is_some_and(|b| b.id_version == "FAT32"));
    let apm = disk.table_type.as_deref() == Some("mac");
    let (format, part) = if apm || hfs.is_some() {
        (DiskFormat::MacHfs, hfs)
    } else if let Some(p) = fat {
        (DiskFormat::Fat32, Some(p))
    } else if let Some(p) = parts.iter().find(mounted) {
        (DiskFormat::Other, Some(p))
    } else {
        (DiskFormat::NoVolume, None)
    };
    let pb = part.and_then(|p| p.block.as_ref());
    let mount = part.and_then(|p| p.mount_points.as_ref()).and_then(|m| m.first().cloned());
    IpodDisk {
        disk: kernel_name(&block.device).unwrap_or_default().to_string(),
        format: format.clone(),
        volume_name: pb.map(|b| b.id_label.clone()).filter(|l| !l.is_empty()),
        free_bytes: mount.as_deref().and_then(&free),
        mount_point: mount,
        partition: pb.and_then(|b| kernel_name(&b.device)).map(str::to_string),
        volume_serial: pb.filter(|_| format == DiskFormat::Fat32).and_then(|b| fat_serial(&b.id_uuid)),
        disk_bytes: (block.size > 0).then_some(block.size),
        usb_product: None,
    }
}

/// The USB product ID of the device a disk is on, from sysfs: the disk's
/// device, then up through its parents to the first with `idVendor` and
/// `idProduct` (the USB device's). Only Apple's vendor ID gives one.
#[cfg(target_os = "linux")]
pub fn usb_product(name: &str) -> Option<u16> {
    if !is_whole_disk_name(name) {
        return None;
    }
    let mut dir = std::fs::canonicalize(format!("/sys/class/block/{name}")).ok()?;
    let hex = |p: PathBuf| std::fs::read_to_string(p).ok().and_then(|s| u16::from_str_radix(s.trim(), 16).ok());
    while dir.starts_with("/sys/devices") {
        if let (Some(v), Some(p)) = (hex(dir.join("idVendor")), hex(dir.join("idProduct"))) {
            return (v == crate::model::APPLE_USB_VENDOR).then_some(p);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn find_ipods() -> Result<Vec<IpodDisk>, String> {
    let objects = crate::udisks::objects().map_err(|e| e.to_string())?;
    Ok(ipod_disks(&objects)
        .into_iter()
        .map(|(d, parts)| {
            let mut c = candidate(d, &parts, super::free_bytes);
            c.usb_product = usb_product(&c.disk);
            c
        })
        .collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// udisks2's objects for a connected iPod, with the properties read
    /// here; written by hand from udisksctl's answer for a disk laid out as
    /// an iPod's, not a capture from one
    pub(crate) fn winpod(mount: Option<&str>) -> Vec<Object> {
        vec![
            Object {
                path: "/org/freedesktop/UDisks2/drives/Apple_iPod_000A27001A2B3C4D".into(),
                drive: Some(Drive { vendor: "Apple".into(), model: "iPod".into(), connection_bus: "usb".into(), can_power_off: true, ejectable: true }),
                ..Default::default()
            },
            Object {
                path: "/org/freedesktop/UDisks2/block_devices/sdb".into(),
                block: Some(Block {
                    device: "/dev/sdb".into(),
                    size: 30_005_821_440,
                    drive: Some("/org/freedesktop/UDisks2/drives/Apple_iPod_000A27001A2B3C4D".into()),
                    ..Default::default()
                }),
                table_type: Some("dos".into()),
                ..Default::default()
            },
            Object {
                path: "/org/freedesktop/UDisks2/block_devices/sdb2".into(),
                block: Some(Block {
                    device: "/dev/sdb2".into(),
                    size: 29_921_509_376,
                    drive: Some("/org/freedesktop/UDisks2/drives/Apple_iPod_000A27001A2B3C4D".into()),
                    id_type: "vfat".into(),
                    id_version: "FAT32".into(),
                    id_label: "IPOD".into(),
                    id_uuid: "D336-37C8".into(),
                }),
                partition: Some(Partition { table: "/org/freedesktop/UDisks2/block_devices/sdb".into(), number: 2 }),
                mount_points: Some(mount.into_iter().map(PathBuf::from).collect()),
                ..Default::default()
            },
            Object {
                path: "/org/freedesktop/UDisks2/block_devices/sdb1".into(),
                block: Some(Block {
                    device: "/dev/sdb1".into(),
                    size: 83_886_080,
                    drive: Some("/org/freedesktop/UDisks2/drives/Apple_iPod_000A27001A2B3C4D".into()),
                    ..Default::default()
                }),
                partition: Some(Partition { table: "/org/freedesktop/UDisks2/block_devices/sdb".into(), number: 1 }),
                ..Default::default()
            },
        ]
    }

    /// The computer's own disk, beside the iPod
    fn internal() -> Vec<Object> {
        vec![
            Object {
                path: "/org/freedesktop/UDisks2/drives/Samsung_SSD_980".into(),
                drive: Some(Drive { vendor: "".into(), model: "Samsung SSD 980 1TB".into(), connection_bus: "".into(), ..Default::default() }),
                ..Default::default()
            },
            Object {
                path: "/org/freedesktop/UDisks2/block_devices/nvme0n1".into(),
                block: Some(Block {
                    device: "/dev/nvme0n1".into(),
                    size: 1_000_204_886_016,
                    drive: Some("/org/freedesktop/UDisks2/drives/Samsung_SSD_980".into()),
                    ..Default::default()
                }),
                table_type: Some("gpt".into()),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn a_mounted_winpod() {
        let mut objects = internal();
        objects.extend(winpod(Some("/run/media/alex/IPOD")));
        let found = ipod_disks(&objects);
        assert_eq!(found.len(), 1);
        let (d, parts) = &found[0];
        assert_eq!(parts.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(), [
            "/org/freedesktop/UDisks2/block_devices/sdb1",
            "/org/freedesktop/UDisks2/block_devices/sdb2"
        ]);
        let c = candidate(d, parts, |m| {
            assert_eq!(m, std::path::Path::new("/run/media/alex/IPOD"));
            Some(11_400_000_000)
        });
        assert_eq!(c.disk, "sdb");
        assert_eq!(c.format, DiskFormat::Fat32);
        assert_eq!(c.volume_name.as_deref(), Some("IPOD"));
        assert_eq!(c.mount_point, Some(PathBuf::from("/run/media/alex/IPOD")));
        assert_eq!(c.partition.as_deref(), Some("sdb2"));
        assert_eq!(c.volume_serial, Some(0xD336_37C8));
        assert_eq!(c.free_bytes, Some(11_400_000_000));
        assert_eq!(c.disk_bytes, Some(30_005_821_440));
    }

    #[test]
    fn an_unmounted_winpod() {
        let objects = winpod(None);
        let found = ipod_disks(&objects);
        let c = candidate(found[0].0, &found[0].1, |_| panic!("nothing mounted to measure"));
        assert_eq!(c.format, DiskFormat::Fat32);
        assert_eq!(c.mount_point, None);
        assert_eq!(c.partition.as_deref(), Some("sdb2"));
    }

    /// A Mac-formatted iPod: by its Apple partition map, or an HFS+ volume
    #[test]
    fn a_macpod() {
        let mut objects = winpod(Some("/run/media/alex/Alex's iPod"));
        objects[1].table_type = Some("mac".into());
        if let Some(b) = &mut objects[2].block {
            b.id_type = "hfsplus".into();
            b.id_version = String::new();
            b.id_label = "Alex's iPod".into();
            b.id_uuid = "5a3c1f2e-0000-3000-8000-000000000000".into();
        }
        let found = ipod_disks(&objects);
        let c = candidate(found[0].0, &found[0].1, |_| None);
        assert_eq!(c.format, DiskFormat::MacHfs);
        assert_eq!(c.volume_name.as_deref(), Some("Alex's iPod"));
        assert_eq!(c.volume_serial, None);
        // and the main screen's state for it reads nothing on the volume
        let state = crate::state::decide(vec![c.clone()], |_| panic!("a macpod's volume isn't read"));
        assert_eq!(state, crate::state::IpodState::MacFormatted { ipod: c });

        // the map alone, with no file system libblkid knows
        let mut objects = winpod(None);
        objects[1].table_type = Some("mac".into());
        if let Some(b) = &mut objects[2].block {
            b.id_type = String::new();
        }
        let found = ipod_disks(&objects);
        assert_eq!(candidate(found[0].0, &found[0].1, |_| None).format, DiskFormat::MacHfs);
    }

    /// Another file system mounted, or none at all
    #[test]
    fn other_and_no_volume() {
        let mut objects = winpod(Some("/run/media/alex/X"));
        if let Some(b) = &mut objects[2].block {
            b.id_type = "exfat".into();
            b.id_version = String::new();
        }
        let found = ipod_disks(&objects);
        assert_eq!(candidate(found[0].0, &found[0].1, |_| None).format, DiskFormat::Other);
        objects[2].mount_points = Some(vec![]);
        let found = ipod_disks(&objects);
        assert_eq!(candidate(found[0].0, &found[0].1, |_| None).format, DiskFormat::NoVolume);
        // FAT16 isn't the iPod's FAT32
        let mut objects = winpod(None);
        if let Some(b) = &mut objects[2].block {
            b.id_version = "FAT16".into();
        }
        let found = ipod_disks(&objects);
        assert_eq!(candidate(found[0].0, &found[0].1, |_| None).format, DiskFormat::NoVolume);
    }

    /// Only a whole SCSI disk on a drive that says iPod
    #[test]
    fn only_ipods() {
        assert!(ipod_disks(&internal()).is_empty());
        let mut objects = winpod(None);
        objects[0].drive.as_mut().unwrap().model = "Extreme".into();
        objects[0].drive.as_mut().unwrap().vendor = "SanDisk".into();
        assert!(ipod_disks(&objects).is_empty());
        // a disk with no drive (a loop device, a partition of something else)
        let mut objects = winpod(None);
        objects[1].block.as_mut().unwrap().drive = None;
        assert!(ipod_disks(&objects).is_empty());
        // a partition is never taken for a disk
        let objects = winpod(None);
        assert_eq!(ipod_disks(&objects).len(), 1);
        // RockWheel's own USB mode answers as Apple's does
        let mut objects = winpod(None);
        objects[0].drive.as_mut().unwrap().model = "iPod Video".into();
        assert_eq!(ipod_disks(&objects).len(), 1);
    }

    #[test]
    fn names() {
        for ok in ["sda", "sdb", "sdz", "sdaa", "sdabc"] {
            assert!(is_whole_disk_name(ok), "{ok}");
        }
        for bad in ["sd", "sdb1", "sdabcd", "/dev/sdb", "sdB", "nvme0n1", "mmcblk0", "sdb ", "../sdb", "sr0"] {
            assert!(!is_whole_disk_name(bad), "{bad}");
        }
        assert!(is_partition_of("sdb2", "sdb"));
        assert!(is_partition_of("sdb12", "sdb"));
        for (p, d) in [("sdb", "sdb"), ("sdbb2", "sdb"), ("sdb2", "sdbb"), ("sdb2/..", "sdb"), ("/dev/sdb2", "sdb"), ("sdbp2", "sdb")] {
            assert!(!is_partition_of(p, d), "{p} {d}");
        }
        assert_eq!(kernel_name("/dev/sdb"), Some("sdb"));
        assert_eq!(kernel_name("/dev/disk/by-id/x"), None);
        assert_eq!(kernel_name("sdb"), None);
    }

    #[test]
    fn fat_serials() {
        assert_eq!(fat_serial("D336-37C8"), Some(0xD336_37C8));
        assert_eq!(fat_serial("0000-0001"), Some(1));
        for bad in ["", "D33637C8", "D336-37C", "5a3c1f2e-0000-3000-8000-000000000000", "G336-37C8"] {
            assert_eq!(fat_serial(bad), None, "{bad}");
        }
    }
}
