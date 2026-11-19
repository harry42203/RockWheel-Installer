//! macOS: `diskutil list -plist external physical`, then `diskutil info -plist`
//! for each whole disk's MediaName, as install.sh does. Nothing here opens a
//! disk device. The parsing is plain code, tested on every system.

use crate::state::{DiskFormat, IpodDisk};
use plist::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedPart {
    pub id: String,
    pub content: String,
    pub mount_point: Option<String>,
    pub volume_name: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedDisk {
    pub id: String,
    /// `FDisk_partition_scheme` for a winpod, `Apple_partition_scheme` for a macpod
    pub content: String,
    pub size: Option<u64>,
    pub partitions: Vec<ListedPart>,
}

fn string(d: &plist::Dictionary, key: &str) -> Option<String> {
    d.get(key).and_then(Value::as_string).map(str::to_string)
}

fn number(d: &plist::Dictionary, key: &str) -> Option<u64> {
    d.get(key).and_then(Value::as_unsigned_integer)
}

/// The whole disks of `diskutil list -plist`, with their partitions
pub fn parse_list(bytes: &[u8]) -> Result<Vec<ListedDisk>, String> {
    let v = Value::from_reader(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let root = v.as_dictionary().ok_or("diskutil list: not a dictionary")?;
    let mut out = Vec::new();
    let Some(all) = root.get("AllDisksAndPartitions").and_then(Value::as_array) else {
        return Ok(out);
    };
    for disk in all.iter().filter_map(Value::as_dictionary) {
        let Some(id) = string(disk, "DeviceIdentifier") else { continue };
        let partitions = disk
            .get("Partitions")
            .and_then(Value::as_array)
            .map(|ps| {
                ps.iter()
                    .filter_map(Value::as_dictionary)
                    .filter_map(|p| {
                        Some(ListedPart {
                            id: string(p, "DeviceIdentifier")?,
                            content: string(p, "Content").unwrap_or_default(),
                            mount_point: string(p, "MountPoint").filter(|m| !m.is_empty()),
                            volume_name: string(p, "VolumeName").filter(|m| !m.is_empty()),
                            size: number(p, "Size"),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(ListedDisk {
            id,
            content: string(disk, "Content").unwrap_or_default(),
            size: number(disk, "Size"),
            partitions,
        });
    }
    Ok(out)
}

/// `MediaName` of `diskutil info -plist`
pub fn media_name(info: &[u8]) -> Option<String> {
    let v = Value::from_reader(std::io::Cursor::new(info)).ok()?;
    string(v.as_dictionary()?, "MediaName")
}

/// install.sh's `*[iI][pP][oO][dD]*`
pub fn looks_like_ipod(media_name: &str) -> bool {
    media_name.to_ascii_lowercase().contains("ipod")
}

/// A disk number diskutil gave: `disk` and digits, the only form the helper takes
pub fn is_whole_disk_id(id: &str) -> bool {
    id.strip_prefix("disk")
        .is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What a listed iPod disk is, without reading anything on it
pub fn candidate(disk: &ListedDisk, free: impl Fn(&str) -> Option<u64>) -> IpodDisk {
    let hfs = disk
        .partitions
        .iter()
        .find(|p| p.content == "Apple_HFS" || p.content == "Apple_HFSX");
    let fat = disk
        .partitions
        .iter()
        .find(|p| p.content == "DOS_FAT_32" || p.content == "Windows_FAT_32");
    let (format, part) = if disk.content == "Apple_partition_scheme" || hfs.is_some() {
        (DiskFormat::MacHfs, hfs)
    } else if let Some(p) = fat {
        (DiskFormat::Fat32, Some(p))
    } else if disk.partitions.iter().any(|p| p.mount_point.is_some()) {
        (DiskFormat::Other, disk.partitions.iter().find(|p| p.mount_point.is_some()))
    } else {
        (DiskFormat::NoVolume, None)
    };
    let mount = part.and_then(|p| p.mount_point.clone());
    IpodDisk {
        disk: disk.id.clone(),
        format,
        volume_name: part.and_then(|p| p.volume_name.clone()),
        free_bytes: mount.as_deref().and_then(&free),
        mount_point: mount.map(PathBuf::from),
        partition: part.map(|p| p.id.clone()),
        volume_serial: None,
        disk_bytes: disk.size,
        usb_product: None,
    }
}

#[cfg(target_os = "macos")]
fn diskutil(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = std::process::Command::new("/usr/sbin/diskutil")
        .args(args)
        .output()
        .map_err(|e| format!("diskutil: {e}"))?;
    if !out.status.success() {
        return Err(format!("diskutil {} failed", args.join(" ")));
    }
    Ok(out.stdout)
}

#[cfg(target_os = "macos")]
pub fn find_ipods() -> Result<Vec<IpodDisk>, String> {
    let listed = parse_list(&diskutil(&["list", "-plist", "external", "physical"])?)?;
    let mut found = Vec::new();
    for disk in listed.iter().filter(|d| is_whole_disk_id(&d.id)) {
        // a disk that vanished between the two calls is simply not there
        let Ok(info) = diskutil(&["info", "-plist", &disk.id]) else { continue };
        if media_name(&info).is_some_and(|n| looks_like_ipod(&n)) {
            let mut c = candidate(disk, |m| super::free_bytes(std::path::Path::new(m)));
            c.usb_product = iokit::usb_product(&disk.id);
            found.push(c);
        }
    }
    Ok(found)
}

/// The USB product ID of the device a whole disk is on, from the I/O
/// Registry: the disk's IOMedia, then up through its parents to the first
/// `idVendor` and `idProduct` (the USB interface's or device's). Only
/// Apple's vendor ID gives one. Nothing is opened.
#[cfg(target_os = "macos")]
pub mod iokit {
    use std::ffi::{c_char, c_void, CString};
    use std::ptr::null;

    type CFTypeRef = *const c_void;
    type IoObject = u32;
    const UTF8: u32 = 0x0800_0100;
    const SINT32: isize = 3;
    /// kIORegistryIterateRecursively | kIORegistryIterateParents
    const UP: u32 = 1 | 2;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOBSDNameMatching(main_port: u32, options: u32, bsd_name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> IoObject;
        fn IORegistryEntrySearchCFProperty(entry: IoObject, plane: *const c_char, key: CFTypeRef, allocator: CFTypeRef, options: u32) -> CFTypeRef;
        fn IOObjectRelease(object: IoObject) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(alloc: CFTypeRef, c_str: *const c_char, encoding: u32) -> CFTypeRef;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: CFTypeRef, the_type: isize, value: *mut c_void) -> u8;
        fn CFRelease(cf: CFTypeRef);
    }

    /// An integer property of `entry` or of its nearest parent with one
    fn number(entry: IoObject, key: &std::ffi::CStr) -> Option<i32> {
        // SAFETY: a NUL-terminated C string; the default allocator
        let k = unsafe { CFStringCreateWithCString(null(), key.as_ptr(), UTF8) };
        if k.is_null() {
            return None;
        }
        // SAFETY: a live registry entry, the service plane's name and a CFString key
        let v = unsafe { IORegistryEntrySearchCFProperty(entry, c"IOService".as_ptr(), k, null(), UP) };
        // SAFETY: the key this function created
        unsafe { CFRelease(k) };
        if v.is_null() {
            return None;
        }
        let mut out = 0i32;
        // SAFETY: v is a CF object (a copy we own); the value is read only
        // when it is a CFNumber, into an i32
        let ok = unsafe { CFGetTypeID(v) == CFNumberGetTypeID() && CFNumberGetValue(v, SINT32, (&mut out as *mut i32).cast()) != 0 };
        // SAFETY: the copy IORegistryEntrySearchCFProperty returned
        unsafe { CFRelease(v) };
        ok.then_some(out)
    }

    /// `disk` is diskutil's whole-disk name (`disk4`)
    pub fn usb_product(disk: &str) -> Option<u16> {
        if !super::is_whole_disk_id(disk) {
            return None;
        }
        let name = CString::new(disk).ok()?;
        // SAFETY: a NUL-terminated BSD name; the default main port (0)
        let matching = unsafe { IOBSDNameMatching(0, 0, name.as_ptr()) };
        if matching.is_null() {
            return None;
        }
        // SAFETY: the dictionary IOBSDNameMatching made, which this consumes
        let media = unsafe { IOServiceGetMatchingService(0, matching) };
        if media == 0 {
            return None;
        }
        let vendor = number(media, c"idVendor");
        let product = number(media, c"idProduct");
        // SAFETY: the service IOServiceGetMatchingService returned
        unsafe { IOObjectRelease(media) };
        if vendor != Some(crate::model::APPLE_USB_VENDOR as i32) {
            return None;
        }
        product.and_then(|p| u16::try_from(p).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The I/O Registry's answer for disks here: none of them an iPod's, so
    /// none gives a product ID; nor does a name that isn't a whole disk's
    #[cfg(target_os = "macos")]
    #[test]
    fn usb_product_ids_of_the_disks_here() {
        // the internal disk, and one that isn't there
        for d in ["disk0", "disk999"] {
            assert_eq!(iokit::usb_product(d), None, "{d}");
        }
        assert_eq!(iokit::usb_product("disk0s1"), None);
        assert_eq!(iokit::usb_product("../disk0"), None);
    }

    /// A connected iPod's product ID, as discovery reads it from the I/O
    /// Registry (nothing is opened):
    /// `RW_IOKIT_DISK=disk4 cargo test -p rw-core --lib iokit_of_a_connected_ipod -- --ignored --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs an iPod connected: RW_IOKIT_DISK=<its whole disk, diskN>"]
    fn iokit_of_a_connected_ipod() {
        let disk = std::env::var("RW_IOKIT_DISK").expect("RW_IOKIT_DISK=diskN");
        let p = iokit::usb_product(&disk);
        eprintln!("{disk}: USB product ID {:?}", p.map(|p| format!("{p:#06x}")));
        eprintln!("said: {:?}", crate::model::said(p, None));
        assert!(p.is_some(), "no Apple USB product ID above {disk}");
    }

    /// The keys and values diskutil prints, as install.sh reads them;
    /// written by hand, not a capture from an iPod
    fn list_plist(disks: &str) -> Vec<u8> {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>AllDisks</key><array/>
<key>AllDisksAndPartitions</key><array>{disks}</array>
<key>VolumesFromDisks</key><array/>
<key>WholeDisks</key><array/>
</dict></plist>"#
        )
        .into_bytes()
    }

    const WINPOD: &str = r#"<dict>
<key>Content</key><string>FDisk_partition_scheme</string>
<key>DeviceIdentifier</key><string>disk4</string>
<key>OSInternal</key><false/>
<key>Partitions</key><array>
  <dict><key>Content</key><string>DOS_FAT_32</string>
  <key>DeviceIdentifier</key><string>disk4s2</string>
  <key>MountPoint</key><string>/Volumes/IPOD</string>
  <key>Size</key><integer>29921509376</integer>
  <key>VolumeName</key><string>IPOD</string></dict>
</array>
<key>Size</key><integer>30005821440</integer>
</dict>"#;

    const MACPOD: &str = r#"<dict>
<key>Content</key><string>Apple_partition_scheme</string>
<key>DeviceIdentifier</key><string>disk5</string>
<key>Partitions</key><array>
  <dict><key>Content</key><string>Apple_partition_map</string>
  <key>DeviceIdentifier</key><string>disk5s1</string><key>Size</key><integer>30720</integer></dict>
  <dict><key>Content</key><string>Apple_MDFW</string>
  <key>DeviceIdentifier</key><string>disk5s2</string><key>Size</key><integer>82214912</integer></dict>
  <dict><key>Content</key><string>Apple_HFS</string>
  <key>DeviceIdentifier</key><string>disk5s3</string>
  <key>MountPoint</key><string>/Volumes/Alex's iPod</string>
  <key>Size</key><integer>79923609600</integer>
  <key>VolumeName</key><string>Alex's iPod</string></dict>
</array>
<key>Size</key><integer>80026361856</integer>
</dict>"#;

    const UNMOUNTED: &str = r#"<dict>
<key>Content</key><string>FDisk_partition_scheme</string>
<key>DeviceIdentifier</key><string>disk6</string>
<key>Partitions</key><array>
  <dict><key>Content</key><string>DOS_FAT_32</string>
  <key>DeviceIdentifier</key><string>disk6s2</string>
  <key>Size</key><integer>29921509376</integer></dict>
</array>
<key>Size</key><integer>30005821440</integer>
</dict>"#;

    #[test]
    fn parses_list() {
        let disks = parse_list(&list_plist(&format!("{WINPOD}{MACPOD}"))).unwrap();
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0].id, "disk4");
        assert_eq!(disks[0].size, Some(30005821440));
        assert_eq!(disks[0].partitions[0].mount_point.as_deref(), Some("/Volumes/IPOD"));
        assert_eq!(disks[1].partitions.len(), 3);
        assert!(parse_list(&list_plist("")).unwrap().is_empty());
        assert!(parse_list(b"not a plist").is_err());
    }

    #[test]
    fn winpod_candidate() {
        let disks = parse_list(&list_plist(WINPOD)).unwrap();
        let c = candidate(&disks[0], |m| {
            assert_eq!(m, "/Volumes/IPOD");
            Some(11_400_000_000)
        });
        assert_eq!(c.disk, "disk4");
        assert_eq!(c.format, DiskFormat::Fat32);
        assert_eq!(c.volume_name.as_deref(), Some("IPOD"));
        assert_eq!(c.mount_point, Some(PathBuf::from("/Volumes/IPOD")));
        assert_eq!(c.partition.as_deref(), Some("disk4s2"));
        assert_eq!(c.free_bytes, Some(11_400_000_000));
        assert_eq!(c.disk_bytes, Some(30005821440));
    }

    #[test]
    fn macpod_candidate() {
        let disks = parse_list(&list_plist(MACPOD)).unwrap();
        let c = candidate(&disks[0], |_| None);
        assert_eq!(c.format, DiskFormat::MacHfs);
        assert_eq!(c.volume_name.as_deref(), Some("Alex's iPod"));
    }

    /// A Mac-formatted iPod is told by its Apple partition map, mounted or
    /// not, and by an HFS+ volume even in another scheme
    #[test]
    fn macpod_unmounted_and_hfsx() {
        let unmounted = MACPOD.replace(
            "<key>MountPoint</key><string>/Volumes/Alex's iPod</string>",
            "",
        );
        let disks = parse_list(&list_plist(&unmounted)).unwrap();
        let c = candidate(&disks[0], |_| panic!("nothing mounted to measure"));
        assert_eq!(c.format, DiskFormat::MacHfs);
        assert_eq!(c.mount_point, None);
        assert_eq!(c.partition.as_deref(), Some("disk5s3"));

        let hfsx = WINPOD.replace("DOS_FAT_32", "Apple_HFSX");
        let disks = parse_list(&list_plist(&hfsx)).unwrap();
        assert_eq!(candidate(&disks[0], |_| None).format, DiskFormat::MacHfs);

        // and the main screen's state for it reads nothing on the volume
        let disks = parse_list(&list_plist(MACPOD)).unwrap();
        let c = candidate(&disks[0], |_| None);
        let state = crate::state::decide(vec![c.clone()], |_| panic!("a macpod's volume isn't read"));
        assert_eq!(state, crate::state::IpodState::MacFormatted { ipod: c });
    }

    #[test]
    fn unmounted_fat() {
        let disks = parse_list(&list_plist(UNMOUNTED)).unwrap();
        let c = candidate(&disks[0], |_| panic!("nothing mounted to measure"));
        assert_eq!(c.format, DiskFormat::Fat32);
        assert_eq!(c.mount_point, None);
    }

    #[test]
    fn media_names() {
        let info = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>MediaName</key><string>Apple iPod Media</string></dict></plist>"#;
        assert_eq!(media_name(info).as_deref(), Some("Apple iPod Media"));
        assert!(looks_like_ipod("Apple iPod Media"));
        assert!(looks_like_ipod("IPOD"));
        assert!(!looks_like_ipod("SanDisk Extreme"));
        assert_eq!(media_name(b"<plist version=\"1.0\"><dict/></plist>"), None);
    }

    #[test]
    fn whole_disk_ids() {
        assert!(is_whole_disk_id("disk4"));
        assert!(is_whole_disk_id("disk123"));
        for bad in ["disk", "disk4s2", "/dev/disk4", "disk1234", "rdisk4", "disk 4"] {
            assert!(!is_whole_disk_id(bad), "{bad}");
        }
    }
}
