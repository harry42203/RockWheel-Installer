//! Linux: the disk check and, for a first install, the bootloader (plan
//! §3.3 step 4), in this process, for the window and the command line
//! alike. The same steps as a Mac's run with authopen (the app's
//! prepare.rs, `mac::run`), through rw_core::linux_disk:
//!
//! 1. the disk opened read-only (polkit's password, once for the run) and
//!    read: rw_core::diskinfo;
//! 2. a backup of this disk's whose write didn't finish (a cut cable) is
//!    settled first, by rw_core::bootwrite::recovery's decision: put back
//!    when it must be, which writes;
//! 3. the model the disk says against the files', before anything is
//!    written ([`PrepareError::WrongModel`]: the run takes that model's
//!    files and comes back);
//! 4. for a first install: the plan and the backup on this computer through
//!    the read-only descriptor, every volume of the disk unmounted, the
//!    read-write exclusive descriptor, rw_core::bootwrite's write with its
//!    identity check and read-back, the FAT32 volume mounted again.
//!
//! What is shown, and the words for each error, are the caller's. There is
//! no conversion of a Mac-formatted iPod here: the window offers it on a
//! Mac only.

use crate::bootwrite::{self, BootError, BootFile, Policy, Recovery, WriteError};
use crate::diskinfo::{self, Readiness};
use crate::linux_disk::{inspect_with, mount_disk, unmount_disk, CheckError, OpenError, Opened, Refused, Session};
use crate::model::Model;
use crate::source::Files;
use crate::state::IpodDisk;
use std::io;
use std::path::{Path, PathBuf};

/// Where the run is, for what the caller shows
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The disk is read and is the files' model
    Checked,
    /// Something is about to be written: a bootloader, or a cut write put back
    Preparing,
}

#[derive(Debug)]
pub enum PrepareError {
    /// The disk couldn't be opened: `step` is "ipod" for the check,
    /// "prepare" for a write
    Open { step: &'static str, error: OpenError },
    Check(CheckError),
    /// The disk is the other model than the files: nothing was written
    WrongModel(Model),
    /// Anything but Ready and NeedsBootloader: nothing was written
    Readiness(Readiness),
    /// The bootloader for the model: `code` is "no_bootloader_file" or
    /// "unknown_bootloader"
    BootFile { code: &'static str, detail: String },
    /// The bootloader's plan refused, before anything was written
    Plan(BootError),
    /// The backup couldn't be kept on this computer; `needed`: its bytes
    Keep { error: io::Error, needed: u64 },
    /// A volume of the disk couldn't be unmounted: nothing was written
    Unmount(Refused),
    /// The write's own failure; the backup's status is set for each
    Write(WriteError),
    /// A backup of a cut write that can't be used
    Damaged { dir: PathBuf, why: String },
    /// A backup of a cut write that couldn't be decided on (a read error):
    /// it stays pending
    Retry(String),
    /// A cut write couldn't be put back
    RestoreFailed(String),
    /// A backup's status couldn't be set
    Status(String),
    /// The FAT32 volume didn't come back after the write
    NoVolume(String),
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrepareError::Open { error, .. } => write!(f, "{error}"),
            PrepareError::Check(e) => write!(f, "{e}"),
            PrepareError::WrongModel(m) => write!(f, "the disk is an iPod {m:?}'s"),
            PrepareError::Readiness(r) => write!(f, "{r:?}"),
            PrepareError::BootFile { detail, .. } => f.write_str(detail),
            PrepareError::Plan(e) => write!(f, "{e}"),
            PrepareError::Keep { error, .. } => write!(f, "{error}"),
            PrepareError::Unmount(r) => write!(f, "{r}"),
            PrepareError::Write(e) => write!(f, "{e}"),
            PrepareError::Damaged { dir, why } => write!(f, "the backup in {} can't be used: {why}", dir.display()),
            PrepareError::Retry(d) | PrepareError::RestoreFailed(d) | PrepareError::Status(d) | PrepareError::NoVolume(d) => f.write_str(d),
        }
    }
}

/// The bootloader for the files' model: the one built into this program, or
/// else the release's file; either must be in the table for that model
pub fn boot_file(files: &Files) -> Result<BootFile, PrepareError> {
    let unknown = |e: BootError| PrepareError::BootFile { code: "unknown_bootloader", detail: e.to_string() };
    if let Some(b) = crate::bootloaders::embedded(files.model) {
        return bootwrite::known_file(b).map_err(unknown);
    }
    let missing = |detail: String| PrepareError::BootFile { code: "no_bootloader_file", detail };
    let path = files.bootloader.clone().ok_or_else(|| missing(format!("the files have no {}", files.model.bootloader_file())))?;
    let bytes = std::fs::read(&path).map_err(|e| missing(e.to_string()))?;
    bootwrite::known_file(&bytes).map_err(unknown)
}

fn settle(dir: &Path, status: &str) -> Result<(), PrepareError> {
    bootwrite::set_status(dir, status).map_err(|e| PrepareError::Status(format!("couldn't set {}'s status to {status}: {e}", dir.display())))
}

/// What `f` gave (or why the read-write descriptor wasn't opened), and
/// where the FAT32 volume is mounted again (or why it isn't)
type Written<T> = (Result<T, OpenError>, Result<PathBuf, String>);

/// Unmounts the disk's volumes, runs `f` with a read-write descriptor, and
/// mounts the FAT32 volume again whatever happened
fn with_writer<T>(s: &mut Session, f: impl FnOnce(&mut Opened) -> T) -> Result<Written<T>, PrepareError> {
    let disk = s.disk().to_string();
    unmount_disk(&disk).map_err(PrepareError::Unmount)?;
    let r = s.open(true).map(|mut w| f(&mut w));
    // the descriptor is closed: udev reads the partitions again
    let mounted = mount_disk(&disk);
    Ok((r, mounted))
}

/// Backups in `backups` whose write may not have finished, settled as
/// rw_core::bootwrite::recovery decides. True if the disk changed.
fn recover(
    s: &mut Session,
    rd: &mut Opened,
    backups: &Path,
    details: &mut Vec<(String, String)>,
    phase: &mut dyn FnMut(Phase),
) -> Result<bool, PrepareError> {
    let mut changed = false;
    for dir in bootwrite::pending(backups) {
        let Ok(plan) = bootwrite::load(&dir) else {
            settle(&dir, "stale")?;
            continue;
        };
        let bytes = rd.bytes;
        match bootwrite::recovery(rd, &plan, bytes) {
            Recovery::NotThisDisk => {}
            Recovery::Stale { why } => {
                details.push(("Recovery".into(), format!("{}: no longer applies ({why})", dir.display())));
                settle(&dir, "stale")?;
            }
            Recovery::Settle { status } => settle(&dir, &status)?,
            Recovery::Damaged { why } => return Err(PrepareError::Damaged { dir, why }),
            // a read error: nothing decided, the backup stays pending
            Recovery::Retry { why } => return Err(PrepareError::Retry(why)),
            Recovery::PutBack => {
                details.push(("Recovery".into(), format!("{} put back", dir.display())));
                phase(Phase::Preparing);
                let (r, mounted) = with_writer(s, |w| {
                    let bytes = w.bytes;
                    bootwrite::restore(w, &plan, bytes)
                })?;
                match r {
                    Ok(Ok(_)) => {
                        settle(&dir, "restored")?;
                        changed = true;
                    }
                    Ok(Err(e)) => return Err(PrepareError::RestoreFailed(e)),
                    Err(e) => return Err(PrepareError::Open { step: "prepare", error: e }),
                }
                mounted.map_err(PrepareError::NoVolume)?;
            }
        }
    }
    Ok(changed)
}

/// Checks the disk, settles an earlier cut write, and writes the
/// bootloader for a first install. True when the bootloader was written
/// now. `backups` is the folder of this program's bootloader backups (in
/// its data folder, never its cache).
pub fn check_and_prepare(
    ipod: &IpodDisk,
    files: &Files,
    backups: &Path,
    details: &mut Vec<(String, String)>,
    phase: &mut dyn FnMut(Phase),
) -> Result<bool, PrepareError> {
    let mut s = Session::begin(&ipod.disk).map_err(|e| PrepareError::Open { step: "ipod", error: e })?;
    let (mut info, mut rd) = inspect_with(&mut s, ipod.disk_bytes).map_err(PrepareError::Check)?;
    if recover(&mut s, &mut rd, backups, details, phase)? {
        drop(rd);
        (info, rd) = inspect_with(&mut s, ipod.disk_bytes).map_err(PrepareError::Check)?;
    }
    details.push(("Disk check".into(), format!("via udisks2: {:?} {:?} {:?}", info.scheme, info.model, info.bootloader)));
    details.push(("Firmware images".into(), crate::fwpart::images_text(&info.images)));
    // the files must be for the disk's model before anything is written
    if let Some(m) = info.model {
        if m != files.model {
            return Err(PrepareError::WrongModel(m));
        }
    }
    match diskinfo::readiness(&info) {
        Readiness::Ready => {
            phase(Phase::Checked);
            return Ok(false);
        }
        Readiness::NeedsBootloader => {}
        other => return Err(PrepareError::Readiness(other)),
    }
    phase(Phase::Checked);
    phase(Phase::Preparing);

    // plan and backup, through the read-only descriptor
    let boot = boot_file(files)?;
    let (sector, bytes) = (rd.sector, rd.bytes);
    let plan = bootwrite::plan(&mut rd, sector, bytes, &boot, Policy::Replaceable).map_err(PrepareError::Plan)?;
    let dir = backups.join(crate::install::stamp());
    let kept = bootwrite::keep_from_disk(&plan, &dir, &mut rd).map_err(|e| PrepareError::Keep { error: e, needed: bootwrite::room_needed(&plan) })?;
    drop(rd);
    details.push(("Backup".into(), format!("{} ({})", kept.dir().display(), kept.sha256())));

    let (r, mounted) = match with_writer(&mut s, |w| {
        let bytes = w.bytes;
        bootwrite::write(w, &plan, bytes, &kept)
    }) {
        Ok(x) => x,
        Err(e) => {
            // the disk couldn't be unmounted: nothing was written
            let _ = bootwrite::set_status(&dir, "unused");
            return Err(e);
        }
    };
    match r {
        Ok(Ok(())) => settle(&dir, "done")?,
        Ok(Err(e)) => {
            match &e {
                WriteError::NotTheSameDisk(_) | WriteError::Backup(_) => {
                    let _ = bootwrite::set_status(&dir, "unused");
                }
                WriteError::RolledBack(_) => {
                    let _ = bootwrite::set_status(&dir, "restored");
                }
                // the backup stays pending: the next run settles it
                WriteError::RestoreFailed { .. } => {}
            }
            return Err(PrepareError::Write(e));
        }
        Err(e) => {
            let _ = bootwrite::set_status(&dir, "unused");
            return Err(PrepareError::Open { step: "prepare", error: e });
        }
    }
    let at = mounted.map_err(PrepareError::NoVolume)?;
    details.push(("Mounted again".into(), at.display().to_string()));
    Ok(true)
}

#[cfg(test)]
mod tests {
    //! Through udisks2 on a loop device, as root: a disk laid out as a 5th
    //! generation Video's (512-byte sectors) or as the owner's 5.5 (2048),
    //! Apple's firmware with no bootloader, checked, then the bootloader
    //! written and read back through the O_DIRECT descriptors, then checked
    //! again. Nothing is mounted (the FAT32 boot sector is all the music
    //! partition has).
    //!
    //! `sudo -E cargo test -p rw-core --lib linux_prepare -- --ignored --test-threads 1`
    //! (udisks2 running; the kernel's partitions of a loop device are added
    //! with partx, as udev doesn't on every system).
    use super::*;
    use crate::bootwrite::testimg::{build, Layout};
    use crate::linux_disk::inspect;
    use std::process::Command;

    struct Loop {
        dev: String,
        image: PathBuf,
    }

    impl Loop {
        fn attach(data: &[u8], sector: u32) -> Loop {
            let image = std::env::temp_dir().join(format!("rw-loop-{}-{sector}.img", std::process::id()));
            // room after the FAT32 boot sector, as a disk has
            let mut d = data.to_vec();
            d.resize(d.len() + (8 << 20), 0);
            std::fs::write(&image, &d).unwrap();
            let out = Command::new("losetup")
                .args(["--find", "--show", "--partscan", "--sector-size", &sector.to_string()])
                .arg(&image)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let dev = String::from_utf8(out.stdout).unwrap().trim().to_string();
            let l = Loop { dev, image };
            l.partitions();
            l
        }

        fn name(&self) -> &str {
            self.dev.strip_prefix("/dev/").unwrap()
        }

        fn partitions(&self) {
            let _ = Command::new("partx").args(["--add", &self.dev]).output();
            let _ = Command::new("udevadm").args(["settle"]).status();
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }

    impl Drop for Loop {
        fn drop(&mut self) {
            let _ = Command::new("losetup").args(["--detach", &self.dev]).status();
            let _ = std::fs::remove_file(&self.image);
        }
    }

    /// The photo's files, with the test table's bootloader to write (seed
    /// 402) as the release's file, unless one is built in
    fn files_for(model: Model, dir: &Path) -> Files {
        use crate::bootwrite::testimg::{bootloader, ipod_file_for};
        let boot = dir.join("bootloader-ipodcolor.ipod");
        std::fs::write(&boot, ipod_file_for(Model::Photo, &bootloader(56_488, 402))).unwrap();
        Files {
            model,
            firmware: PathBuf::new(),
            firmware_sha256: String::new(),
            games: None,
            bootloader: Some(boot),
            version: None,
            tag: None,
        }
    }

    fn first_install_on(layout: Layout) {
        let sector = layout.sector;
        let l = Loop::attach(&build(&layout, None, 7), sector);
        let ipod = IpodDisk {
            disk: l.name().to_string(),
            format: crate::state::DiskFormat::Fat32,
            volume_name: None,
            mount_point: None,
            partition: None,
            volume_serial: None,
            disk_bytes: None,
            free_bytes: None,
            usb_product: None,
        };
        let info = inspect(&ipod.disk, None).unwrap();
        assert_eq!(info.sector_size, sector);
        assert_eq!(diskinfo::readiness(&info), Readiness::NeedsBootloader);

        let root = std::env::temp_dir().join(format!("rw-prepare-{}-{sector}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let backups = root.join("bootloader-backups");
        std::fs::create_dir_all(&root).unwrap();
        let files = files_for(Model::Photo, &root);
        let mut details = Vec::new();
        let mut phases = Vec::new();
        let r = check_and_prepare(&ipod, &files, &backups, &mut details, &mut |p| phases.push(p));
        // nothing to mount here: the write is done and checked, and the
        // FAT32 boot sector alone is no volume udisks2 can mount
        match r {
            Err(PrepareError::NoVolume(_)) => {}
            other => panic!("{other:?} {details:?}"),
        }
        assert_eq!(phases, [Phase::Checked, Phase::Preparing]);
        let dirs: Vec<_> = std::fs::read_dir(&backups).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(dirs.len(), 1);
        assert_eq!(std::fs::read_to_string(dirs[0].join("status")).unwrap(), "done");
        assert!(bootwrite::pending(&backups).is_empty());

        // the kernel read the partitions again when the writer closed
        l.partitions();
        let info = inspect(&ipod.disk, None).unwrap();
        assert_eq!(diskinfo::readiness(&info), Readiness::Ready, "{:?}", info.bootloader);
        // what is on the iPod's disk now, read from the image file itself:
        // the O_DIRECT writes reached it
        let on_disk = std::fs::read(&l.image).unwrap();
        let fw = crate::fwpart::read_layout(&mut &on_disk[..], sector).unwrap();
        assert!(fw.osos().entry_offset != 0, "no bootloader in the image file");
        // and again: ready, nothing written
        let mut phases = Vec::new();
        let r = check_and_prepare(&ipod, &files, &backups, &mut details, &mut |p| phases.push(p));
        assert!(matches!(r, Ok(false)), "{r:?}");
        assert_eq!(phases, [Phase::Checked]);
        // files for the other model: refused before anything
        let r = check_and_prepare(&ipod, &files_for(Model::Video, &root), &backups, &mut details, &mut |_| {});
        assert!(matches!(r, Err(PrepareError::WrongModel(Model::Photo))), "{r:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    #[ignore = "needs root, udisks2 and loop devices"]
    fn a_first_install_through_udisks_512() {
        first_install_on(Layout::photo_stock());
    }

    /// 2048-byte sectors, as the 5.5th generation's: the photo's images
    /// where the owner's Video has OSOS (0x4800), AUPD on the next sector
    #[test]
    #[ignore = "needs root, udisks2 and loop devices"]
    fn a_first_install_through_udisks_2048() {
        let mut l = Layout::photo(0x4cbff8, 0, 0x4d0800);
        l.sector = 2048;
        l.fw_sectors = 4096;
        l.images[0].dev_offset = 0x4800;
        first_install_on(l);
    }

    /// The read-write descriptor is exclusive: refused while something
    /// holds the disk exclusively (as a mounted volume does)
    #[test]
    #[ignore = "needs root, udisks2 and loop devices"]
    fn the_writer_is_exclusive() {
        let l = Loop::attach(&build(&Layout::sector512(0x30_0000, 0), None, 9), 512);
        let mut s = Session::begin(l.name()).unwrap();
        let w = s.open(true).unwrap();
        let again = s.open(true);
        assert!(matches!(again, Err(OpenError::Busy { .. })), "{:?}", again.err());
        // a reader beside it is fine
        let r = s.open(false).unwrap();
        assert_eq!(r.sector, 512);
        drop((w, r));
        l.partitions();
    }
}
