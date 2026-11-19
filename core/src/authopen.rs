//! macOS: the iPod's whole disk opened through Apple's `/usr/libexec/authopen`
//! (plan §3.2, the owner's decision after stage 0). The app asks for the right
//! to open one device, `sys.openfile.readonly./dev/rdiskN`, with the system's
//! password dialog; authopen opens it as root and hands the open descriptor
//! back over a socket (`-stdoutpipe`, SCM_RIGHTS). Nothing runs as root
//! beyond authopen itself, and the app reads the partition table and image
//! directory with [`crate::fwpart`] in its own process.
//!
//! The same as Raspberry Pi Imager does: AuthorizationCreate with the right
//! and a prompt, its external form on authopen's stdin (`-extauth`), so that
//! the dialog names this app and a Cancel is told apart from a failure.
//!
//! If macOS's privacy control refuses the device (EPERM, as stage 0 saw for
//! the root helper), the window asks for Full Disk Access instead.
//!
//! A first install opens the disk a second time, read-write, with the same
//! authorization ([`Session`]), for the bootloader's write (crate::bootwrite)
//! after the disk's volumes are unmounted.

use crate::diskinfo::{self, DiskInfo, InfoError};
use crate::fwpart::SectorRead;
use crate::inspect::{parse_disk, Platform};
use security_framework::authorization::{Authorization, AuthorizationItemSetBuilder, Flags};
use serde::Serialize;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::process::{Command, Stdio};

const AUTHOPEN: &str = "/usr/libexec/authopen";
/// errAuthorizationCanceled
const CANCELED: i32 = -60006;
/// errAuthorizationDenied: a wrong password three times, or no admin user
const DENIED: i32 = -60005;
/// DKIOCGETBLOCKSIZE, `_IOR('d', 24, uint32_t)`
const DKIOCGETBLOCKSIZE: libc::c_ulong = 0x4004_6418;
/// DKIOCGETBLOCKCOUNT, `_IOR('d', 25, uint64_t)`
const DKIOCGETBLOCKCOUNT: libc::c_ulong = 0x4008_6419;
/// How long authopen gets to hand the descriptor over, once the password is in
const HANDOVER_SECONDS: libc::time_t = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// The app could open it itself (its user may read disks)
    Direct,
    Authopen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpenError {
    /// Not a disk number
    BadDisk,
    /// The password dialog was cancelled
    Cancelled,
    /// macOS's privacy control refused the device: Full Disk Access is needed
    Denied { detail: String },
    /// The password was refused, or the user isn't an administrator
    NotAllowed,
    Failed { detail: String },
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::BadDisk => f.write_str("not a disk number"),
            OpenError::Cancelled => f.write_str("cancelled"),
            OpenError::Denied { detail } => write!(f, "macOS refused access to the disk: {detail}"),
            OpenError::NotAllowed => f.write_str("the password wasn't accepted"),
            OpenError::Failed { detail } => write!(f, "{detail}"),
        }
    }
}

/// An open whole disk
pub struct Opened {
    pub fd: OwnedFd,
    pub via: Via,
    pub sector: u32,
    pub bytes: Option<u64>,
    /// The drive refused its cache flush (DKIOCSYNCHRONIZECACHE) at least
    /// once: a detail for the report, since the read-back decides
    pub flush_note: Option<String>,
}

impl SectorRead for Opened {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            // SAFETY: a valid descriptor; the pointer and length are of `buf`'s tail
            let n = unsafe {
                libc::pread(
                    self.fd.as_raw_fd(),
                    buf[done..].as_mut_ptr().cast(),
                    buf.len() - done,
                    (offset + done as u64) as libc::off_t,
                )
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "past the end of the disk"));
            }
            done += n as usize;
        }
        Ok(())
    }
}

fn ioctl_u32(fd: RawFd, req: libc::c_ulong) -> Option<u32> {
    let mut v: u32 = 0;
    // SAFETY: the request writes one u32
    (unsafe { libc::ioctl(fd, req, &mut v as *mut u32) } == 0).then_some(v)
}

fn ioctl_u64(fd: RawFd, req: libc::c_ulong) -> Option<u64> {
    let mut v: u64 = 0;
    // SAFETY: the request writes one u64
    (unsafe { libc::ioctl(fd, req, &mut v as *mut u64) } == 0).then_some(v)
}

fn describe(fd: OwnedFd, via: Via) -> Result<Opened, OpenError> {
    // SAFETY: a zeroed stat for fstat to fill
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor and stat
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 || (st.st_mode & libc::S_IFMT) != libc::S_IFCHR {
        return Err(OpenError::Failed { detail: "what was opened isn't a raw disk".into() });
    }
    let sector = ioctl_u32(fd.as_raw_fd(), DKIOCGETBLOCKSIZE).filter(|&s| s > 0).unwrap_or(512);
    let bytes = ioctl_u64(fd.as_raw_fd(), DKIOCGETBLOCKCOUNT).map(|n| n * sector as u64);
    Ok(Opened { fd, via, sector, bytes, flush_note: None })
}

/// The password asked once for a disk, and the descriptors opened with it.
/// A session for a first install asks for both rights at once,
/// `sys.openfile.readonly.` and `sys.openfile.readwrite./dev/rdiskN`, so that
/// the check and the bootloader's write take one password.
pub struct Session {
    path: String,
    write: bool,
    auth: Option<Authorization>,
    /// The app's own read-only descriptor, when its user may read disks
    direct: Option<OwnedFd>,
    privacy_refused: bool,
}

impl Session {
    /// Asks for the right(s) to `/dev/rdiskN`, the disk named by its number
    /// only. The dialog shows here.
    pub fn begin(disk: &str, write: bool, prompt: &str) -> Result<Session, OpenError> {
        let d = parse_disk(disk, Platform::Mac).map_err(|_| OpenError::BadDisk)?;
        let path = format!("/dev/rdisk{}", d.number);

        // First the app itself: it fails for an ordinary user (the device is
        // root's), but how it fails says whether macOS's privacy control is
        // in the way (EPERM) or only the file's owner (EACCES), and the
        // attempt lets macOS ask for the volume permission in the app's name.
        let (direct, privacy_refused) = match std::fs::File::open(&path) {
            Ok(f) => (Some(OwnedFd::from(f)), false),
            Err(e) => (None, e.raw_os_error() == Some(libc::EPERM)),
        };
        if direct.is_some() && !write {
            return Ok(Session { path, write, auth: None, direct, privacy_refused });
        }

        let mut rights = AuthorizationItemSetBuilder::new()
            .add_right(format!("sys.openfile.readonly.{path}").as_bytes())
            .map_err(|e| OpenError::Failed { detail: e.to_string() })?;
        if write {
            rights = rights
                .add_right(format!("sys.openfile.readwrite.{path}").as_bytes())
                .map_err(|e| OpenError::Failed { detail: e.to_string() })?;
        }
        let env = AuthorizationItemSetBuilder::new()
            .add_string("prompt", prompt)
            .map_err(|e| OpenError::Failed { detail: e.to_string() })?
            .build();
        let auth = Authorization::new(
            Some(rights.build()),
            Some(env),
            Flags::INTERACTION_ALLOWED | Flags::EXTEND_RIGHTS | Flags::PREAUTHORIZE,
        )
        .map_err(|e| match e.code() {
            CANCELED => OpenError::Cancelled,
            DENIED => OpenError::NotAllowed,
            c => OpenError::Failed { detail: format!("authorization failed ({c})") },
        })?;
        Ok(Session { path, write, auth: Some(auth), direct, privacy_refused })
    }

    pub fn can_write(&self) -> bool {
        self.write && self.auth.is_some()
    }

    /// A descriptor: read-only, or read-write for a session that asked for
    /// it. For read-write, the disk's volumes must be unmounted first.
    pub fn open(&mut self, write: bool) -> Result<Opened, OpenError> {
        if !write {
            if let Some(fd) = &self.direct {
                let fd = fd.try_clone().map_err(|e| OpenError::Failed { detail: e.to_string() })?;
                return describe(fd, Via::Direct);
            }
        } else if !self.can_write() {
            return Err(OpenError::Failed { detail: "this session didn't ask to write".into() });
        }
        let auth = self.auth.as_ref().ok_or(OpenError::Failed { detail: "no authorization".into() })?;
        let ext = auth.make_external_form().map_err(|e| OpenError::Failed { detail: e.to_string() })?;
        let ext_bytes: [u8; 32] = ext.bytes.map(|c| c as u8);
        let flags = if write { libc::O_RDWR } else { libc::O_RDONLY };
        match run_authopen(&self.path, flags, &ext_bytes) {
            Ok(fd) => describe(fd, Via::Authopen),
            Err(detail) => Err(classify(detail, self.privacy_refused)),
        }
    }
}

/// authopen's own words decide: "Operation not permitted" is macOS's privacy
/// control. The app's own probe only adds a hint; EBUSY (a volume mounted
/// again), EIO and the rest are failures as they are.
pub fn classify(detail: String, app_probe_refused: bool) -> OpenError {
    if detail.to_ascii_lowercase().contains("not permitted") {
        OpenError::Denied { detail }
    } else if app_probe_refused {
        OpenError::Failed { detail: format!("{detail} (the app itself was refused too)") }
    } else {
        OpenError::Failed { detail }
    }
}

impl Drop for Session {
    /// The rights go with the session, not left shared for minutes
    fn drop(&mut self) {
        if let Some(a) = self.auth.take() {
            a.destroy_rights();
        }
    }
}

/// `/dev/rdiskN` in one go: a session for one descriptor
pub fn open(disk: &str, write: bool, prompt: &str) -> Result<Opened, OpenError> {
    Session::begin(disk, write, prompt)?.open(write)
}

/// DKIOCSYNCHRONIZECACHE, `_IO('d', 22)`: the drive's own cache to the medium
const DKIOCSYNCHRONIZECACHE: libc::c_ulong = 0x2000_6416;

/// The errors that mean "this drive has no such command": ENOTTY, ENOTSUP,
/// EOPNOTSUPP, EINVAL, ENODEV. Which one macOS gives for a refused SCSI
/// SYNCHRONIZE CACHE is for the device runs to show; only the report's
/// wording depends on it.
pub fn sync_unsupported(errno: Option<i32>) -> bool {
    matches!(errno, Some(libc::ENOTTY | libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL | libc::ENODEV))
}

impl crate::bootwrite::SectorWrite for Opened {
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<usize> {
        loop {
            // SAFETY: a valid descriptor; the pointer and length are `buf`'s
            let n = unsafe { libc::pwrite(self.fd.as_raw_fd(), buf.as_ptr().cast(), buf.len(), offset as libc::off_t) };
            if n >= 0 {
                return Ok(n as usize);
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    /// fsync, whose failure stands; then the drive's own cache. A refused
    /// cache flush is only a detail (`flush_note`): RockWheel's own USB mode
    /// refuses SYNCHRONIZE CACHE as unknown, ipodpatcher never flushes, and
    /// the read-back after each write is the real check.
    fn sync(&mut self) -> io::Result<()> {
        // SAFETY: a valid descriptor
        if unsafe { libc::fsync(self.fd.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the request takes no argument
        if unsafe { libc::ioctl(self.fd.as_raw_fd(), DKIOCSYNCHRONIZECACHE) } != 0 {
            let e = io::Error::last_os_error();
            let what = if sync_unsupported(e.raw_os_error()) { "has no cache flush" } else { "refused its cache flush" };
            self.flush_note = Some(format!("the drive {what}: {e}"));
        }
        Ok(())
    }
}

fn cloexec(fd: RawFd) {
    // SAFETY: a valid descriptor; F_SETFD takes an int
    unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
}

/// Starts authopen with the external form on stdin and a socket for stdout,
/// and takes the one descriptor it sends. Errors are authopen's own words.
fn run_authopen(path: &str, flags: i32, ext: &[u8; 32]) -> Result<OwnedFd, String> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: an array of two descriptors for socketpair to fill
    if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) } != 0 {
        return Err(format!("socketpair: {}", io::Error::last_os_error()));
    }
    // SAFETY: socketpair just made both, and nothing else owns them
    let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    cloexec(ours.as_raw_fd());
    let tv = libc::timeval { tv_sec: HANDOVER_SECONDS, tv_usec: 0 };
    // SAFETY: a valid socket and a timeval of the size given
    unsafe {
        libc::setsockopt(
            ours.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&tv as *const libc::timeval).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    let (stdin_r, mut stdin_w) = io::pipe().map_err(|e| format!("pipe: {e}"))?;
    let mut child = Command::new(AUTHOPEN)
        .args(["-stdoutpipe", "-extauth", "-o", &flags.to_string(), path])
        .stdin(Stdio::from(stdin_r))
        .stdout(Stdio::from(theirs))
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't start authopen: {e}"))?;
    // authopen reads the form, then sees the end of its input
    let wrote = stdin_w.write_all(ext);
    drop(stdin_w);

    let got = if wrote.is_ok() { receive_fd(ours.as_raw_fd()) } else { Err("couldn't hand authopen the authorization".into()) };
    if got.is_err() {
        // our own child, by its handle; it may have ended already
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.by_ref().take(16 * 1024).read_to_string(&mut err);
    }
    let err = err.trim().to_string();
    match got {
        Ok(fd) if status.success() => Ok(fd),
        Ok(_) => Err(format!("authopen ended with {status}: {err}")),
        Err(e) if err.is_empty() => Err(e),
        Err(_) => Err(err),
    }
}

/// One descriptor sent with SCM_RIGHTS, waiting at most the socket's timeout
fn receive_fd(sock: RawFd) -> Result<OwnedFd, String> {
    loop {
        let mut data = [0u8; 64];
        let mut iov = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: data.len() };
        // SAFETY: CMSG_SPACE only computes a size
        let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<libc::c_int>() as u32) } as usize;
        // u64s: aligned for a cmsghdr
        let mut control = vec![0u64; space.div_ceil(8) + 1];
        // SAFETY: a zeroed msghdr is its empty state
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = (control.len() * 8) as libc::socklen_t;
        // SAFETY: msg points at live buffers of the lengths it states
        let n = unsafe { libc::recvmsg(sock, &mut msg, 0) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if e.kind() == io::ErrorKind::WouldBlock {
                return Err("authopen didn't answer in time".into());
            }
            return Err(format!("recvmsg: {e}"));
        }
        let mut found: Option<OwnedFd> = None;
        // SAFETY: walking the control messages recvmsg filled, as CMSG_* define
        unsafe {
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<libc::c_int>();
                    let p = libc::CMSG_DATA(c) as *const libc::c_int;
                    for i in 0..count {
                        let fd = std::ptr::read_unaligned(p.add(i));
                        let owned = OwnedFd::from_raw_fd(fd);
                        // one is expected; any other is closed as it drops
                        if found.is_none() {
                            cloexec(fd);
                            found = Some(owned);
                        }
                    }
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
        }
        if let Some(fd) = found {
            return Ok(fd);
        }
        if n == 0 {
            return Err("authopen sent no descriptor".into());
        }
        // data without a descriptor: keep reading until it comes or the end
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckError {
    Open(OpenError),
    /// The disk isn't the size discovery saw: another disk got the number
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
/// the disk's size as discovery saw it, so that a disk that changed between
/// the two isn't read in its place.
pub fn inspect(disk: &str, expected: Option<u64>, prompt: &str) -> Result<(DiskInfo, Via), CheckError> {
    let mut s = Session::begin(disk, false, prompt).map_err(CheckError::Open)?;
    inspect_with(&mut s, expected).map(|(i, d)| (i, d.via))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_authopens_own_refusal_asks_for_full_disk_access() {
        assert!(matches!(classify("authopen: /dev/rdisk4: Operation not permitted".into(), false), OpenError::Denied { .. }));
        assert!(matches!(classify("open: Resource busy".into(), true), OpenError::Failed { .. }));
        assert!(matches!(classify("Input/output error".into(), false), OpenError::Failed { .. }));
    }

    #[test]
    fn a_drive_without_a_cache_command_has_nothing_to_flush() {
        for e in [libc::ENOTTY, libc::ENOTSUP, libc::EOPNOTSUPP, libc::EINVAL, libc::ENODEV] {
            assert!(sync_unsupported(Some(e)));
        }
        assert!(!sync_unsupported(Some(libc::EIO)));
        assert!(!sync_unsupported(None));
    }
}
