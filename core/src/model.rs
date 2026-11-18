//! The iPods RockWheel runs on: the iPod Video (5th and 5.5th generation)
//! and, since 2.0, the iPod photo (4th generation with a colour screen, the
//! iPod color). Everything that differs between them is here: the target
//! the firmware names, the model number in the firmware partition, the
//! `.ipod` file's header, the release's file names, and how a volume tells
//! which one it is.

use crate::sysinfo::Family;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    Video,
    Photo,
}

impl Model {
    pub const ALL: [Model; 2] = [Model::Video, Model::Photo];

    /// The target rockbox-info.txt names (tools/configure's)
    pub fn target(self) -> &'static str {
        match self {
            Model::Video => "ipodvideo",
            Model::Photo => "ipodcolor",
        }
    }

    pub fn from_target(t: &str) -> Option<Model> {
        Model::ALL.into_iter().find(|m| m.target() == t)
    }

    /// `getmodel`'s number: the OSOS image's `vers >> 8` (ipodpatcher.c)
    pub fn fw_model(self) -> u32 {
        match self {
            Model::Video => 0xb0,
            Model::Photo => 0x60,
        }
    }

    pub fn from_fw_model(n: u32) -> Option<Model> {
        Model::ALL.into_iter().find(|m| m.fw_model() == n)
    }

    /// The `.ipod` file's header: its model name, and the number its
    /// checksum starts from (ipodpatcher's `modelname`, `modelnum`)
    pub fn ipod_name(self) -> &'static [u8; 4] {
        match self {
            Model::Video => b"ipvd",
            Model::Photo => b"ipco",
        }
    }

    pub fn ipod_num(self) -> u32 {
        match self {
            Model::Video => 5,
            Model::Photo => 3,
        }
    }

    pub fn from_ipod_name(name: &[u8]) -> Option<Model> {
        Model::ALL.into_iter().find(|m| &m.ipod_name()[..] == name)
    }

    /// The release's firmware archive. The Video's keeps its old name, which
    /// older installers and install.sh take.
    pub fn firmware_zip(self) -> &'static str {
        match self {
            Model::Video => "rockbox.zip",
            Model::Photo => "rockbox-ipodcolor.zip",
        }
    }

    /// The release's bootloader file
    pub fn bootloader_file(self) -> &'static str {
        match self {
            Model::Video => "bootloader-ipodvideo.ipod",
            Model::Photo => "bootloader-ipodcolor.ipod",
        }
    }

    /// The release's extra games, listed in SHA256SUMS-games
    pub fn games_zip(self) -> &'static str {
        match self {
            Model::Video => "rockbox-games.zip",
            Model::Photo => "rockbox-games-ipodcolor.zip",
        }
    }

    /// ipodpatcher's `--list` model line (its `modelstr`)
    pub fn patcher_name(self) -> &'static str {
        match self {
            Model::Video => "Video (aka 5th Generation)",
            Model::Photo => "Photo/Color",
        }
    }

    /// The model a `--list` line names: the scripts match `Video`; the photo
    /// is ipodpatcher's `Photo/Color`
    pub fn from_patcher(model: &str) -> Option<Model> {
        if model.contains("Video") {
            Some(Model::Video)
        } else if model.contains("Photo/Color") {
            Some(Model::Photo)
        } else {
            None
        }
    }

    /// Apple's last firmware for this iPod: OSOS's `vers` low byte, and its
    /// version. From Apple's own images: the Video's 1.3 is 0xb012
    /// (iPod_25.1.3.ipsw, Firmware-25.6.3, VisibleBuildID 0x01308000, for
    /// the 5th and 5.5th generation), the photo's 1.2.1 is 0x6013
    /// (iPod_5.1.2.1.ipsw, and the owner's photo after Finder's Update; his
    /// 1.0 was 0x6000). RockWheel's bootloader needs it: on the photo's 1.0
    /// it hung on Apple's logo.
    pub fn latest_apple(self) -> (u32, &'static str) {
        match self {
            Model::Video => (0x12, "1.3"),
            Model::Photo => (0x13, "1.2.1"),
        }
    }

    /// OSOS's `vers` is Apple's last firmware for this iPod, or later
    pub fn has_latest_apple(self, vers: u32) -> bool {
        vers & 0xff >= self.latest_apple().0
    }

    /// Apple's version for OSOS's `vers`, where it is known
    pub fn apple_version(self, vers: u32) -> Option<&'static str> {
        match (self, vers & 0xff) {
            (Model::Photo, 0x00) => Some("1.0"),
            (Model::Photo, 0x13) => Some("1.2.1"),
            (Model::Video, 0x12) => Some("1.3"),
            _ => None,
        }
    }

    pub fn from_family(f: Family) -> Option<Model> {
        match f {
            Family::Video => Some(Model::Video),
            Family::Photo => Some(Model::Photo),
            Family::Classic => None,
        }
    }
}

/// The iPod photo and iPod color's model numbers, as SysInfo's ModelNumStr
/// has them (M or P, then four characters): the 20, 30, 40 and 60 GB photo
/// and color, the colour U2 edition (A127) and the Harry Potter one (A215).
/// Not M9787: the 4th generation U2 edition with the monochrome screen.
const PHOTO_MODEL_NUMBERS: &[&str] = &["9585", "9586", "9829", "9830", "A079", "A127", "A215"];

/// The model SysInfo's `ModelNumStr:` names, when it is one of the photo's.
/// The Apple firmware writes SysInfo on the 4th generation (the owner's photo:
/// `ModelNumStr: M9829`).
pub fn model_from_sysinfo(text: &str) -> Option<Model> {
    let num = text.lines().find_map(|l| l.strip_prefix("ModelNumStr:"))?.trim();
    let tail = num.get(1..)?;
    (num.len() == 5 && PHOTO_MODEL_NUMBERS.contains(&tail)).then_some(Model::Photo)
}

pub const SYSINFO: &str = "iPod_Control/Device/SysInfo";

/// Which iPod a mounted volume belongs to, as far as its files say: the
/// target its Rockbox or RockWheel names, else SysInfoExtended's family, else
/// SysInfo's model number. `None`: it doesn't say (a stock Video, often);
/// the disk check then tells.
pub fn model_of(root: &Path) -> Option<Model> {
    let info = std::fs::read_to_string(root.join(crate::state::ROCKBOX_INFO)).ok();
    if let Some(t) = info.as_deref().and_then(|t| crate::version::RockboxInfo::parse(t).target) {
        return Model::from_target(&t);
    }
    if let Some(m) = crate::sysinfo::read_family(root).and_then(Model::from_family) {
        return Some(m);
    }
    let text = crate::sysinfo::read_plain(&root.join(SYSINFO), 64 * 1024)?;
    model_from_sysinfo(&String::from_utf8_lossy(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_models_round_trip() {
        for m in Model::ALL {
            assert_eq!(Model::from_target(m.target()), Some(m));
            assert_eq!(Model::from_fw_model(m.fw_model()), Some(m));
            assert_eq!(Model::from_ipod_name(m.ipod_name()), Some(m));
            assert_eq!(Model::from_patcher(m.patcher_name()), Some(m));
        }
        assert_eq!(Model::from_target("ipod4g"), None);
        assert_eq!(Model::from_fw_model(0x30), None);
        assert_eq!(Model::from_patcher("Nano"), None);
        // the Video's names are the ones older releases have
        assert_eq!(Model::Video.firmware_zip(), "rockbox.zip");
        assert_eq!(Model::Video.games_zip(), "rockbox-games.zip");
    }

    #[test]
    fn apple_s_last_firmware() {
        assert!(Model::Photo.has_latest_apple(0x6013));
        assert!(!Model::Photo.has_latest_apple(0x6000), "the photo's 1.0");
        assert!(Model::Video.has_latest_apple(0xb012));
        assert!(!Model::Video.has_latest_apple(0xb011));
        assert_eq!(Model::Photo.apple_version(0x6000), Some("1.0"));
        assert_eq!(Model::Photo.apple_version(0x6013), Some("1.2.1"));
        assert_eq!(Model::Video.apple_version(0xb012), Some("1.3"));
        assert_eq!(Model::Video.apple_version(0xb011), None);
    }

    #[test]
    fn the_owner_s_photo_by_its_sysinfo() {
        let owner = "BoardHwName: iPod P98\npszSerialNumber: 8K6290XXSAY\nModelNumStr: M9829\nFirewireGuid: 0x000A27000123ABCD\n";
        assert_eq!(model_from_sysinfo(owner), Some(Model::Photo));
        assert_eq!(model_from_sysinfo("ModelNumStr: MA002\n"), None, "a Video's: not said here");
        assert_eq!(model_from_sysinfo("ModelNumStr: M9787\n"), None, "the monochrome U2 4th generation");
        assert_eq!(model_from_sysinfo("ModelNumStr: MA127\n"), Some(Model::Photo), "the colour U2");
        assert_eq!(model_from_sysinfo("ModelNumStr: M98\n"), None);
        assert_eq!(model_from_sysinfo(""), None);
    }

    #[test]
    fn a_volume_s_model() {
        let d = crate::testvol::scratch("model-of");
        assert_eq!(model_of(&d), None);
        std::fs::create_dir_all(d.join("iPod_Control/Device")).unwrap();
        std::fs::write(d.join(SYSINFO), "ModelNumStr: M9829\n").unwrap();
        assert_eq!(model_of(&d), Some(Model::Photo));
        // the firmware's own target wins
        std::fs::create_dir_all(d.join(".rockbox")).unwrap();
        std::fs::write(d.join(crate::state::ROCKBOX_INFO), "Target: ipodvideo\nVersion: 1.4.1\n").unwrap();
        assert_eq!(model_of(&d), Some(Model::Video));
        std::fs::write(d.join(crate::state::ROCKBOX_INFO), "Target: ipodnano2g\n").unwrap();
        assert_eq!(model_of(&d), None, "another player's target");
    }
}
