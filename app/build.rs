fn main() {
    // The helper's SHA-256 without its code signature, from `cargo xtask
    // prepare`: on a Mac the root command checks the helper against it
    // before running it. Empty when the helper wasn't prepared (a debug
    // build): the Mac fallback then refuses to run it.
    println!("cargo:rerun-if-changed=binaries/rw-helper.sha256");
    let h = std::fs::read_to_string("binaries/rw-helper.sha256").unwrap_or_default();
    let h = h.trim();
    let h = if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) { h } else { "" };
    println!("cargo:rustc-env=RW_HELPER_SHA256={h}");
    tauri_build::build()
}
