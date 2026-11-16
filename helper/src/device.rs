//! A whole disk: read-only for a few sectors (inspect), or the raw device
//! read-write for add-bootloader's write

use rw_core::bootwrite::SectorWrite;
use rw_core::fwpart::SectorRead;
use rw_core::inspect::Disk;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};

pub struct RawDisk {
    file: File,
    sector: u32,
    bytes: Option<u64>,
}

impl RawDisk {
    /// Opened for reading only: `/dev/diskN`, `\\.\PhysicalDriveN`
    pub fn open(disk: &Disk) -> io::Result<RawDisk> {
        RawDisk::from(File::open(disk.device_path())?)
    }

    /// The raw device for writing too (`/dev/rdiskN`: past the system's
    /// cache, in whole sectors). A Mac's volumes must be unmounted: the app
    /// unmounts them before it starts the helper.
    pub fn open_rw(disk: &Disk) -> io::Result<RawDisk> {
        RawDisk::from(OpenOptions::new().read(true).write(true).open(disk.raw_device_path())?)
    }

    fn from(file: File) -> io::Result<RawDisk> {
        let (sector, bytes) = geometry(&file);
        Ok(RawDisk { file, sector: sector.unwrap_or(512), bytes })
    }

    pub fn sector_size(&self) -> u32 {
        self.sector
    }

    /// The whole disk's size, when the device says
    pub fn bytes(&self) -> Option<u64> {
        self.bytes
    }
}

impl SectorRead for RawDisk {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read_exact(buf)
    }
}

impl SectorWrite for RawDisk {
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<usize> {
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write(buf)
    }

    fn sync(&mut self) -> io::Result<()> {
        rw_core::volume::sync_file(&self.file)
    }
}

/// DKIOCGETBLOCKSIZE, `_IOR('d', 24, uint32_t)`, as ipodpatcher asks it, and
/// DKIOCGETBLOCKCOUNT, `_IOR('d', 25, uint64_t)`
#[cfg(target_os = "macos")]
fn geometry(file: &File) -> (Option<u32>, Option<u64>) {
    use std::os::unix::io::AsRawFd;
    const DKIOCGETBLOCKSIZE: libc::c_ulong = 0x4004_6418;
    const DKIOCGETBLOCKCOUNT: libc::c_ulong = 0x4008_6419;
    let mut size: u32 = 0;
    let mut count: u64 = 0;
    // SAFETY: each ioctl writes one integer of the type given
    let r = unsafe { libc::ioctl(file.as_raw_fd(), DKIOCGETBLOCKSIZE, &mut size as *mut u32) };
    let size = (r == 0 && size > 0).then_some(size);
    // SAFETY: as above
    let r = unsafe { libc::ioctl(file.as_raw_fd(), DKIOCGETBLOCKCOUNT, &mut count as *mut u64) };
    let bytes = size.filter(|_| r == 0 && count > 0).map(|s| count * s as u64);
    (size, bytes)
}

/// IOCTL_DISK_GET_DRIVE_GEOMETRY_EX's BytesPerSector, as ipodpatcher asks
/// it, and DiskSize
#[cfg(windows)]
fn geometry(file: &File) -> (Option<u32>, Option<u64>) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: u32 = 0x0007_00A0;
    let mut buf = [0u8; 256];
    let mut returned = 0u32;
    // SAFETY: an output buffer of the length given; no overlapped I/O
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle() as _,
            IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
            std::ptr::null(),
            0,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return (None, None);
    }
    match rw_core::discover::winparse::parse_geometry_ex(&buf[..returned as usize]) {
        Some((s, size)) => (Some(s), Some(size)),
        None => (None, None),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn geometry(_: &File) -> (Option<u32>, Option<u64>) {
    (None, None)
}
