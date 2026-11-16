//! What the iPod's disk says about itself, read in the app's own process from
//! a disk opened read-only (through authopen on a Mac): the partition table,
//! the firmware partition's image directory, the model, and the bootloader's
//! bytes, named by their hash. A few sectors and the bootloader (about 52 KB).

use crate::bootloaders;
use crate::fwpart::{read_layout, Gap, Layout, LayoutError, Scheme, SectorRead};
use serde::Serialize;

/// `getmodel`'s number for the iPod Video, 5th and 5.5th generation
pub const MODEL_VIDEO: u32 = 0xb0;
/// No bootloader of this installer's era is anywhere near this
const MAX_BOOTLOADER: u32 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Bootloader {
    /// OSOS has no entryOffset: the stock firmware alone
    None,
    Installed {
        bytes: u32,
        sha256: String,
        /// Its name when the hash is in the app's table
        known: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiskInfo {
    pub sector_size: u32,
    pub scheme: Scheme,
    /// `vers >> 8` of the OSOS image, as `getmodel` reads it
    pub model_number: u32,
    pub is_video: bool,
    pub fw_partition_bytes: u64,
    /// ipodpatcher takes image 0 for OSOS (`ipod_has_bootloader`,
    /// `add_bootloader`); an iPod Video has it there
    pub osos_index: usize,
    pub gap: Gap,
    pub bootloader: Bootloader,
    /// The whole disk, when the device said
    pub disk_bytes: Option<u64>,
}

impl DiskInfo {
    /// "winpod" or "macpod", as ipodpatcher says it
    pub fn kind(&self) -> &'static str {
        match self.scheme {
            Scheme::Dos => "winpod",
            Scheme::Apple => "macpod",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InfoError {
    Layout(LayoutError),
    BadBootloader(String),
}

impl std::fmt::Display for InfoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InfoError::Layout(e) => write!(f, "{e}"),
            InfoError::BadBootloader(e) => write!(f, "the bootloader's entry doesn't add up: {e}"),
        }
    }
}

impl std::error::Error for InfoError {}

/// Whole sectors around `[offset, offset + len)`, then that slice
fn read_span(r: &mut impl SectorRead, sector: u32, offset: u64, len: usize) -> Result<Vec<u8>, InfoError> {
    let ss = sector as u64;
    let start = offset / ss * ss;
    let end = (offset + len as u64).div_ceil(ss) * ss;
    let mut buf = vec![0u8; (end - start) as usize];
    r.read_at(start, &mut buf).map_err(|e| InfoError::Layout(LayoutError::Read(e.to_string())))?;
    let at = (offset - start) as usize;
    Ok(buf[at..at + len].to_vec())
}

fn bootloader_of(r: &mut impl SectorRead, l: &Layout) -> Result<Bootloader, InfoError> {
    let o = l.osos();
    if o.entry_offset == 0 {
        return Ok(Bootloader::None);
    }
    let len = o.len.checked_sub(o.entry_offset).ok_or_else(|| {
        InfoError::BadBootloader(format!("entryOffset {:#x} past len {:#x}", o.entry_offset, o.len))
    })?;
    if len == 0 || len > MAX_BOOTLOADER {
        return Err(InfoError::BadBootloader(format!("{len} bytes")));
    }
    let at = l.fw_offset + o.dev_offset as u64 + o.entry_offset as u64;
    let bytes = read_span(r, l.sector_size, at, len as usize)?;
    let sha256 = crate::archive::sha256_bytes(&bytes);
    let known = bootloaders::by_payload_hash(&sha256).map(|k| k.name.to_string());
    Ok(Bootloader::Installed { bytes: len, sha256, known })
}

/// Everything above from a disk; `disk_bytes` from the device, if known
pub fn read(r: &mut impl SectorRead, sector: u32, disk_bytes: Option<u64>) -> Result<DiskInfo, InfoError> {
    let l = read_layout(r, sector).map_err(InfoError::Layout)?;
    let gap = l.gap();
    let bootloader = bootloader_of(r, &l)?;
    Ok(DiskInfo {
        sector_size: sector,
        scheme: l.scheme,
        model_number: gap.model_number,
        is_video: gap.model_number == MODEL_VIDEO,
        fw_partition_bytes: l.fw_size,
        osos_index: l.osos_index,
        gap,
        bootloader,
        disk_bytes,
    })
}

/// What an install may do on this disk
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Readiness {
    /// A Video, FAT32, with a bootloader: an update copies files only
    Ready,
    /// A Video, FAT32, no bootloader: a first install writes it first
    NeedsBootloader,
    NotVideo,
    MacFormatted,
    /// A directory laid out otherwise than ipodpatcher expects: nothing is
    /// written to it
    Unusual,
}

pub fn readiness(i: &DiskInfo) -> Readiness {
    if !i.is_video {
        Readiness::NotVideo
    } else if i.scheme == Scheme::Apple {
        Readiness::MacFormatted
    } else if i.osos_index != 0 {
        Readiness::Unusual
    } else if i.bootloader == Bootloader::None {
        Readiness::NeedsBootloader
    } else {
        Readiness::Ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fwpart::synth;

    fn with_bootloader(boot: &[u8]) -> synth::Img {
        let entry = 0x61c000u32;
        let mut img = synth::winpod(512, 63, 160587, &synth::video_entries(entry, boot.len() as u32));
        // OSOS data at fw_offset + devOffset; the bootloader at + entryOffset
        let at = 63 * 512 + 512 + 0x4400 + entry as usize;
        if img.data.len() < at + boot.len() + 512 {
            img.data.resize(at + boot.len() + 512, 0);
        }
        img.data[at..at + boot.len()].copy_from_slice(boot);
        img
    }

    #[test]
    fn names_a_bootloader_by_its_hash() {
        let boot: Vec<u8> = (0..51_988u32).map(|i| (i * 7) as u8).collect();
        let img = with_bootloader(&boot);
        let mut r: &[u8] = &img.data;
        let i = read(&mut r, 512, Some(img.data.len() as u64)).unwrap();
        assert!(i.is_video);
        assert_eq!(i.kind(), "winpod");
        match &i.bootloader {
            Bootloader::Installed { bytes, sha256, known } => {
                assert_eq!(*bytes, 51_988);
                assert_eq!(*sha256, crate::archive::sha256_bytes(&boot));
                assert_eq!(*known, None, "not the real one");
            }
            b => panic!("{b:?}"),
        }
        assert_eq!(readiness(&i), Readiness::Ready);
    }

    #[test]
    fn stock_and_refusals() {
        let img = synth::winpod(2048, 4, 20076, &synth::video_entries(0, 0));
        let mut r: &[u8] = &img.data;
        let i = read(&mut r, 2048, None).unwrap();
        assert_eq!(i.bootloader, Bootloader::None);
        assert_eq!(readiness(&i), Readiness::NeedsBootloader);

        // a Nano's model number
        let mut e = synth::video_entries(0, 0);
        e[0].vers = 0x62 << 8;
        let img = synth::winpod(512, 63, 160587, &e);
        let mut r: &[u8] = &img.data;
        assert_eq!(readiness(&read(&mut r, 512, None).unwrap()), Readiness::NotVideo);

        // entryOffset past the image's length
        let mut e = synth::video_entries(0x100, 0);
        e[0].len = 0x80;
        let img = synth::winpod(512, 63, 160587, &e);
        let mut r: &[u8] = &img.data;
        assert!(matches!(read(&mut r, 512, None), Err(InfoError::BadBootloader(_))));

        // a disk that ends inside the bootloader
        let img = with_bootloader(&[1u8; 4000]);
        let mut r: &[u8] = &img.data[..img.data.len() - 4000];
        assert!(matches!(read(&mut r, 512, None), Err(InfoError::Layout(LayoutError::Read(_)))));
    }
}
