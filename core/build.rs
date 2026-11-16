//! The bootloader the app and the helper write, built in: the file recorded
//! by `cargo xtask record-patcher` in vendor/bootloader/. It is checked
//! against rw_core::bootloaders' table when used, never trusted for its name.
//! A build without it (a fresh checkout's tests) builds in nothing, and then
//! a first install takes the release's checked file (the app) or refuses
//! (the helper).

use std::path::PathBuf;

fn main() {
    let src = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../vendor/bootloader/bootloader-ipodvideo.ipod");
    println!("cargo:rerun-if-changed={}", src.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("bootloader-ipodvideo.ipod");
    let bytes = std::fs::read(&src).unwrap_or_default();
    std::fs::write(out, bytes).unwrap();
}
