//! File helpers: an atomic replace, and one helper run at a time.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The temporary name next to `path`: same folder, so the same volume
pub fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".rw-new");
    path.with_file_name(name)
}

/// Replaces `path` with `bytes`: writes a temporary file in the same folder,
/// flushes it to the disk, renames it over `path`, then flushes the folder.
/// Until the rename the old file is untouched; after it the new one is
/// complete. On an error the temporary file is removed and `path` is as it was.
pub fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = temp_path(path);
    let res = (|| {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        f.write_all(bytes)?;
        sync_file(&f)?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    sync_dir(path.parent().unwrap_or(Path::new(".")));
    Ok(())
}

/// Flushes a file to the disk: F_FULLFSYNC on a Mac, FlushFileBuffers on
/// Windows. Where a Mac file system refuses F_FULLFSYNC, plain fsync, as
/// SQLite does. (macOS 26's FAT driver takes F_FULLFSYNC: checked on a FAT32
/// disk image, 2026-11-15.)
pub fn sync_file(f: &File) -> io::Result<()> {
    match f.sync_all() {
        Ok(()) => Ok(()),
        #[cfg(target_os = "macos")]
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::ENOTTY | libc::EINVAL)
            ) =>
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: a valid descriptor; fsync has no memory effects
            if unsafe { libc::fsync(f.as_raw_fd()) } == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        Err(e) => Err(e),
    }
}

/// On a FAT volume a Mac keeps a file's extended attributes in a `._<name>`
/// file beside it. macOS gives every file a process writes a
/// `com.apple.provenance` attribute that can't be removed, so writing the log
/// leaves `._.scrobbler.log` at the iPod's root. This removes it, as the
/// firmware's installer removes `._*` files; the log itself is unaffected.
pub fn remove_apple_double(path: &Path) {
    #[cfg(target_os = "macos")]
    if let Some(name) = path.file_name() {
        let mut dot = std::ffi::OsString::from("._");
        dot.push(name);
        let _ = fs::remove_file(path.with_file_name(dot));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

/// Makes the rename itself durable where the system allows it. FAT volumes
/// on a Mac may refuse; the rename has still happened.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// An exclusive hold on the data folder for one run: a second run (the
/// background agent and the CLI at once) waits for nothing and stops.
/// Released when dropped, and by the system when the process ends.
pub struct RunLock {
    _file: File,
}

impl RunLock {
    pub fn acquire(dir: &Path) -> io::Result<RunLock> {
        fs::create_dir_all(dir)?;
        let path = dir.join("lock");
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
            // SAFETY: a valid descriptor; flock has no memory effects
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(busy());
            }
            Ok(RunLock { _file: f })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // No sharing: a second open fails while this handle lives
            match OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(&path) {
                Ok(f) => Ok(RunLock { _file: f }),
                Err(e) if e.raw_os_error() == Some(32) => Err(busy()), // ERROR_SHARING_VIOLATION
                Err(e) => Err(e),
            }
        }
    }
}

/// What a run refused for a held lock says; a send that finds it is busy,
/// not failed (rw-lastfm-agent's send_one)
pub const BUSY: &str = "another Last.fm run is in progress";

fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, BUSY)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rw-lastfm-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn replace_writes_whole_file_and_leaves_no_temp() {
        let d = scratch("replace");
        let p = d.join("f.log");
        fs::write(&p, b"old contents that are longer").unwrap();
        replace_file(&p, b"new").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"new");
        assert!(!temp_path(&p).exists());
    }

    #[test]
    fn a_failed_replace_leaves_the_old_file() {
        let d = scratch("replace-fail");
        let p = d.join("f.log");
        fs::write(&p, b"old").unwrap();
        // The temporary name is taken by a folder: the write fails before the rename
        fs::create_dir(temp_path(&p)).unwrap();
        assert!(replace_file(&p, b"new").is_err());
        assert_eq!(fs::read(&p).unwrap(), b"old");
    }

    #[test]
    fn sync_file_flushes_a_normal_file() {
        let d = scratch("sync");
        let f = File::create(d.join("f")).unwrap();
        sync_file(&f).unwrap();
    }

    /// Run against a mounted FAT32 image (review 1, L4):
    /// `RW_LASTFM_FAT_DIR=<mount point> cargo test -p rw-lastfm -- --ignored --test-threads=1 fat`
    #[test]
    #[ignore]
    fn fat_volume_replace_and_flush() {
        let dir = PathBuf::from(std::env::var("RW_LASTFM_FAT_DIR").expect("RW_LASTFM_FAT_DIR"));
        let p = dir.join(".scrobbler.log");
        fs::write(&p, b"#AUDIOSCROBBLER/1.1\nA\tB\tC\t1\t100\tL\t1\t\n").unwrap();
        remove_apple_double(&p);
        replace_file(&p, b"").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"");
        assert!(!temp_path(&p).exists());
        remove_apple_double(&p);
        let names: Vec<String> =
            fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(!names.iter().any(|n| n.starts_with("._")), "{names:?}");
        // F_FULLFSYNC itself, without the fallback
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::io::AsRawFd;
            let f = File::open(&p).unwrap();
            assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_FULLFSYNC) }, 0, "{}", io::Error::last_os_error());
        }
    }

    #[test]
    fn one_run_at_a_time() {
        let d = scratch("lock");
        let a = RunLock::acquire(&d).unwrap();
        let e = RunLock::acquire(&d).err().expect("second lock refused");
        assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
        drop(a);
        RunLock::acquire(&d).unwrap();
    }
}
