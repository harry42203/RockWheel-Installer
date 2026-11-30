# RockWheel, the app

The RockWheel app (this repository, RockWheel-Installer) is a window that installs and updates [RockWheel](https://github.com/ssarkisy/RockWheel)
on an iPod Video or, since 2.0, an iPod photo, for macOS, Windows and Linux. It finds the iPod, shows the installed
and the latest version, checks the iPod's disk, and updates RockWheel on an
iPod that already starts it: the release by its exact tag (or a folder), the
room check, the copy, a check of the copy read back from the iPod, and the
eject. A first install also writes the bootloader, by ipodpatcher's own steps.
The iPod's card has an Eject button (⏏), as do the done screens: it lets the
Last.fm helper finish a send and holds the next one off, then ejects the whole
disk, and says which process holds it when one does.
Its Options column, always beside the main screen, adds or takes off the extra games, as the scripts'
`--games` and `--no-games` do, brings playlist folders over from Music or
iTunes, as their `--folders` does, and makes the covers of songs added
without syncing for the iPod to take at its next Updating Library. On a Mac
it converts a Mac-formatted iPod to FAT32 after the person types ERASE, as
install.sh does, then installs; on Windows such an iPod is refused with what
to do (restore it in iTunes on that PC), and on Linux too (restore it in
iTunes on a Windows PC). On Linux, Bring Over isn't offered: there is no Music
or iTunes to read. `rockwheel-cli` does the same install and update in a
terminal on Linux ("Linux" below).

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
| `core/src/model.rs` | The two iPods: the Video (`ipodvideo`, model 0xb0) and the photo (`ipodcolor`, 0x60): their `.ipod` headers, the release's file names for each, and which one a volume says it is (its firmware's target, SysInfoExtended, SysInfo). |
| `core/src/bootwrite.rs`, `core/oracle/` | The bootloader's write: exactly ipodpatcher's `add_bootloader` for the Video and the photo, its image moving included (the photo's AUPD follows its firmware directly, so every write there moves it), with a backup on the computer first (the moved bytes too: up to 16 MB as hex in its JSON, more in a binary `moved.bin` beside it, checked chunk by chunk, after a check that the computer has room, and removed once the write is settled), an identity check right before, a read-back and a restore. The oracle test compiles ipodpatcher.c (vendored, unchanged) against a file-backed I/O layer and requires the same resulting image, byte for byte. It needs `cc`. Two ignored tests do the same on dumps of a real photo's firmware partition (`RW_PHOTO_DUMPS`, `RW_PHOTO_V40`; read only), one of them against what ipodpatcher did on that iPod. |
| `core/src/convert.rs`, `core/oracle/convert.c`, `core/oracle/newfs-shim.c` | A Mac-formatted iPod to FAT32: ipodpatcher's `--convert` partition table (the MBR in sector 0, the Apple map's sectors zeroed) and the music partition's FAT32 exactly as Apple's `newfs_msdos` writes it with install.sh's options (32 KB clusters, the first FAT and the clusters on 4 MiB, wipefs's zeros), on the whole-disk descriptor; only a map it knows (the map itself, free space, one firmware partition, one HFS+ partition after it), only when the bootloader's write would follow, the identity checked right before, the table read back and put back, the format read back. One oracle test compiles ipodpatcher.c's `write_dos_partition_table` against the file-backed I/O layer and requires the same table; an ignored one (macOS) runs Apple's own `newfs_msdos` on image files (a copied, ad-hoc signed x86_64 slice under Rosetta, with a shim that answers the disk ioctls for one file and refuses any device) and requires the same sectors; another (`RW_MACPOD_HEAD`) reads the head of the owner's Video from before its conversion. |
| `core/src/folders.rs`, `core/src/folders/read-folders.ps1` | Playlist folders: install.sh's AppleScript (osascript) on a Mac; on Windows install.ps1's iTunes COM code, as `read-folders.ps1` beside the app in Program Files, run by PowerShell 5.1 with `-File` and printing hex digits; the answer parsed and checked, and `.rockbox/playlist_folders.txt` written whole under a temporary name and renamed. The tests run osascript on scripts that only return fixtures, never on Music; with PowerShell 7 at hand (`RW_PWSH`), the script runs against a stub of iTunes. |
| `core/src/sysinfo.rs`, `itunesdb.rs` | The device card: the iPod's family from `SysInfoExtended`, read as a stream of plist events with its nesting capped, and its name, the master playlist's title in `iTunesDB`, by a bounded walk of its records. Both are read as the user, without following a link; anything malformed gives the defaults. |
| `core/src/covers/` | Covers for the songs outside Finder, made on the computer for the iPod's next Updating Library: each song's own picture where the firmware's parsers find it (`tags.rs`, checked against the firmware's `warble -m`), else its folder's image by the firmware's search (`folder.rs`); decoded (JPEG baseline and progressive, PNG, BMP) and made into every part the iPod makes, at its screen's sizes, with the firmware's rounding and colour (`pictures.rs`); written as `.rockbox/covers_inbox.dat` under a temporary name, given the time the reading began less 2 s, and renamed (`inbox.rs`). Music files are only read. Room short, the pictures the iPod can't read itself go first; no room, no file. It is rw-core's default `covers` feature: the privileged helper and the Last.fm helper are built without it and without its decoders. |
| `core/src/udisks.rs`, `discover/linux.rs`, `linux_disk.rs`, `linux_prepare.rs` | Linux: udisks2 over the system bus (libdbus, the `dbus` crate), for everything an ordinary user may not do: the iPod found (a whole SCSI disk whose drive says Apple iPod, its FAT32 volume, its USB product ID from sysfs), the disk opened by udisks2 with polkit's password and the descriptor handed over (as authopen does), O_DIRECT so that every read comes from the iPod, the volumes unmounted and mounted again around the bootloader's write on an exclusive (O_EXCL) read-write descriptor, the eject (unmount, then power off). `linux_prepare.rs` is the Mac's disk check and first install, for the window and `rockwheel-cli` alike. The parsing is tested on every system; ignored tests run the whole first install through a running udisks2 on loop devices, at 512 and 2048 bytes a sector. |
| `cli/` | `rockwheel-cli`, the installer in a terminal, on Linux: `status`, `install [--tag <tag> \| --from <path>] [--games add\|remove] [--reinstall] [--no-eject] [--yes]`, `check`, `covers [--dry-run]`, `eject`. The window's steps, on rw-core, with the window's cache and data folders. |
| `core/src/report.rs` | "Copy Report": the text for an issue, without the serial number, the computer's name or home paths. |
| `core/src/bin/rw-core-cli.rs` | A test CLI: `state`, `volume <folder>`, `latest`, `parse-list <file>`, `read-image <file>`, `fetch <tag>`, `plan`/`install`/`check --volume <folder> (--tag <tag> \| --from <path>) [--games keep\|add\|remove]`, `mark <folder>`, `folders <saved answer> [--hex] [--volume <folder>]`, `covers --volume <folder> [--dry-run] [--free <bytes>]`, `covers-tags <file>...`. It runs on folders only and refuses anything under /Volumes. |
| `helper/` | `rw-helper`, the only part that runs with administrator rights. It takes an action and a disk number (`inspect PhysicalDrive2`; `add-bootloader PhysicalDrive2 <volume serial>`; on a Mac `convert disk4 <identity>`), nothing else, and writes into the empty launch folder it is started in, every file created new. `inspect` reads (the bundled ipodpatcher's `--list`, and the directory directly); `add-bootloader` writes the bootloader built into it with `rw_core::bootwrite` on its own descriptor, on a first install (Windows, and a Mac where authopen can't write), and returns its plan as the backup. `convert` (a Mac where authopen can't write) converts a Mac-formatted iPod with `rw_core::convert`, only the disk whose plan has the identity the app read. On a Mac root runs only a private copy of the helper, checked against a SHA-256 built into the app. |
| `lastfm/` | `rw-lastfm`: the Last.fm helper's core. It reads the iPod's `.scrobbler.log`, signs in through the browser (desktop auth, the session in the Keychain, Credential Manager or the Linux desktop's keyring), sends the plays in batches with a ledger so nothing goes twice, and empties the log (to zero bytes: the firmware starts it again with its header). `rw-lastfm` is its test CLI. |
| `agent/` | `rw-lastfm-agent`, the Last.fm helper. It is a small native program with no WebView and an icon in the menu bar (Mac), the notification area (Windows) or the panel's system tray (Linux) while "Send my plays to Last.fm" is on. When a RockWheel iPod is mounted (DiskArbitration, `WM_DEVICECHANGE`, udisks2's signals), it sends its log with `rw-lastfm`; plays left unanswered go again 10 minutes later while it stays connected. Its menu has the last send, Send Now (which always answers, with a notification or, where they aren't shown, an alert), Open RockWheel…, Start at Login and Quit. Start at login is SMAppService on macOS 13 and later, a LaunchAgent on 11 and 12, the user's Run key on Windows and an XDG autostart entry on Linux, always read back from the system. On a Mac it is its own app, `RockWheel.app/Contents/Library/LoginItems/RockWheel Last.fm.app`; on Windows `rw-lastfm-agent.exe` sits beside the app, and on Linux `rw-lastfm-agent` beside `RockWheel` ("Linux" below). The window runs its commands (`sign-in`, `sign-out`, `login-item`, `send-now`, `info`) and shares its files in rw-lastfm's data folder (`agent/src/files.rs`), so only the helper's own program touches the session. Its menu and notifications use the window's catalog messages `lastfm.agent`, which the window writes into its settings. The helper formats them itself (`message.rs`, `plural.rs`, checked against `Intl.PluralRules`); without them it uses English. On a Mac it logs what macOS answers about its notifications and writes their state (`notifications.json`); when they are on in Options and off in System Settings, Options says so beside a button to the helper's own page there. |
| `app/ui/i18n.js`, `app/ui/i18n/` | The window's languages. A catalog per language (`<tag>.js`: strict JSON inside `I18N.add`) with ICU-style messages (`{name}`, `{n, plural, …}` with each CLDR category of the language, `{x, select, …}`), English (UK) as the source and fallback; `args.js` names the arguments of the messages the window calls as functions. The language follows the system's preferred languages (asked from Rust) unless one is chosen in Options. Apostrophes are literal: there is no ICU quoting. `app/tests/i18n.rs` checks every catalog against English (keys, arguments, plural categories, selects, the file's exact template) and that each one is in the bundles; with deno installed it also runs `app/tests/i18n-check.js`, which formats every message with i18n.js itself and checks the language matching. To add a language: add its catalog, its line in `i18n.js`'s `LANGS`, its CLDR categories in the test, and its entry in `app/i18n-bundle.json` (its NSIS language or null, and its `.lproj` if that isn't its tag); for an NSIS language Tauri doesn't wire, add `app/nsis/<Language>.nsh` with Tauri's 27 strings. Then run `python3 -I scripts/make-infoplist-strings.py`, which writes the `InfoPlist.strings` and `tauri.conf.json`'s lists of them and of the setup's languages. |
| `app/macos/*.lproj`, `app/nsis/`, `app/i18n-bundle.json` | macOS's own texts per language (`InfoPlist.strings`: the Music and removable-volume questions), made from the catalogs by `scripts/make-infoplist-strings.py`; NSIS strings for the setup's languages Tauri has no file for, and Hebrew, whose file Tauri 2.10 ships but doesn't use; each catalog's `.lproj` and NSIS language. |
| `app/` | The Tauri 2 app. `src/` has the commands, the run of an update (`flow.rs`), the app's own updates (`updater.rs`, "Updates" below), the run of the covers for songs added without syncing (`covers.rs`: no install or Bring Over meanwhile, the Last.fm helper held off, Stop with nothing written) and the elevation for the helper (`elevate.rs`: `ShellExecuteExW` "runas" on Windows; the osascript path, unused on a Mac now), the words the window hands the Rust side for the password prompts, the folder picker and the Mac's menu bar (`texts.rs`, `menu.rs`); `ui/` is static HTML, CSS and JS, with its words in `ui/i18n/`. |
| `app/tauri.linux.conf.json` | Linux's bundles (deb, rpm, AppImage), which need udisks2. `app/tauri.bundle.linux.json` adds the Last.fm helper beside the app for a bundle build, as `app/tauri.bundle.json` adds the Mac's and Windows' sidecars. |
| `app/tauri.conf.json` | The app's configuration. `app/tauri.bundle.json` adds the two sidecars (`rw-helper`, `ipodpatcher`) for bundling, and on a Mac the Last.fm helper's app in `Contents/Library/LoginItems`. `app/tauri.windows.conf.json`, which Tauri merges for a Windows target, adds `read-folders.ps1` and `rw-lastfm-agent.exe` to the resources, so that the setup puts them beside the app. It also adds `app/nsis/hooks.nsh`, which closes the running helper before an install or uninstall. Its start at login is left as it is on an uninstall: a manual upgrade runs the old uninstaller first, and must not turn it off. `app/tauri.test.json` names a test build ("A test build with a local release"). |
| `xtask/` | Build steps: `cargo xtask record-patcher`, `prepare`, `dmg` (the disk image, with the app's icon as its volume icon), `build` (the release build), `updater-archive`, `updater-sign` and `latest-json` ("Updates"). |
| `app/icons/`, `scripts/make-icons.py` | The app's icons and their SVG sources: the 1024 px master on macOS's icon grid, a Windows master, and the 16 and 32 px icons drawn on their own pixel grid. The script makes `icon.icns`, `icon.ico` and Tauri's PNGs from them (rsvg-convert, and iconutil on a Mac). |
| `vendor/ipodpatcher/SHA256SUMS`, `vendor/bootloader/SHA256SUMS` | The SHA-256 of the ipodpatcher binaries that go into the bundle, and of the bootloader rw-core builds in. The binaries themselves are not committed. |
| `scripts/sign-mac.sh` | Signing and notarization with your own Developer ID. |
| `scripts/make-test-release.py` | A served release folder for a test build ("A test build with a local release"). |
| `deny.toml`, `deny-gplv2.toml` | Licence checks: the whole workspace for the app (GPLv3), and the engine, the helper and the Last.fm crate each on their own (GPLv2). |

## What you need

- Rust stable (`rustup`), and the Tauri CLI: `cargo install tauri-cli --version '^2' --locked`.
- Mac: Xcode's Command Line Tools; for a universal build, `rustup target add x86_64-apple-darwin`.
- Windows: Rust with the MSVC toolchain (Visual Studio Build Tools, "Desktop development with C++"). WebView2 is part of Windows 11; the setup installs it on Windows 10 when it's missing.
- Windows setup made on a Mac (experimental in Tauri): `rustup target add x86_64-pc-windows-gnu`, and `brew install mingw-w64 nsis`.
- Linux: Tauri's packages (on Debian and Ubuntu `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev libxdo-dev libssl-dev`, on Arch `webkit2gtk-4.1 gtk3 librsvg libayatana-appindicator xdotool openssl`), libdbus's headers and pkg-config (`libdbus-1-dev pkg-config`, Arch's `dbus` has them). To run: udisks2 and a polkit authentication agent, which every desktop has, and for Last.fm a keyring (Secret Service) and a notification service, which desktops have too.

Node isn't needed: the window is static files.

## Building

The ipodpatcher binaries and the bootloader come from a RockWheel release,
once per new release of them:

    cargo xtask record-patcher "<release folder with ipodpatcher, ipodpatcher.exe, bootloader-ipodvideo.ipod and bootloader-ipodcolor.ipod>"

This copies them into `vendor/ipodpatcher/` and `vendor/bootloader/` and
writes their SHA-256 into each folder's `SHA256SUMS`. A release folder
without the photo's bootloader (before 2.0) leaves the vendored one as it is.
A bundle build refuses files that don't match the record, and needs both
bootloaders. rw-core builds them in; each is also checked against
`core/src/bootloaders.rs`'s table for its model wherever it is used.

Tests, lints, licences and a debug build:

    cargo test --workspace
    cargo clippy --workspace --all-targets
    cargo deny check
    for c in core helper lastfm cli; do cargo deny --manifest-path $c/Cargo.toml --config deny-gplv2.toml check; done
    cargo build --workspace

The tests touch no disk: the volume is a folder in the temporary directory or
a FAT32 image file read and written in-process.

The Mac app, universal and ad-hoc signed, then its disk image:

    cargo xtask build --target universal-apple-darwin --config app/tauri.bundle.json --bundles app
    cargo xtask dmg

`cargo xtask build` is `cargo tauri build` for a release: it remaps the build
account's home folder (and `CARGO_HOME` when it is elsewhere) out of every
binary (`--remap-path-prefix`, in `CARGO_ENCODED_RUSTFLAGS`, which the
helpers' builds inherit), so the crates' paths in the binaries name no
account. It refuses a test build's settings (the `test-release-source`
feature or `--all-features`, `app/tauri.test.json` or any configuration,
`app/tauri.<os>.conf.json` and `TAURI_CONFIG` included, that lets the updater
use http or names a `.test` identifier, a debug build, `RW_UPDATER_TEST_PUBKEY`)
and tauri.conf.json's placeholder for the updater's public key ("Updates"
below), then checks the built app: its identifier, and none of a test build's
address, code or the placeholder key in its binary. `cargo xtask build --local …`
takes the placeholder, for a build that stays on this computer and can't
install updates.

The app is `target/universal-apple-darwin/release/bundle/macos/RockWheel.app`,
the image is in `…/bundle/dmg/`. `cargo xtask dmg` uses `hdiutil makehybrid`, which
mounts nothing. Tauri's own `--bundles dmg` works too, but mounts a temporary image
under /Volumes and asks Finder to arrange its window (macOS asks once to let the
terminal control Finder).

The Windows setup, on Windows:

    cargo xtask build --config app/tauri.bundle.json --bundles nsis

or on a Mac, with mingw-w64 and NSIS:

    cargo xtask build --target x86_64-pc-windows-gnu --config app/tauri.bundle.json --bundles nsis

The setup is `target/<target>/release/bundle/nsis/RockWheel_<version>_x64-setup.exe`.
It installs for all users, under Program Files: the helper runs as administrator,
so it must not sit in a folder the user can write to.

`--config app/tauri.bundle.json` runs `cargo xtask prepare` first, which builds
`rw-helper` in release for the target and puts it and ipodpatcher into
`app/binaries/` under the names Tauri expects. It also builds the Last.fm
helper: on a Mac its app, `app/binaries/RockWheel Last.fm.app` (signed ad hoc),
on Windows `app/binaries/agent/rw-lastfm-agent.exe`.

The Last.fm API account goes into the helper's build only. Put the key and the
shared secret in `.cargo/lastfm-secrets.toml` (git-ignored, as `[env]`
`RW_LASTFM_API_KEY` and `RW_LASTFM_SHARED_SECRET`) and name that file when
building:

    RW_LASTFM_CONFIG=.cargo/lastfm-secrets.toml cargo xtask build --target universal-apple-darwin --config app/tauri.bundle.json --bundles app

`cargo xtask prepare` passes it to cargo as `--config` for the helper and never
reads it itself. Without it the build works, and Options › Last.fm says this
build can't send.

The Linux bundles, on Linux:

    cargo xtask build --config app/tauri.bundle.linux.json --bundles deb,rpm,appimage

`--config app/tauri.bundle.linux.json` runs `cargo xtask prepare` first, which
builds the Last.fm helper (with `RW_LASTFM_CONFIG`, as above) and puts it in
`app/binaries/` for Tauri to install beside the app: the only program that goes
with it, as udisks2 opens the disk. `app/tauri.linux.conf.json` adds udisks2 to
the packages' dependencies. They are in
`target/release/bundle/{deb,rpm,appimage}/`. A Mac can't build them: the
`Linux` workflow (`.github/workflows/linux.yml`) builds all three on GitHub's
Ubuntu 22.04 when it's run by hand (Actions › Linux › Run workflow, naming the
release whose bootloaders go in), checks the bootloaders it downloads against
`vendor/bootloader/SHA256SUMS`, signs the AppImage for the updater with the
repository's `RW_UPDATER_KEY` secret (its password in
`RW_UPDATER_KEY_PASSWORD`), builds the Last.fm helper with
`RW_LASTFM_API_KEY` and `RW_LASTFM_SHARED_SECRET` when those secrets are set,
and keeps the files under the release's names as the run's artifact. On every
pull request it runs the tests, the lints and the licence checks on Linux. The
command line, on its own:

    cargo build --release -p rockwheel-cli

## Linux

The window and `rockwheel-cli` do what the Mac's window does, through
udisks2, the service the file manager uses for disks:

- The iPod is a whole SCSI disk (`sdb`) whose drive says Apple iPod (Apple's
  firmware and RockWheel's USB mode both do), with its FAT32 volume where the
  desktop mounted it. A volume that isn't mounted is told to be opened in the
  file manager.
- The disk check asks udisks2 to open the disk (Block.OpenDevice): polkit asks
  for the person's password in the desktop's dialog, and udisks2 hands the
  open descriptor over. The disk is read in the app's process, as on a Mac.
  polkit keeps the password for a few minutes, so a first install asks once.
  In a terminal with no desktop, `rockwheel-cli` starts pkttyagent, which asks
  in the terminal.
- A first install's bootloader: the backup, the volumes unmounted, the disk
  opened again read-write and exclusive (the kernel refuses it while a volume
  is mounted, and refuses a mount meanwhile), the write and its read-back
  (O_DIRECT, so nothing comes from the computer's cache), the volume mounted
  again. A write that didn't finish is settled at the next run, by the window
  or the command line: they share the backups' folder
  (`~/.local/share/io.github.ssarkisy.rockwheel-installer`).
- The check of the copy reads with O_DIRECT too. The eject unmounts and
  powers the iPod off, as "Safely remove" does, and names the program using
  the iPod when /proc shows it.
- The app updates itself only as an AppImage; a package is updated by the
  system's package manager.
- The AppImage carries WebKitGTK and the libraries it needs, but leaves to
  the system, as AppImages do, the ones a desktop always has: OpenGL and
  OpenGL ES, FreeType, HarfBuzz, fribidi, libgpg-error. The default installs
  of Debian 12 and 13 (GNOME, KDE Plasma, Xfce, Cinnamon, MATE, LXQt), Ubuntu
  22.04 and 24.04 with Kubuntu, Xubuntu and Lubuntu, Fedora (Workstation, KDE,
  Xfce, Cinnamon, LXQt), Arch (GNOME, Plasma, Xfce, Cinnamon) and openSUSE
  Tumbleweed (GNOME, Plasma, Xfce) have them all. openSUSE Leap 15.6's
  FreeType (2.10) is older than the AppImage's WebKitGTK needs.
- The window is one: started again (from the menu, or by the Last.fm
  helper's Open RockWheel…), it brings the open one forward
  (tauri-plugin-single-instance, over the session bus).

The Last.fm helper on Linux:

- Its icon is a StatusNotifierItem, which KDE Plasma, Xfce, Cinnamon, MATE,
  LXQt and GNOME with the AppIndicator extension (Ubuntu's default) show in
  the panel's system tray. tray-icon's ksni backend speaks it over the session
  bus itself, so the helper needs neither GTK nor an appindicator library.
  Where no panel shows it, the helper still sends, and the window's Options do
  what its menu does.
- It hears of iPods connected and mounted from udisks2's signals
  (`rw_core::udisks::watch`), and sends a notification through the desktop's
  notification service. Its times are in the computer's own formats (LC_TIME).
- The Last.fm session is kept in the desktop's keyring through the Secret
  Service (GNOME Keyring, KWallet, KeePassXC), encrypted on the bus.
- Start at login is an entry in `~/.config/autostart`, which GNOME's and KDE's
  settings list. From a package it starts `/usr/bin/rw-lastfm-agent`. From an
  AppImage, whose files are mounted somewhere new at every start, it starts
  `RockWheel.AppImage --lastfm-helper`, which runs the helper in the
  AppImage's place; the window starts the helper the same way, so it stays
  when the window closes. The window and the helper know each other by the
  AppImage's own path.

The ignored tests run a first install through the running udisks2, as root,
on loop devices:

    sudo -E cargo test -p rw-core --lib linux_prepare -- --ignored --test-threads 1

Two more take the desktop's own services: udisks2's signals (plug in or mount
a disk while it runs), and the keyring, which keeps, replaces and forgets a
session:

    cargo test -p rw-core --lib udisks::live -- --ignored --nocapture
    cargo test -p rw-lastfm --lib store -- --ignored

## A test build with a local release

For trying the whole online path on an iPod that may only get a particular
build: the latest-release check, the download into the cache, the checksums,
the bootloader table, the install, the check of the copy and the eject, all
with the real code. Only where the releases come from differs.

A build with the `test-release-source` feature asks a folder served over http
instead of GitHub. A release build never has it: the code is compiled in only
with the feature, and the normal builds above don't turn it on.

    python3 -I scripts/make-test-release.py <rockbox.zip> <folder> [--also <rockbox.zip>] [--tag v1.4.2] [--games <rockbox-games.zip>] [--also-games <rockbox-games.zip>]
    python3 -m http.server 8765 --bind 127.0.0.1 --directory <folder>

The script lays the folder out as GitHub serves a release:
`releases/latest` holds the API's answer, and
`releases/download/<tag>/` holds each model's firmware, its bootloader (by
default vendor/bootloader's) and SHA256SUMS, under a release's names: the
Video's as `rockbox.zip` and `bootloader-ipodvideo.ipod`, the photo's as
`rockbox-ipodcolor.zip` and `bootloader-ipodcolor.ipod`; the games as
`rockbox-games.zip` and `rockbox-games-ipodcolor.zip`. Each zip's Target
says its model; `--also` adds the other model's. It refuses a zip for
another player, and a bootloader that `core/src/bootloaders.rs` doesn't
write on that model.

The test app, with its own name and identifier so that it sits beside the
real one and keeps its own data, settings and permissions:

    cargo tauri build --target universal-apple-darwin --config app/tauri.bundle.json --config app/tauri.test.json --features test-release-source --bundles app
    cargo xtask dmg "target/universal-apple-darwin/release/bundle/macos/RockWheel Test.app"
    cargo tauri build --target x86_64-pc-windows-gnu --config app/tauri.bundle.json --config app/tauri.test.json --features test-release-source --bundles nsis

How it differs from the real app:

- It asks `http://127.0.0.1:8765`, or the address in `RW_TEST_RELEASES`
  (for example a Mac's `http://192.168.1.20:8765` from a PC, served there
  with `--bind 0.0.0.0`).
- It keeps its downloads and its latest-release answer in a cache folder of
  its own (`test-release-source`).
- A yellow line atop the window names the address.
- It offers the served release to an iPod with a development build (an
  ipod-native one), which the real app offers nothing. The version the iPod
  shows afterwards is the zip's own, whatever the tag.
- It asks the served folder for the app's own update too
  (`releases/latest/download/latest.json`, over http, which
  `app/tauri.test.json` allows), and checks the update's signature against
  `RW_UPDATER_TEST_PUBKEY` as it was when the test build was made: a test
  key's public key ("Updates" below). Without it, no update installs.

## Signing a Mac build

    RW_UPDATER_KEY=<updater private key> scripts/sign-mac.sh "Developer ID Application: Your Name (TEAMID)" <notarytool profile>

It builds (`cargo xtask build`), signs the helpers, the Last.fm helper's app and the app with hardened runtime and a timestamp,
notarizes and staples the app, makes the app's update from that app
(`RockWheel-mac.app.tar.gz` and its `.sig`, "Updates" below), makes the disk image, then signs, notarizes and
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

## Updates

The app updates itself with Tauri's updater (`tauri-plugin-updater`,
`app/src/updater.rs`). When the window opens it reads `latest.json` on
RockWheel's latest release
(`https://github.com/ssarkisy/RockWheel/releases/latest/download/latest.json`,
tauri.conf.json's `plugins.updater.endpoints`); when its version is newer than
the app's, the footer says so beside an Update button. Update downloads the
package, checks its minisign signature against the public key in
tauri.conf.json's `plugins.updater.pubkey`, installs it and starts the app
again: on a Mac the new RockWheel.app takes the old one's place (macOS asks for
an administrator's password where the folder can't be written; a copy on a
disk image or one macOS runs from a read-only place is asked to move to
Applications first), on Windows the setup runs, with UAC, and on Linux an AppImage replaces its own
file. Nothing installs
while an install, the covers, playlist folders or an eject has the iPod.
Offline, or any failure of the check, says nothing.

The updater's key pair is its own (`cargo tauri signer generate`), not the
Developer ID: the private key stays off the repository and is named by
`RW_UPDATER_KEY` (its password in `RW_UPDATER_KEY_PASSWORD`) when signing. Its
public key is in tauri.conf.json (minisign key ID 82CBC0A367856CB4). A build
of your own needs a key pair of its own: put its public key there in place of
this one; with `RW-UPDATER-PUBKEY-PLACEHOLDER` there, `cargo xtask build`
refuses a release.

The app's releases are RockWheel's releases. Every firmware release carries
the app's files, none of them in a SHA256SUMS: `RockWheel-mac.dmg`,
`RockWheel-windows-setup.exe`, `RockWheel-linux.deb`, `RockWheel-linux.rpm`
and `RockWheel-linux.AppImage`, which install it (the AppImage updates itself
too), and for the updater:

- `RockWheel-mac.app.tar.gz`: the notarized and stapled app, made and signed
  by `scripts/sign-mac.sh` (`cargo xtask updater-archive`);
- `latest.json`, written by

      cargo xtask latest-json --tag <the release's tag> --mac RockWheel-mac.app.tar.gz --windows RockWheel-windows-setup.exe --linux RockWheel-linux.AppImage

  from the three files and their `.sig` (the Windows setup's signed with
  `cargo xtask updater-sign RockWheel-windows-setup.exe`, the AppImage's by the
  `Linux` workflow or with `cargo xtask updater-sign RockWheel-linux.AppImage`),
  with the workspace's version. The AppImage's entry is
  `linux-x86_64-appimage`: the updater looks for its bundle's own entry first,
  so a deb or an rpm, which the system's package manager updates, is never
  offered it.

An update of the app alone replaces those files on the current latest
release: `latest-json --tag` names that release's tag, and the version is the
app's own. The tag and the firmware's files stay as they are. Upload
`latest.json` last, after the files it names: an app that reads the new one
before them finds an update signed for another version, which doesn't install.

Each signature names the version it was made for (`updater-archive` takes
the version in the app's Info.plist, `updater-sign` the workspace's or the one
given), and the updater refuses an update whose latest.json names another, or
whose signature names none (`requireSignedVersion`): `latest-json` refuses to
write such a file. The check gives up after a minute, the download after
half an hour.

To try an update with test builds, make a test key (`cargo tauri signer
generate -w .updater-test/test.key`, a git-ignored folder), build the older
test app with `RW_UPDATER_TEST_PUBKEY` set to its public key, sign the newer
one's archive with `RW_UPDATER_KEY=.updater-test/test.key`, and serve
`latest-json --base http://127.0.0.1:8765` and the archive as a test release
does.

## Trying the window without an iPod

A debug build takes `RW_DEV_VOLUME=<folder>`: the folder stands for the music
volume of one FAT32 iPod, and no disk is looked at. An update then runs on
the folder, without the disk check and the eject.

    RW_DEV_VOLUME=/tmp/IPOD cargo run -p rockwheel-installer

`rw-core-cli volume <folder>` prints the same state in a terminal, and
`rw-core-cli install --volume <folder> --from <release folder>` runs the copy
and its check on the folder.

## Network

The window makes two requests when it opens: `releases/latest` of the firmware
repository, with `User-Agent: RockWheel-Installer/<version>` and nothing that
identifies the computer, the iPod or the person, and then that release's
`latest.json`, the app's own newest version ("Updates"). The first answer is kept for an hour
with its ETag. An update downloads that release's files by their exact tag
(`releases/download/<tag>/…`) and keeps them in the app's cache folder; the
app's own update downloads only when the person chooses Update. TLS is
the system's (Security.framework, SChannel, OpenSSL on Linux).

With "Send my plays to Last.fm" on, the Last.fm helper talks to
`ws.audioscrobbler.com` when a RockWheel iPod is connected: before each batch
it reads the account's recent scrobbles for the batch's times (so nothing goes
twice), then sends the plays in its log (artist, title, album, length, time),
signed with the session. Signing in opens `www.last.fm` in the browser. Nothing
else is sent. The session stays in the Keychain or Credential Manager after an
uninstall, and the ledger and the log copies after signing out, until removed.

## Licence

The source code is under the GNU General Public License, version 2 or (at
your option) any later version: see LICENSE.

The built app (RockWheel.app, the Windows setup, the Linux packages) is distributed
under the GNU General Public License, version 3 or later: see LICENSE-GPL-3.0.
It links Tauri's window library `tao`, which is under the Apache License 2.0
only (and `dpi`, under "Apache-2.0 AND MIT"). Apache-2.0 is compatible with
GPLv3 but not with GPLv2, and "or later" lets the whole be distributed under
version 3. The app bundle carries both licence texts.

The engine (`core/`), the helper (`helper/`), the Last.fm crate
(`lastfm/`) and `rockwheel-cli` (`cli/`) contain nothing under Apache-2.0
alone and stay usable under GPLv2: `deny-gplv2.toml` checks each of them on
its own. The covers' engine
(`core/src/covers/`) follows RockWheel's firmware (Rockbox, GPL-2.0-or-later)
in its tag parsers, folder search, sizes, rounding and colour, and decodes
pictures with `image`, `zune-jpeg` and `png`, each also under MIT, Zlib or
BSD-3-Clause. The Last.fm helper
(`agent/`) uses `tao`, `tray-icon` and `muda` on a Mac, so as a program it is
under version 3 or later, like the app.
