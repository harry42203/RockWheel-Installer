//! The bootloaders the app and the helper write, built in: the files
//! recorded by `cargo xtask record-patcher` in vendor/bootloader/, one per
//! iPod (bootloader-ipodvideo.ipod, bootloader-ipodcolor.ipod). They are
//! checked against rw_core::bootloaders' table when used, never trusted for
//! their name. A build without one (a fresh checkout's tests) builds in
//! nothing for that iPod, and then a first install takes the release's
//! checked file (the app) or refuses (the helper).

use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../vendor/bootloader");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    for name in ["bootloader-ipodvideo.ipod", "bootloader-ipodcolor.ipod"] {
        let src = dir.join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        let bytes = std::fs::read(&src).unwrap_or_default();
        std::fs::write(out.join(name), bytes).unwrap();
    }
}
