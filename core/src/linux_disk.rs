//! Linux: the iPod's whole disk, opened through udisks2 (plan §3.2's
//! authopen, on Linux). The app asks udisks2 to open `/dev/sdX`; polkit asks
//! for the password in the desktop's dialog, udisks2 opens the device as
//! root and hands the open descriptor back over the bus. Nothing runs as
//! root beyond udisks2 itself, and the app reads the partition table and
//! image directory with [`crate::fwpart`] in its own process.
//!
//! The descriptor is opened with O_DIRECT: every read comes from the iPod,
//! never from the computer's cache, as a Mac's raw `/dev/rdiskN` and
//! Windows' `\\.\PhysicalDriveN` read, so the read-back after each write
//! (crate::bootwrite) checks what the iPod holds. O_DIRECT wants memory
//! aligned to the sector: reads and writes go through an aligned buffer.
//!
//! A first install opens the disk a second time, read-write and with
//! O_EXCL, for the bootloader's write after the disk's volumes are
//! unmounted: the kernel then refuses the descriptor while anything has a
//! volume of the disk mounted, and refuses a mount while the write runs.
//! polkit keeps the password for a few minutes, so a first install asks
//! once.

use crate::bootwrite::SectorWrite;
use crate::diskinfo::{self, DiskInfo, InfoError};
use crate::discover::linux::{is_partition_of, is_whole_disk_name, kernel_name, Object};
use crate::fwpart::SectorRead;
use crate::udisks;
use serde::Serialize;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The aligned buffer's size: a multiple of every sector size (512 to 4096)
const CHUNK: usize = 1 << 20;
const ALIGN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpenError {
    /// Not a whole disk's name
    BadDisk,
    /// The password dialog was cancelled
    Cancelled,
    /// polkit refused: a wrong password, a user who may not, or no
    /// authentication agent to ask
    NotAllowed { detail: String },
    /// A volume of the disk is mounted (O_EXCL refused it)
    Busy { detail: String },
    /// The disk isn't the one discovery saw, or is gone
    NotTheDisk { detail: String },
    Failed { detail: String },
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::BadDisk => f.write_str("not a disk name"),
            OpenError::Cancelled => f.write_str("cancelled"),
            OpenError::NotAllowed { detail } => write!(f, "the system didn't allow opening the disk: {detail}"),
            OpenError::Busy { detail } => write!(f, "the disk is in use: {detail}"),
            OpenError::NotTheDisk { detail } | OpenError::Failed { detail } => f.write_str(detail),
        }
    }
}

fn open_error(e: udisks::Error) -> OpenError {
    match e {
        udisks::Error::Cancelled => OpenError::Cancelled,
        udisks::Error::NotAuthorized(d) => OpenError::NotAllowed { detail: d },
        udisks::Error::Busy(d) => OpenError::Busy { detail: d },
        udisks::Error::Gone(d) => OpenError::NotTheDisk { detail: d },
        // udisks2's own open(2) error: EBUSY is O_EXCL's refusal
        udisks::Error::Failed(d) if d.contains("Device or resource busy") => OpenError::Busy { detail: d },
        e => OpenError::Failed { detail: e.to_string() },
    }
}

/// Memory aligned for O_DIRECT, CHUNK bytes of it
struct Aligned {
    store: Vec<u8>,
    start: usize,
}

impl Aligned {
    fn new() -> Aligned {
        let store = vec![0u8; CHUNK + ALIGN];
        let start = store.as_ptr().align_offset(ALIGN);
        Aligned { store, start }
    }

    fn get(&mut self, len: usize) -> &mut [u8] {
        &mut self.store[self.start..self.start + len]
    }
}

/// An open whole disk
pub struct Opened {
    pub fd: OwnedFd,
    pub sector: u32,
    pub bytes: Option<u64>,
    buf: Aligned,
}

impl Opened {
    fn aligned(&self, x: u64) -> bool {
        x.is_multiple_of(self.sector as u64)
    }
}

impl SectorRead for Opened {
    /// Any span: the sectors around it are read, whole, and the span
    /// copied out (crate::fwpart asks for whole sectors only)
    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        let ss = self.sector as u64;
        let first = offset / ss * ss;
        let end = (offset + out.len() as u64).div_ceil(ss) * ss;
        let mut at = first;
        while at < end {
            let n = ((end - at) as usize).min(CHUNK);
            let fd = self.fd.as_raw_fd();
            let buf = self.buf.get(n);
            let mut done = 0usize;
            while done < n {
                // SAFETY: a valid descriptor; the pointer and length are the
                // aligned buffer's tail
                let r = unsafe { libc::pread(fd, buf[done..].as_mut_ptr().cast(), n - done, (at + done as u64) as libc::off_t) };
                if r < 0 {
                    let e = io::Error::last_os_error();
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(e);
                }
                if r == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "past the end of the disk"));
                }
                done += r as usize;
            }
            // the part of this chunk inside the span asked for
            let lo = offset.max(at);
            let hi = (offset + out.len() as u64).min(at + n as u64);
            if lo < hi {
                out[(lo - offset) as usize..(hi - offset) as usize].copy_from_slice(&buf[(lo - at) as usize..(hi - at) as usize]);
            }
            at += n as u64;
        }
        Ok(())
    }
}

impl SectorWrite for Opened {
    /// Whole sectors only, as crate::bootwrite writes them: at most a
    /// chunk at a time, through the aligned buffer
    fn write_at(&mut self, offset: u64, data: &[u8]) -> io::Result<usize> {
        if !self.aligned(offset) || !self.aligned(data.len() as u64) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a write of part of a sector"));
        }
        let n = data.len().min(CHUNK);
        let fd = self.fd.as_raw_fd();
        let buf = self.buf.get(n);
        buf.copy_from_slice(&data[..n]);
        loop {
            // SAFETY: a valid descriptor; the pointer and length are the aligned buffer's
            let r = unsafe { libc::pwrite(fd, buf.as_ptr().cast(), n, offset as libc::off_t) };
            if r >= 0 {
                return Ok(r as usize);
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    /// fsync on a whole disk: what was written, then the drive's own
    /// cache, which the kernel flushes when the drive has one
    fn sync(&mut self) -> io::Result<()> {
        // SAFETY: a valid descriptor
        if unsafe { libc::fsync(self.fd.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The device number of `/dev/<name>`, a block device
fn rdev_of(path: &Path) -> Option<libc::dev_t> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: a zeroed stat for stat to fill
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and a stat of the right type
    if unsafe { libc::stat(c.as_ptr(), &mut st) } != 0 || (st.st_mode & libc::S_IFMT) != libc::S_IFBLK {
        return None;
    }
    Some(st.st_rdev)
}

fn describe(fd: OwnedFd, rdev: libc::dev_t) -> Result<Opened, OpenError> {
    // SAFETY: a zeroed stat for fstat to fill
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor and stat
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 || (st.st_mode & libc::S_IFMT) != libc::S_IFBLK {
        return Err(OpenError::Failed { detail: "what was opened isn't a disk".into() });
    }
    if st.st_rdev != rdev {
        return Err(OpenError::NotTheDisk { detail: "udisks2 opened another device".into() });
    }
    let mut ss: libc::c_int = 0;
    // SAFETY: BLKSSZGET writes one int
    let sector = if unsafe { libc::ioctl(fd.as_raw_fd(), libc::BLKSSZGET, &mut ss) } == 0 && ss > 0 { ss as u32 } else { 512 };
    if !(512..=4096).contains(&sector) || !sector.is_power_of_two() {
        return Err(OpenError::Failed { detail: format!("a sector size of {sector} bytes") });
    }
    // SAFETY: a valid descriptor; reads go by pread, so where this leaves
    // the offset doesn't matter
    let end = unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END) };
    let bytes = (end > 0).then_some(end as u64);
    Ok(Opened { fd, sector, bytes, buf: Aligned::new() })
}

/// The block object of `/dev/<disk>` and its drive's, as udisks2 lists them
fn find_block<'a>(objects: &'a [Object], disk: &str) -> Option<&'a Object> {
    objects
        .iter()
        .find(|o| o.partition.is_none() && o.block.as_ref().is_some_and(|b| kernel_name(&b.device) == Some(disk)))
}

/// One disk, opened as often as the run needs, through udisks2. The block
/// object and device number are taken once, so that every descriptor is
/// of the same device.
pub struct Session {
    disk: String,
    block: String,
    rdev: libc::dev_t,
    wrote: bool,
}

impl Session {
    /// The disk named by its kernel name only (`sdb`). Nothing is opened yet:
    /// the password is asked by the first [`Session::open`].
    pub fn begin(disk: &str) -> Result<Session, OpenError> {
        if !is_whole_disk_name(disk) {
            return Err(OpenError::BadDisk);
        }
        let objects = udisks::objects().map_err(open_error)?;
        let block = find_block(&objects, disk).ok_or_else(|| OpenError::NotTheDisk { detail: format!("no disk {disk}") })?;
        let rdev = rdev_of(&Path::new("/dev").join(disk)).ok_or_else(|| OpenError::NotTheDisk { detail: format!("/dev/{disk} isn't a disk") })?;
        Ok(Session { disk: disk.to_string(), block: block.path.clone(), rdev, wrote: false })
    }

    pub fn disk(&self) -> &str {
        &self.disk
    }

    /// A descriptor: read-only, or read-write and exclusive. For
    /// read-write, the disk's volumes must be unmounted first.
    pub fn open(&mut self, write: bool) -> Result<Opened, OpenError> {
        let flags = libc::O_DIRECT | libc::O_CLOEXEC | if write { libc::O_EXCL } else { 0 };
        let fd = udisks::open_device(&self.block, write, flags).map_err(open_error)?;
        self.wrote |= write;
        describe(fd, self.rdev)
    }

    /// Whether a read-write descriptor was opened: closing it makes udev
    /// read the disk's partition table again, so its volumes come back
    /// as new objects
    pub fn wrote(&self) -> bool {
        self.wrote
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckError {
    Open(OpenError),
    /// The disk isn't the size discovery saw: another disk got the name
    NotTheSameDisk { expected: u64, found: u64 },
    Read { detail: String },
    /// The disk was read and isn't laid out as an iPod Video's or photo's
    /// (LayoutError::not_an_ipods), with sector 0's table for the report
    NotAnIpods { detail: String, table: Option<String> },
}

impl std::fmt::Display for CheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckError::Open(e) => write!(f, "{e}"),
            CheckError::NotTheSameDisk { expected, found } => {
                write!(f, "the disk is {found} bytes, not the {expected} seen a moment ago")
            }
            CheckError::Read { detail } => write!(f, "{detail}"),
            CheckError::NotAnIpods { detail, table } => match table {
                Some(t) => write!(f, "{detail} (partition table: {t})"),
                None => write!(f, "{detail}"),
            },
        }
    }
}

/// Opens the disk read-only and reads what [`diskinfo`] needs. `expected` is
/// the disk's size as discovery saw it.
pub fn inspect(disk: &str, expected: Option<u64>) -> Result<DiskInfo, CheckError> {
    let mut s = Session::begin(disk).map_err(CheckError::Open)?;
    inspect_with(&mut s, expected).map(|(i, _)| i)
}

/// The same with a session's read-only descriptor, which is handed back for
/// what comes next (the bootloader's plan reads through it)
pub fn inspect_with(s: &mut Session, expected: Option<u64>) -> Result<(DiskInfo, Opened), CheckError> {
    let mut d = s.open(false).map_err(CheckError::Open)?;
    if let (Some(e), Some(f)) = (expected, d.bytes) {
        if e != f {
            return Err(CheckError::NotTheSameDisk { expected: e, found: f });
        }
    }
    let (sector, bytes) = (d.sector, d.bytes);
    let info = match diskinfo::read(&mut d, sector, bytes) {
        Ok(i) => i,
        Err(InfoError::Layout(e)) if e.not_an_ipods() => {
            let table = crate::fwpart::table_text(&mut d, sector);
            return Err(CheckError::NotAnIpods { detail: e.to_string(), table });
        }
        Err(e) => return Err(CheckError::Read { detail: e.to_string() }),
    };
    Ok((info, d))
}

/// Why the disk's volumes weren't unmounted: the system's words, and the
/// program holding one when it could be told
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub detail: String,
    pub by: Option<(String, u32)>,
    pub cancelled: bool,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.by {
            Some((name, _)) => write!(f, "{name} is using the iPod"),
            None => f.write_str(&self.detail),
        }
    }
}

/// The partitions of `disk` with a file system, and where each is mounted
fn volumes(objects: &[Object], disk: &str) -> Vec<(String, Vec<PathBuf>, String, String)> {
    objects
        .iter()
        .filter_map(|o| {
            let b = o.block.as_ref()?;
            let name = kernel_name(&b.device)?;
            if !is_partition_of(name, disk) {
                return None;
            }
            let m = o.mount_points.clone()?;
            Some((o.path.clone(), m, b.id_type.clone(), b.id_version.clone()))
        })
        .collect()
}

/// Every mounted volume of the disk unmounted, as ipodpatcher's caller does
/// before it writes. A refusal names the program holding one, when this
/// process may see it (/proc).
pub fn unmount_disk(disk: &str) -> Result<(), Refused> {
    if !is_whole_disk_name(disk) {
        return Err(Refused { detail: format!("not a disk: {disk}"), by: None, cancelled: false });
    }
    let objects = udisks::objects().map_err(|e| Refused { detail: e.to_string(), by: None, cancelled: false })?;
    for (path, mounts, _, _) in volumes(&objects, disk) {
        if mounts.is_empty() {
            continue;
        }
        match udisks::unmount(&path) {
            Ok(()) | Err(udisks::Error::NotMounted(_)) => {}
            Err(udisks::Error::Cancelled) => return Err(Refused { detail: "cancelled".into(), by: None, cancelled: true }),
            Err(e @ udisks::Error::Busy(_)) => {
                let by = holders(&mounts).into_iter().next();
                return Err(Refused { detail: e.to_string(), by, cancelled: false });
            }
            Err(e) => return Err(Refused { detail: e.to_string(), by: None, cancelled: false }),
        }
    }
    Ok(())
}

/// The disk's FAT32 volume mounted again, after a write: where it is. A
/// disk written through a read-write descriptor has its partitions read
/// again by the kernel (udev's watch) when the descriptor closes, so the
/// volume is waited for, half a minute at most; a desktop that mounts new
/// volumes itself may have mounted it first.
pub fn mount_disk(disk: &str) -> Result<PathBuf, String> {
    if !is_whole_disk_name(disk) {
        return Err(format!("not a disk: {disk}"));
    }
    let start = Instant::now();
    let mut last = String::from("the iPod's volume didn't come back");
    // a moment for udev to begin, so that the old objects aren't taken
    std::thread::sleep(Duration::from_millis(300));
    while start.elapsed() < Duration::from_secs(30) {
        let objects = udisks::objects().map_err(|e| e.to_string())?;
        let fat = volumes(&objects, disk).into_iter().find(|(_, _, ty, ver)| ty == "vfat" && ver == "FAT32");
        if let Some((path, mounts, _, _)) = fat {
            if let Some(m) = mounts.first() {
                return Ok(m.clone());
            }
            match udisks::mount(&path) {
                Ok(m) => return Ok(m),
                Err(udisks::Error::Cancelled) => return Err("the password dialog was cancelled".into()),
                Err(e @ udisks::Error::NotAuthorized(_)) => return Err(e.to_string()),
                // AlreadyMounted: read where, next time round; Gone and the
                // rest: the partitions are being read again
                Err(e) => last = e.to_string(),
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(last)
}

/// The processes with a file, folder or working directory under one of
/// `mounts`, by /proc: name and process number, this process left out.
/// Only what this user may see (a file manager, a terminal, a player).
pub fn holders(mounts: &[PathBuf]) -> Vec<(String, u32)> {
    let me = std::process::id();
    let under = |p: &Path| mounts.iter().any(|m| p.starts_with(m));
    let mut out = Vec::new();
    let Ok(procs) = std::fs::read_dir("/proc") else { return out };
    for e in procs.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid == me {
            continue;
        }
        let dir = e.path();
        let mut holds = ["cwd", "root", "exe"].iter().any(|l| std::fs::read_link(dir.join(l)).is_ok_and(|p| under(&p)));
        if !holds {
            if let Ok(fds) = std::fs::read_dir(dir.join("fd")) {
                holds = fds.flatten().any(|f| std::fs::read_link(f.path()).is_ok_and(|p| under(&p)));
            }
        }
        if holds {
            let name = std::fs::read_to_string(dir.join("comm")).map(|s| s.trim().to_string()).unwrap_or_default();
            out.push((if name.is_empty() { format!("process {pid}") } else { name }, pid));
        }
    }
    out.sort_by_key(|(_, p)| *p);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::linux::tests::winpod;

    #[test]
    fn the_disk_s_volumes() {
        let objects = winpod(Some("/run/media/alex/IPOD"));
        let v = volumes(&objects, "sdb");
        // the firmware partition has no file system interface
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, "/org/freedesktop/UDisks2/block_devices/sdb2");
        assert_eq!(v[0].1, vec![PathBuf::from("/run/media/alex/IPOD")]);
        assert!(volumes(&objects, "sdc").is_empty());
        assert_eq!(find_block(&objects, "sdb").map(|o| o.path.as_str()), Some("/org/freedesktop/UDisks2/block_devices/sdb"));
        assert!(find_block(&objects, "sdb2").is_none());
    }

    /// A folder this process holds open is found as held, by this
    /// process's own child: a shell started in it
    #[test]
    fn a_program_in_a_folder_holds_it() {
        let dir = std::env::temp_dir().join(format!("rw-holders-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = std::process::Command::new("sleep").arg("5").current_dir(&dir).spawn().unwrap();
        let found = holders(std::slice::from_ref(&dir));
        child.kill().unwrap();
        let _ = child.wait();
        assert!(found.iter().any(|(n, p)| n == "sleep" && *p == child.id()), "{found:?}");
        assert!(holders(&[PathBuf::from("/nonexistent-mount")]).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn opened_on(file: &Path, sector: u32) -> Opened {
        let f = std::fs::OpenOptions::new().read(true).write(true).open(file).unwrap();
        Opened { fd: f.into(), sector, bytes: None, buf: Aligned::new() }
    }

    /// Spans inside a sector, across chunks, and whole sectors read back
    /// what was written, through the aligned buffer
    #[test]
    fn reads_and_writes_through_the_aligned_buffer() {
        let path = std::env::temp_dir().join(format!("rw-linux-disk-{}.img", std::process::id()));
        let data: Vec<u8> = (0..(3 * CHUNK + 4096)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        for ss in [512u32, 2048] {
            let mut d = opened_on(&path, ss);
            let mut b = vec![0u8; 100];
            d.read_at(1000, &mut b).unwrap();
            assert_eq!(b, data[1000..1100]);
            let mut b = vec![0u8; CHUNK + 3 * ss as usize];
            d.read_at(CHUNK as u64 - ss as u64, &mut b).unwrap();
            assert_eq!(b, data[CHUNK - ss as usize..2 * CHUNK + 2 * ss as usize]);
            let mut past = vec![0u8; ss as usize];
            assert!(d.read_at(data.len() as u64, &mut past).is_err());
            // a write of part of a sector is refused; whole ones go
            assert!(d.write_at(1, &[0u8; 512]).is_err());
            assert!(d.write_at(0, &[0u8; 100]).is_err());
            let new = vec![0xa5u8; 2 * CHUNK];
            let mut done = 0;
            while done < new.len() {
                done += d.write_at(ss as u64 + done as u64, &new[done..]).unwrap();
            }
            d.sync().unwrap();
            let mut b = vec![0u8; 2 * CHUNK];
            d.read_at(ss as u64, &mut b).unwrap();
            assert_eq!(b, new);
            std::fs::write(&path, &data).unwrap();
        }
        std::fs::remove_file(&path).unwrap();
    }
}
