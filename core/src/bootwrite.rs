//! Writing the bootloader: exactly what ipodpatcher's `add_bootloader` does
//! to an iPod Video or an iPod photo (utils/ipodpatcher/ipodpatcher.c; both
//! take its common path, not the nano 2G's), its image moving (`diskmove`)
//! included, with a backup, an identity check right before the write, a
//! read-back and a restore.
//!
//! What ipodpatcher does, and what this does the same way:
//! - entryOffset is OSOS's own when a bootloader is there, otherwise OSOS's
//!   length rounded up to a sector;
//! - the `.ipod` file's header must name the disk's model (`ipvd` for the
//!   Video, `ipco` for the photo), and its checksum must be the model number
//!   (5, 3) plus the sum of the bytes;
//! - when OSOS and the bootloader would run past image 1's devOffset, the
//!   images after OSOS move forward by `delta = devOffset0 + entryOffset +
//!   padded - devOffset1 + sector`: the bytes from `start + devOffset1` (one
//!   sector before image 1's data) to the last image's end rounded up to a
//!   sector, relative to the partition's start, go `delta` further on, and
//!   those images' devOffsets grow by `delta` in the directory sector. The
//!   photo needs it: its AUPD follows OSOS directly;
//! - `[entryOffset, entryOffset + padded)` of OSOS gets the bootloader, then
//!   zeros to the sector (ipodpatcher's are its fresh 8 MB buffer's, which a
//!   fresh allocation fills with zeros: the oracle test shows it);
//! - directory entry 0 gets len = entryOffset + length, entryOffset, a
//!   checksum = the 32-bit sum of the bytes `[0, entryOffset + length)` of
//!   OSOS, and loadAddr 0xffffffff.
//!
//! What it does differently:
//! - ipodpatcher writes `[0, entryOffset + padded)`, the Apple firmware's
//!   5 to 7.5 MB with the bytes it just read; this writes only the
//!   bootloader's sectors. ipodpatcher moves images through its buffer, 8 MB
//!   at a time from the end; this writes the moved bytes, read before
//!   anything is written, in one go. The resulting disk is the same, byte for
//!   byte (the oracle test).
//! - It moves images only when the directory lists them in order, each on a
//!   sector, with every entry in the directory's sector, and when the moved
//!   bytes end inside the firmware partition (ipodpatcher doesn't check).
//! - Before writing, the bytes about to change are kept on the computer
//!   ([`keep`]), the moved ones included; right before writing, the disk must
//!   still be the one planned for; after each write it is read back; on any
//!   difference the old bytes are written back.
//! - A kept plan applied later ([`restore`]) is first checked against the
//!   disk's own layout and the app's bootloader table ([`check_plan`]), and
//!   puts back only a disk whose every sector holds its old or its new bytes.
//!
//! Only the two models' layout is taken: a DOS partition table, model 0xb0
//! (the Video) or 0x60 (the photo), OSOS as image 0 (which ipodpatcher
//! assumes), and a directory entry that lies in one sector.

use crate::archive::{hex, sha256_bytes};
use crate::bootloaders;
use crate::fwpart::{read_layout, Layout, LayoutError, Scheme, SectorRead};
use crate::model::Model;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// ipodpatcher's buffer: OSOS up to the bootloader's end must fit it
pub const BUFFER_SIZE: u64 = 8 * 1024 * 1024;
const MAX_BOOTLOADER: usize = 1 << 20;
/// The most a plan moves: the photo moves its AUPD, about 1.1 MB; a Video's
/// RSRC and AUPD would be about 6.3 MB. The backup holds them twice, as hex.
pub const MAX_MOVE: u64 = 16 << 20;
/// A kept backup's largest size: [`MAX_MOVE`] twice, as hex, and the rest
const MAX_BACKUP: u64 = 4 * MAX_MOVE + (8 << 20);

/// A disk that can also be written
pub trait SectorWrite: SectorRead {
    /// Writes at most `buf.len()` bytes at `offset`, as pwrite does
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<usize>;
    /// What was written reaches the medium
    fn sync(&mut self) -> io::Result<()>;
}

fn write_all_at(d: &mut impl SectorWrite, offset: u64, buf: &[u8]) -> io::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        match d.write_at(offset + done as u64, &buf[done..]) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "the disk took nothing")),
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootError {
    /// Not a `.ipod` file for either model, or its checksum is wrong
    BadFile(String),
    /// The file isn't one the app knows
    UnknownFile,
    Layout(String),
    MacFormatted,
    /// Neither a Video nor a photo
    NotSupported,
    /// The file is the other model's
    WrongModel { disk: Model, file: Model },
    /// Apple's firmware on it is older than its last, which RockWheel's
    /// bootloader needs (Policy::Replaceable, the app's)
    OldFirmware { has: String, needs: String },
    /// Not laid out as ipodpatcher expects
    Unusual(String),
    /// A bootloader is there and the policy doesn't replace it
    AlreadyInstalled { known: Option<String> },
    /// It doesn't fit: before the next image, or, with the images moved,
    /// inside the firmware partition
    NoRoom { end: u64, next: u64 },
    /// OSOS and the bootloader together exceed ipodpatcher's buffer
    TooBig,
    /// The images to move exceed [`MAX_MOVE`]
    TooMuchToMove { bytes: u64 },
    Read(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BootError::BadFile(e) => write!(f, "the bootloader file isn't right: {e}"),
            BootError::UnknownFile => f.write_str("the bootloader file isn't one this installer knows"),
            BootError::Layout(e) => write!(f, "{e}"),
            BootError::MacFormatted => f.write_str("the iPod is formatted for Mac"),
            BootError::NotSupported => f.write_str("neither an iPod Video nor an iPod photo"),
            BootError::WrongModel { disk, file } => write!(f, "a bootloader for the {file:?} on an iPod {disk:?}"),
            BootError::OldFirmware { has, needs } => write!(f, "Apple's firmware {has} on the iPod; RockWheel needs {needs}"),
            BootError::Unusual(e) => write!(f, "the firmware partition isn't laid out as expected: {e}"),
            BootError::AlreadyInstalled { known } => {
                write!(f, "a bootloader is already installed ({})", known.as_deref().unwrap_or("unknown"))
            }
            BootError::NoRoom { end, next } => {
                write!(f, "the bootloader would end at {end:#x}, past the next image at {next:#x}")
            }
            BootError::TooBig => f.write_str("the firmware and the bootloader exceed ipodpatcher's buffer"),
            BootError::TooMuchToMove { bytes } => write!(f, "{bytes} bytes of images would have to move"),
            BootError::Read(e) => write!(f, "reading the disk failed: {e}"),
        }
    }
}

impl std::error::Error for BootError {}

/// A `.ipod` file, checked as ipodpatcher checks it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootFile {
    /// The model its header names
    pub model: Model,
    pub payload: Vec<u8>,
    pub file_sha256: String,
    pub payload_sha256: String,
}

pub fn parse_ipod_file(bytes: &[u8]) -> Result<BootFile, BootError> {
    if bytes.len() <= 8 || bytes.len() - 8 > MAX_BOOTLOADER {
        return Err(BootError::BadFile(format!("{} bytes", bytes.len())));
    }
    let Some(model) = Model::from_ipod_name(&bytes[4..8]) else {
        return Err(BootError::BadFile("its model is neither the iPod Video's nor the iPod photo's".into()));
    };
    let want = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as u64;
    let payload = &bytes[8..];
    // ipodpatcher sums into a 32-bit int; a bootloader under 1 MB never wraps
    let sum = payload.iter().fold(model.ipod_num() as u64, |s, &b| s + b as u64);
    if sum != want {
        return Err(BootError::BadFile("its checksum doesn't match".into()));
    }
    Ok(BootFile { model, payload: payload.to_vec(), file_sha256: sha256_bytes(bytes), payload_sha256: sha256_bytes(payload) })
}

/// The app's file: as [`parse_ipod_file`], and its hash must be in the table
pub fn known_file(bytes: &[u8]) -> Result<BootFile, BootError> {
    let f = parse_ipod_file(bytes)?;
    if bootloaders::by_file_hash(f.model, &f.file_sha256).is_none() {
        return Err(BootError::UnknownFile);
    }
    Ok(f)
}

/// What may be there already
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    /// A first install: no bootloader may be there (the app, part 2)
    FirstInstallOnly,
    /// A first install of RockWheel: no bootloader, or one the table marks
    /// to be replaced on that model (the photo's v4.0)
    Replaceable,
    /// Replace one whose hash is in the table (1.6, plan §3.4). Tests and
    /// comparisons only: a kept backup of such a write isn't put back
    /// ([`check_plan`] takes what Replaceable makes)
    AllowKnown,
    /// Replace any, by the person's explicit consent. Tests and comparisons
    /// only, as AllowKnown
    AllowAny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Existing {
    None,
    Known { name: String },
    Unknown { sha256: String, bytes: u32 },
}

/// Bytes about to change: what is there, and what goes there
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub offset: u64,
    #[serde(with = "hexbytes")]
    pub old: Vec<u8>,
    #[serde(with = "hexbytes")]
    pub new: Vec<u8>,
}

/// Everything decided before a write, and everything needed to undo it. This
/// is also the backup kept on the computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub version: u32,
    pub sector: u32,
    pub disk_bytes: Option<u64>,
    /// Sector 0, and the first sector of the music partition (its FAT boot
    /// sector holds the volume's serial number): the disk's identity
    #[serde(with = "hexbytes")]
    pub mbr: Vec<u8>,
    pub fat_boot_offset: u64,
    #[serde(with = "hexbytes")]
    pub fat_boot: Vec<u8>,
    /// The moved images when there are (`delta` > 0), the bootloader's
    /// sectors, then the directory sector: written in this order, restored
    /// in the other
    pub regions: Vec<Region>,
    /// How far the images after OSOS move; 0: they stay (and the kept JSON
    /// is as before moves were made, version 1)
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delta: u32,
    pub entry_offset: u32,
    pub length: u32,
    pub padded: u32,
    pub chksum: u32,
    pub existing: Existing,
    /// SHA-256 of OSOS's `[0, entryOffset)`, read for the checksum
    pub apple_sha256: String,
    pub payload_sha256: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn pad(n: u64, ss: u64) -> u64 {
    n.div_ceil(ss) * ss
}

/// The 32-bit sum of the bytes, as the iPod's checksums are
fn sum32(b: &[u8]) -> u32 {
    b.iter().fold(0u32, |s, &x| s.wrapping_add(x as u32))
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// ipodpatcher's diskmove as add_bootloader asks for it, relative to the
/// partition's start: `[src, src_end)` goes to `src + delta`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Move {
    delta: u64,
    /// image 1's devOffset: one sector before its data
    src: u64,
    /// the last image's data end, rounded up to a sector
    src_end: u64,
}

/// The move a bootloader ending at `end` (relative to fwoffset, as
/// devOffsets are) needs, when it runs past image 1's devOffset. Taken only
/// for a layout where it means what ipodpatcher assumes: a version-3
/// directory (fwoffset a sector after the start), every entry in the
/// directory's sector (`x` into it), the images in order on sectors, image
/// 1's data at least a sector after OSOS's start, and the moved bytes ending
/// inside the partition.
fn move_for(l: &Layout, end: u64, x: u64) -> Result<Option<Move>, BootError> {
    let ss = l.sector_size as u64;
    let n = l.images.len();
    if n < 2 || end <= l.images[1].dev_offset as u64 {
        return Ok(None);
    }
    let unusual = |s: &str| Err(BootError::Unusual(format!("images would move, and {s}")));
    if l.fw_offset != l.fw_start + ss {
        return unusual("the directory isn't version 3");
    }
    if x + 40 * n as u64 > ss {
        return unusual("their entries cross a sector");
    }
    if l.images.windows(2).any(|w| w[0].dev_offset as u64 + w[0].len as u64 > w[1].dev_offset as u64) {
        return unusual("the images aren't in order");
    }
    if l.images.iter().any(|i| !(i.dev_offset as u64).is_multiple_of(ss)) {
        return unusual("an image doesn't start on a sector");
    }
    let src = l.images[1].dev_offset as u64;
    if src < ss + l.images[0].dev_offset as u64 {
        return unusual("image 1 starts inside OSOS's first sector");
    }
    let last = l.images[n - 1];
    let src_end = pad(last.dev_offset as u64 + ss + last.len as u64, ss);
    let delta = end - src + ss;
    if src_end - src > MAX_MOVE {
        return Err(BootError::TooMuchToMove { bytes: src_end - src });
    }
    if src_end + delta > l.fw_size || last.dev_offset as u64 + delta > u32::MAX as u64 {
        return Err(BootError::NoRoom { end: src_end + delta, next: l.fw_size });
    }
    Ok(Some(Move { delta, src, src_end }))
}

/// `len` bytes at `offset`, read as whole sectors (a raw device takes no
/// less)
fn read(d: &mut impl SectorRead, ss: u64, offset: u64, len: usize) -> Result<Vec<u8>, BootError> {
    let start = offset / ss * ss;
    let end = (offset + len as u64).div_ceil(ss) * ss;
    let mut buf = vec![0u8; (end - start) as usize];
    d.read_at(start, &mut buf).map_err(|e| BootError::Read(e.to_string()))?;
    let at = (offset - start) as usize;
    Ok(buf[at..at + len].to_vec())
}

/// Decides the write, reading what it needs: the layout, the bootloader
/// that is there, OSOS's first `entryOffset` bytes (about 7.5 MB, for the
/// checksum, as ipodpatcher reads them), and the sectors that will change.
pub fn plan(
    d: &mut impl SectorRead,
    sector: u32,
    disk_bytes: Option<u64>,
    boot: &BootFile,
    policy: Policy,
) -> Result<Plan, BootError> {
    let l = read_layout(d, sector).map_err(|e: LayoutError| BootError::Layout(e.to_string()))?;
    if l.scheme != Scheme::Dos {
        return Err(BootError::MacFormatted);
    }
    let Some(model) = Model::from_fw_model(l.osos().vers >> 8) else {
        return Err(BootError::NotSupported);
    };
    if boot.model != model {
        return Err(BootError::WrongModel { disk: model, file: boot.model });
    }
    // The app's writes need Apple's last firmware (on the photo's 1.0 the
    // bootloader hung); the other policies are the tests' and comparisons'
    if policy == Policy::Replaceable {
        if let crate::diskinfo::Readiness::OldFirmware { has, needs } = crate::diskinfo::to_write(model, l.osos().vers, None) {
            return Err(BootError::OldFirmware { has, needs });
        }
    }
    if l.osos_index != 0 {
        return Err(BootError::Unusual("OSOS isn't the first image".into()));
    }
    let ss = sector as u64;
    let o = l.images[0];
    let osos_data = l.fw_offset + o.dev_offset as u64;
    if !osos_data.is_multiple_of(ss) {
        return Err(BootError::Unusual("OSOS doesn't start on a sector".into()));
    }

    let mut replaceable = false;
    // the bootloader there, for OSOS's checksum below
    let mut there = Vec::new();
    let existing = if o.entry_offset == 0 {
        Existing::None
    } else {
        let len = o
            .len
            .checked_sub(o.entry_offset)
            .filter(|&n| n > 0 && n as usize <= MAX_BOOTLOADER)
            .ok_or_else(|| BootError::Unusual(format!("entryOffset {:#x}, len {:#x}", o.entry_offset, o.len)))?;
        let bytes = read(d, ss, osos_data + o.entry_offset as u64, len as usize)?;
        let sha = sha256_bytes(&bytes);
        there = bytes;
        match bootloaders::by_payload_hash(&sha) {
            Some(k) => {
                replaceable = k.model == model && k.role == bootloaders::Role::Replaced;
                Existing::Known { name: k.name.into() }
            }
            None => Existing::Unknown { sha256: sha, bytes: len },
        }
    };
    match (&existing, policy) {
        (Existing::None, _) | (_, Policy::AllowAny) | (Existing::Known { .. }, Policy::AllowKnown) => {}
        (Existing::Known { .. }, Policy::Replaceable) if replaceable => {}
        (Existing::Known { name }, _) => return Err(BootError::AlreadyInstalled { known: Some(name.clone()) }),
        (Existing::Unknown { .. }, _) => return Err(BootError::AlreadyInstalled { known: None }),
    }

    let entry = if o.entry_offset > 0 { o.entry_offset as u64 } else { pad(o.len as u64, ss) };
    if !entry.is_multiple_of(ss) {
        return Err(BootError::Unusual(format!("entryOffset {entry:#x} isn't on a sector")));
    }
    let length = boot.payload.len() as u64;
    let padded = pad(length, ss);
    if entry + padded > BUFFER_SIZE {
        return Err(BootError::TooBig);
    }
    let x = l.dir_offset % ss;
    if x + 40 > ss {
        return Err(BootError::Unusual("the directory entry crosses a sector".into()));
    }
    let end = o.dev_offset as u64 + entry + padded;
    let mv = move_for(&l, end, x)?;
    if mv.is_none() {
        // beyond ipodpatcher's own test: no other image may start inside,
        // and a lone OSOS mustn't run past the firmware partition
        if let Some(i) = l.images[1..].iter().find(|i| (o.dev_offset as u64..end).contains(&(i.dev_offset as u64))) {
            return Err(BootError::NoRoom { end, next: i.dev_offset as u64 });
        }
        if l.fw_offset + end > l.fw_start + l.fw_size {
            return Err(BootError::NoRoom { end, next: l.fw_size });
        }
    }

    // The checksum: OSOS's bytes up to entryOffset as they are on the disk,
    // then the bootloader's, summed into 32 bits as ipodpatcher's int2le keeps
    let apple = read(d, ss, osos_data, entry as usize)?;
    let chksum = apple
        .iter()
        .chain(boot.payload.iter())
        .fold(0u32, |s, &b| s.wrapping_add(b as u32));
    // The checksum there now is OSOS's own bytes' sum (the bootloader's
    // included), as the iPod checks it: a kept plan's old entry is later
    // held to the same (check_plan)
    let apple_len = (o.len as u64).min(entry) as usize;
    if sum32(&apple[..apple_len]).wrapping_add(sum32(&there)) != o.chksum {
        return Err(BootError::Unusual("OSOS's checksum isn't the sum of its bytes".into()));
    }

    let mut regions = Vec::with_capacity(3);
    // the images' bytes, all read before anything is written, as ipodpatcher
    // reads each chunk before writing it further on
    if let Some(m) = mv {
        let block = (m.src_end - m.src) as usize;
        let new = read(d, ss, l.fw_start + m.src, block)?;
        let old = read(d, ss, l.fw_start + m.src + m.delta, block)?;
        regions.push(Region { offset: l.fw_start + m.src + m.delta, old, new });
    }

    let boot_at = osos_data + entry;
    let mut new_boot = boot.payload.clone();
    new_boot.resize(padded as usize, 0);
    let old_boot = read(d, ss, boot_at, padded as usize)?;
    regions.push(Region { offset: boot_at, old: old_boot, new: new_boot });

    let dir_at = l.fw_start + l.dir_offset - x;
    let old_dir = read(d, ss, dir_at, sector as usize)?;
    let x = x as usize;
    if &old_dir[x..x + 8] != b"!ATAsoso" {
        return Err(BootError::Unusual("directory entry 0 isn't OSOS".into()));
    }
    let mut new_dir = old_dir.clone();
    new_dir[x + 16..x + 20].copy_from_slice(&((entry + length) as u32).to_le_bytes());
    new_dir[x + 24..x + 28].copy_from_slice(&(entry as u32).to_le_bytes());
    new_dir[x + 28..x + 32].copy_from_slice(&chksum.to_le_bytes());
    new_dir[x + 36..x + 40].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    if let Some(m) = mv {
        for (i, im) in l.images.iter().enumerate().skip(1) {
            let at = x + i * 40;
            if &old_dir[at..at + 4] != b"!ATA" || le32(&old_dir, at + 12) != im.dev_offset {
                return Err(BootError::Unusual(format!("directory entry {i} isn't in its sector")));
            }
            new_dir[at + 12..at + 16].copy_from_slice(&((im.dev_offset as u64 + m.delta) as u32).to_le_bytes());
        }
    }
    regions.push(Region { offset: dir_at, old: old_dir, new: new_dir });

    // no two regions may touch
    for (i, a) in regions.iter().enumerate() {
        for b in &regions[i + 1..] {
            if a.offset < b.offset + b.new.len() as u64 && b.offset < a.offset + a.new.len() as u64 {
                return Err(BootError::Unusual("the regions to write would overlap".into()));
            }
        }
    }

    let mbr = read(d, ss, 0, sector as usize)?;
    let fat_boot_offset = l.partitions[1].start * ss;
    let fat_boot = read(d, ss, fat_boot_offset, sector as usize)?;
    let delta = mv.map_or(0, |m| m.delta as u32);
    Ok(Plan {
        version: if delta > 0 { 2 } else { 1 },
        sector,
        disk_bytes,
        mbr,
        fat_boot_offset,
        fat_boot,
        regions,
        delta,
        entry_offset: entry as u32,
        length: length as u32,
        padded: padded as u32,
        chksum,
        existing,
        apple_sha256: sha256_bytes(&apple),
        payload_sha256: boot.payload_sha256.clone(),
    })
}

impl Plan {
    /// The music volume's serial number, from its FAT32 boot sector (0x43):
    /// what Windows' GetVolumeInformationW reports, and what the helper is
    /// given to tie its write to the iPod the app checked
    pub fn volume_serial(&self) -> Option<u32> {
        self.fat_boot.get(0x43..0x47).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// What the regions hold now, sector by sector
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// As before: nothing was written, or it was all put back
    Original,
    /// As planned: the bootloader is in
    New,
    /// Every sector holds its old bytes, its new bytes, or the start of one
    /// and the rest of the other, and not all the same: what a cut of this
    /// write (or of putting it back) leaves, since each goes in order
    Mixed,
    /// Some sector holds anything else: something else changed the iPod since
    Foreign,
}

/// `now` is `a`'s first bytes then `b`'s, at some point
fn torn(now: &[u8], a: &[u8], b: &[u8]) -> bool {
    let k = now.iter().zip(a).take_while(|(x, y)| x == y).count();
    now[k..] == b[k..]
}

/// What one region holds now: all its old bytes, all its new bytes, and
/// whether a sector holds anything else
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    old: bool,
    new: bool,
    foreign: bool,
}

fn held(d: &mut impl SectorRead, p: &Plan) -> Result<Vec<Held>, BootError> {
    let ss = p.sector as usize;
    let mut v = Vec::with_capacity(p.regions.len());
    for r in &p.regions {
        let now = read(d, p.sector as u64, r.offset, r.old.len())?;
        let mut h = Held { old: true, new: true, foreign: false };
        for ((n, o), w) in now.chunks(ss).zip(r.old.chunks(ss)).zip(r.new.chunks(ss)) {
            let (is_old, is_new) = (n == o, n == w);
            h.old &= is_old;
            h.new &= is_new;
            h.foreign |= !is_old && !is_new && !torn(n, w, o) && !torn(n, o, w);
        }
        v.push(h);
    }
    Ok(v)
}

pub fn state(d: &mut impl SectorRead, p: &Plan) -> Result<State, BootError> {
    let h = held(d, p)?;
    Ok(if h.iter().all(|r| r.old) {
        State::Original
    } else if h.iter().all(|r| r.new) {
        State::New
    } else if h.iter().any(|r| r.foreign) {
        State::Foreign
    } else {
        State::Mixed
    })
}

/// The regions as only a cut can leave them. The write goes region by
/// region in order (the moved images, the bootloader's sectors, the
/// directory), each synced before the next; putting back goes the other
/// way, from wherever the write stopped. Either leaves the regions before
/// some one wholly new and those after it wholly old, that one anything
/// (its sectors in any order). Any other mix is not this plan's doing.
fn a_cut_leaves(h: &[Held]) -> bool {
    (0..=h.len()).any(|k| h[..k.min(h.len())].iter().all(|r| r.new) && h.iter().skip(k + 1).all(|r| r.old))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// Not the disk that was planned for, or not as it was: nothing written
    NotTheSameDisk(String),
    /// The backup on the computer isn't the plan being written: nothing written
    Backup(String),
    /// Something failed after the first write; the old bytes were written
    /// back and read back: the disk is as it was
    RolledBack(String),
    /// …and putting them back failed too: the backup on the computer is
    /// needed ([`restore`]), with the disk reconnected
    RestoreFailed { cause: String, restore: String },
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::NotTheSameDisk(e) => write!(f, "the disk isn't the one checked: {e}"),
            WriteError::Backup(e) => write!(f, "the backup isn't right: {e}"),
            WriteError::RolledBack(e) => write!(f, "{e}; the iPod was put back as it was"),
            WriteError::RestoreFailed { cause, restore } => {
                write!(f, "{cause}; putting the iPod back failed too: {restore}")
            }
        }
    }
}

impl std::error::Error for WriteError {}

/// The disk is the one planned for: the same size, MBR and FAT boot sector
pub fn same_disk(d: &mut impl SectorRead, p: &Plan, disk_bytes: Option<u64>) -> Result<(), String> {
    if let (Some(a), Some(b)) = (p.disk_bytes, disk_bytes) {
        if a != b {
            return Err(format!("{b} bytes, not {a}"));
        }
    }
    let ss = p.sector as usize;
    if p.mbr.len() != ss || p.fat_boot.len() != ss || !(512..=4096).contains(&ss) {
        return Err("the plan's sectors aren't whole".into());
    }
    let mut buf = vec![0u8; ss];
    d.read_at(0, &mut buf).map_err(|e| e.to_string())?;
    if buf != p.mbr {
        return Err("another partition table".into());
    }
    d.read_at(p.fat_boot_offset, &mut buf).map_err(|e| e.to_string())?;
    if buf != p.fat_boot {
        return Err("another music volume".into());
    }
    Ok(())
}

type Known<'a> = &'a dyn Fn(&str) -> bool;

/// A bootloader this installer writes (not one it only recognises)
fn in_table(payload_sha256: &str) -> bool {
    bootloaders::by_payload_hash(payload_sha256).is_some_and(|k| k.role == bootloaders::Role::Writes)
}

/// A kept plan, checked against the disk as it is now: the identity; the
/// regions are exactly the directory sector holding entry 0,
/// `[entryOffset, entryOffset + padded)` of OSOS as the disk's layout puts
/// them and, when images move, the moved bytes where the old directory's
/// layout puts them; the new bootloader bytes are one in the app's table,
/// then zeros; the old and new directory sectors differ only in entry 0's
/// len, entryOffset, checksum and loadAddr (and the moved images'
/// devOffsets, each by the move), with the old entry a stock one (or this
/// bootloader's place) and the new one what `plan` makes; the bytes it moves
/// are the ones the plan found where they come from (OSOS's own, the
/// bootloader's sectors' and the moved region's old bytes); and the checksum
/// is the disk's OSOS bytes plus the bootloader's. So a planted or stale
/// backup can't write anything a fresh plan wouldn't.
pub fn check_plan(d: &mut impl SectorRead, p: &Plan, disk_bytes: Option<u64>) -> Result<(), String> {
    check_plan_with(d, p, disk_bytes, &in_table)
}

fn check_plan_with(d: &mut impl SectorRead, p: &Plan, disk_bytes: Option<u64>, known: Known) -> Result<(), String> {
    same_disk(d, p, disk_bytes)?;
    let ss = p.sector as u64;
    let (moved, boot, dir) = match (&p.regions[..], p.delta) {
        ([boot, dir], 0) => (None, boot, dir),
        ([moved, boot, dir], delta) if delta > 0 => (Some(moved), boot, dir),
        _ => return Err("the regions aren't the ones a plan makes".into()),
    };
    let l = read_layout(d, p.sector).map_err(|e| e.to_string())?;
    let model = Model::from_fw_model(l.osos().vers >> 8);
    if l.scheme != Scheme::Dos || l.osos_index != 0 || model.is_none() {
        return Err("not an iPod Video's or an iPod photo's layout".into());
    }
    // a bootloader of the table is for one model: that of the disk
    if bootloaders::by_payload_hash(&p.payload_sha256).is_some_and(|k| Some(k.model) != model) {
        return Err("the bootloader is for the other model".into());
    }
    let x = l.dir_offset % ss;
    if x + 40 > ss || dir.offset != l.fw_start + l.dir_offset - x {
        return Err("the directory region isn't the directory sector".into());
    }
    let x = x as usize;
    let (entry, length, padded) = (p.entry_offset as u64, p.length as u64, p.padded as u64);
    // OSOS doesn't move: its devOffset is the same in the old and new directory
    let o_dev = l.images[0].dev_offset as u64;
    let osos_data = l.fw_offset + o_dev;
    if entry == 0 || !entry.is_multiple_of(ss) || padded != pad(length, ss) || boot.offset != osos_data + entry {
        return Err("the bootloader region isn't after OSOS".into());
    }
    if boot.old.len() as u64 != padded || boot.new.len() as u64 != padded || dir.old.len() as u64 != ss || dir.new.len() as u64 != ss {
        return Err("the regions' sizes don't add up".into());
    }
    let n = l.images.len();
    let end = o_dev + entry + padded;
    let mut fields = vec![x + 16..x + 20, x + 24..x + 28, x + 28..x + 32, x + 36..x + 40];
    match moved {
        None => {
            // nothing moves: image 1's devOffset is the disk's
            if n > 1 && end > l.images[1].dev_offset as u64 {
                return Err("the bootloader runs into the next image".into());
            }
        }
        Some(m) => {
            // The layout before the write, from the old directory sector (the
            // disk's may be the new one already): the move it needs
            if x + 40 * n > ss as usize {
                return Err("the directory's entries cross a sector".into());
            }
            let mut before = l.clone();
            for (i, im) in before.images.iter_mut().enumerate() {
                let at = x + i * 40;
                if &dir.old[at..at + 4] != b"!ATA" {
                    return Err("the old directory doesn't list the disk's images".into());
                }
                im.dev_offset = le32(&dir.old, at + 12);
                im.len = le32(&dir.old, at + 16);
                im.entry_offset = le32(&dir.old, at + 24);
            }
            if before.images[0].dev_offset as u64 != o_dev {
                return Err("OSOS moved".into());
            }
            let mv = match move_for(&before, end, x as u64) {
                Ok(Some(mv)) => mv,
                Ok(None) => return Err("nothing needs to move".into()),
                Err(e) => return Err(e.to_string()),
            };
            let dest = l.fw_start + mv.src + mv.delta;
            let block = (mv.src_end - mv.src) as usize;
            if mv.delta != p.delta as u64 || m.offset != dest || m.old.len() != block || m.new.len() != block || dest != boot.offset + padded {
                return Err("the moved images aren't where the layout puts them".into());
            }
            // What it moves is what the plan found there: OSOS's own last
            // bytes (which no write touches), then the bootloader region's
            // old bytes, then the moved region's
            let (src, src_end) = (l.fw_start + mv.src, l.fw_start + mv.src_end);
            let part = |a: u64, b: u64| (a.max(src), b.min(src_end));
            let mut was = Vec::with_capacity(block);
            let (a1, b1) = part(osos_data, boot.offset);
            if a1 < b1 {
                was.extend(read(d, ss, a1, (b1 - a1) as usize).map_err(|e| e.to_string())?);
            }
            let (a2, b2) = part(boot.offset, dest);
            if a2 < b2 {
                was.extend_from_slice(&boot.old[(a2 - boot.offset) as usize..(b2 - boot.offset) as usize]);
            }
            let (a3, b3) = part(dest, src_end);
            if a3 < b3 {
                was.extend_from_slice(&m.old[(a3 - dest) as usize..(b3 - dest) as usize]);
            }
            if was != m.new {
                return Err("the moved bytes aren't the ones the plan found there".into());
            }
            for (i, im) in before.images.iter().enumerate().skip(1) {
                let at = x + i * 40 + 12;
                if le32(&dir.new, at) as u64 != im.dev_offset as u64 + mv.delta {
                    return Err("the moved images' devOffsets aren't moved by the move".into());
                }
                fields.push(at..at + 4);
            }
        }
    }
    let payload = &boot.new[..length as usize];
    if sha256_bytes(payload) != p.payload_sha256 || !known(&p.payload_sha256) || boot.new[length as usize..].iter().any(|&b| b != 0) {
        return Err("the new bytes aren't a bootloader the app knows".into());
    }
    // entry 0 is OSOS in both, and only its four fields (and the moved
    // images' devOffsets) differ
    for (i, (a, b)) in dir.old.iter().zip(&dir.new).enumerate() {
        if a != b && !fields.iter().any(|f| f.contains(&i)) {
            return Err("the directory sectors differ outside entry 0".into());
        }
    }
    if &dir.old[x..x + 8] != b"!ATAsoso" {
        return Err("entry 0 isn't OSOS".into());
    }
    let le = |b: &[u8], at: usize| le32(b, at) as u64;
    let (old_len, old_entry) = (le(&dir.old, x + 16), le(&dir.old, x + 24));
    let old_ok = (old_entry == 0 && pad(old_len, ss) == entry) || old_entry == entry;
    let new_ok = le(&dir.new, x + 16) == entry + length
        && le(&dir.new, x + 24) == entry
        && le(&dir.new, x + 28) == p.chksum as u64
        && le(&dir.new, x + 36) == 0xffff_ffff;
    if !old_ok || !new_ok || (old_entry == 0) != (p.existing == Existing::None) {
        return Err("entry 0's fields aren't what a plan makes".into());
    }
    // The old entry 0 is the disk's: its checksum the sum of OSOS's bytes as
    // they were (an old bootloader's included), that bootloader the one the
    // backup names, with a bootloader's loadAddr. (A first install's old
    // loadAddr is the disk's whenever its directory is: the sector is
    // compared whole.)
    let osos_before = before(d, p, osos_data, old_len as usize)?;
    if sum32(&osos_before) as u64 != le(&dir.old, x + 28) {
        return Err("entry 0's old checksum isn't the disk's".into());
    }
    if old_entry != 0 {
        // The app writes over no bootloader but one the table replaces on
        // that model (Policy::Replaceable): a backup of a write over any
        // other (a stranger's, on the backup's own word) isn't put back
        let old_boot = osos_before.get(entry as usize..).unwrap_or_default();
        let sha = sha256_bytes(old_boot);
        let named = match &p.existing {
            Existing::Known { name } => bootloaders::by_payload_hash(&sha)
                .is_some_and(|k| k.name == name.as_str() && k.role == bootloaders::Role::Replaced && Some(k.model) == model),
            Existing::Unknown { .. } | Existing::None => false,
        };
        if old_boot.is_empty() || !named || le(&dir.old, x + 36) != 0xffff_ffff {
            return Err("the old bootloader isn't the one the backup names".into());
        }
    }
    let apple = read(d, ss, osos_data, entry as usize).map_err(|e| e.to_string())?;
    let sum = apple.iter().chain(payload).fold(0u32, |s, &b| s.wrapping_add(b as u32));
    if sum != p.chksum {
        return Err("the checksum isn't the disk's".into());
    }
    Ok(())
}

/// What the disk held at `[offset, offset + len)` before the plan's write:
/// the regions' old bytes where they lie, the disk's own elsewhere (no write
/// touches those)
fn before(d: &mut impl SectorRead, p: &Plan, offset: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut v = read(d, p.sector as u64, offset, len).map_err(|e| e.to_string())?;
    let end = offset + len as u64;
    for r in &p.regions {
        let (a, b) = (offset.max(r.offset), end.min(r.offset + r.old.len() as u64));
        if a < b {
            v[(a - offset) as usize..(b - offset) as usize].copy_from_slice(&r.old[(a - r.offset) as usize..(b - r.offset) as usize]);
        }
    }
    Ok(v)
}

/// Proof that the backup was kept before anything is written: only [`keep`]
/// makes one, and [`write`] reads the backup again and compares it with the
/// plan before it writes
pub struct Kept {
    dir: PathBuf,
    sha256: String,
}

impl Kept {
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// A new file in `dir`, never through a link and never over anything: a
/// temporary name opened with create_new (O_EXCL, and O_NOFOLLOW on Unix),
/// flushed, then renamed into place. The helper writes in a folder its user
/// owns, so nothing there is opened as it is found. A temporary file left by
/// a crash is removed first (an unlink, which doesn't follow a link); one
/// planted after that makes the create fail, never succeed elsewhere.
fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW).mode(0o644);
    }
    let mut f = o.open(&tmp)?;
    f.write_all(bytes)?;
    crate::volume::sync_file(&f)?;
    drop(f);
    fs::rename(&tmp, dir.join(name))?;
    sync_dir(dir);
    Ok(())
}

/// The renames themselves reach the disk: F_FULLFSYNC on the folder on a
/// Mac (fsync where refused). Windows commits a rename with the file.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = fs::File::open(dir) {
        let _ = crate::volume::sync_file(&d);
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Reads a small regular file: opened without following a link and without
/// waiting (O_NOFOLLOW | O_NONBLOCK on Unix, so a FIFO swapped in can't
/// hang root), then checked on the open descriptor itself
fn read_plain(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = o.open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.len() > MAX_BACKUP {
        return Err(io::Error::other(format!("{} isn't a plain file", path.display())));
    }
    let mut v = Vec::with_capacity(m.len() as usize);
    f.take(MAX_BACKUP).read_to_end(&mut v)?;
    Ok(v)
}

/// The plan as kept on the computer: `backup.json`, `backup.json.sha256` and
/// `status` (`writing`) in `dir`, each flushed before anything is written
pub fn keep(p: &Plan, dir: &Path) -> io::Result<Kept> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_vec_pretty(p).map_err(io::Error::other)?;
    let sha = sha256_bytes(&json);
    write_new(dir, "backup.json", &json)?;
    write_new(dir, "backup.json.sha256", format!("{sha}  backup.json\n").as_bytes())?;
    set_status(dir, "writing")?;
    let kept = Kept { dir: dir.to_path_buf(), sha256: sha };
    // read back: what the computer holds is what will be written
    if load(dir)? != *p {
        return Err(io::Error::other("the kept backup reads back differently"));
    }
    Ok(kept)
}

/// A kept plan, if its hash still matches
pub fn load(dir: &Path) -> io::Result<Plan> {
    let json = read_plain(&dir.join("backup.json"))?;
    let sums = String::from_utf8_lossy(&read_plain(&dir.join("backup.json.sha256"))?).into_owned();
    if sums.split_whitespace().next() != Some(sha256_bytes(&json).as_str()) {
        return Err(io::Error::other("the backup's hash doesn't match"));
    }
    serde_json::from_slice(&json).map_err(io::Error::other)
}

/// `writing` until the write is done or undone; then `done`, `restored`,
/// `settled`, `unused` or `stale`
pub fn set_status(dir: &Path, status: &str) -> io::Result<()> {
    write_new(dir, "status", status.as_bytes())
}

pub fn status(dir: &Path) -> Option<String> {
    read_plain(&dir.join("status")).ok().map(|s| String::from_utf8_lossy(&s).trim().to_string())
}

/// Backups whose write may not have finished, newest first: status
/// `writing`, or no status at all (a crash between the files)
pub fn pending(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("backup.json").is_file() && matches!(status(p).as_deref(), None | Some("writing")))
        .collect();
    v.sort();
    v.reverse();
    v
}

/// Writes the old bytes back, the directory first, and decides by reading
/// them back: a sync the device refuses is only a detail
fn put_back(d: &mut impl SectorWrite, p: &Plan) -> Result<(), String> {
    for r in p.regions.iter().rev() {
        write_all_at(d, r.offset, &r.old).map_err(|e| e.to_string())?;
    }
    let synced = d.sync().err().map(|e| format!(" (the flush failed: {e})")).unwrap_or_default();
    for r in &p.regions {
        let mut now = vec![0u8; r.old.len()];
        d.read_at(r.offset, &mut now).map_err(|e| format!("{e}{synced}"))?;
        if now != r.old {
            return Err(format!("{:#x} reads back differently{synced}", r.offset));
        }
    }
    Ok(())
}

/// The write. `kept` is the proof that the backup is on the computer; it is
/// read again and must be this plan.
pub fn write(d: &mut impl SectorWrite, p: &Plan, disk_bytes: Option<u64>, kept: &Kept) -> Result<(), WriteError> {
    match load(&kept.dir) {
        Ok(k) if k == *p => {}
        Ok(_) => return Err(WriteError::Backup("it holds another plan".into())),
        Err(e) => return Err(WriteError::Backup(e.to_string())),
    }
    same_disk(d, p, disk_bytes).map_err(WriteError::NotTheSameDisk)?;
    match state(d, p) {
        Ok(State::Original) => {}
        Ok(s) => return Err(WriteError::NotTheSameDisk(format!("the bytes to change aren't as checked ({s:?})"))),
        Err(e) => return Err(WriteError::NotTheSameDisk(e.to_string())),
    }
    for r in &p.regions {
        let res = write_all_at(d, r.offset, &r.new).and_then(|()| d.sync());
        if let Err(e) = res {
            return Err(undo(d, p, format!("writing {:#x} failed: {e}", r.offset)));
        }
        let mut now = vec![0u8; r.new.len()];
        if let Err(e) = d.read_at(r.offset, &mut now) {
            return Err(undo(d, p, format!("reading {:#x} back failed: {e}", r.offset)));
        }
        if now != r.new {
            return Err(undo(d, p, format!("{:#x} reads back differently", r.offset)));
        }
    }
    // As the window will see it: a bootloader, of this hash
    match crate::diskinfo::read_with(d, p.sector, None, false) {
        Ok(i) => match i.bootloader {
            crate::diskinfo::Bootloader::Installed { sha256, bytes, .. }
                if sha256 == p.payload_sha256 && bytes == p.length => Ok(()),
            b => Err(undo(d, p, format!("after the write the disk says {b:?}"))),
        },
        Err(e) => Err(undo(d, p, format!("after the write the disk can't be read: {e}"))),
    }
}

fn undo(d: &mut impl SectorWrite, p: &Plan, cause: String) -> WriteError {
    match put_back(d, p) {
        Ok(()) => WriteError::RolledBack(cause),
        Err(restore) => WriteError::RestoreFailed { cause, restore },
    }
}

/// What to do with a kept backup whose write didn't finish
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Recovery {
    /// Not this disk's backup
    NotThisDisk,
    /// It no longer applies: the iPod changed since, or the backup isn't one
    /// a plan makes. Nothing is written; its status becomes `stale`.
    Stale { why: String },
    /// Nothing to write; the status to set
    Settle { status: String },
    /// The old bytes go back
    PutBack,
}

/// The decision, read-only:
/// - Original: `restored`; New: `done`;
/// - Mixed, for a first install that moves nothing, whose directory sector
///   is still the old one: `settled` without writing. The directory still
///   describes the stock firmware, so the iPod starts as before; only the
///   unused bytes after the Apple image differ, and a new plan takes them as
///   its "old".
/// - Mixed otherwise (the directory changed, a bootloader was being
///   replaced, or images were moving, which overwrites the old images'
///   bytes before the directory changes): put back;
/// - Foreign, or a plan that doesn't check out against the disk: stale.
pub fn recovery(d: &mut impl SectorRead, p: &Plan, disk_bytes: Option<u64>) -> Recovery {
    recovery_with(d, p, disk_bytes, &in_table)
}

fn recovery_with(d: &mut impl SectorRead, p: &Plan, disk_bytes: Option<u64>, known: Known) -> Recovery {
    if same_disk(d, p, disk_bytes).is_err() {
        return Recovery::NotThisDisk;
    }
    if let Err(why) = check_plan_with(d, p, disk_bytes, known) {
        return Recovery::Stale { why };
    }
    let settle = |s: &str| Recovery::Settle { status: s.into() };
    let cut = match held(d, p) {
        Ok(h) => a_cut_leaves(&h),
        Err(e) => return Recovery::Stale { why: e.to_string() },
    };
    match state(d, p) {
        Ok(State::Original) => settle("restored"),
        Ok(State::New) => settle("done"),
        Ok(State::Foreign) => Recovery::Stale { why: "the iPod changed since".into() },
        Ok(State::Mixed) if !cut => Recovery::Stale { why: "the regions aren't as a cut write or putting back leaves them".into() },
        Ok(State::Mixed) => {
            let dir = &p.regions[p.regions.len() - 1];
            let dir_old = read(d, p.sector as u64, dir.offset, dir.old.len()).is_ok_and(|now| now == dir.old);
            if p.existing == Existing::None && p.delta == 0 && dir_old {
                settle("settled")
            } else {
                Recovery::PutBack
            }
        }
        Err(e) => Recovery::Stale { why: e.to_string() },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Restored {
    /// It already was as before
    WasOriginal,
    /// The write had finished: it is left in
    WasNew,
    /// A first install cut before its directory sector: nothing to undo
    Settled,
    /// The old bytes were written back
    PutBack,
}

/// After a cut, from the kept backup, with the disk reconnected: as
/// [`recovery`] decides
pub fn restore(d: &mut impl SectorWrite, p: &Plan, disk_bytes: Option<u64>) -> Result<Restored, String> {
    restore_with(d, p, disk_bytes, &in_table)
}

fn restore_with(d: &mut impl SectorWrite, p: &Plan, disk_bytes: Option<u64>, known: Known) -> Result<Restored, String> {
    match recovery_with(d, p, disk_bytes, known) {
        Recovery::NotThisDisk => Err("another disk".into()),
        Recovery::Stale { why } => Err(format!("the iPod changed since the backup: {why}")),
        Recovery::Settle { status } => Ok(match status.as_str() {
            "restored" => Restored::WasOriginal,
            "done" => Restored::WasNew,
            _ => Restored::Settled,
        }),
        Recovery::PutBack => put_back(d, p).map(|()| Restored::PutBack),
    }
}

/// The helper's first install of RockWheel, on a disk it opened itself: the
/// plan (with the app's own bootloader; [`Policy::Replaceable`]: none there,
/// or one the table replaces), tied to the music volume the app checked by
/// its serial number, kept in `dir`, then written
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperOutcome {
    /// "written", "refused", "rolled_back", "restore_failed"
    pub outcome: String,
    pub detail: Option<String>,
    /// The plan, as kept: the app keeps it in its own data folder
    pub plan: Option<Plan>,
}

pub fn first_install(
    d: &mut impl SectorWrite,
    sector: u32,
    disk_bytes: Option<u64>,
    boot: &BootFile,
    serial: u32,
    dir: &Path,
) -> HelperOutcome {
    let refused = |detail: String| HelperOutcome { outcome: "refused".into(), detail: Some(detail), plan: None };
    let p = match plan(d, sector, disk_bytes, boot, Policy::Replaceable) {
        Ok(p) => p,
        Err(e) => return refused(e.to_string()),
    };
    if p.volume_serial() != Some(serial) {
        // no numbers: a volume serial identifies the person's iPod
        return refused("another music volume than the one the app checked".into());
    }
    let kept = match keep(&p, dir) {
        Ok(k) => k,
        Err(e) => return refused(format!("couldn't keep the backup: {e}")),
    };
    let (outcome, detail, status) = match write(d, &p, disk_bytes, &kept) {
        Ok(()) => ("written", None, "done"),
        Err(e @ WriteError::RolledBack(_)) => ("rolled_back", Some(e.to_string()), "restored"),
        Err(e @ WriteError::RestoreFailed { .. }) => ("restore_failed", Some(e.to_string()), "writing"),
        Err(e) => ("refused", Some(e.to_string()), "unused"),
    };
    let _ = set_status(dir, status);
    HelperOutcome { outcome: outcome.into(), detail, plan: Some(p) }
}

/// What the helper did with a backup of the app's whose write didn't finish
/// (Windows, where only the helper reads the disk), before anything else
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settled {
    /// "not_this_disk", "stale", "settled", "put_back", "put_back_failed"
    pub outcome: String,
    /// The backup's status to set in the app's folder; None: it stays pending
    pub status: Option<String>,
    pub detail: Option<String>,
}

/// A pending backup, settled as a Mac's next run settles it
/// ([`recovery`]'s decision), on the volume with this serial number only
pub fn settle_pending(d: &mut impl SectorWrite, p: &Plan, disk_bytes: Option<u64>, serial: u32) -> Settled {
    let s = |outcome: &str, status: Option<&str>, detail: Option<String>| Settled {
        outcome: outcome.into(),
        status: status.map(str::to_string),
        detail,
    };
    if p.volume_serial() != Some(serial) {
        return s("not_this_disk", None, None);
    }
    match recovery(d, p, disk_bytes) {
        Recovery::NotThisDisk => s("not_this_disk", None, None),
        Recovery::Stale { why } => s("stale", Some("stale"), Some(why)),
        Recovery::Settle { status } => s("settled", Some(&status), None),
        Recovery::PutBack => match put_back(d, p) {
            Ok(()) => s("put_back", Some("restored"), None),
            Err(e) => s("put_back_failed", None, Some(e)),
        },
    }
}

/// Bytes as lowercase hex in the kept JSON
mod hexbytes {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::hex(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        // ASCII hex digits only, so that the byte offsets below are characters
        if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(serde::de::Error::custom("not hex"));
        }
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(serde::de::Error::custom))
            .collect()
    }
}

/// A disk in memory, for tests and for the oracle's comparisons
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemDisk(pub Vec<u8>);

impl SectorRead for MemDisk {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut s: &[u8] = &self.0;
        s.read_at(offset, buf)
    }
}

impl SectorWrite for MemDisk {
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<usize> {
        let start = offset as usize;
        let end = start.checked_add(buf.len()).filter(|&e| e <= self.0.len());
        let Some(end) = end else {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "past the end"));
        };
        self.0[start..end].copy_from_slice(buf);
        Ok(buf.len())
    }
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod testimg;
#[cfg(test)]
mod tests;
#[cfg(all(test, unix))]
mod oracle;
