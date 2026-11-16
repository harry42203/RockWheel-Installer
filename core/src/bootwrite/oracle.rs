//! The oracle: ipodpatcher's own `add_bootloader` (core/oracle/, compiled
//! here with `cc` against a file-backed ipodio) run on the same images as
//! the writer. The two resulting images must be equal, byte for byte, over
//! the whole image. Nothing here touches a device: the images are files in
//! the temporary directory.

use super::testimg::{bootloader, build, ipod_file, Layout};
use super::*;
use crate::testvol::scratch;
use std::process::Command;
use std::sync::OnceLock;

fn oracle() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle");
        let out = std::env::temp_dir().join(format!("rw-oracle-bin-{}", std::process::id()));
        fs::create_dir_all(&out).unwrap();
        let bin = out.join("oracle");
        let st = Command::new("cc")
            .args(["-std=gnu99", "-O1", "-w", "-I"])
            .arg(src.join("ipodpatcher"))
            .arg("-o")
            .arg(&bin)
            .arg(src.join("oracle.c"))
            .arg(src.join("ipodio-file.c"))
            .arg(src.join("ipodpatcher/ipodpatcher.c"))
            .status()
            .expect("the oracle needs a C compiler (cc)");
        assert!(st.success(), "compiling the oracle failed");
        bin
    })
}

struct Run {
    code: i32,
    image: Vec<u8>,
    stderr: String,
}

fn ipodpatcher(name: &str, img: &[u8], sector: u32, file: &[u8], poison: bool) -> Run {
    let dir = scratch(&format!("oracle-{name}"));
    let disk = dir.join("disk.img");
    let boot = dir.join("bootloader.ipod");
    fs::write(&disk, img).unwrap();
    fs::write(&boot, file).unwrap();
    let mut cmd = Command::new(oracle());
    cmd.arg(&disk).arg(&boot).env("ORACLE_SECTOR_SIZE", sector.to_string());
    if poison {
        cmd.env("ORACLE_POISON", "1");
    }
    let out = cmd.output().unwrap();
    let image = fs::read(&disk).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    Run { code: out.status.code().unwrap_or(-1), image, stderr: String::from_utf8_lossy(&out.stderr).into_owned() }
}

fn writer(name: &str, img: &[u8], sector: u32, file: &[u8], policy: Policy) -> Result<Vec<u8>, String> {
    let f = parse_ipod_file(file).map_err(|e| e.to_string())?;
    let mut d = MemDisk(img.to_vec());
    let p = plan(&mut d, sector, None, &f, policy).map_err(|e| e.to_string())?;
    let dir = scratch(&format!("oracle-ours-{name}"));
    let k = keep(&p, &dir).unwrap();
    let r = write(&mut d, &p, None, &k).map_err(|e| e.to_string());
    fs::remove_dir_all(&dir).unwrap();
    r.map(|()| d.0)
}

/// Both write, and the images are equal everywhere
fn same(name: &str, img: &[u8], sector: u32, file: &[u8], policy: Policy) -> Vec<u8> {
    let theirs = ipodpatcher(name, img, sector, file, false);
    assert_eq!(theirs.code, 0, "{name}: ipodpatcher failed: {}", theirs.stderr);
    let ours = writer(name, img, sector, file, policy).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(ours.len(), theirs.image.len());
    if let Some(i) = (0..ours.len()).find(|&i| ours[i] != theirs.image[i]) {
        panic!("{name}: the images differ first at {i:#x}");
    }
    ours
}

fn stock_owner(seed: u64) -> Vec<u8> {
    build(&Layout::owner(0x736000 - 1000, 0), None, seed)
}

/// The owner's Video with a bootloader of `len` already there
fn owner_with(len: u32, seed: u64) -> (Vec<u8>, Vec<u8>) {
    let boot = bootloader(len as usize, seed);
    (build(&Layout::owner(0x736000 + len, 0x736000), Some(&boot), 100 + seed), boot)
}

fn our_file() -> Vec<u8> {
    ipod_file(&bootloader(51_988, 1))
}

#[test]
fn owner_video_first_install() {
    let img = stock_owner(1);
    let out = same("first", &img, 2048, &our_file(), Policy::FirstInstallOnly);
    assert!(out != img);
}

#[test]
fn owner_video_our_bootloader_again() {
    // the same bytes as the file: both leave the disk exactly as it was
    let (img, _) = owner_with(51_988, 1);
    let out = same("again", &img, 2048, &our_file(), Policy::AllowAny);
    assert!(out == img, "the same bootloader again changed the disk");
}

#[test]
fn owner_video_older_rockwheel_bootloader() {
    // shorter, and longer within the same padded sectors
    for (i, len) in [49_000u32, 52_600].into_iter().enumerate() {
        let (img, _) = owner_with(len, 20 + i as u64);
        let out = same(&format!("older-{len}"), &img, 2048, &our_file(), Policy::AllowAny);
        assert!(out != img);
    }
}

#[test]
fn owner_video_unknown_third_party_bootloader() {
    let (img, _) = owner_with(40_000, 30);
    same("unknown", &img, 2048, &our_file(), Policy::AllowAny);
}

#[test]
fn sector_512_video() {
    // stock, Apple's length not on a sector
    let img = build(&Layout::sector512(0x61b8f0, 0), None, 40);
    same("512-first", &img, 512, &our_file(), Policy::FirstInstallOnly);
    // stock, its length exactly on a sector
    let img = build(&Layout::sector512(0x61c000, 0), None, 41);
    same("512-aligned", &img, 512, &our_file(), Policy::FirstInstallOnly);
    // an unknown bootloader there
    let boot = bootloader(30_001, 42);
    let img = build(&Layout::sector512(0x61c000 + 30_001, 0x61c000), Some(&boot), 43);
    same("512-unknown", &img, 512, &our_file(), Policy::AllowAny);
}

#[test]
fn a_bootloader_that_does_not_fit() {
    // 60,000 bytes after 0x736000 run past RSRC at 0x748000: ipodpatcher
    // moves the images after OSOS (diskmove) and rewrites their offsets; the
    // writer refuses and changes nothing
    let img = stock_owner(50);
    let file = ipod_file(&bootloader(60_000, 51));
    let theirs = ipodpatcher("nofit", &img, 2048, &file, false);
    assert_eq!(theirs.code, 0, "{}", theirs.stderr);
    assert!(theirs.stderr.contains("Moving images"), "{}", theirs.stderr);
    let l = Layout::owner(0x736000 - 1000, 0);
    let dir = l.fw_start() + 0x4200;
    let rsrc_after = u32::from_le_bytes(theirs.image[dir + 40 + 12..dir + 40 + 16].try_into().unwrap());
    assert!(rsrc_after > 0x748000, "{rsrc_after:#x}");
    let e = writer("nofit", &img, 2048, &file, Policy::FirstInstallOnly).unwrap_err();
    assert!(e.contains("past the next image"), "{e}");
}

#[test]
fn bad_files_are_refused_by_both() {
    let img = stock_owner(60);
    let mut wrong_sum = our_file();
    wrong_sum[3] ^= 1;
    let mut wrong_model = our_file();
    wrong_model[4..8].copy_from_slice(b"ipco");
    for (name, file) in [("sum", wrong_sum), ("model", wrong_model)] {
        let theirs = ipodpatcher(&format!("bad-{name}"), &img, 2048, &file, false);
        assert_ne!(theirs.code, 0, "{name}");
        assert!(theirs.image == img, "{name}: ipodpatcher refuses before writing");
        assert!(writer(name, &img, 2048, &file, Policy::FirstInstallOnly).is_err());
    }
}

/// The bytes after the bootloader, to the end of its last sector, come from
/// ipodpatcher's buffer. A fresh 8 MB malloc is zeros, and the writer writes
/// zeros; with a buffer full of 0xa5 those bytes, and only those, differ.
#[test]
fn only_the_padding_comes_from_ipodpatchers_buffer() {
    let img = stock_owner(70);
    let l = Layout::owner(0x736000 - 1000, 0);
    let poisoned = ipodpatcher("poison", &img, 2048, &our_file(), true);
    assert_eq!(poisoned.code, 0);
    let ours = writer("poison", &img, 2048, &our_file(), Policy::FirstInstallOnly).unwrap();
    let diff: Vec<usize> = (0..ours.len()).filter(|&i| ours[i] != poisoned.image[i]).collect();
    let start = l.osos_data() + 0x736000 + 51_988;
    let end = l.osos_data() + 0x736000 + 53_248;
    assert_eq!(diff.first(), Some(&start));
    assert_eq!(diff.last(), Some(&(end - 1)));
    assert!(diff.iter().all(|&i| poisoned.image[i] == 0xa5));
}
