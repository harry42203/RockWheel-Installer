//! Ejecting the iPod at the end (plan §7.5).
//!
//! - Mac: `diskutil eject diskN`, the whole disk. When something holds it,
//!   diskutil names the process ("dissented by PID n (path)"): the window says
//!   which app to close.
//! - Windows: `CM_Request_Device_EjectW` on the iPod's USB device, as Safely
//!   Remove Hardware does; a refusal names the holder in its veto.
//!
//! Never run by the tests: they check the parsing only.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EjectOutcome {
    Ejected,
    /// Something holds the disk: its name when the system said
    Busy { by: Option<String> },
    Failed { detail: String },
}

/// The app a dissenter's path belongs to: `Finder` from
/// `/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder`
pub fn app_name(path: &str) -> String {
    if let Some(i) = path.find(".app/") {
        let head = &path[..i];
        return head.rsplit('/').next().unwrap_or(head).to_string();
    }
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string()
}

/// diskutil's "… PID 389 (/path/to/app) …"
pub fn dissenter(text: &str) -> Option<String> {
    let at = text.find("PID ")?;
    let rest = &text[at..];
    let open = rest.find('(')?;
    let close = rest[open..].find(')')? + open;
    let path = rest[open + 1..close].trim();
    (!path.is_empty()).then(|| app_name(path))
}

#[cfg(target_os = "macos")]
pub fn eject(disk: &str) -> EjectOutcome {
    use crate::inspect::{parse_disk, Platform};
    if parse_disk(disk, Platform::Mac).is_err() {
        return EjectOutcome::Failed { detail: format!("not a disk number: {disk}") };
    }
    let out = match std::process::Command::new("/usr/sbin/diskutil").args(["eject", disk]).output() {
        Ok(o) => o,
        Err(e) => return EjectOutcome::Failed { detail: format!("diskutil: {e}") },
    };
    if out.status.success() {
        return EjectOutcome::Ejected;
    }
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    match dissenter(&text) {
        Some(by) => EjectOutcome::Busy { by: Some(by) },
        None if text.contains("dissent") || text.contains("in use") => EjectOutcome::Busy { by: None },
        None => EjectOutcome::Failed { detail: text.trim().to_string() },
    }
}

#[cfg(windows)]
pub fn eject(disk: &str) -> EjectOutcome {
    use crate::inspect::{parse_disk, Platform};
    match parse_disk(disk, Platform::Windows) {
        Ok(d) => windows::eject(d.number),
        Err(_) => EjectOutcome::Failed { detail: format!("not a disk number: {disk}") },
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn eject(_: &str) -> EjectOutcome {
    EjectOutcome::Failed { detail: "only macOS and Windows are supported".into() }
}

#[cfg(windows)]
mod windows {
    use super::EjectOutcome;
    use crate::discover::winparse::parse_device_number;
    use std::ptr::{null, null_mut};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Parent, CM_Request_Device_EjectW, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
        SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW, CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
        SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const GUID_DEVINTERFACE_DISK: GUID = GUID::from_u128(0x53f56307_b6bf_11d0_94f2_00a0c91efb8b);
    const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
    const PNP_VETO_TYPE_UNKNOWN: i32 = 0;
    const MAX_PATH: usize = 260;
    /// A refused eject is asked again a few times: a volume often lets go
    /// a moment after the copy's last flush
    const TRIES: u32 = 3;

    /// The disk number of a device interface path, asked with no access rights
    fn number_of(path: *const u16) -> Option<u32> {
        // SAFETY: a NUL-terminated path from SetupAPI; no security attributes
        let h = unsafe { CreateFileW(path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return None;
        }
        let mut buf = [0u8; 12];
        let mut got = 0u32;
        // SAFETY: an output buffer of the length given; no overlapped I/O
        let ok = unsafe {
            DeviceIoControl(
                h,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                null(),
                0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut got,
                null_mut(),
            )
        };
        // SAFETY: the handle CreateFileW gave
        unsafe { CloseHandle(h) };
        if ok == 0 {
            return None;
        }
        parse_device_number(&buf[..got as usize])
    }

    /// The device node of `PhysicalDrive<number>`
    fn disk_devinst(number: u32) -> Option<u32> {
        // SAFETY: the interface class GUID; no enumerator or window
        let set = unsafe { SetupDiGetClassDevsW(&GUID_DEVINTERFACE_DISK, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) };
        if set == -1 {
            return None;
        }
        let mut found = None;
        for i in 0..64 {
            // SAFETY: zeroed is the documented empty state, with cbSize set
            let mut iface: SP_DEVICE_INTERFACE_DATA = unsafe { std::mem::zeroed() };
            iface.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            // SAFETY: a live set and an output struct
            if unsafe { SetupDiEnumDeviceInterfaces(set, null(), &GUID_DEVINTERFACE_DISK, i, &mut iface) } == 0 {
                break;
            }
            let mut need = 0u32;
            // SAFETY: asking the size only
            unsafe { SetupDiGetDeviceInterfaceDetailW(set, &iface, null_mut(), 0, &mut need, null_mut()) };
            if !(8..=4096).contains(&need) {
                continue;
            }
            // u32s: aligned for the struct
            let mut buf = vec![0u32; (need as usize).div_ceil(4)];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            // SAFETY: the buffer is at least `need` bytes and aligned
            unsafe { (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 };
            // SAFETY: zeroed is the documented empty state, with cbSize set
            let mut info: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            // SAFETY: buffers of the sizes stated
            let ok = unsafe { SetupDiGetDeviceInterfaceDetailW(set, &iface, detail, need, null_mut(), &mut info) };
            if ok == 0 {
                continue;
            }
            // SAFETY: DevicePath is NUL-terminated inside the buffer
            let path = unsafe { std::ptr::addr_of!((*detail).DevicePath) as *const u16 };
            if number_of(path) == Some(number) {
                found = Some(info.DevInst);
                break;
            }
        }
        // SAFETY: the set SetupDiGetClassDevsW gave
        unsafe { SetupDiDestroyDeviceInfoList(set) };
        found
    }

    pub fn eject(number: u32) -> EjectOutcome {
        let Some(disk) = disk_devinst(number) else {
            return EjectOutcome::Failed { detail: format!("PhysicalDrive{number} isn't there") };
        };
        let mut parent = 0u32;
        // SAFETY: an output u32
        if unsafe { CM_Get_Parent(&mut parent, disk, 0) } != CR_SUCCESS {
            return EjectOutcome::Failed { detail: "no USB device above the disk".into() };
        }
        let mut last = EjectOutcome::Busy { by: None };
        for _ in 0..TRIES {
            let mut veto = PNP_VETO_TYPE_UNKNOWN;
            let mut name = [0u16; MAX_PATH];
            // SAFETY: an output veto type and a name buffer of MAX_PATH
            let r = unsafe { CM_Request_Device_EjectW(parent, &mut veto, name.as_mut_ptr(), MAX_PATH as u32, 0) };
            if r == CR_SUCCESS && veto == PNP_VETO_TYPE_UNKNOWN {
                return EjectOutcome::Ejected;
            }
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            let by = String::from_utf16_lossy(&name[..end]);
            last = EjectOutcome::Busy { by: (!by.is_empty()).then_some(by) };
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dissenters() {
        // the shapes of diskutil's messages, written by hand
        let finder = "Unmount of disk4 failed: at least one volume could not be unmounted\n\
                      Unmount was refused due to a dissenter with PID 389 \
                      (/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder)";
        assert_eq!(dissenter(finder).as_deref(), Some("Finder"));
        let music = "Disk disk4 failed to eject: dissented by PID 1234 (/System/Applications/Music.app/Contents/MacOS/Music)";
        assert_eq!(dissenter(music).as_deref(), Some("Music"));
        let tool = "dissented by PID 77 (/usr/libexec/mds_stores)";
        assert_eq!(dissenter(tool).as_deref(), Some("mds_stores"));
        assert_eq!(dissenter("Disk disk4 failed to eject"), None);
        assert_eq!(dissenter("PID 5 ()"), None);
    }
}
