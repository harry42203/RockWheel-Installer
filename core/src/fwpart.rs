//! The partition table and the firmware partition's image directory, read the
//! way ipodpatcher's `read_partinfo` and `read_directory` read them
//! (utils/ipodpatcher/ipodpatcher.c). Read-only: a few sectors.
//!
//! Offsets: `start` is partition 0's first sector times the sector size;
//! the directory is at `start + diroffset`; an image's data is at
//! `fwoffset + devOffset`, where `fwoffset` is `start + sector_size` (and
//! `start` alone for a 3rd generation iPod's version-2 directory).

use serde::Serialize;
use std::io;

/// Reads whole sectors from a disk or an image
pub trait SectorRead {
    /// `buf.len()` bytes at `offset`; both are multiples of the sector size
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
}

impl SectorRead for &[u8] {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let start = usize::try_from(offset).map_err(|_| eof())?;
        let end = start.checked_add(buf.len()).ok_or_else(eof)?;
        let src = self.get(start..end).ok_or_else(eof)?;
        buf.copy_from_slice(src);
        Ok(())
    }
}

fn eof() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "read past the end")
}

pub const PARTTYPE_HFS: u32 = 0xffff;
const MAX_IMAGES: usize = 10;
/// The first 256 bytes of the firmware partition (with the string's NUL),
/// ipodpatcher's `apple_stop_sign`
const APPLE_STOP_SIGN: &[u8] = concat!(
    "{{~~  /-----\\   ",
    "{{~~ /       \\  ",
    "{{~~|         | ",
    "{{~~| S T O P | ",
    "{{~~|         | ",
    "{{~~ \\       /  ",
    "{{~~  \\-----/   ",
    "Copyright(C) 200",
    "1 Apple Computer",
    ", Inc.----------",
    "----------------",
    "----------------",
    "----------------",
    "----------------",
    "----------------",
    "---------------",
    "\0"
)
.as_bytes();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    /// A DOS partition table: a "winpod"
    Dos,
    /// An Apple Partition Map: a "macpod"
    Apple,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Partition {
    /// 0 for the firmware partition, 0x0b/0x0c FAT32, 0xffff HFS
    pub kind: u32,
    pub start: u64,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageType {
    Osos,
    Rsrc,
    Aupd,
    Hibe,
    Osbk,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Image {
    pub kind: ImageType,
    pub id: u32,
    pub dev_offset: u32,
    pub len: u32,
    pub addr: u32,
    pub entry_offset: u32,
    pub chksum: u32,
    pub vers: u32,
    pub load_addr: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Layout {
    pub sector_size: u32,
    pub scheme: Scheme,
    pub partitions: [Partition; 4],
    /// The firmware partition, in bytes from the start of the disk
    pub fw_start: u64,
    pub fw_size: u64,
    pub dir_version: u16,
    pub dir_offset: u64,
    pub fw_offset: u64,
    pub images: Vec<Image>,
    pub osos_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    Read(String),
    BadSignature,
    NotAnIpodLayout,
    NoStopSign,
    BadDirectory,
    NoOsos,
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayoutError::Read(e) => write!(f, "read failed: {e}"),
            LayoutError::BadSignature => f.write_str("bad boot sector signature"),
            LayoutError::NotAnIpodLayout => f.write_str("partition layout is not an iPod"),
            LayoutError::NoStopSign => f.write_str("firmware partition doesn't start with Apple's stop sign"),
            LayoutError::BadDirectory => f.write_str("bad firmware directory"),
            LayoutError::NoOsos => f.write_str("no OSOS image"),
        }
    }
}

impl std::error::Error for LayoutError {}

impl LayoutError {
    /// The disk was read, and isn't laid out as an iPod Video's or photo's:
    /// no partition table, no firmware partition, or no Apple directory in it
    pub fn not_an_ipods(&self) -> bool {
        !matches!(self, LayoutError::Read(_))
    }
}

/// Sector 0's partition table, for a report: each DOS entry's type, start
/// and size in sectors, or an Apple map's, or that there is neither
pub fn table_text(r: &mut impl SectorRead, sector_size: u32) -> Option<String> {
    if !(512..=4096).contains(&sector_size) {
        return None;
    }
    let s = read(r, 0, sector_size as usize).ok()?;
    if s[510] == 0x55 && s[511] == 0xaa {
        let entries: Vec<String> = (0..4)
            .map(|i| {
                let e = 0x1be + 16 * i;
                format!("{i}: type {:#04x} start {} size {}", s[e + 4], le32(&s, e + 8), le32(&s, e + 12))
            })
            .collect();
        Some(format!("DOS, {}", entries.join("; ")))
    } else if &s[0..2] == b"ER" {
        Some("Apple partition map".into())
    } else {
        Some("no partition table in sector 0".into())
    }
}

/// The images, for a report: type, devOffset and length of each
pub fn images_text(images: &[Image]) -> String {
    images
        .iter()
        .map(|i| format!("{} {:#x}+{}", serde_json::to_value(i.kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(), i.dev_offset, i.len))
        .collect::<Vec<_>>()
        .join(", ")
}

fn read(r: &mut impl SectorRead, offset: u64, len: usize) -> Result<Vec<u8>, LayoutError> {
    let mut buf = vec![0u8; len];
    r.read_at(offset, &mut buf).map_err(|e| LayoutError::Read(e.to_string()))?;
    Ok(buf)
}

fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The partition table: `read_partinfo`
pub fn read_partitions(
    r: &mut impl SectorRead,
    sector_size: u32,
) -> Result<(Scheme, [Partition; 4]), LayoutError> {
    let ss = sector_size as usize;
    let sector = read(r, 0, ss)?;
    let mut parts = [Partition::default(); 4];
    let scheme;
    if sector[510] == 0x55 && sector[511] == 0xaa {
        scheme = Scheme::Dos;
        for (i, p) in parts.iter_mut().enumerate() {
            let e = 0x1be + 16 * i;
            p.kind = sector[e + 4] as u32;
            p.start = le32(&sector, e + 8) as u64;
            p.size = le32(&sector, e + 12) as u64;
        }
    } else if &sector[0..2] == b"ER" {
        scheme = Scheme::Apple;
        // The map's block size, from the driver descriptor's sbBlkSize
        let block = (sector[2] as u64 / 2) * 512;
        if block == 0 {
            return Err(LayoutError::NotAnIpodLayout);
        }
        let (mut blk, mut count, mut i) = (1u64, 1u64, 0usize);
        // An APM of an iPod has a handful of entries; a damaged count can't
        // make this read on and on
        while blk <= count && blk <= 64 {
            let e = read(r, blk * block, ss)?;
            if &e[0..2] != b"PM" {
                break;
            }
            count = be32(&e, 4) as u64;
            let start = be32(&e, 8) as u64;
            let size = be32(&e, 12) as u64;
            let name = &e[48..80];
            let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(32)];
            let kind = match name {
                b"Apple_MDFW" => Some(0),
                b"Apple_HFS" => Some(PARTTYPE_HFS),
                _ => None,
            };
            if let Some(kind) = kind {
                if i < 4 {
                    parts[i] = Partition { kind, start, size };
                    i += 1;
                }
            }
            blk += 1;
        }
    } else {
        return Err(LayoutError::BadSignature);
    }
    // Partition 0 is the firmware (type 0, not empty); partition 1 is FAT32
    // or HFS
    let ok = parts[0].kind == 0
        && parts[0].size != 0
        && matches!(parts[1].kind, 0x0b | 0x0c | PARTTYPE_HFS);
    if !ok || parts[0].start == 0 {
        return Err(LayoutError::NotAnIpodLayout);
    }
    Ok((scheme, parts))
}

/// The whole layout: `read_partinfo` then `read_directory`
pub fn read_layout(r: &mut impl SectorRead, sector_size: u32) -> Result<Layout, LayoutError> {
    if !(512..=4096).contains(&sector_size) || !sector_size.is_power_of_two() {
        return Err(LayoutError::Read(format!("unusual sector size {sector_size}")));
    }
    let (scheme, partitions) = read_partitions(r, sector_size)?;
    let ss = sector_size as u64;
    let fw_start = partitions[0].start * ss;
    let fw_size = partitions[0].size * ss;

    let head = read(r, fw_start, sector_size as usize)?;
    if &head[..256] != APPLE_STOP_SIGN {
        return Err(LayoutError::NoStopSign);
    }
    if &head[0x100..0x104] != b"]ih[" {
        return Err(LayoutError::BadDirectory);
    }
    // ipodpatcher only warns about a version other than 2 or 3
    let dir_version = le16(&head, 0x10a);
    let mut dir_offset = le32(&head, 0x104) as u64 + 0x200;

    // diroffset need not be sector-aligned. ipodpatcher reads one sector and
    // looks at up to 400 bytes past `x`; two sectors cover that for any `x`.
    let x = dir_offset % ss;
    let mut dir = read(r, fw_start + dir_offset - x, 2 * sector_size as usize)?;
    let mut p = x as usize;
    let limit = x as usize + 400;
    if dir[p] == 0 {
        // ipodpatcher's 2nd-generation Nano case: the directory starts in the
        // next sector
        dir_offset += ss - x;
        dir = read(r, fw_start + dir_offset, 2 * sector_size as usize)?;
        p = 0;
    }

    let mut images = Vec::new();
    let mut osos_index = None;
    while images.len() < MAX_IMAGES
        && p < limit
        && p + 40 <= dir.len()
        && (&dir[p..p + 4] == b"!ATA" || &dir[p..p + 4] == b"DNAN")
    {
        let kind = match &dir[p + 4..p + 8] {
            b"soso" => ImageType::Osos,
            b"crsr" => ImageType::Rsrc,
            b"dpua" => ImageType::Aupd,
            b"kbso" => ImageType::Osbk,
            b"ebih" => ImageType::Hibe,
            _ => ImageType::Unknown,
        };
        if kind == ImageType::Osos {
            osos_index = Some(images.len());
        }
        images.push(Image {
            kind,
            id: le32(&dir, p + 8),
            dev_offset: le32(&dir, p + 12),
            len: le32(&dir, p + 16),
            addr: le32(&dir, p + 20),
            entry_offset: le32(&dir, p + 24),
            chksum: le32(&dir, p + 28),
            vers: le32(&dir, p + 32),
            load_addr: le32(&dir, p + 36),
        });
        p += 40;
    }
    let osos_index = osos_index.ok_or(LayoutError::NoOsos)?;
    let fw_offset = if images.len() > 1 && dir_version == 2 { fw_start } else { fw_start + ss };
    Ok(Layout {
        sector_size,
        scheme,
        partitions,
        fw_start,
        fw_size,
        dir_version,
        dir_offset,
        fw_offset,
        images,
        osos_index,
    })
}

/// What plan §3.4 step 3 needs: the room after the installed bootloader
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Gap {
    pub osos_dev_offset: u32,
    pub osos_len: u32,
    pub osos_entry_offset: u32,
    /// `len - entryOffset` when a bootloader is there
    pub bootloader_len: Option<u32>,
    /// The `getmodel` number, `vers >> 8`: 0xb0 is the Video
    pub model_number: u32,
    /// OSOS's whole `vers`: its low byte tells Apple's firmware version
    /// (rw_core::model::Model::apple_version)
    pub osos_vers: u32,
    /// ipodpatcher's add_bootloader compares with image 1's devOffset; this is
    /// the image after OSOS in the directory
    pub next_index: Option<usize>,
    pub next_dev_offset: Option<u32>,
    /// The smallest devOffset above OSOS's, when it is another image than `next_index`
    pub nearest_dev_offset: Option<u32>,
    /// From the end of OSOS, rounded up to a sector, to the next image
    pub gap_after_osos: Option<i64>,
    /// The biggest bootloader that fits at the same entryOffset without
    /// moving images (rounded down to a sector)
    pub max_bootloader_without_move: Option<i64>,
}

impl Layout {
    pub fn osos(&self) -> &Image {
        &self.images[self.osos_index]
    }

    pub fn gap(&self) -> Gap {
        let ss = self.sector_size as i64;
        let pad = |n: i64| (n + ss - 1) / ss * ss;
        let o = *self.osos();
        let next_index = (self.osos_index + 1 < self.images.len()).then_some(self.osos_index + 1);
        let next = next_index.map(|i| self.images[i].dev_offset);
        let nearest = self
            .images
            .iter()
            .map(|i| i.dev_offset)
            .filter(|&d| d > o.dev_offset)
            .min();
        let entry = if o.entry_offset > 0 { o.entry_offset as i64 } else { pad(o.len as i64) };
        Gap {
            osos_dev_offset: o.dev_offset,
            osos_len: o.len,
            osos_entry_offset: o.entry_offset,
            bootloader_len: (o.entry_offset > 0).then(|| o.len.saturating_sub(o.entry_offset)),
            model_number: o.vers >> 8,
            osos_vers: o.vers,
            next_index,
            next_dev_offset: next,
            nearest_dev_offset: nearest.filter(|&d| Some(d) != next),
            gap_after_osos: next.map(|n| n as i64 - (o.dev_offset as i64 + pad(o.len as i64))),
            max_bootloader_without_move: next
                .map(|n| (n as i64 - o.dev_offset as i64 - entry) / ss * ss),
        }
    }
}

#[cfg(test)]
pub(crate) mod synth {
    //! A synthetic disk image laid out as an iPod's, built in memory

    use super::*;

    pub struct Img {
        pub sector: u32,
        pub data: Vec<u8>,
    }

    pub struct Entry {
        pub tag: &'static [u8; 4],
        pub dev_offset: u32,
        pub len: u32,
        pub entry_offset: u32,
        pub vers: u32,
    }

    /// Apple's 1.3 for the Video
    pub const VIDEO_VERS: u32 = 0xb0 << 8 | 0x12;

    /// A winpod: partition 0 at sector `fw_lba` of `fw_sectors`, FAT32 after it,
    /// the directory at 0x4200 of the firmware partition
    pub fn winpod(sector: u32, fw_lba: u32, fw_sectors: u32, entries: &[Entry]) -> Img {
        let ss = sector as usize;
        let fw_start = fw_lba as usize * ss;
        let mut data = vec![0u8; fw_start + 0x4200 + 4 * ss];
        // MBR
        let e0 = 0x1be;
        data[e0 + 4] = 0x00;
        data[e0 + 8..e0 + 12].copy_from_slice(&fw_lba.to_le_bytes());
        data[e0 + 12..e0 + 16].copy_from_slice(&fw_sectors.to_le_bytes());
        let e1 = 0x1be + 16;
        data[e1 + 4] = 0x0b;
        data[e1 + 8..e1 + 12].copy_from_slice(&(fw_lba + fw_sectors).to_le_bytes());
        data[e1 + 12..e1 + 16].copy_from_slice(&1_000_000u32.to_le_bytes());
        data[510] = 0x55;
        data[511] = 0xaa;
        firmware_head(&mut data[fw_start..], 0x4000, 3);
        directory(&mut data[fw_start + 0x4200..], entries);
        Img { sector, data }
    }

    pub fn firmware_head(fw: &mut [u8], dir_field: u32, version: u16) {
        fw[..256].copy_from_slice(APPLE_STOP_SIGN);
        fw[0x100..0x104].copy_from_slice(b"]ih[");
        fw[0x104..0x108].copy_from_slice(&dir_field.to_le_bytes());
        fw[0x10a..0x10c].copy_from_slice(&version.to_le_bytes());
    }

    pub fn directory(dir: &mut [u8], entries: &[Entry]) {
        for (i, e) in entries.iter().enumerate() {
            let p = i * 40;
            dir[p..p + 4].copy_from_slice(b"!ATA");
            dir[p + 4..p + 8].copy_from_slice(e.tag);
            dir[p + 8..p + 12].copy_from_slice(&(i as u32).to_le_bytes());
            dir[p + 12..p + 16].copy_from_slice(&e.dev_offset.to_le_bytes());
            dir[p + 16..p + 20].copy_from_slice(&e.len.to_le_bytes());
            dir[p + 20..p + 24].copy_from_slice(&0x1000_0000u32.to_le_bytes());
            dir[p + 24..p + 28].copy_from_slice(&e.entry_offset.to_le_bytes());
            // the sum of an image's bytes, which these images leave zero
            dir[p + 28..p + 32].copy_from_slice(&0u32.to_le_bytes());
            dir[p + 32..p + 36].copy_from_slice(&e.vers.to_le_bytes());
            dir[p + 36..p + 40].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
        }
    }

    /// Video-like images: OSOS with a bootloader of `boot` bytes after
    /// `entry`, then RSRC, AUPD, HIBE
    pub fn video_entries(entry: u32, boot: u32) -> Vec<Entry> {
        vec![
            Entry { tag: b"soso", dev_offset: 0x4400, len: entry + boot, entry_offset: entry, vers: VIDEO_VERS },
            Entry { tag: b"crsr", dev_offset: 0x640000, len: 0x1e0000, entry_offset: 0, vers: 0 },
            Entry { tag: b"dpua", dev_offset: 0x820000, len: 0x104000, entry_offset: 0, vers: 0 },
            Entry { tag: b"ebih", dev_offset: 0x924000, len: 0x150000, entry_offset: 0, vers: 0 },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::synth::*;
    use super::*;

    fn layout(img: &Img) -> Result<Layout, LayoutError> {
        let mut r: &[u8] = &img.data;
        read_layout(&mut r, img.sector)
    }

    #[test]
    fn stop_sign_is_ipodpatchers() {
        // 255 characters and the NUL, "{{~~" lines of 16
        assert_eq!(APPLE_STOP_SIGN.len(), 256);
        assert_eq!(&APPLE_STOP_SIGN[112..128], b"Copyright(C) 200");
        assert_eq!(APPLE_STOP_SIGN[255], 0);
    }

    #[test]
    fn video_with_bootloader_512() {
        let img = winpod(512, 63, 160587, &video_entries(0x61c000, 51988));
        let l = layout(&img).unwrap();
        assert_eq!(l.scheme, Scheme::Dos);
        assert_eq!(l.fw_start, 63 * 512);
        assert_eq!(l.fw_size, 160587 * 512);
        assert_eq!(l.dir_version, 3);
        assert_eq!(l.dir_offset, 0x4200);
        assert_eq!(l.fw_offset, 63 * 512 + 512);
        assert_eq!(l.images.len(), 4);
        assert_eq!(l.osos_index, 0);
        assert_eq!(l.images[1].kind, ImageType::Rsrc);
        assert_eq!(l.images[3].kind, ImageType::Hibe);

        let g = l.gap();
        assert_eq!(g.model_number, 0xb0);
        assert_eq!(g.osos_dev_offset, 0x4400);
        assert_eq!(g.osos_entry_offset, 0x61c000);
        assert_eq!(g.bootloader_len, Some(51988));
        assert_eq!(g.next_index, Some(1));
        assert_eq!(g.next_dev_offset, Some(0x640000));
        assert_eq!(g.nearest_dev_offset, None);
        // 0x61c000 + 51988 = 0x628b14, padded 0x628c00; from 0x4400 + that to 0x640000
        assert_eq!(g.gap_after_osos, Some(0x640000 - (0x4400 + 0x628c00)));
        assert_eq!(g.max_bootloader_without_move, Some(0x640000 - 0x4400 - 0x61c000));
    }

    #[test]
    fn video_stock_2048() {
        let img = winpod(2048, 4, 20076, &video_entries(0, 0));
        // stock: no entryOffset; OSOS len is the Apple firmware alone
        let mut img = img;
        let fw = 4 * 2048 + 0x4200;
        img.data[fw + 16..fw + 20].copy_from_slice(&6_406_144u32.to_le_bytes());
        let l = layout(&img).unwrap();
        assert_eq!(l.sector_size, 2048);
        assert_eq!(l.fw_start, 4 * 2048);
        assert_eq!(l.fw_offset, 4 * 2048 + 2048);
        let g = l.gap();
        assert_eq!(g.bootloader_len, None);
        assert_eq!(g.osos_len, 6_406_144);
        let padded = (6_406_144i64 + 2047) / 2048 * 2048;
        assert_eq!(g.gap_after_osos, Some(0x640000 - 0x4400 - padded));
        assert_eq!(g.max_bootloader_without_move, Some((0x640000 - 0x4400 - padded) / 2048 * 2048));
    }

    #[test]
    fn directory_not_on_a_sector_boundary() {
        // diroffset 0x4000 + 0x200 + 0x150: x = 0x150 of a 512-byte sector,
        // so the four entries run into the next sector
        let mut img = winpod(512, 63, 160587, &[]);
        let fw = 63 * 512;
        firmware_head(&mut img.data[fw..], 0x4150, 3);
        directory(&mut img.data[fw + 0x4350..], &video_entries(0x61c000, 51988));
        let l = layout(&img).unwrap();
        assert_eq!(l.dir_offset, 0x4350);
        assert_eq!(l.images.len(), 4);
        assert_eq!(l.gap().bootloader_len, Some(51988));
    }

    #[test]
    fn nano2g_hack_and_osos_not_first() {
        // a zero at the directory's offset: it starts in the next sector
        let mut img = winpod(512, 63, 160587, &[]);
        let fw = 63 * 512;
        let mut entries = video_entries(0, 0);
        entries.swap(0, 1);
        directory(&mut img.data[fw + 0x4400..], &entries);
        let l = layout(&img).unwrap();
        assert_eq!(l.dir_offset, 0x4400);
        assert_eq!(l.osos_index, 1);
        assert_eq!(l.osos().kind, ImageType::Osos);
        // RSRC came first in the directory, at a higher devOffset than OSOS
        let g = l.gap();
        assert_eq!(g.next_index, Some(2));
        assert_eq!(g.next_dev_offset, Some(0x820000));
        assert_eq!(g.nearest_dev_offset, Some(0x640000));
    }

    #[test]
    fn version_2_with_several_images_reads_from_the_partition_start() {
        let mut img = winpod(512, 63, 160587, &video_entries(0, 0));
        let fw = 63 * 512;
        img.data[fw + 0x10a] = 2;
        let l = layout(&img).unwrap();
        assert_eq!(l.fw_offset, l.fw_start);
    }

    #[test]
    fn apple_partition_map() {
        // A macpod: DDM with 2048-byte blocks, then map entries in blocks 1..3
        let ss = 2048usize;
        let fw_blk = 4u32;
        let mut data = vec![0u8; (fw_blk as usize) * ss + 0x4200 + 4 * ss];
        data[0..2].copy_from_slice(b"ER");
        data[2..4].copy_from_slice(&2048u16.to_be_bytes());
        let ents: [(&[u8], u32, u32); 3] = [
            (b"Apple_partition_map", 1, 3),
            (b"Apple_MDFW", fw_blk, 20076),
            (b"Apple_HFS", 20080, 19505888),
        ];
        for (i, (name, start, size)) in ents.iter().enumerate() {
            let e = (i + 1) * ss;
            data[e..e + 2].copy_from_slice(b"PM");
            data[e + 4..e + 8].copy_from_slice(&3u32.to_be_bytes());
            data[e + 8..e + 12].copy_from_slice(&start.to_be_bytes());
            data[e + 12..e + 16].copy_from_slice(&size.to_be_bytes());
            data[e + 48..e + 48 + name.len()].copy_from_slice(name);
        }
        let fw = fw_blk as usize * ss;
        firmware_head(&mut data[fw..], 0x4000, 3);
        directory(&mut data[fw + 0x4200..], &video_entries(0, 0));
        let mut r: &[u8] = &data;
        let l = read_layout(&mut r, 2048).unwrap();
        assert_eq!(l.scheme, Scheme::Apple);
        assert_eq!(l.partitions[0], Partition { kind: 0, start: 4, size: 20076 });
        assert_eq!(l.partitions[1].kind, PARTTYPE_HFS);
        assert_eq!(l.fw_start, 4 * 2048);
        assert_eq!(l.images.len(), 4);
    }

    #[test]
    fn refusals() {
        let good = winpod(512, 63, 160587, &video_entries(0x61c000, 51988));

        let mut no_sig = good.data.clone();
        no_sig[510] = 0;
        let mut r: &[u8] = &no_sig;
        assert_eq!(read_layout(&mut r, 512), Err(LayoutError::BadSignature));

        let mut fat_first = good.data.clone();
        fat_first[0x1be + 4] = 0x0b;
        let mut r: &[u8] = &fat_first;
        assert_eq!(read_layout(&mut r, 512), Err(LayoutError::NotAnIpodLayout));

        let mut empty_fw = good.data.clone();
        empty_fw[0x1be + 12..0x1be + 16].copy_from_slice(&0u32.to_le_bytes());
        let mut r: &[u8] = &empty_fw;
        assert_eq!(read_layout(&mut r, 512), Err(LayoutError::NotAnIpodLayout));

        let mut ntfs = good.data.clone();
        ntfs[0x1be + 16 + 4] = 0x07;
        let mut r: &[u8] = &ntfs;
        assert_eq!(read_layout(&mut r, 512), Err(LayoutError::NotAnIpodLayout));

        let mut no_stop = good.data.clone();
        no_stop[63 * 512 + 120] = b'X';
        let mut r: &[u8] = &no_stop;
        assert_eq!(read_layout(&mut r, 512), Err(LayoutError::NoStopSign));

        let mut no_dir = good.data.clone();
        no_dir[63 * 512 + 0x100] = b'x';
        let mut r: &[u8] = &no_dir;
        assert_eq!(read_layout(&mut r, 512), Err(LayoutError::BadDirectory));

        let no_osos = winpod(512, 63, 160587, &video_entries(0, 0)[1..]);
        let mut r: &[u8] = &no_osos.data;
        assert_eq!(read_layout(&mut r, 512), Err(LayoutError::NoOsos));

        // a disk shorter than its table says
        let mut r: &[u8] = &good.data[..63 * 512];
        assert!(matches!(read_layout(&mut r, 512), Err(LayoutError::Read(_))));

        let mut r: &[u8] = &good.data;
        assert!(matches!(read_layout(&mut r, 1000), Err(LayoutError::Read(_))));
    }

    #[test]
    fn report_texts() {
        let img = winpod(512, 63, 160587, &video_entries(0x61c000, 51988));
        let mut r: &[u8] = &img.data;
        let t = table_text(&mut r, 512).unwrap();
        assert!(t.starts_with("DOS, 0: type 0x00 start 63 size 160587; 1: type 0x0b start 160650"), "{t}");
        let l = layout(&img).unwrap();
        assert_eq!(images_text(&l.images), "osos 0x4400+6458132, rsrc 0x640000+1966080, aupd 0x820000+1064960, hibe 0x924000+1376256");
        // a classic-like table, FAT32 first: read, and not an iPod Video's or photo's
        let mut fat = img.data.clone();
        fat[0x1be + 4] = 0x0b;
        let mut r: &[u8] = &fat;
        let e = read_layout(&mut r, 512).unwrap_err();
        assert!(e.not_an_ipods(), "{e}");
        assert!(!LayoutError::Read("x".into()).not_an_ipods());
        let mut r: &[u8] = &[0u8; 512];
        assert_eq!(table_text(&mut r, 512).as_deref(), Some("no partition table in sector 0"));
    }

    #[test]
    fn at_most_ten_images() {
        let many: Vec<Entry> = (0..12)
            .map(|i| Entry {
                tag: if i == 0 { b"soso" } else { b"crsr" },
                dev_offset: 0x4400 + i * 0x10000,
                len: 0x100,
                entry_offset: 0,
                vers: VIDEO_VERS,
            })
            .collect();
        let img = winpod(512, 63, 160587, &many);
        assert_eq!(layout(&img).unwrap().images.len(), 10);
    }
}
