//! Disk images laid out as an iPod Video's, for the writer's tests and the
//! oracle: a DOS partition table, the firmware partition with Apple's stop
//! sign and directory, the images' bytes (pseudo-random), and a FAT32 boot
//! sector with a volume serial at the music partition's start.

use crate::fwpart::synth::firmware_head;

#[derive(Debug, Clone, Copy)]
pub struct Image {
    pub tag: &'static [u8; 4],
    pub dev_offset: u32,
    pub len: u32,
    pub entry_offset: u32,
    pub vers: u32,
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub sector: u32,
    pub fw_lba: u32,
    pub fw_sectors: u32,
    /// The directory field at 0x104: the directory is at field + 0x200
    pub dir_field: u32,
    pub images: Vec<Image>,
}

pub const VIDEO_VERS: u32 = 0xb0 << 8 | 0x11;

impl Layout {
    /// The owner's Video as stage 0 read it: 2048-byte sectors, the firmware
    /// partition at sector 63, the directory at 0x4200, OSOS at 0x4800, RSRC
    /// at 0x748000, AUPD at 0xc49000. The partition is shorter than his
    /// 160 MB (16 MB), which nothing here reads.
    pub fn owner(osos_len: u32, entry: u32) -> Layout {
        Layout {
            sector: 2048,
            fw_lba: 63,
            fw_sectors: 8192,
            dir_field: 0x4000,
            images: vec![
                Image { tag: b"soso", dev_offset: 0x4800, len: osos_len, entry_offset: entry, vers: VIDEO_VERS },
                Image { tag: b"crsr", dev_offset: 0x748000, len: 5_244_928, entry_offset: 0, vers: 0x0001_0000 },
                Image { tag: b"dpua", dev_offset: 12_881_920, len: 1_075_200, entry_offset: 0, vers: 0x0001_0000 },
            ],
        }
    }

    /// A 5th generation with 512-byte sectors (the 30 GB Video): OSOS at
    /// 0x4400, the directory at 0x4200, RSRC at 0x640000
    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn sector512(osos_len: u32, entry: u32) -> Layout {
        Layout {
            sector: 512,
            fw_lba: 63,
            fw_sectors: 40960,
            dir_field: 0x4000,
            images: vec![
                Image { tag: b"soso", dev_offset: 0x4400, len: osos_len, entry_offset: entry, vers: VIDEO_VERS },
                Image { tag: b"crsr", dev_offset: 0x640000, len: 0x1e0000, entry_offset: 0, vers: 0x0001_0000 },
                Image { tag: b"dpua", dev_offset: 0x820000, len: 0x104000, entry_offset: 0, vers: 0x0001_0000 },
                Image { tag: b"ebih", dev_offset: 0x924000, len: 0x150000, entry_offset: 0, vers: 0x0001_0000 },
            ],
        }
    }

    pub fn fw_start(&self) -> usize {
        self.fw_lba as usize * self.sector as usize
    }

    pub fn fw_offset(&self) -> usize {
        self.fw_start() + self.sector as usize
    }

    pub fn fat_lba(&self) -> u32 {
        self.fw_lba + self.fw_sectors
    }

    /// Where OSOS's bytes start on the disk
    pub fn osos_data(&self) -> usize {
        self.fw_offset() + self.images[0].dev_offset as usize
    }
}

/// xorshift: the same bytes for the same seed
pub fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut v = Vec::with_capacity(len + 8);
    while v.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.truncate(len);
    v
}

/// The whole image. Every byte of the firmware partition starts as noise
/// (what a used disk holds), then the structures go on top. `boot` is the
/// installed bootloader's bytes when entry_offset is set.
pub fn build(l: &Layout, boot: Option<&[u8]>, seed: u64) -> Vec<u8> {
    let ss = l.sector as usize;
    let fat_at = l.fat_lba() as usize * ss;
    let mut data = vec![0u8; fat_at + ss];
    let fw_end = fat_at;
    let n = noise(fw_end - l.fw_start(), seed);
    data[l.fw_start()..fw_end].copy_from_slice(&n);

    // MBR: partition 0 the firmware (type 0), partition 1 FAT32
    let e0 = 0x1be;
    data[e0 + 4] = 0;
    data[e0 + 8..e0 + 12].copy_from_slice(&l.fw_lba.to_le_bytes());
    data[e0 + 12..e0 + 16].copy_from_slice(&l.fw_sectors.to_le_bytes());
    let e1 = 0x1be + 16;
    data[e1 + 4] = 0x0b;
    data[e1 + 8..e1 + 12].copy_from_slice(&l.fat_lba().to_le_bytes());
    data[e1 + 12..e1 + 16].copy_from_slice(&125_000_000u32.to_le_bytes());
    data[510] = 0x55;
    data[511] = 0xaa;

    // the firmware partition's head and directory
    let fw = l.fw_start();
    for b in &mut data[fw..fw + ss] {
        *b = 0;
    }
    firmware_head(&mut data[fw..], l.dir_field, 3);
    let dir = fw + l.dir_field as usize + 0x200;
    for (i, im) in l.images.iter().enumerate() {
        let p = dir + i * 40;
        data[p..p + 4].copy_from_slice(b"!ATA");
        data[p + 4..p + 8].copy_from_slice(im.tag);
        data[p + 8..p + 12].copy_from_slice(&(i as u32).to_le_bytes());
        data[p + 12..p + 16].copy_from_slice(&im.dev_offset.to_le_bytes());
        data[p + 16..p + 20].copy_from_slice(&im.len.to_le_bytes());
        data[p + 20..p + 24].copy_from_slice(&0x1000_0000u32.to_le_bytes());
        data[p + 24..p + 28].copy_from_slice(&im.entry_offset.to_le_bytes());
        data[p + 28..p + 32].copy_from_slice(&(0x1234_0000u32 + i as u32).to_le_bytes());
        data[p + 32..p + 36].copy_from_slice(&im.vers.to_le_bytes());
        data[p + 36..p + 40].copy_from_slice(&0x1000_0000u32.to_le_bytes());
    }
    // the end of the directory: the next "entry" isn't "!ATA"
    let end = dir + l.images.len() * 40;
    data[end..end + 4].copy_from_slice(b"\0\0\0\0");

    // An installed bootloader as ipodpatcher leaves it: its bytes, zeros to
    // the end of its sector, and entry 0's checksum and loadAddr rewritten
    if let Some(b) = boot {
        let o = l.osos_data();
        let at = o + l.images[0].entry_offset as usize;
        data[at..at + b.len()].copy_from_slice(b);
        let end = (at + b.len()).div_ceil(ss) * ss;
        for x in &mut data[at + b.len()..end] {
            *x = 0;
        }
        let len = l.images[0].len as usize;
        let sum = data[o..o + len].iter().fold(0u32, |s, &x| s.wrapping_add(x as u32));
        data[dir + 28..dir + 32].copy_from_slice(&sum.to_le_bytes());
        data[dir + 36..dir + 40].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    }

    // a FAT32 boot sector: jump, OEM name, the volume serial at 0x43
    let fat = &mut data[fat_at..fat_at + ss];
    for b in fat.iter_mut() {
        *b = 0;
    }
    fat[0..3].copy_from_slice(&[0xeb, 0x58, 0x90]);
    fat[3..11].copy_from_slice(b"MSWIN4.1");
    fat[0x43..0x47].copy_from_slice(&((seed as u32) ^ 0x5eed_1d00).to_le_bytes());
    fat[0x52..0x5a].copy_from_slice(b"FAT32   ");
    fat[510] = 0x55;
    fat[511] = 0xaa;
    data
}

/// A `.ipod` file for the Video: the checksum (5 + the sum of the bytes),
/// big-endian, then "ipvd", then the bytes
pub fn ipod_file(payload: &[u8]) -> Vec<u8> {
    let sum = payload.iter().fold(5u32, |s, &b| s.wrapping_add(b as u32));
    let mut v = sum.to_be_bytes().to_vec();
    v.extend_from_slice(b"ipvd");
    v.extend_from_slice(payload);
    v
}

/// A bootloader's bytes: `len` of noise
pub fn bootloader(len: usize, seed: u64) -> Vec<u8> {
    noise(len, seed ^ 0xb007)
}
