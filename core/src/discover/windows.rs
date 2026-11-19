//! Windows: iPod disks and their volumes without administrator rights.
//!
//! - Each `\\.\PhysicalDriveN` is opened with no access rights, which any user
//!   may do, and asked IOCTL_STORAGE_QUERY_PROPERTY for its vendor and product
//!   (install.ps1 matches "iPod" in Win32_DiskDrive's Model, which is the two).
//! - Each drive letter is opened the same way and asked
//!   IOCTL_STORAGE_GET_DEVICE_NUMBER, which gives its disk's number.
//! - The volume's file system and free space come from GetVolumeInformationW
//!   and GetDiskFreeSpaceExW.
//!
//! Windows doesn't mount HFS+, so a Mac-formatted iPod is a disk with no
//! volume here. IOCTL_DISK_GET_DRIVE_LAYOUT_EX, also asked with no access
//! rights, tells it from a winpod without a drive letter: Windows reads no
//! partition table on it (`winparse::windows_format`). If Windows refuses that
//! question, the disk is "no volume", and the helper's `inspect` tells which.

use super::winparse::{parse_device_descriptor, parse_device_number, parse_geometry_ex, parse_layout_style, windows_format};
use crate::state::{DiskFormat, IpodDisk};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: u32 = 0x0007_00A0;
/// CTL_CODE(IOCTL_DISK_BASE, 0x14, METHOD_BUFFERED, FILE_ANY_ACCESS)
const IOCTL_DISK_GET_DRIVE_LAYOUT_EX: u32 = 0x0007_0050;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
/// Disks looked at: PhysicalDrive0 to 31
const MAX_DISKS: u32 = 32;

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// A handle with no access rights, closed when dropped
struct Device(HANDLE);

impl Device {
    fn open(path: &str) -> Option<Device> {
        let w = wide(path);
        // SAFETY: a NUL-terminated path; no security attributes, no template
        let h = unsafe {
            CreateFileW(
                w.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        (h != INVALID_HANDLE_VALUE && !h.is_null()).then_some(Device(h))
    }

    fn ioctl(&self, code: u32, input: &[u8], out: &mut [u8]) -> Option<usize> {
        let mut returned = 0u32;
        // SAFETY: both buffers are valid for their lengths; no overlapped I/O
        let ok = unsafe {
            DeviceIoControl(
                self.0,
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                out.as_mut_ptr().cast(),
                out.len() as u32,
                &mut returned,
                null_mut(),
            )
        };
        (ok != 0).then_some(returned as usize)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: a handle CreateFileW gave and nothing else closes
        unsafe { CloseHandle(self.0) };
    }
}

struct Found {
    number: u32,
    size: Option<u64>,
    /// PartitionStyle, when Windows answers
    layout: Option<u32>,
}

fn ipod_disks() -> Vec<Found> {
    let mut found = Vec::new();
    for n in 0..MAX_DISKS {
        let Some(dev) = Device::open(&format!(r"\\.\PhysicalDrive{n}")) else { continue };
        // STORAGE_PROPERTY_QUERY { StorageDeviceProperty, PropertyStandardQuery }
        let query = [0u8; 12];
        let mut buf = vec![0u8; 1024];
        let Some(len) = dev.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &query, &mut buf) else { continue };
        let Some(desc) = parse_device_descriptor(&buf[..len]) else { continue };
        if !desc.is_ipod() {
            continue;
        }
        let mut geo = [0u8; 256];
        let size = dev
            .ioctl(IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut geo)
            .and_then(|l| parse_geometry_ex(&geo[..l]))
            .map(|(_, size)| size);
        // 128 entries of 144 bytes after the 48-byte header: more than any iPod has
        let mut lay = vec![0u8; 48 + 128 * 144];
        let layout = dev
            .ioctl(IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], &mut lay)
            .and_then(|l| parse_layout_style(&lay[..l]));
        found.push(Found { number: n, size, layout });
    }
    found
}

struct Volume {
    root: String,
    disk: u32,
    fs: String,
    label: String,
    serial: Option<u32>,
}

fn volumes() -> Vec<Volume> {
    let mut out = Vec::new();
    // SAFETY: no arguments
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{letter}:\\");
        let wroot = wide(&root);
        // SAFETY: a NUL-terminated path
        let kind = unsafe { GetDriveTypeW(wroot.as_ptr()) };
        if kind != DRIVE_REMOVABLE && kind != DRIVE_FIXED {
            continue;
        }
        let Some(dev) = Device::open(&format!(r"\\.\{letter}:")) else { continue };
        let mut num = [0u8; 12];
        let Some(disk) = dev
            .ioctl(IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], &mut num)
            .and_then(|l| parse_device_number(&num[..l]))
        else {
            continue;
        };
        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        let mut serial = 0u32;
        // SAFETY: buffers of the lengths given; the other outputs aren't wanted
        let ok = unsafe {
            GetVolumeInformationW(
                wroot.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                &mut serial,
                null_mut(),
                null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        let text = |b: &[u16]| {
            let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            String::from_utf16_lossy(&b[..end])
        };
        let (label, fs) = if ok != 0 { (text(&label), text(&fs)) } else { (String::new(), String::new()) };
        out.push(Volume { root, disk, fs, label, serial: (ok != 0).then_some(serial) });
    }
    out
}

pub fn free_bytes(mount: &Path) -> Option<u64> {
    let w = wide(&mount.to_string_lossy());
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path and one output; the others may be null
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, null_mut(), null_mut()) };
    (ok != 0).then_some(free)
}

pub fn find_ipods() -> Result<Vec<IpodDisk>, String> {
    let disks = ipod_disks();
    if disks.is_empty() {
        return Ok(Vec::new());
    }
    let vols = volumes();
    Ok(disks
        .into_iter()
        .map(|d| {
            let mine: Vec<&Volume> = vols.iter().filter(|v| v.disk == d.number).collect();
            let systems: Vec<&str> = mine.iter().map(|v| v.fs.as_str()).collect();
            let format = windows_format(&systems, d.layout);
            let vol = match format {
                DiskFormat::Fat32 => mine.iter().find(|v| v.fs.eq_ignore_ascii_case("FAT32")).copied(),
                _ => mine.first().copied(),
            };
            let mount = vol.map(|v| PathBuf::from(&v.root));
            IpodDisk {
                disk: format!("PhysicalDrive{}", d.number),
                format,
                volume_name: vol.map(|v| v.label.clone()).filter(|l| !l.is_empty()),
                free_bytes: mount.as_deref().and_then(free_bytes),
                volume_serial: vol.and_then(|v| v.serial),
                mount_point: mount,
                partition: None,
                disk_bytes: d.size,
                usb_product: crate::eject::windows::usb_product(d.number),
            }
        })
        .collect())
}
