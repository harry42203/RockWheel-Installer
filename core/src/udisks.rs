//! Linux: udisks2, the system service the file manager uses for disks, over
//! the system bus (libdbus, as Tauri's window on Linux uses). Everything an
//! ordinary user may not do itself goes through it, and polkit asks for the
//! password where it must, in the desktop's own dialog (or pkttyagent's in a
//! terminal):
//!
//! - the disks and their volumes ([`objects`]: GetManagedObjects);
//! - the iPod's whole disk opened ([`open_device`]: Block.OpenDevice,
//!   polkit's `org.freedesktop.udisks2.open-device`, which a desktop keeps
//!   for a few minutes, so that the check and the bootloader's write take
//!   one password): udisks opens it as root and hands the descriptor over,
//!   as authopen does on a Mac;
//! - its volume unmounted and mounted again around the write
//!   (Filesystem.Unmount, Filesystem.Mount);
//! - the eject (Drive.PowerOff, as "Safely remove" does);
//! - disks and volumes coming, going, mounted and unmounted ([`watch`]: its
//!   signals), for the Last.fm helper, as DiskArbitration and
//!   WM_DEVICECHANGE tell it on a Mac and on Windows.
//!
//! The answers are turned into rw_core::discover::linux's plain structs,
//! which the tests build by hand.

use crate::discover::linux::{Block, Drive, Object, Partition};
use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::stdintf::org_freedesktop_dbus::ObjectManager;
use dbus::blocking::Connection;
use dbus::channel::MatchingReceiver;
use dbus::message::MatchRule;
use std::collections::HashMap;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const DEST: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const PARTITION: &str = "org.freedesktop.UDisks2.Partition";
const TABLE: &str = "org.freedesktop.UDisks2.PartitionTable";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
/// An answer that needs nobody
const QUICK: Duration = Duration::from_secs(25);
/// An answer that may wait for the password dialog
const ASKS: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No system bus, or udisks2 isn't there
    NotRunning(String),
    /// The password dialog was cancelled (NotAuthorizedDismissed)
    Cancelled,
    /// polkit refused: the password wasn't accepted, or no agent could ask
    NotAuthorized(String),
    /// A volume is in use (DeviceBusy)
    Busy(String),
    /// Mount: it already is (AlreadyMounted)
    AlreadyMounted(String),
    /// Unmount: it wasn't (NotMounted)
    NotMounted(String),
    /// The object went away: the disk was unplugged, or the kernel is
    /// reading its partitions again
    Gone(String),
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotRunning(d) => write!(f, "udisks2 isn't running: {d}"),
            Error::Cancelled => f.write_str("cancelled"),
            Error::NotAuthorized(d) | Error::Busy(d) | Error::AlreadyMounted(d) | Error::NotMounted(d) | Error::Gone(d) | Error::Failed(d) => {
                f.write_str(d)
            }
        }
    }
}

/// A D-Bus error, by its name
pub fn classify(name: &str, message: &str) -> Error {
    let m = message.to_string();
    match name.strip_prefix("org.freedesktop.UDisks2.Error.") {
        Some("NotAuthorizedDismissed") => Error::Cancelled,
        Some("NotAuthorized" | "NotAuthorizedCanObtain") => Error::NotAuthorized(m),
        Some("DeviceBusy") => Error::Busy(m),
        Some("AlreadyMounted") => Error::AlreadyMounted(m),
        Some("NotMounted") => Error::NotMounted(m),
        _ => match name {
            "org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner" | "org.freedesktop.DBus.Error.NoServer" => {
                Error::NotRunning(m)
            }
            "org.freedesktop.DBus.Error.UnknownObject" | "org.freedesktop.DBus.Error.UnknownMethod" => Error::Gone(m),
            _ => Error::Failed(if m.is_empty() { name.to_string() } else { m }),
        },
    }
}

fn from_dbus(e: dbus::Error) -> Error {
    classify(e.name().unwrap_or(""), e.message().unwrap_or(""))
}

fn bus() -> Result<Connection, Error> {
    Connection::new_system().map_err(|e| Error::NotRunning(e.message().unwrap_or("no system bus").to_string()))
}

fn arg<'a>(p: &'a PropMap, key: &str) -> Option<&'a (dyn RefArg + 'static)> {
    p.get(key).map(|v| &*v.0)
}

fn string(p: &PropMap, key: &str) -> String {
    arg(p, key).and_then(|a| a.as_str()).unwrap_or_default().to_string()
}

fn number(p: &PropMap, key: &str) -> u64 {
    arg(p, key).and_then(|a| a.as_u64()).unwrap_or(0)
}

fn boolean(p: &PropMap, key: &str) -> bool {
    arg(p, key).and_then(|a| a.as_u64()).is_some_and(|n| n != 0)
}

/// An object path, None for "/"
fn object(p: &PropMap, key: &str) -> Option<String> {
    arg(p, key).and_then(|a| a.as_str()).filter(|s| *s != "/").map(str::to_string)
}

/// An `ay` as udisks gives a path: bytes ending with a NUL
fn bytestring(a: &dyn RefArg) -> Option<Vec<u8>> {
    let mut v: Vec<u8> = a.as_iter()?.map(|b| b.as_u64().and_then(|n| u8::try_from(n).ok())).collect::<Option<_>>()?;
    while v.last() == Some(&0) {
        v.pop();
    }
    Some(v)
}

fn path_of(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

/// One object's interfaces, as discover::linux reads them
pub fn parse(path: &str, ifaces: &HashMap<String, PropMap>) -> Object {
    let block = ifaces.get(BLOCK).map(|p| Block {
        device: arg(p, "Device").and_then(bytestring).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(),
        size: number(p, "Size"),
        drive: object(p, "Drive"),
        id_type: string(p, "IdType"),
        id_version: string(p, "IdVersion"),
        id_label: string(p, "IdLabel"),
        id_uuid: string(p, "IdUUID"),
    });
    let partition = ifaces.get(PARTITION).map(|p| Partition {
        table: object(p, "Table").unwrap_or_default(),
        number: number(p, "Number") as u32,
    });
    let table_type = ifaces.get(TABLE).map(|p| string(p, "Type"));
    let mount_points = ifaces.get(FILESYSTEM).map(|p| {
        arg(p, "MountPoints")
            .and_then(|a| a.as_iter())
            .map(|it| it.filter_map(bytestring).filter(|b| !b.is_empty()).map(path_of).collect())
            .unwrap_or_default()
    });
    let drive = ifaces.get(DRIVE).map(|p| Drive {
        vendor: string(p, "Vendor"),
        model: string(p, "Model"),
        connection_bus: string(p, "ConnectionBus"),
        can_power_off: boolean(p, "CanPowerOff"),
        ejectable: boolean(p, "Ejectable"),
    });
    Object { path: path.to_string(), block, partition, table_type, mount_points, drive }
}

/// Every disk, volume and drive udisks2 knows, in its objects' order
pub fn objects() -> Result<Vec<Object>, Error> {
    let c = bus()?;
    let p = c.with_proxy(DEST, ROOT, QUICK);
    let all = p.get_managed_objects().map_err(from_dbus)?;
    let mut v: Vec<Object> = all.iter().map(|(path, ifaces)| parse(path, ifaces)).collect();
    v.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(v)
}

fn no_options() -> PropMap {
    PropMap::new()
}

/// A block device opened by udisks2, read-only or read-write, with open(2)
/// `flags` added (O_DIRECT, O_EXCL, O_CLOEXEC). polkit's dialog shows here
/// when the person hasn't given the password for it in the last minutes.
pub fn open_device(block: &str, write: bool, flags: i32) -> Result<OwnedFd, Error> {
    let c = bus()?;
    let p = c.with_proxy(DEST, block, ASKS);
    let mut options = no_options();
    options.insert("flags".into(), Variant(Box::new(flags)));
    let (fd,): (dbus::arg::OwnedFd,) =
        p.method_call(BLOCK, "OpenDevice", (if write { "rw" } else { "r" }, options)).map_err(from_dbus)?;
    // SAFETY: the descriptor libdbus received for this call, now ours alone
    Ok(unsafe { OwnedFd::from_raw_fd(fd.into_raw_fd()) })
}

/// A file system's mount, by its block object; it may ask for the password
/// (a volume mounted by another user)
pub fn unmount(block: &str) -> Result<(), Error> {
    let c = bus()?;
    let p = c.with_proxy(DEST, block, ASKS);
    p.method_call::<(), _, _, _>(FILESYSTEM, "Unmount", (no_options(),)).map_err(from_dbus)
}

/// Mounts a file system where udisks2 mounts removable volumes
/// (`/run/media/<user>/<label>`, `/media/<user>/<label>`): its mount point
pub fn mount(block: &str) -> Result<PathBuf, Error> {
    let c = bus()?;
    let p = c.with_proxy(DEST, block, ASKS);
    let (at,): (String,) = p.method_call(FILESYSTEM, "Mount", (no_options(),)).map_err(from_dbus)?;
    Ok(PathBuf::from(at))
}

/// The drive's power off, as the file manager's "Safely remove": its
/// volumes must be unmounted first
pub fn power_off(drive: &str) -> Result<(), Error> {
    let c = bus()?;
    let p = c.with_proxy(DEST, drive, ASKS);
    p.method_call::<(), _, _, _>(DRIVE, "PowerOff", (no_options(),)).map_err(from_dbus)
}

/// The drive's eject (SCSI START STOP UNIT), for a drive that can't be
/// powered off
pub fn eject(drive: &str) -> Result<(), Error> {
    let c = bus()?;
    let p = c.with_proxy(DEST, drive, ASKS);
    p.method_call::<(), _, _, _>(DRIVE, "Eject", (no_options(),)).map_err(from_dbus)
}

/// How often [`watch`] asks its caller whether to go on while nothing
/// happens
const WATCH_TURN: Duration = Duration::from_secs(1);

/// Whether a signal from udisks2 may change which iPods are connected and
/// mounted: an object added or removed (a disk or a volume came or went),
/// or a file system's or a block device's properties changed (MountPoints
/// set or cleared, a volume's type read after it appeared). Other objects'
/// changes, as a drive's SMART data, don't.
pub fn signal_matters(member: &str, interface: Option<&str>) -> bool {
    match member {
        "InterfacesAdded" | "InterfacesRemoved" => true,
        "PropertiesChanged" => matches!(interface, Some(FILESYSTEM | BLOCK)),
        _ => false,
    }
}

/// Calls `changed` once for each burst of udisks2's signals that may change
/// which iPods are connected and mounted ([`signal_matters`]), until
/// `changed` returns false. With nothing happening it is asked every second
/// (`changed(false)`), so the caller can end it. Blocks the thread; an error
/// is the system bus's or udisks2's, at the start or when the bus goes.
pub fn watch(mut changed: impl FnMut(bool) -> bool) -> Result<(), Error> {
    let c = bus()?;
    let seen = Arc::new(AtomicBool::new(false));
    for (interface, member) in [
        ("org.freedesktop.DBus.ObjectManager", "InterfacesAdded"),
        ("org.freedesktop.DBus.ObjectManager", "InterfacesRemoved"),
        ("org.freedesktop.DBus.Properties", "PropertiesChanged"),
    ] {
        let rule = MatchRule::new_signal(interface, member).with_sender(DEST);
        c.add_match_no_cb(&rule.match_str()).map_err(from_dbus)?;
        let s = seen.clone();
        c.start_receive(
            rule,
            Box::new(move |msg, _| {
                let first = msg.read1::<&str>().ok();
                if signal_matters(member, first) {
                    s.store(true, Ordering::Relaxed);
                }
                true
            }),
        );
    }
    loop {
        // one message at a time, the rest of a burst at once after it: one
        // call for the signals a plug or a mount brings together
        if c.process(WATCH_TURN).map_err(from_dbus)? {
            while c.process(Duration::ZERO).map_err(from_dbus)? {}
        }
        let came = seen.swap(false, Ordering::Relaxed);
        if !changed(came) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v<T: RefArg + 'static>(x: T) -> Variant<Box<dyn RefArg>> {
        Variant(Box::new(x))
    }

    /// The property types udisks2's introspection gives: `ay` paths with
    /// their NUL, `aay` mount points, `o` objects, `t` sizes, `b` flags
    #[test]
    fn parses_udisks_answers() {
        let mut block = PropMap::new();
        block.insert("Device".into(), v(b"/dev/sdb2\0".to_vec()));
        block.insert("Size".into(), v(29_921_509_376u64));
        block.insert("Drive".into(), v(dbus::Path::from("/org/freedesktop/UDisks2/drives/Apple_iPod")));
        block.insert("IdType".into(), v("vfat".to_string()));
        block.insert("IdVersion".into(), v("FAT32".to_string()));
        block.insert("IdLabel".into(), v("IPOD".to_string()));
        block.insert("IdUUID".into(), v("D336-37C8".to_string()));
        let mut part = PropMap::new();
        part.insert("Table".into(), v(dbus::Path::from("/org/freedesktop/UDisks2/block_devices/sdb")));
        part.insert("Number".into(), v(2u32));
        let mut fs = PropMap::new();
        fs.insert("MountPoints".into(), v(vec![b"/run/media/alex/IPOD\0".to_vec()]));
        let mut ifaces = HashMap::new();
        ifaces.insert(BLOCK.to_string(), block);
        ifaces.insert(PARTITION.to_string(), part);
        ifaces.insert(FILESYSTEM.to_string(), fs);
        let o = parse("/org/freedesktop/UDisks2/block_devices/sdb2", &ifaces);
        let b = o.block.unwrap();
        assert_eq!(b.device, "/dev/sdb2");
        assert_eq!(b.size, 29_921_509_376);
        assert_eq!(b.drive.as_deref(), Some("/org/freedesktop/UDisks2/drives/Apple_iPod"));
        assert_eq!((b.id_type.as_str(), b.id_version.as_str(), b.id_label.as_str(), b.id_uuid.as_str()), ("vfat", "FAT32", "IPOD", "D336-37C8"));
        assert_eq!(o.partition, Some(Partition { table: "/org/freedesktop/UDisks2/block_devices/sdb".into(), number: 2 }));
        assert_eq!(o.mount_points, Some(vec![PathBuf::from("/run/media/alex/IPOD")]));
        assert_eq!(o.drive, None);

        // a block with no drive ("/"), a file system mounted nowhere
        let mut block = PropMap::new();
        block.insert("Device".into(), v(b"/dev/loop0\0".to_vec()));
        block.insert("Drive".into(), v(dbus::Path::from("/")));
        let mut fs = PropMap::new();
        fs.insert("MountPoints".into(), v(Vec::<Vec<u8>>::new()));
        let mut drive = PropMap::new();
        drive.insert("Vendor".into(), v("Apple".to_string()));
        drive.insert("Model".into(), v("iPod".to_string()));
        drive.insert("CanPowerOff".into(), v(true));
        let mut ifaces = HashMap::new();
        ifaces.insert(BLOCK.to_string(), block);
        ifaces.insert(FILESYSTEM.to_string(), fs);
        ifaces.insert(DRIVE.to_string(), drive);
        let o = parse("/x", &ifaces);
        assert_eq!(o.block.unwrap().drive, None);
        assert_eq!(o.mount_points, Some(vec![]));
        let d = o.drive.unwrap();
        assert!(d.can_power_off && !d.ejectable);
        assert_eq!(d.model, "iPod");
    }

    #[test]
    fn errors_by_name() {
        assert_eq!(classify("org.freedesktop.UDisks2.Error.NotAuthorizedDismissed", "Not authorized"), Error::Cancelled);
        assert!(matches!(classify("org.freedesktop.UDisks2.Error.NotAuthorizedCanObtain", "x"), Error::NotAuthorized(_)));
        assert!(matches!(classify("org.freedesktop.UDisks2.Error.DeviceBusy", "target is busy"), Error::Busy(_)));
        assert!(matches!(classify("org.freedesktop.UDisks2.Error.AlreadyMounted", "x"), Error::AlreadyMounted(_)));
        assert!(matches!(classify("org.freedesktop.UDisks2.Error.NotMounted", "x"), Error::NotMounted(_)));
        assert!(matches!(classify("org.freedesktop.DBus.Error.ServiceUnknown", "x"), Error::NotRunning(_)));
        assert!(matches!(classify("org.freedesktop.DBus.Error.UnknownObject", "x"), Error::Gone(_)));
        assert_eq!(classify("org.freedesktop.UDisks2.Error.Failed", ""), Error::Failed("org.freedesktop.UDisks2.Error.Failed".into()));
    }

    /// A disk or volume coming or going, and a mount or unmount, count; a
    /// drive's other properties and other signals don't
    #[test]
    fn signals_that_matter() {
        assert!(signal_matters("InterfacesAdded", Some("/org/freedesktop/UDisks2/block_devices/sdb2")));
        assert!(signal_matters("InterfacesRemoved", None));
        assert!(signal_matters("PropertiesChanged", Some(FILESYSTEM)));
        assert!(signal_matters("PropertiesChanged", Some(BLOCK)));
        assert!(!signal_matters("PropertiesChanged", Some(DRIVE)));
        assert!(!signal_matters("PropertiesChanged", Some("org.freedesktop.UDisks2.Drive.Ata")));
        assert!(!signal_matters("PropertiesChanged", None));
        assert!(!signal_matters("JobCompleted", Some(FILESYSTEM)));
    }
}

#[cfg(test)]
mod live {
    /// udisks2's own answer, parsed: every block device with its device
    /// path and size, a partition with its table and number, a file system
    /// with its mount points. `sudo cargo test -p rw-core --lib udisks::live -- --ignored --nocapture`
    #[test]
    #[ignore = "needs udisks2 running"]
    fn the_running_udisks_answer() {
        let all = super::objects().unwrap();
        for o in &all {
            eprintln!("{o:?}");
        }
        let blocks: Vec<_> = all.iter().filter_map(|o| o.block.as_ref()).collect();
        assert!(!blocks.is_empty());
        assert!(blocks.iter().all(|b| b.device.starts_with("/dev/") && !b.device.ends_with('\0')));
        assert!(blocks.iter().any(|b| b.size > 0));
        for o in all.iter().filter(|o| o.partition.is_some()) {
            let p = o.partition.as_ref().unwrap();
            assert!(p.number > 0 && p.table.starts_with("/org/freedesktop/UDisks2/block_devices/"), "{o:?}");
        }
    }

    /// The watch takes its signals from the running udisks2, is asked each
    /// second with nothing happening, and ends when told to. Plug in or
    /// mount a disk during the five seconds to see `true`.
    /// `cargo test -p rw-core --lib udisks::live -- --ignored --nocapture`
    #[test]
    #[ignore = "needs udisks2 running"]
    fn the_watch_turns_and_ends() {
        let mut turns = 0;
        super::watch(|came| {
            eprintln!("turn {turns}: {came}");
            turns += 1;
            turns < 5
        })
        .unwrap();
        assert_eq!(turns, 5);
    }
}
