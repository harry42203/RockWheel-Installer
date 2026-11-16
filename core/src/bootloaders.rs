//! The bootloaders this installer knows, by hash (plan §3.4, §11 question 12).
//! A bootloader file is written only when its SHA-256 is in this table, and a
//! bootloader found on an iPod is named only by the hash of its bytes.

/// The release file name
pub const FILE_NAME: &str = "bootloader-ipodvideo.ipod";

pub struct Known {
    pub name: &'static str,
    /// SHA-256 of the `.ipod` file, with its 8-byte header
    pub file_sha256: &'static str,
    /// SHA-256 of the bytes that go on the iPod: the file without its header,
    /// as `[entryOffset, len)` of the OSOS image holds them
    pub payload_sha256: &'static str,
    pub payload_len: u32,
}

/// Rockbox's bootloader v4.0, the one RockWheel 1.0 to 1.4.x install and
/// Rockbox Utility installs. Checked against RockWheel 1.4.1's file
/// (install.sh's BOOTLOADER_SHA256) and the owner's iPod (51,988 bytes).
pub const KNOWN: &[Known] = &[Known {
    name: "Rockbox bootloader v4.0",
    file_sha256: "19dfa0e930689f5afdeaae18f4c56b472cbed9c6c3a7039bb32b646d8040298f",
    payload_sha256: "5f54e2e43005dd49e72903fbb7c8eb42980044cf9011746a6e69a202f32100ae",
    payload_len: 51_988,
}];

/// The bootloader built into this build (vendor/bootloader/, see build.rs),
/// if any; the caller checks it against the table like any other file
pub fn embedded() -> Option<&'static [u8]> {
    let b: &'static [u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bootloader-ipodvideo.ipod"));
    (!b.is_empty()).then_some(b)
}

/// The file this installer would write, by its SHA-256
pub fn by_file_hash(sha256: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.file_sha256 == sha256)
}

/// A bootloader on an iPod, by the SHA-256 of its bytes
pub fn by_payload_hash(sha256: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.payload_sha256 == sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_well_formed() {
        for k in KNOWN {
            for h in [k.file_sha256, k.payload_sha256] {
                assert_eq!(h.len(), 64);
                assert!(h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            }
        }
        assert!(by_file_hash(KNOWN[0].file_sha256).is_some());
        assert!(by_payload_hash(KNOWN[0].payload_sha256).is_some());
        assert!(by_file_hash(KNOWN[0].payload_sha256).is_none());
    }
}
