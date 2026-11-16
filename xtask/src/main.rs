//! Build steps for the bundle.
//!
//!   cargo xtask record-patcher <dir>
//!       Copies ipodpatcher and ipodpatcher.exe from <dir> (a RockWheel release's
//!       files) into vendor/ipodpatcher/, and bootloader-ipodvideo.ipod into
//!       vendor/bootloader/ (rw-core builds it in), and records their SHA-256
//!       in each folder's SHA256SUMS. The binaries are never committed; the
//!       records are.
//!
//!   cargo xtask prepare [<target triple>]
//!       Puts the bundle's sidecars in app/binaries/ under the names Tauri wants:
//!       rw-helper built in release for the target, and ipodpatcher checked
//!       against the record. The bootloader must be there and recorded too.
//!       On a Mac it also writes app/binaries/rw-helper.sha256: the helper's
//!       SHA-256 with its code signature taken off (signing changes the file;
//!       the code it signs doesn't), which the app checks before root runs
//!       the helper. The triple defaults to TAURI_ENV_TARGET_TRIPLE (set by
//!       `cargo tauri build`), then to the host. For universal-apple-darwin
//!       both Mac architectures are built and joined.
//!
//!   cargo xtask dmg [<path to .app>]
//!       Makes a compressed .dmg of a built .app with `hdiutil makehybrid` and
//!       `hdiutil convert`, which don't mount anything.

use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

const MAC_ARCHS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
const UNIVERSAL: &str = "universal-apple-darwin";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn die(msg: &str) -> ! {
    eprintln!("xtask: {msg}");
    exit(1)
}

fn sha256(path: &Path) -> String {
    let bytes = fs::read(path).unwrap_or_else(|e| die(&format!("{}: {e}", path.display())));
    Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn run(cmd: &mut Command) {
    eprintln!("xtask: {cmd:?}");
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        die("command failed");
    }
}

fn vendor() -> PathBuf {
    root().join("vendor/ipodpatcher")
}

fn bootloader_dir() -> PathBuf {
    root().join("vendor/bootloader")
}

fn record_bootloader(from: &Path) {
    let name = "bootloader-ipodvideo.ipod";
    let dst = bootloader_dir().join(name);
    fs::create_dir_all(bootloader_dir()).unwrap_or_else(|e| die(&e.to_string()));
    fs::copy(from.join(name), &dst).unwrap_or_else(|e| die(&format!("{name}: {e}")));
    let line = format!("{}  {name}\n", sha256(&dst));
    fs::write(bootloader_dir().join("SHA256SUMS"), &line).unwrap_or_else(|e| die(&e.to_string()));
    print!("{line}");
}

/// The recorded bootloader, checked: a bundle never builds without it
fn check_bootloader() {
    let name = "bootloader-ipodvideo.ipod";
    let path = bootloader_dir().join(name);
    if !path.is_file() {
        die("vendor/bootloader/bootloader-ipodvideo.ipod is missing: run `cargo xtask record-patcher <release folder>`");
    }
    let sums = fs::read_to_string(bootloader_dir().join("SHA256SUMS")).unwrap_or_default();
    let want = sums.split_whitespace().next().unwrap_or("");
    if sha256(&path) != want {
        die("vendor/bootloader/bootloader-ipodvideo.ipod isn't the recorded file");
    }
}

/// SHA-256 of a Mac binary with its code signature taken off: sign a copy
/// ad hoc (so that a linker's signature and a codesign one end the same),
/// then remove it. The app's root command does the same before it runs the
/// helper.
fn unsigned_sha256(bin: &Path) -> String {
    let tmp = root().join("target/helper/unsigned-check");
    let _ = fs::remove_file(&tmp);
    fs::copy(bin, &tmp).unwrap_or_else(|e| die(&e.to_string()));
    run(Command::new("codesign").args(["--force", "-s", "-"]).arg(&tmp));
    run(Command::new("codesign").arg("--remove-signature").arg(&tmp));
    let h = sha256(&tmp);
    let _ = fs::remove_file(&tmp);
    h
}

fn record_patcher(from: &Path) {
    record_bootloader(from);
    let mut sums = String::new();
    for name in ["ipodpatcher", "ipodpatcher.exe"] {
        let src = from.join(name);
        let dst = vendor().join(name);
        fs::copy(&src, &dst).unwrap_or_else(|e| die(&format!("{}: {e}", src.display())));
        sums += &format!("{}  {name}\n", sha256(&dst));
    }
    fs::write(vendor().join("SHA256SUMS"), &sums).unwrap_or_else(|e| die(&e.to_string()));
    print!("{sums}");
}

/// The recorded SHA-256 of a vendored ipodpatcher, checked
fn checked_patcher(name: &str) -> PathBuf {
    let path = vendor().join(name);
    if !path.is_file() {
        die(&format!(
            "{} is missing: run `cargo xtask record-patcher <folder of a RockWheel release>` first",
            path.display()
        ));
    }
    let sums = fs::read_to_string(vendor().join("SHA256SUMS")).unwrap_or_default();
    let want = sums
        .lines()
        .filter_map(|l| l.split_once("  "))
        .find(|(_, n)| *n == name)
        .map(|(h, _)| h.to_string())
        .unwrap_or_else(|| die(&format!("no recorded SHA-256 for {name}")));
    let got = sha256(&path);
    if got != want {
        die(&format!("{name} isn't the recorded binary: {got}, recorded {want}"));
    }
    path
}

fn copy_exec(src: &Path, dst: &Path) {
    fs::copy(src, dst).unwrap_or_else(|e| die(&format!("{} -> {}: {e}", src.display(), dst.display())));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dst, fs::Permissions::from_mode(0o755));
    }
}

fn build_helper(triple: &str) -> PathBuf {
    let target_dir = root().join("target/helper");
    run(Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .current_dir(root())
        .args(["build", "--release", "-p", "rw-helper", "--target", triple, "--target-dir"])
        .arg(&target_dir));
    let exe = if triple.contains("windows") { "rw-helper.exe" } else { "rw-helper" };
    target_dir.join(triple).join("release").join(exe)
}

fn prepare(triple: &str) {
    check_bootloader();
    let bin = root().join("app/binaries");
    fs::create_dir_all(&bin).unwrap_or_else(|e| die(&e.to_string()));
    if triple == UNIVERSAL || triple.contains("apple-darwin") {
        let patcher = checked_patcher("ipodpatcher");
        let archs: Vec<&str> = if triple == UNIVERSAL { MAC_ARCHS.to_vec() } else { vec![triple] };
        let mut built = Vec::new();
        for arch in &archs {
            let h = build_helper(arch);
            // tauri-build copies the per-architecture names while compiling
            copy_exec(&h, &bin.join(format!("rw-helper-{arch}")));
            copy_exec(&patcher, &bin.join(format!("ipodpatcher-{arch}")));
            built.push(h);
        }
        let bundled = if triple == UNIVERSAL {
            let out = bin.join(format!("rw-helper-{UNIVERSAL}"));
            run(Command::new("lipo").arg("-create").arg("-output").arg(&out).args(&built));
            copy_exec(&patcher, &bin.join(format!("ipodpatcher-{UNIVERSAL}")));
            out
        } else {
            bin.join(format!("rw-helper-{triple}"))
        };
        let h = unsigned_sha256(&bundled);
        fs::write(bin.join("rw-helper.sha256"), format!("{h}\n")).unwrap_or_else(|e| die(&e.to_string()));
        eprintln!("xtask: rw-helper without its signature: {h}");
    } else if triple.contains("windows") {
        let patcher = checked_patcher("ipodpatcher.exe");
        let h = build_helper(triple);
        copy_exec(&h, &bin.join(format!("rw-helper-{triple}.exe")));
        copy_exec(&patcher, &bin.join(format!("ipodpatcher-{triple}.exe")));
    } else {
        die(&format!("no bundle for {triple}"));
    }
    eprintln!("xtask: sidecars for {triple} are in {}", bin.display());
}

fn host_triple() -> String {
    let out = Command::new("rustc").arg("-vV").output().unwrap_or_else(|e| die(&e.to_string()));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        .unwrap_or_else(|| die("no host triple"))
}

fn dmg(app: &Path) {
    let name = app.file_stem().and_then(|n| n.to_str()).unwrap_or_else(|| die("no .app name"));
    let version = env!("CARGO_PKG_VERSION");
    let out_dir = app.parent().unwrap().parent().unwrap().join("dmg");
    fs::create_dir_all(&out_dir).unwrap_or_else(|e| die(&e.to_string()));
    let stage = out_dir.join("stage");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).unwrap();
    // ditto keeps the bundle's signature, links and modes as they are
    run(Command::new("ditto").arg(app).arg(stage.join(format!("{name}.app"))));
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", stage.join("Applications")).unwrap();
    // The volume's icon: .VolumeIcon.icns at its root, and the folder's
    // custom-icon flag, which makehybrid carries into the image's root
    // folder. Nothing is mounted.
    fs::copy(root().join("app/icons/icon.icns"), stage.join(".VolumeIcon.icns")).unwrap_or_else(|e| die(&e.to_string()));
    match Command::new("/usr/bin/SetFile").args(["-a", "C"]).arg(&stage).status() {
        Ok(s) if s.success() => {}
        _ => eprintln!("xtask: SetFile isn't there (Xcode's command line tools): the image keeps the default volume icon"),
    }
    let raw = out_dir.join("raw.dmg");
    let _ = fs::remove_file(&raw);
    let arch = if app.to_string_lossy().contains(UNIVERSAL) { "universal" } else { std::env::consts::ARCH };
    let out = out_dir.join(format!("{}_{version}_{arch}.dmg", name.replace(' ', "-")));
    let _ = fs::remove_file(&out);
    run(Command::new("hdiutil")
        .args(["makehybrid", "-hfs", "-default-volume-name", name, "-o"])
        .arg(&raw)
        .arg(&stage));
    run(Command::new("hdiutil")
        .args(["convert", "-format", "UDZO", "-imagekey", "zlib-level=9", "-o"])
        .arg(&out)
        .arg(&raw));
    let _ = fs::remove_file(&raw);
    let _ = fs::remove_dir_all(&stage);
    println!("{}", out.display());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["record-patcher", dir] => record_patcher(Path::new(dir)),
        ["prepare"] => {
            let t = std::env::var("TAURI_ENV_TARGET_TRIPLE").unwrap_or_else(|_| host_triple());
            prepare(&t)
        }
        ["prepare", triple] => prepare(triple),
        ["dmg", app] => dmg(Path::new(app)),
        ["dmg"] => dmg(&root().join(format!(
            "target/{UNIVERSAL}/release/bundle/macos/RockWheel.app"
        ))),
        _ => die("usage: cargo xtask record-patcher <dir> | prepare [<triple>] | dmg [<app>]"),
    }
}
