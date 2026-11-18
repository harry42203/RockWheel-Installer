//! The iPod's music volume on a Mac, with the remount the check needs (plan
//! §3.3 step 6): `diskutil unmount` then `diskutil mount` of its partition,
//! so that what is read next comes from the iPod, not from the Mac's memory.
//! After the remount the partition must still belong to the same disk and
//! have the same volume UUID, or nothing more is read or written.
//!
//! Never run by the tests (they use folders and image files).

use crate::volume::{DirEntry, DirVolume, FileWriter, Meta, Volume};
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::Command;

pub struct MacVolume {
    dir: DirVolume,
    /// `disk4`
    disk: String,
    /// `disk4s2`
    partition: String,
    uuid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartInfo {
    pub mount: Option<PathBuf>,
    pub uuid: Option<String>,
    pub parent: Option<String>,
}

/// `diskNsM` of `diskN`
pub fn is_partition_of(partition: &str, disk: &str) -> bool {
    partition
        .strip_prefix(disk)
        .and_then(|r| r.strip_prefix('s'))
        .is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
        && crate::discover::mac::is_whole_disk_id(disk)
}

pub fn parse_info(plist: &[u8]) -> Option<PartInfo> {
    let v = plist::Value::from_reader(std::io::Cursor::new(plist)).ok()?;
    let d = v.as_dictionary()?;
    let s = |k: &str| d.get(k).and_then(|x| x.as_string()).map(str::to_string).filter(|x| !x.is_empty());
    Some(PartInfo { mount: s("MountPoint").map(PathBuf::from), uuid: s("VolumeUUID"), parent: s("ParentWholeDisk") })
}

fn diskutil(args: &[&str]) -> io::Result<Vec<u8>> {
    let out = Command::new("/usr/sbin/diskutil").args(args).output()?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let by = crate::eject::dissenter(&text);
        Err(io::Error::other(match by {
            Some((app, _)) => format!("{app} is using the iPod"),
            None => text.trim().to_string(),
        }))
    }
}

/// `diskutil unmountDisk diskN`: every volume of the disk, as ipodpatcher
/// does before it writes. A refusal names the app holding it.
pub fn unmount_disk(disk: &str) -> io::Result<()> {
    if !crate::discover::mac::is_whole_disk_id(disk) {
        return Err(io::Error::other(format!("not a disk: {disk}")));
    }
    diskutil(&["unmountDisk", disk]).map(|_| ())
}

/// `diskutil mountDisk diskN`, after the write
pub fn mount_disk(disk: &str) -> io::Result<()> {
    if !crate::discover::mac::is_whole_disk_id(disk) {
        return Err(io::Error::other(format!("not a disk: {disk}")));
    }
    diskutil(&["mountDisk", disk]).map(|_| ())
}

fn info(partition: &str) -> io::Result<PartInfo> {
    parse_info(&diskutil(&["info", "-plist", partition])?).ok_or_else(|| io::Error::other("diskutil info: no answer"))
}

impl MacVolume {
    pub fn new(disk: &str, partition: &str) -> io::Result<MacVolume> {
        if !is_partition_of(partition, disk) {
            return Err(io::Error::other(format!("{partition} isn't a partition of {disk}")));
        }
        let i = info(partition)?;
        if i.parent.as_deref() != Some(disk) {
            return Err(io::Error::other(format!("{partition} isn't on {disk}")));
        }
        let mount = i.mount.ok_or_else(|| io::Error::other("the iPod's volume isn't mounted"))?;
        Ok(MacVolume { dir: DirVolume::new(mount), disk: disk.into(), partition: partition.into(), uuid: i.uuid })
    }

    pub fn mount_point(&self) -> &std::path::Path {
        self.dir.root()
    }

    /// diskutil's VolumeUUID of the partition, kept across the remount
    pub fn uuid(&self) -> Option<&str> {
        self.uuid.as_deref()
    }
}

impl Volume for MacVolume {
    fn stat(&self, path: &str) -> io::Result<Option<Meta>> {
        self.dir.stat(path)
    }
    fn create_dir_all(&self, path: &str) -> io::Result<()> {
        self.dir.create_dir_all(path)
    }
    fn create(&self, path: &str) -> io::Result<Box<dyn FileWriter + '_>> {
        self.dir.create(path)
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.dir.rename(from, to)
    }
    fn remove_file(&self, path: &str) -> io::Result<()> {
        self.dir.remove_file(path)
    }
    fn list_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        self.dir.list_dir(path)
    }
    fn open_read(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        self.dir.open_read(path)
    }
    fn open_read_uncached(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        self.dir.open_read_uncached(path)
    }
    fn free_bytes(&self) -> io::Result<u64> {
        self.dir.free_bytes()
    }
    fn sync(&self) -> io::Result<()> {
        self.dir.sync()
    }

    fn reload(&mut self) -> io::Result<()> {
        self.dir.sync()?;
        diskutil(&["unmount", &self.partition])?;
        diskutil(&["mount", &self.partition])?;
        let i = info(&self.partition)?;
        if i.parent.as_deref() != Some(self.disk.as_str()) || i.uuid != self.uuid {
            return Err(io::Error::other("after the remount the volume isn't the same one"));
        }
        let mount = i.mount.ok_or_else(|| io::Error::other("the iPod's volume didn't mount again"))?;
        self.dir.set_root(mount);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions() {
        assert!(is_partition_of("disk4s2", "disk4"));
        for (p, d) in [("disk4s", "disk4"), ("disk44s2", "disk4"), ("disk4s2", "disk44"), ("disk4", "disk4"), ("disk4s2/..", "disk4"), ("/dev/disk4s2", "disk4")] {
            assert!(!is_partition_of(p, d), "{p} {d}");
        }
    }

    #[test]
    fn info_plist() {
        // the keys diskutil prints, written by hand
        let p = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>MountPoint</key><string>/Volumes/IPOD</string>
<key>ParentWholeDisk</key><string>disk4</string>
<key>VolumeUUID</key><string>0E239BC6-F960-3107-89CF-1C97F78BB46B</string>
</dict></plist>"#;
        let i = parse_info(p).unwrap();
        assert_eq!(i.mount, Some(PathBuf::from("/Volumes/IPOD")));
        assert_eq!(i.parent.as_deref(), Some("disk4"));
        assert!(i.uuid.is_some());
        let unmounted = br#"<plist version="1.0"><dict><key>MountPoint</key><string></string></dict></plist>"#;
        assert_eq!(parse_info(unmounted).unwrap().mount, None);
    }
}
