//! Build steps for the bundle.
//!
//!   cargo xtask record-patcher <dir>
//!       Copies ipodpatcher and ipodpatcher.exe from <dir> (a RockWheel release's
//!       files) into vendor/ipodpatcher/, and the bootloaders
//!       bootloader-ipodvideo.ipod and bootloader-ipodcolor.ipod, those <dir>
//!       has, into vendor/bootloader/ (rw-core builds them in), and records
//!       their SHA-256 in each folder's SHA256SUMS. A bootloader <dir> hasn't
//!       (a release before 1.5 has no photo's) stays as vendored. The
//!       binaries are never committed; the records are.
//!
//!   cargo xtask prepare [<target triple>]
//!       Puts the bundle's sidecars in app/binaries/ under the names Tauri wants:
//!       rw-helper built in release for the target, and ipodpatcher checked
//!       against the record. Both bootloaders must be there and recorded too.
//!       On a Mac it also writes app/binaries/rw-helper.sha256: the helper's
//!       SHA-256 with its code signature taken off (signing changes the file;
//!       the code it signs doesn't), which the app checks before root runs
//!       the helper. The triple defaults to TAURI_ENV_TARGET_TRIPLE (set by
//!       `cargo tauri build`), then to the host. For universal-apple-darwin
//!       both Mac architectures are built and joined.
//!       It also builds the Last.fm helper: on a Mac its own app,
//!       app/binaries/RockWheel Last.fm.app (tauri.bundle.json puts it in
//!       Contents/Library/LoginItems), on Windows
//!       app/binaries/agent/rw-lastfm-agent.exe. RW_LASTFM_CONFIG, the path of
//!       a cargo config file, gives that build the Last.fm API account.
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

/// The bootloaders rw-core builds in, one per model
const BOOTLOADERS: [&str; 2] = ["bootloader-ipodvideo.ipod", "bootloader-ipodcolor.ipod"];

fn record_bootloader(from: &Path) {
    fs::create_dir_all(bootloader_dir()).unwrap_or_else(|e| die(&e.to_string()));
    let mut sums = String::new();
    for name in BOOTLOADERS {
        let dst = bootloader_dir().join(name);
        if from.join(name).is_file() {
            fs::copy(from.join(name), &dst).unwrap_or_else(|e| die(&format!("{name}: {e}")));
        } else if name == BOOTLOADERS[0] {
            die(&format!("{name} isn't in {}", from.display()));
        }
        if dst.is_file() {
            sums += &format!("{}  {name}\n", sha256(&dst));
        }
    }
    fs::write(bootloader_dir().join("SHA256SUMS"), &sums).unwrap_or_else(|e| die(&e.to_string()));
    print!("{sums}");
}

/// The recorded bootloaders, checked: a bundle never builds without them
fn check_bootloader() {
    let sums = fs::read_to_string(bootloader_dir().join("SHA256SUMS")).unwrap_or_default();
    for name in BOOTLOADERS {
        let path = bootloader_dir().join(name);
        if !path.is_file() {
            die(&format!("vendor/bootloader/{name} is missing: run `cargo xtask record-patcher <release folder>`"));
        }
        let want = sums.lines().filter_map(|l| l.split_once("  ")).find(|(_, n)| *n == name).map(|(h, _)| h);
        if want != Some(sha256(&path).as_str()) {
            die(&format!("vendor/bootloader/{name} isn't the recorded file"));
        }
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

/// The Last.fm helper in release for `triple`. With RW_LASTFM_CONFIG set to
/// a cargo config file (the owner's `.cargo/lastfm-secrets.toml`), it is
/// passed to cargo, which gives the build the Last.fm API account; this
/// program never reads that file.
fn build_agent(triple: &str) -> PathBuf {
    let target_dir = root().join("target/agent");
    let mut cmd = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    cmd.current_dir(root());
    if let Some(cfg) = std::env::var_os("RW_LASTFM_CONFIG") {
        cmd.arg("--config").arg(cfg);
    }
    run(cmd.args(["build", "--release", "-p", "rw-lastfm-agent", "--target", triple, "--target-dir"]).arg(&target_dir));
    let exe = if triple.contains("windows") { "rw-lastfm-agent.exe" } else { "rw-lastfm-agent" };
    target_dir.join(triple).join("release").join(exe)
}

/// The helper's own app, which RockWheel.app carries in
/// Contents/Library/LoginItems: an agent (LSUIElement) with its own
/// identifier, signed ad hoc here like the rest of a local build
fn agent_app(bin: &Path, exe: &Path) {
    let app = bin.join(AGENT_APP);
    let _ = fs::remove_dir_all(&app);
    let contents = app.join("Contents");
    for d in ["MacOS", "Resources"] {
        fs::create_dir_all(contents.join(d)).unwrap_or_else(|e| die(&e.to_string()));
    }
    copy_exec(exe, &contents.join("MacOS/rw-lastfm-agent"));
    fs::copy(root().join("app/icons/icon.icns"), contents.join("Resources/icon.icns")).unwrap_or_else(|e| die(&e.to_string()));
    let version = env!("CARGO_PKG_VERSION");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key><string>en</string>
	<key>CFBundleDisplayName</key><string>RockWheel Last.fm</string>
	<key>CFBundleExecutable</key><string>rw-lastfm-agent</string>
	<key>CFBundleIconFile</key><string>icon.icns</string>
	<key>CFBundleIdentifier</key><string>io.github.ssarkisy.rockwheel-installer.lastfm</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleName</key><string>RockWheel Last.fm</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>{version}</string>
	<key>CFBundleVersion</key><string>{version}</string>
	<key>LSMinimumSystemVersion</key><string>11.0</string>
	<key>LSUIElement</key><true/>
	<key>NSHumanReadableCopyright</key><string>GPL-3.0-or-later</string>
</dict>
</plist>
"#
    );
    fs::write(contents.join("Info.plist"), plist).unwrap_or_else(|e| die(&e.to_string()));
    fs::write(contents.join("PkgInfo"), "APPL????").unwrap_or_else(|e| die(&e.to_string()));
    run(Command::new("codesign").args(["--force", "--sign", "-"]).arg(&app));
}

/// The helper app's folder name in app/binaries and in the bundle
const AGENT_APP: &str = "RockWheel Last.fm.app";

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
        let agents: Vec<PathBuf> = archs.iter().map(|a| build_agent(a)).collect();
        let agent = if triple == UNIVERSAL {
            let out = root().join("target/agent/rw-lastfm-agent-universal");
            run(Command::new("lipo").arg("-create").arg("-output").arg(&out).args(&agents));
            out
        } else {
            agents[0].clone()
        };
        agent_app(&bin, &agent);
    } else if triple.contains("windows") {
        let patcher = checked_patcher("ipodpatcher.exe");
        let h = build_helper(triple);
        copy_exec(&h, &bin.join(format!("rw-helper-{triple}.exe")));
        copy_exec(&patcher, &bin.join(format!("ipodpatcher-{triple}.exe")));
        // installed beside RockWheel.exe (tauri.windows.conf.json's resources)
        let agent = build_agent(triple);
        fs::create_dir_all(bin.join("agent")).unwrap_or_else(|e| die(&e.to_string()));
        copy_exec(&agent, &bin.join("agent/rw-lastfm-agent.exe"));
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
