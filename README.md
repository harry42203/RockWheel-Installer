# RockWheel, the app

The RockWheel app (this repository, RockWheel-Installer) is a window that installs and updates [RockWheel](https://github.com/ssarkisy/RockWheel)
on an iPod Video, for macOS and Windows. It finds the iPod, shows the installed
and the latest version, checks the iPod's disk, and updates RockWheel on an
iPod that already starts it: the release by its exact tag (or a folder), the
room check, the copy, a check of the copy read back from the iPod, and the
eject. A first install also writes the bootloader, by ipodpatcher's own steps.
Its Options sheet adds or takes off the extra games, as the scripts'
`--games` and `--no-games` do, and brings playlist folders over from Music or
iTunes, as their `--folders` does. A Mac-formatted iPod is refused with what to
do: the window doesn't convert it.

The app is called RockWheel wherever a person sees it. Its bundle identifier
stays `io.github.ssarkisy.rockwheel-installer`, so its data folder, the
permissions macOS gave it and its keychain entries carry over from the builds
named RockWheel Installer.

This README is for developers.

## Where things are

| Path | What |
|---|---|
| `core/` | `rw-core`: the engine, no window code. Finding the iPod (`discover/`), the main screen's rules (`state.rs`), versions (`version.rs`), the latest release with its one-hour cache (`release.rs`), parsers for `ipodpatcher --list` (`patcher.rs`) and for the partition table and image directory (`fwpart.rs`), the helper's arguments and report (`inspect.rs`). |
| `core/src/source.rs`, `archive.rs`, `bootloaders.rs` | The files: a release by exact tag with SHA256SUMS and SHA256SUMS-games checked and a cache by tag, or a folder (install.sh's `--from`); rockbox.zip's entries, checked before anything is written; the bootloaders the app knows, by hash. |
| `core/src/install.rs`, `volume.rs` | The copy and its check: the room formula, another Rockbox moved aside, the `.install-incomplete` mark, temporary name and rename per file, rockbox.ipod last, the CRC32 check read past the computer's cache, one rewrite on a mismatch. Tests run on folders, on FAT32 image files (the `fatfs` crate, in-process) and through injected faults (`testvol.rs`). |
| `core/src/authopen.rs`, `diskinfo.rs`, `mac_volume.rs`, `eject.rs` | Mac: the disk opened through `/usr/libexec/authopen` and read in the app's process; the volume's remount before the check. Both systems: what the disk says (model, bootloader by hash), and the eject. |
| `core/src/bootwrite.rs`, `core/oracle/` | The bootloader's write: exactly ipodpatcher's `add_bootloader` for the Video, without its image moving, with a backup on the computer first, an identity check right before, a read-back and a restore. The oracle test compiles ipodpatcher.c (vendored, unchanged) against a file-backed I/O layer and requires the same resulting image, byte for byte. It needs `cc`. |
| `core/src/folders.rs`, `core/src/folders/read-folders.ps1` | Playlist folders: install.sh's AppleScript (osascript) on a Mac; on Windows install.ps1's iTunes COM code, as `read-folders.ps1` beside the app in Program Files, run by PowerShell 5.1 with `-File` and printing hex digits; the answer parsed and checked, and `.rockbox/playlist_folders.txt` written whole under a temporary name and renamed. The tests run osascript on scripts that only return fixtures, never on Music; with PowerShell 7 at hand (`RW_PWSH`), the script runs against a stub of iTunes. |
| `core/src/report.rs` | "Copy Report": the text for an issue, without the serial number, the computer's name or home paths. |
| `core/src/bin/rw-core-cli.rs` | A test CLI: `state`, `volume <folder>`, `latest`, `parse-list <file>`, `read-image <file>`, `fetch <tag>`, `plan`/`install`/`check --volume <folder> (--tag <tag> \| --from <path>) [--games keep\|add\|remove]`, `mark <folder>`, `folders <saved answer> [--hex] [--volume <folder>]`. It runs on folders only and refuses anything under /Volumes. |
| `helper/` | `rw-helper`, the only part that runs with administrator rights. It takes an action and a disk number (`inspect PhysicalDrive2`; `add-bootloader PhysicalDrive2 <volume serial>`), nothing else, and writes into the empty launch folder it is started in, every file created new. `inspect` reads (the bundled ipodpatcher's `--list`, and the directory directly); `add-bootloader` writes the bootloader built into it with `rw_core::bootwrite` on its own descriptor, on a first install (Windows, and a Mac where authopen can't write), and returns its plan as the backup. On a Mac root runs only a private copy of the helper, checked against a SHA-256 built into the app. |
| `app/` | The Tauri 2 app. `src/` has the commands, the run of an update (`flow.rs`) and the elevation for the helper (`elevate.rs`: `ShellExecuteExW` "runas" on Windows; the osascript path, unused on a Mac now); `ui/` is static HTML, CSS and JS, with every string in `ui/strings.js`. |
| `app/tauri.conf.json` | The app's configuration. `app/tauri.bundle.json` adds the two sidecars (`rw-helper`, `ipodpatcher`) for bundling; `app/tauri.windows.conf.json`, which Tauri merges for a Windows target, adds `read-folders.ps1` to the resources, so that the setup puts it beside the app. |
| `xtask/` | Build steps: `cargo xtask record-patcher`, `prepare`, `dmg` (the disk image, with the app's icon as its volume icon). |
| `app/icons/`, `scripts/make-icons.py` | The app's icons and their SVG sources: the 1024 px master on macOS's icon grid, a Windows master, and the 16 and 32 px icons drawn on their own pixel grid. The script makes `icon.icns`, `icon.ico` and Tauri's PNGs from them (rsvg-convert, and iconutil on a Mac). |
| `vendor/ipodpatcher/SHA256SUMS`, `vendor/bootloader/SHA256SUMS` | The SHA-256 of the ipodpatcher binaries that go into the bundle, and of the bootloader rw-core builds in. The binaries themselves are not committed. |
| `scripts/sign-mac.sh` | Signing and notarization with your own Developer ID. |
| `deny.toml`, `deny-gplv2.toml` | Licence checks: the whole workspace for the app (GPLv3), and the engine, the helper and the Last.fm crate each on their own (GPLv2). |

## What you need

- Rust stable (`rustup`), and the Tauri CLI: `cargo install tauri-cli --version '^2' --locked`.
- Mac: Xcode's Command Line Tools; for a universal build, `rustup target add x86_64-apple-darwin`.
- Windows: Rust with the MSVC toolchain (Visual Studio Build Tools, "Desktop development with C++"). WebView2 is part of Windows 11; the setup installs it on Windows 10 when it's missing.
- Windows setup made on a Mac (experimental in Tauri): `rustup target add x86_64-pc-windows-gnu`, and `brew install mingw-w64 nsis`.

Node isn't needed: the window is static files.

## Building

The ipodpatcher binaries and the bootloader come from a RockWheel release,
once per new release of them:

    cargo xtask record-patcher "<release folder with ipodpatcher, ipodpatcher.exe and bootloader-ipodvideo.ipod>"

This copies them into `vendor/ipodpatcher/` and `vendor/bootloader/` and
writes their SHA-256 into each folder's `SHA256SUMS`. A bundle build refuses
files that don't match it. rw-core builds the bootloader in; it is also
checked against `core/src/bootloaders.rs`'s table wherever it is used.

Tests, lints, licences and a debug build:

    cargo test --workspace
    cargo clippy --workspace --all-targets
    cargo deny check
    for c in core helper lastfm; do cargo deny --manifest-path $c/Cargo.toml --config deny-gplv2.toml check; done
    cargo build --workspace

The tests touch no disk: the volume is a folder in the temporary directory or
a FAT32 image file read and written in-process.

The Mac app, universal and ad-hoc signed, then its disk image:

    cargo tauri build --target universal-apple-darwin --config app/tauri.bundle.json --bundles app
    cargo xtask dmg

The app is `target/universal-apple-darwin/release/bundle/macos/RockWheel.app`,
the image is in `…/bundle/dmg/`. `cargo xtask dmg` uses `hdiutil makehybrid`, which
mounts nothing. Tauri's own `--bundles dmg` works too, but mounts a temporary image
under /Volumes and asks Finder to arrange its window (macOS asks once to let the
terminal control Finder).

The Windows setup, on Windows:

    cargo tauri build --config app/tauri.bundle.json --bundles nsis

or on a Mac, with mingw-w64 and NSIS:

    cargo tauri build --target x86_64-pc-windows-gnu --config app/tauri.bundle.json --bundles nsis

The setup is `target/<target>/release/bundle/nsis/RockWheel_<version>_x64-setup.exe`.
It installs for all users, under Program Files: the helper runs as administrator,
so it must not sit in a folder the user can write to.

`--config app/tauri.bundle.json` runs `cargo xtask prepare` first, which builds
`rw-helper` in release for the target and puts it and ipodpatcher into
`app/binaries/` under the names Tauri expects.

## Signing a Mac build

    scripts/sign-mac.sh "Developer ID Application: Your Name (TEAMID)" <notarytool profile>

It builds, signs the helpers and the app with hardened runtime and a timestamp,
notarizes and staples the app, makes the disk image, then signs, notarizes and
staples that too. The profile is one made once with `xcrun notarytool store-credentials`.

Checks afterwards:

    codesign --verify --deep --strict --verbose=2 "RockWheel.app"
    spctl --assess --type execute --verbose=4 "RockWheel.app"
    xcrun stapler validate "RockWheel.app"

The app runs without App Sandbox: raw disk access and the password dialog aren't
available inside one. It is therefore distributed outside the Mac App Store.

The app's signature carries `app/Entitlements.plist`: the hardened runtime's
`com.apple.security.automation.apple-events`, which lets macOS ask the person
whether the installer may read Music's playlists (Playlist folders). The text
of that question is `NSAppleEventsUsageDescription` in `app/Info.plist`, which
the build merges into the bundle. `scripts/sign-mac.sh` passes the entitlements
for the app only, not for the two helpers.

## Trying the window without an iPod

A debug build takes `RW_DEV_VOLUME=<folder>`: the folder stands for the music
volume of one FAT32 iPod, and no disk is looked at. An update then runs on
the folder, without the disk check and the eject.

    RW_DEV_VOLUME=/tmp/IPOD cargo run -p rockwheel-installer

`rw-core-cli volume <folder>` prints the same state in a terminal, and
`rw-core-cli install --volume <folder> --from <release folder>` runs the copy
and its check on the folder.

## Network

The window makes one request when it opens: `releases/latest` of the firmware
repository, with `User-Agent: RockWheel-Installer/<version>` and nothing that
identifies the computer, the iPod or the person. The answer is kept for an hour
with its ETag. An update downloads that release's files by their exact tag
(`releases/download/<tag>/…`) and keeps them in the app's cache folder. TLS is
the system's (Security.framework, SChannel).

## Licence

The source code is under the GNU General Public License, version 2 or (at
your option) any later version: see LICENSE.

The built app (RockWheel.app, the Windows setup) is distributed
under the GNU General Public License, version 3 or later: see LICENSE-GPL-3.0.
It links Tauri's window library `tao`, which is under the Apache License 2.0
only (and `dpi`, under "Apache-2.0 AND MIT"). Apache-2.0 is compatible with
GPLv3 but not with GPLv2, and "or later" lets the whole be distributed under
version 3. The app bundle carries both licence texts.

The engine (`core/`), the helper (`helper/`) and the Last.fm crate
(`lastfm/`) contain nothing under Apache-2.0 alone and stay usable under
GPLv2: `deny-gplv2.toml` checks each of them on its own.
