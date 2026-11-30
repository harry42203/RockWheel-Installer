//! The commands, as the window runs them (app/src/flow.rs)

use crate::agent::Agent;
use crate::term::{self, confirm, gb, mb, step, stopped, Progress, STOP};
use rw_core::archive::Archive;
use rw_core::diskinfo::{self, Bootloader, Readiness};
use rw_core::eject::EjectOutcome;
use rw_core::install::{self, EngineError, GamesAction, GamesChoice, Job};
use rw_core::linux_disk::{CheckError, OpenError};
use rw_core::linux_prepare::{check_and_prepare, Phase, PrepareError};
use rw_core::model::{model_of, usb_says, Model, Said};
use rw_core::release;
use rw_core::source::{self, Files, SourceError};
use rw_core::state::{decide, offer, read_games, read_installed, Installed, IpodDisk, IpodState, Offer};
use rw_core::version::{Version, VersionKind};
use rw_core::volume::DirVolume;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The window's identifier: its folders are this program's too
const IDENTIFIER: &str = "io.github.ssarkisy.rockwheel-installer";

/// A run's end that isn't a success: what to say, and the exit code
pub struct Fail {
    text: String,
    code: u8,
}

fn fail(text: impl Into<String>) -> Fail {
    Fail { text: text.into(), code: 1 }
}

fn usage(text: impl Into<String>) -> Fail {
    Fail { text: format!("{}\n(rockwheel-cli --help lists the commands)", text.into()), code: 2 }
}

pub fn main(args: &[String]) -> ExitCode {
    term::catch_stop();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = match a.as_slice() {
        ["status"] => status(),
        ["install", rest @ ..] => InstallOpts::parse(rest).and_then(|o| install(&o)),
        ["check"] => check(),
        ["covers"] => covers(false),
        ["covers", "--dry-run"] => covers(true),
        ["eject"] => eject_now(),
        [other, ..] => Err(usage(format!("unknown command or options: {other}"))),
        [] => Err(usage("no command")),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            if !f.text.is_empty() {
                eprintln!("{}", f.text);
            }
            ExitCode::from(f.code)
        }
    }
}

/// An XDG folder: the variable when it is an absolute path, else under the
/// home folder, as the window's Tauri finds it
fn xdg(var: &str, fallback: &str) -> Result<PathBuf, Fail> {
    if let Some(p) = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Ok(p.join(IDENTIFIER));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).ok_or_else(|| fail("HOME isn't set"))?;
    Ok(home.join(fallback).join(IDENTIFIER))
}

fn cache_dir() -> Result<PathBuf, Fail> {
    xdg("XDG_CACHE_HOME", ".cache")
}

fn data_dir() -> Result<PathBuf, Fail> {
    xdg("XDG_DATA_HOME", ".local/share")
}

/// The bootloader backups' folder: the window's (app/src/prepare.rs, BACKUPS)
fn backups() -> Result<PathBuf, Fail> {
    Ok(data_dir()?.join("bootloader-backups"))
}

fn version_text(k: &Option<VersionKind>) -> String {
    match k {
        Some(VersionKind::Release { version }) => version.clone(),
        Some(VersionKind::Development { raw }) => format!("a development build ({raw})"),
        None => "an unknown version".into(),
    }
}

fn describe(installed: &Installed) -> String {
    match installed {
        Installed::StockOnly => "Apple's firmware only: RockWheel isn't installed".into(),
        Installed::RockWheel { version } => format!("RockWheel {}", version_text(version)),
        Installed::Rockbox { version } => format!("Rockbox or another fork ({}): an install keeps its folder aside", version_text(version)),
        Installed::OtherModel { target } => format!("firmware for another player ({target})"),
        Installed::Unreadable { error } => format!("the volume can't be read: {error}"),
        Installed::Unfinished { mark, .. } => format!("an install of {} that didn't finish: install finishes it", mark.to),
    }
}

fn found() -> Result<IpodState, Fail> {
    let disks = rw_core::discover::find_ipods().map_err(|e| fail(format!("couldn't look for the iPod: {e}")))?;
    Ok(decide(disks, read_installed))
}

/// The one FAT32 iPod with a mounted volume, or why not
fn one_ipod() -> Result<(IpodDisk, Installed), Fail> {
    match found()? {
        IpodState::NoIpod => Err(fail("No iPod is connected. On Apple's firmware it shows up in your file manager.")),
        IpodState::MoreThanOne { count } => Err(fail(format!("{count} iPods are connected: leave only the one to install on."))),
        IpodState::MacFormatted { .. } => Err(fail(
            "This iPod is formatted for Mac. RockWheel needs the Windows format (FAT32): restore the iPod in iTunes \
             on a Windows PC (that erases it), then install RockWheel.",
        )),
        IpodState::NoMusicVolume { ipod } => Err(fail(format!(
            "Linux sees the iPod ({}) but hasn't mounted its music volume: open it in your file manager, or unplug it and connect it again.",
            ipod.disk
        ))),
        IpodState::One { ipod, installed } => Ok((ipod, installed)),
    }
}

fn not_ours(ipod: &IpodDisk) -> Result<(), Fail> {
    if let Said::Other { what } = usb_says(ipod.usb_product) {
        return Err(fail(format!("RockWheel runs on the iPod Video and the iPod photo, and this is {what}.")));
    }
    Ok(())
}

fn latest() -> Result<release::Release, Fail> {
    let cache = cache_dir()?.join("latest-release.json");
    release::latest(&release::GITHUB, &cache, release::now(), &release::Http::default())
        .map(|l| l.release)
        .map_err(|e| fail(format!("couldn't get the latest release: {e}")))
}

// ---------------------------------------------------------------- status

fn status() -> Result<(), Fail> {
    let state = found()?;
    let latest = latest();
    let latest_v = latest.as_ref().ok().and_then(|r| r.version.as_deref()).and_then(Version::parse);
    match &latest {
        Ok(r) => println!("Latest release: {}", r.version.as_deref().unwrap_or(&r.tag)),
        Err(f) => println!("Latest release: unknown ({})", f.text),
    }
    match &state {
        IpodState::NoIpod => println!("No iPod is connected."),
        IpodState::MoreThanOne { count } => println!("{count} iPods are connected: leave only one."),
        IpodState::MacFormatted { ipod } => println!("iPod on /dev/{}: formatted for Mac, which RockWheel can't use.", ipod.disk),
        IpodState::NoMusicVolume { ipod } => println!("iPod on /dev/{}: its music volume isn't mounted.", ipod.disk),
        IpodState::One { ipod, installed } => {
            let name = ipod.volume_name.as_deref().unwrap_or("iPod");
            let model = ipod.mount_point.as_deref().and_then(model_of);
            println!(
                "{name} on /dev/{} at {}: {} disk, {} free",
                ipod.disk,
                ipod.mount_point.as_deref().map(|m| m.display().to_string()).unwrap_or_default(),
                ipod.disk_bytes.map(gb).unwrap_or("?".into()),
                ipod.free_bytes.map(gb).unwrap_or("?".into())
            );
            if let Some(m) = model {
                println!("Model: iPod {}", if m == Model::Video { "Video" } else { "photo" });
            }
            println!("On it: {}", describe(installed));
            if let Said::Other { what } = usb_says(ipod.usb_product) {
                println!("RockWheel doesn't run on it: {what}");
            } else {
                let next = match offer(installed, latest_v.as_ref()) {
                    Offer::Install { to } => format!("install installs RockWheel {to}"),
                    Offer::Update { from, to } => format!("install updates it from {from} to {to}"),
                    Offer::UpToDate { version } => format!("it is up to date ({version}); install --reinstall puts it on again"),
                    Offer::Newer { version, latest } => format!("{version} is newer than the latest release, {latest}"),
                    Offer::DevelopmentBuild { raw } => format!("a development build ({raw}): install --tag <tag> installs a release"),
                    Offer::UnknownVersion => "install installs the latest release".into(),
                    Offer::NoRelease => "the latest release isn't known: install --tag <tag> or --from <path>".into(),
                    Offer::Finish { to, .. } => format!("install finishes the update to {to}"),
                    Offer::NotSupported | Offer::CantRead => "nothing can be installed".into(),
                };
                println!("Next: {next}");
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- install

pub struct InstallOpts {
    tag: Option<String>,
    from: Option<PathBuf>,
    games: Option<GamesChoice>,
    reinstall: bool,
    eject: bool,
    yes: bool,
}

impl InstallOpts {
    fn parse(args: &[&str]) -> Result<InstallOpts, Fail> {
        let mut o = InstallOpts { tag: None, from: None, games: None, reinstall: false, eject: true, yes: false };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let mut value = || it.next().map(|s| s.to_string()).ok_or_else(|| usage(format!("{a} needs a value")));
            match *a {
                "--tag" => o.tag = Some(value()?),
                "--from" => o.from = Some(PathBuf::from(value()?)),
                "--games" => {
                    o.games = Some(match value()?.as_str() {
                        "add" => GamesChoice::Add,
                        "remove" => GamesChoice::Remove,
                        other => return Err(usage(format!("--games takes add or remove, not {other}"))),
                    })
                }
                "--reinstall" => o.reinstall = true,
                "--no-eject" => o.eject = false,
                "-y" | "--yes" => o.yes = true,
                other => return Err(usage(format!("unknown option {other}"))),
            }
        }
        if o.tag.is_some() && o.from.is_some() {
            return Err(usage("--tag and --from can't both be given"));
        }
        Ok(o)
    }
}

enum Src {
    Release(String),
    Folder(PathBuf),
}

fn source_fail(e: SourceError) -> Fail {
    match e {
        SourceError::Stopped => fail("Stopped. Nothing was changed on the iPod."),
        e => fail(format!("The files couldn't be had: {e}")),
    }
}

fn files_for(src: &Src, model: Model, cache: &Path, p: &mut Progress) -> Result<Files, Fail> {
    match src {
        Src::Release(tag) => {
            let mut each = |f: &source::Fetching| {
                if f.file == model.firmware_zip() {
                    p.show("Downloading", f.done, f.total.unwrap_or(0), None);
                }
            };
            let r = source::fetch_release(&source::Http, &release::GITHUB, tag, model, cache, &STOP, &mut each);
            p.end();
            r.map_err(source_fail)
        }
        Src::Folder(path) => source::from_folder(path, model).map_err(source_fail),
    }
}

/// What to install when nothing was asked: the update the iPod didn't
/// finish, or the latest release unless the iPod has it (or a newer one)
fn pick(o: &InstallOpts, installed: &Installed) -> Result<Src, Fail> {
    if let Some(f) = &o.from {
        return Ok(Src::Folder(f.clone()));
    }
    if let Some(t) = &o.tag {
        return Ok(Src::Release(t.clone()));
    }
    if let Installed::Unfinished { mark, .. } = installed {
        if let Some(tag) = &mark.tag {
            return Ok(Src::Release(tag.clone()));
        }
        return Err(fail(format!(
            "An install of {} from a folder didn't finish: run install --from with that folder again.",
            mark.to
        )));
    }
    let r = latest()?;
    let v = r.version.as_deref().and_then(Version::parse);
    match offer(installed, v.as_ref()) {
        Offer::UpToDate { version } if !o.reinstall => {
            Err(Fail { text: format!("RockWheel {version} is on the iPod already: install --reinstall puts it on again."), code: 0 })
        }
        Offer::Newer { version, latest } => Err(fail(format!(
            "The iPod has {version}, newer than the latest release ({latest}): install --tag {} goes back to it.",
            r.tag
        ))),
        Offer::DevelopmentBuild { raw } => Err(fail(format!(
            "The iPod has a development build ({raw}): install --tag {} puts the release on.",
            r.tag
        ))),
        _ => Ok(Src::Release(r.tag)),
    }
}

fn engine_fail(e: EngineError) -> Fail {
    match e {
        EngineError::Stopped => fail("Stopped. The update isn't finished: until it is, the iPod starts its previous version. Run install again to finish it."),
        EngineError::NoRoom(s) => fail(format!(
            "The iPod needs {} more free space: remove a few albums from it, and try again. Nothing was changed.",
            mb(s.short_by())
        )),
        EngineError::Read { .. } | EngineError::Mismatch { .. } => {
            fail(format!("{e}. Unplug the iPod, connect it again, and run install again: it checks the copy and finishes."))
        }
        e => fail(format!("{e}. Run install again: it finishes what was copied.")),
    }
}

fn room_for(mount: &Path, fw: &Archive, games: Option<&Archive>, choice: GamesChoice) -> Result<(), Fail> {
    let dir = DirVolume::new(mount);
    let plan = install::plan(&dir, fw, games, choice).map_err(|e| fail(format!("the iPod's volume can't be read: {e}")))?;
    let room = install::space(&dir, &plan, fw, games).map_err(|e| fail(format!("the iPod's volume can't be read: {e}")))?;
    if room.short_by() > 0 {
        return Err(engine_fail(EngineError::NoRoom(room)));
    }
    Ok(())
}

fn open_fail(e: &OpenError) -> Fail {
    match e {
        OpenError::Cancelled => fail("The password was cancelled. Nothing was changed."),
        OpenError::NotAllowed { detail } => fail(format!(
            "Your system didn't allow reading the iPod's disk ({detail}). In a terminal with no desktop, run this from \
             a desktop session, or install polkit's pkttyagent."
        )),
        OpenError::Busy { detail } => fail(format!("Something is using the iPod ({detail}): close it, and try again. Nothing was changed.")),
        e => fail(format!("The iPod's disk couldn't be opened: {e}")),
    }
}

fn check_fail(e: &CheckError, ipod: &IpodDisk) -> Fail {
    match e {
        CheckError::Open(o) => open_fail(o),
        CheckError::NotAnIpods { .. } => match rw_core::model::said(ipod.usb_product, ipod.mount_point.as_deref()) {
            Said::Other { what } => fail(format!("RockWheel runs on the iPod Video and the iPod photo, and this is {what}. Nothing was changed.")),
            _ => fail(format!(
                "This iPod's disk isn't laid out as an iPod Video's or photo's ({e}). If it is one of them, restore it in \
                 iTunes on a Windows PC (that erases it), then install RockWheel. Nothing was changed."
            )),
        },
        e => fail(format!("The iPod's disk couldn't be read: {e}. Unplug it, connect it again, and try again.")),
    }
}

fn readiness_fail(r: &Readiness) -> Fail {
    match r {
        Readiness::OldFirmware { has, needs } => fail(format!(
            "It has Apple's software {has}, and RockWheel needs {needs}. Select the iPod in iTunes on a Windows PC or in Finder on a \
             Mac, and choose Update, not Restore: Update keeps your music. Then run install again. Nothing was changed."
        )),
        Readiness::NotSupported => fail("RockWheel runs on the iPod Video and the iPod photo only. Nothing was changed."),
        Readiness::MacFormatted => fail("This iPod is formatted for Mac: restore it in iTunes on a Windows PC, then install RockWheel."),
        Readiness::Unusual => restore_fail("the firmware directory isn't laid out as ipodpatcher expects"),
        r => fail(format!("The disk check said {r:?}. Nothing was changed.")),
    }
}

fn restore_fail(why: &str) -> Fail {
    fail(format!(
        "Its firmware partition is laid out in a way the installer can't safely change ({why}), so nothing was changed. \
         Restoring the iPod in iTunes on a Windows PC lays it out again (that erases it); then install RockWheel."
    ))
}

fn prepare_fail(e: PrepareError, ipod: &IpodDisk) -> Fail {
    use rw_core::bootwrite::{BootError, WriteError};
    let detail = e.to_string();
    match e {
        PrepareError::Open { error, .. } => open_fail(&error),
        PrepareError::Check(c) => check_fail(&c, ipod),
        PrepareError::WrongModel(m) => fail(format!("The disk says it is an iPod {m:?}'s, again another model than the files.")),
        PrepareError::Readiness(r) => readiness_fail(&r),
        PrepareError::BootFile { detail, .. } => fail(format!("The bootloader for this iPod isn't in the files: {detail}. Nothing was changed.")),
        PrepareError::Plan(b) => match b {
            BootError::NoRoom { .. } | BootError::TooBig | BootError::Unusual(_) => restore_fail(&b.to_string()),
            BootError::OldFirmware { has, needs } => readiness_fail(&Readiness::OldFirmware { has, needs }),
            b => fail(format!("The bootloader can't be written: {b}. Nothing was changed.")),
        },
        PrepareError::Keep { error, needed } if error.kind() == std::io::ErrorKind::StorageFull => fail(format!(
            "This computer needs {} free for the backup of what the bootloader changes: free some, and try again. Nothing was changed.",
            mb(needed)
        )),
        PrepareError::Keep { error, .. } => fail(format!("The backup couldn't be kept on this computer: {error}. Nothing was changed.")),
        PrepareError::Unmount(r) if r.cancelled => fail("The password was cancelled. Nothing was changed."),
        PrepareError::Unmount(r) => match r.by {
            Some((name, pid)) => fail(format!("{name} (PID {pid}) is using the iPod: quit it, and try again. Nothing was changed.")),
            None => fail(format!("The iPod's volume couldn't be unmounted ({}): close what uses it, and try again. Nothing was changed.", r.detail)),
        },
        PrepareError::Write(w) => match w {
            WriteError::NotTheSameDisk(_) => fail(format!("The iPod changed during the check ({detail}). Nothing was changed.")),
            WriteError::Backup(_) => fail(format!("The backup on this computer couldn't be used ({detail}). Nothing was changed.")),
            WriteError::RolledBack(_) => fail(format!("Writing the bootloader failed and was undone ({detail}). Run install again.")),
            WriteError::RestoreFailed { .. } => fail(format!(
                "Writing the bootloader failed, and undoing it did too ({detail}). Don't unplug the iPod: run install again, which \
                 puts it back from this computer's backup."
            )),
        },
        PrepareError::Damaged { why, .. } => fail(format!(
            "This computer's copy of what an earlier install changed can't be used ({why}), so it can't be finished or undone. \
             The iPod's firmware may be half changed: restore it in iTunes on a Windows PC (that erases it), then install RockWheel."
        )),
        PrepareError::Retry(why) => fail(format!("The iPod's disk couldn't be read ({why}). Unplug it, connect it again, and run install again.")),
        PrepareError::RestoreFailed(why) => fail(format!(
            "An earlier install's change couldn't be put back ({why}). Don't unplug the iPod: run install again."
        )),
        PrepareError::Status(why) => fail(format!("A backup on this computer couldn't be updated: {why}")),
        PrepareError::NoVolume(why) => fail(format!(
            "The bootloader is written, but the iPod's volume didn't come back ({why}). Open it in your file manager, then run install again."
        )),
    }
}

fn install(o: &InstallOpts) -> Result<(), Fail> {
    let mut p = Progress::new();
    let cache = cache_dir()?;
    let backups = backups()?;

    // 1. the iPod, and what is on it
    let (ipod, installed) = one_ipod()?;
    not_ours(&ipod)?;
    if let Installed::Unreadable { error } = &installed {
        return Err(fail(format!("The iPod's volume can't be read: {error}")));
    }
    let mount = ipod.mount_point.clone().expect("one_ipod");
    let name = ipod.volume_name.clone().unwrap_or_else(|| "the iPod".into());
    eprintln!("{name} on /dev/{}: {}", ipod.disk, describe(&installed));

    // 2. the files, for the model the volume says (the Video's otherwise)
    let src = pick(o, &installed)?;
    let said = model_of(&mount);
    step(&mut p, "Getting the files…");
    let mut files = files_for(&src, said.unwrap_or(Model::Video), &cache, &mut p)?;
    let version = files.version_text();
    let first = matches!(installed, Installed::StockOnly | Installed::Rockbox { .. } | Installed::OtherModel { .. });
    let what = if first { format!("Install RockWheel {version} on {name}") } else { format!("Put RockWheel {version} on {name}") };
    if !o.yes {
        // SAFETY: a plain query
        if unsafe { libc::isatty(0) } != 1 {
            return Err(usage("not asked in a terminal: --yes starts without asking"));
        }
        if !confirm(&format!("{what}?")) {
            return Err(Fail { text: "Nothing was changed.".into(), code: 1 });
        }
    }

    // 3. the room on it, before any password
    let open = |files: &Files| -> Result<(Archive, Option<Archive>), Fail> {
        let fw = Archive::open_firmware(&files.firmware, files.model).map_err(|e| fail(format!("rockbox.zip can't be read: {e}")))?;
        let games = files.games.as_deref().map(Archive::open).transpose().map_err(|e| fail(format!("the games can't be read: {e}")))?;
        Ok((fw, games))
    };
    let (mut fw, mut games) = open(&files)?;
    let choice = read_games(&mount).choice(o.games);
    if o.games == Some(GamesChoice::Add) && games.is_none() {
        eprintln!("This release has no extra games: RockWheel goes on without them.");
    }
    room_for(&mount, &fw, games.as_ref(), choice)?;

    // 4. the disk check, and a first install's bootloader
    let agent = Agent::start();
    step(&mut p, "Checking the iPod's disk (your system may ask for your password)…");
    let mut details = Vec::new();
    let mut phase = |ph: Phase| {
        if ph == Phase::Preparing {
            eprintln!("Preparing the iPod to start RockWheel…");
        }
    };
    let wrote = match check_and_prepare(&ipod, &files, &backups, &mut details, &mut phase) {
        // the disk is the other model: nothing was written; that model's
        // files, their room, and the check again
        Err(PrepareError::WrongModel(m)) => {
            eprintln!("The disk says it is an iPod {}: getting its files.", if m == Model::Video { "Video" } else { "photo" });
            files = files_for(&src, m, &cache, &mut p)?;
            if files.version_text() != version {
                return Err(fail("The other model's files are another version."));
            }
            (fw, games) = open(&files)?;
            room_for(&mount, &fw, games.as_ref(), choice)?;
            check_and_prepare(&ipod, &files, &backups, &mut details, &mut phase).map_err(|e| prepare_fail(e, &ipod))?
        }
        r => r.map_err(|e| prepare_fail(e, &ipod))?,
    };
    drop(agent);

    // 5. the same iPod as before the check: after the bootloader's write its
    // volume was mounted again, perhaps elsewhere
    let (again, _) = one_ipod()?;
    let moved = again.mount_point != ipod.mount_point && !wrote;
    let other_volume = matches!((ipod.volume_serial, again.volume_serial), (Some(a), Some(b)) if a != b);
    if again.disk != ipod.disk || again.partition != ipod.partition || moved || other_volume {
        return Err(fail("The iPod changed during the check. Run install again."));
    }
    let mount = again.mount_point.clone().expect("one_ipod");

    // 6. the copy, and its check
    let mut vol = DirVolume::new(&mount);
    let plan = install::plan(&vol, &fw, games.as_ref(), choice).map_err(|e| fail(format!("the iPod's volume can't be read: {e}")))?;
    let games_action = plan.games;
    let mut job = Job { firmware: &mut fw, games: games.as_mut(), plan, to: version.clone(), tag: files.tag.clone() };
    let room = install::space(&vol, &job.plan, job.firmware, job.games.as_deref()).map_err(|e| fail(format!("the iPod's volume can't be read: {e}")))?;
    if room.short_by() > 0 {
        return Err(engine_fail(EngineError::NoRoom(room)));
    }
    step(&mut p, "Copying RockWheel to the iPod…");
    let outcome = {
        let mut each = |pr: &install::Progress| p.show("Copying", pr.bytes_done, pr.bytes_total, Some((pr.files_done, pr.files_total)));
        install::copy(&vol, &mut job, &STOP, &mut each).map_err(engine_fail)?
    };
    step(&mut p, "Checking the copy…");
    {
        let mut each = |pr: &install::Progress| p.show("Checking", pr.bytes_done, pr.bytes_total, Some((pr.files_done, pr.files_total)));
        install::check(&mut vol, &mut job, &STOP, &mut each).map_err(engine_fail)?;
    }
    install::finish(&vol).map_err(engine_fail)?;
    p.end();
    if let Some(aside) = &outcome.moved_aside {
        eprintln!("The other Rockbox's folder is kept as {aside}.");
    }
    match games_action {
        GamesAction::Copy => eprintln!("The extra games are on it."),
        GamesAction::Remove => eprintln!("The extra games are off it."),
        GamesAction::None => {}
    }
    eprintln!("RockWheel {version} is on the iPod.");

    // 7. the eject
    drop(vol);
    if o.eject && !stopped() {
        eject(&ipod.disk);
    }
    if wrote || first {
        eprintln!(
            "Next: unplug the iPod. If it doesn't restart by itself, hold Menu and Select until it does. Connect it again and \
             copy your music onto it; don't format it, which removes RockWheel. The library comes in while the progress bar runs."
        );
    }
    Ok(())
}

// ---------------------------------------------------------------- the rest

fn check() -> Result<(), Fail> {
    let (ipod, _) = one_ipod()?;
    let _agent = Agent::start();
    eprintln!("Reading the iPod's disk (your system may ask for your password; nothing is written)…");
    let info = rw_core::linux_disk::inspect(&ipod.disk, ipod.disk_bytes).map_err(|e| check_fail(&e, &ipod))?;
    let model = match info.model {
        Some(Model::Video) => "iPod Video".to_string(),
        Some(Model::Photo) => "iPod photo".to_string(),
        None => format!("another iPod (model {:#x})", info.model_number),
    };
    println!("Disk: /dev/{}, {} sectors of {} bytes, {}", ipod.disk, info.disk_bytes.map(|b| b / info.sector_size as u64).unwrap_or(0), info.sector_size, info.kind());
    println!("Model: {model}");
    println!("Apple's software: {}", info.apple_software.as_deref().unwrap_or("unknown"));
    println!(
        "Bootloader: {}",
        match &info.bootloader {
            Bootloader::None => "none (Apple's firmware starts by itself)".to_string(),
            Bootloader::Installed { known: Some(k), .. } => k.clone(),
            Bootloader::Installed { bytes, .. } => format!("one this installer doesn't know ({bytes} bytes)"),
        }
    );
    println!(
        "Ready: {}",
        match diskinfo::readiness(&info) {
            Readiness::Ready => "yes: an update copies files only".to_string(),
            Readiness::NeedsBootloader => "a first install writes the bootloader".to_string(),
            r => readiness_fail(&r).text,
        }
    );
    Ok(())
}

fn covers(dry_run: bool) -> Result<(), Fail> {
    let (ipod, installed) = one_ipod()?;
    if !matches!(installed, Installed::RockWheel { .. }) {
        return Err(fail("Covers are made for RockWheel: install it first."));
    }
    let mount = ipod.mount_point.clone().expect("one_ipod");
    let opts = rw_core::covers::Options { dry_run, maker: format!("RockWheel {}", env!("CARGO_PKG_VERSION")), free_bytes: None };
    let mut p = Progress::new();
    let r = rw_core::covers::run_with(&mount, &opts, &STOP, &mut |pr| match pr {
        rw_core::covers::Progress::Reading { done, total } => p.show("Reading the songs", done as u64, total as u64, None),
        rw_core::covers::Progress::Making { done, total } => p.show("Making covers", done as u64, total as u64, None),
        rw_core::covers::Progress::Writing => {}
    });
    p.end();
    let r = r.map_err(|e| fail(format!("Covers couldn't be made: {e}")))?;
    println!(
        "{} songs read, {} with a picture; {} pictures, {} made, {} on the iPod already",
        r.songs, r.with_picture, r.pictures, r.made, r.known
    );
    if r.left_out > 0 {
        println!("{} left out for want of room on the iPod", r.left_out);
    }
    match (r.written, &r.none_because) {
        (true, _) => println!("Written: eject the iPod, and RockWheel takes them in at its next start."),
        (false, Some(why)) => println!("Nothing written: {why}"),
        (false, None) if dry_run => println!("Nothing written (--dry-run)"),
        _ => {}
    }
    Ok(())
}

/// True when the iPod may be unplugged
fn eject(disk: &str) -> bool {
    let out = rw_core::eject::eject(disk);
    match &out {
        EjectOutcome::Ejected => eprintln!("The iPod is ejected: you can unplug it."),
        EjectOutcome::Busy { by: Some(by), pid } => eprintln!(
            "{by}{} is using the iPod, so it wasn't ejected: quit it, then run rockwheel-cli eject.",
            pid.map(|p| format!(" (PID {p})")).unwrap_or_default()
        ),
        EjectOutcome::Busy { by: None, .. } => eprintln!("Something is using the iPod, so it wasn't ejected: close it, then run rockwheel-cli eject."),
        EjectOutcome::Failed { detail } => eprintln!("The iPod couldn't be ejected: {detail}"),
    }
    out == EjectOutcome::Ejected
}

fn eject_now() -> Result<(), Fail> {
    let disks = rw_core::discover::find_ipods().map_err(|e| fail(format!("couldn't look for the iPod: {e}")))?;
    match disks.as_slice() {
        [] => Err(fail("No iPod is connected.")),
        [one] => {
            let _agent = Agent::start();
            if eject(&one.disk) {
                Ok(())
            } else {
                Err(Fail { text: String::new(), code: 1 })
            }
        }
        _ => Err(fail("More than one iPod is connected.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Result<InstallOpts, Fail> {
        InstallOpts::parse(v)
    }

    #[test]
    fn install_options() {
        let o = a(&[]).ok().unwrap();
        assert!(o.eject && !o.yes && !o.reinstall && o.tag.is_none() && o.games.is_none());
        let o = a(&["--tag", "v1.6.0", "--games", "add", "-y", "--no-eject"]).ok().unwrap();
        assert_eq!(o.tag.as_deref(), Some("v1.6.0"));
        assert_eq!(o.games, Some(GamesChoice::Add));
        assert!(o.yes && !o.eject);
        for bad in [&["--tag"][..], &["--games", "some"], &["--tag", "x", "--from", "y"], &["--colour"]] {
            assert!(a(bad).is_err(), "{bad:?}");
        }
    }

    /// The window's folders: an XDG variable when absolute, else the home's
    #[test]
    fn the_window_s_folders() {
        // SAFETY: the tests here don't read the environment meanwhile
        unsafe {
            std::env::set_var("HOME", "/home/alex");
            std::env::set_var("XDG_DATA_HOME", "relative/ignored");
            std::env::set_var("XDG_CACHE_HOME", "/var/cache/alex");
        }
        assert_eq!(backups().ok().unwrap(), PathBuf::from("/home/alex/.local/share/io.github.ssarkisy.rockwheel-installer/bootloader-backups"));
        assert_eq!(cache_dir().ok().unwrap(), PathBuf::from("/var/cache/alex/io.github.ssarkisy.rockwheel-installer"));
    }
}
