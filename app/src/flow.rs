//! One install or update, run on its own thread, told to the window as
//! "install" events (plan §3.3): the files, the iPod and its disk check, the
//! bootloader for a first install (prepare.rs), the copy, the check of the
//! copy, the eject.
//!
//! The files are the release's (or the folder's) for the model the iPod's
//! volume says (rw_core::model::model_of), the Video's when it says nothing.
//! The disk check reads the model from the firmware partition itself; when
//! it is the other one, no bootloader has been written yet (on a Mac an
//! earlier cut write may have been put back first, which is a restore): the
//! run takes that model's files, checks the room for them again, and checks
//! the disk again (a second password on a Mac; on Windows a second UAC for
//! the helper's inspect, so a first install asks three times).

use crate::{cache_dir, dev_volume, find_ipods};
use rw_core::archive::Archive;
use rw_core::eject::EjectOutcome;
use rw_core::install::{self, EngineError, GamesAction, GamesChoice, Job, Progress};
use rw_core::model::{model_of, Model};
use rw_core::report::Report;
use rw_core::source::{self, Files, SourceError};
use rw_core::state::{read_games, read_installed, DiskFormat, Installed, IpodDisk};
use rw_core::volume::{DirVolume, Volume};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

pub enum Src {
    Release(String),
    Folder(PathBuf),
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Event {
    /// The version is known (from the files), and the iPod they are for;
    /// again when the disk check takes the other model's files
    Begin { version: String, from_folder: bool, model: Model },
    Step { step: &'static str, state: &'static str, detail: Option<String> },
    Progress { step: &'static str, done: u64, total: u64, files_done: usize, files_total: usize },
    Done {
        version: String,
        /// The iPod it is on
        model: Model,
        ejected: EjectOutcome,
        moved_aside: Option<String>,
        rewritten: usize,
        first_install: bool,
        /// What the run did with the extra games
        games: GamesAction,
        /// The person chose in the Options column, but these files have no
        /// games: they were left as they are, as the scripts leave them
        games_missing: bool,
    },
    /// The password dialog was cancelled: nothing changed
    Cancelled,
    /// macOS refused the disk: the Full Disk Access screen
    NeedsFullDiskAccess { detail: String },
    /// Stop was pressed
    Stopped { step: &'static str, unfinished: bool },
    Failed(Failure),
}

#[derive(Debug, Clone, Serialize)]
struct Failure {
    step: &'static str,
    /// What the window says, by this key in strings.js
    code: String,
    detail: String,
    /// Continue is offered
    can_continue: bool,
    /// Continue only checks the copy again
    check_only: bool,
    short_mb: Option<u64>,
    /// The app holding the iPod, when the system named it
    by: Option<String>,
    /// Apple's firmware on the iPod, and the one RockWheel needs (old_firmware)
    #[serde(skip_serializing_if = "Option::is_none")]
    has: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    needs: Option<String>,
    /// For "Copy report", already scrubbed
    report: String,
}

pub(crate) enum Stop {
    Failed { step: &'static str, code: String, detail: String, can_continue: bool, check_only: bool, short_mb: Option<u64>, by: Option<String> },
    Cancelled,
    NeedsFda(String),
    Stopped { step: &'static str, unfinished: bool },
    /// The disk check found the other model than the files are for, before
    /// anything was written: the run takes that model's files
    WrongModel(Model),
    /// A bootloader to write, and Apple's firmware older than its last for
    /// this iPod: nothing was written
    OldFirmware { has: String, needs: String },
}

pub(crate) fn fail(step: &'static str, code: &str, detail: impl Into<String>) -> Stop {
    Stop::Failed { step, code: code.into(), detail: detail.into(), can_continue: false, check_only: false, short_mb: None, by: None }
}

pub(crate) fn fail_continue(step: &'static str, code: &str, detail: impl Into<String>, check_only: bool) -> Stop {
    Stop::Failed { step, code: code.into(), detail: detail.into(), can_continue: true, check_only, short_mb: None, by: None }
}

pub(crate) struct Ctx<'a> {
    app: &'a AppHandle,
    pub(crate) details: Vec<(String, String)>,
    private: Vec<String>,
    last_emit: Instant,
}

impl Ctx<'_> {
    fn emit(&self, e: Event) {
        let _ = self.app.emit("install", e);
    }

    pub(crate) fn step(&self, step: &'static str, state: &'static str, detail: Option<String>) {
        self.emit(Event::Step { step, state, detail });
    }

    /// At most ten a second, and always the last one
    fn progress(&mut self, step: &'static str, done: u64, total: u64, files: (usize, usize)) {
        let end = done >= total && total > 0;
        if end || self.last_emit.elapsed() >= Duration::from_millis(100) {
            self.last_emit = Instant::now();
            self.emit(Event::Progress { step, done, total, files_done: files.0, files_total: files.1 });
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// `games` is the Options column's switch, when the person changed it; else
/// the iPod's own choice is kept
pub fn run(app: &AppHandle, src: Src, games: Option<GamesChoice>, stop: &AtomicBool, check_only: bool, after_fda: bool, hwnd: isize) {
    let from_folder = matches!(src, Src::Folder(_));
    let mut cx = Ctx {
        app,
        details: vec![("Source".into(), if from_folder { "a folder".into() } else { "a release".into() })],
        private: Vec::new(),
        last_emit: Instant::now() - Duration::from_secs(1),
    };
    // flow takes the other model's files once; a second time is a failure
    let res = flow(&mut cx, src, games, stop, check_only, after_fda, hwnd).map_err(|e| match e {
        Stop::WrongModel(m) => fail("ipod", "generic", format!("the disk is an iPod {m:?}'s, again another model than the files")),
        e => e,
    });
    match res {
        Ok(done) => cx.emit(done),
        Err(Stop::Cancelled) => cx.emit(Event::Cancelled),
        Err(Stop::NeedsFda(detail)) => cx.emit(Event::NeedsFullDiskAccess { detail }),
        Err(Stop::Stopped { step, unfinished }) => cx.emit(Event::Stopped { step, unfinished }),
        Err(Stop::WrongModel(_)) => unreachable!("made a failure above"),
        Err(Stop::OldFirmware { has, needs }) => {
            let detail = format!("Apple's firmware {has} on the iPod; RockWheel needs {needs}");
            let report = Report {
                installer: env!("CARGO_PKG_VERSION").into(),
                system: rw_core::report::system(),
                step: "ipod".into(),
                code: "old_firmware".into(),
                error: detail.clone(),
                details: cx.details.clone(),
            }
            .render(home().as_deref(), &cx.private);
            cx.emit(Event::Failed(Failure {
                step: "ipod",
                code: "old_firmware".into(),
                detail,
                can_continue: false,
                check_only: false,
                short_mb: None,
                by: None,
                has: Some(has),
                needs: Some(needs),
                report,
            }));
        }
        Err(Stop::Failed { step, code, detail, can_continue, check_only, short_mb, by }) => {
            let report = Report {
                installer: env!("CARGO_PKG_VERSION").into(),
                system: rw_core::report::system(),
                step: step.into(),
                code: code.clone(),
                error: detail.clone(),
                details: cx.details.clone(),
            }
            .render(home().as_deref(), &cx.private);
            let detail = rw_core::report::scrub(&detail, home().as_deref(), &cx.private);
            cx.emit(Event::Failed(Failure { step, code, detail, can_continue, check_only, short_mb, by, has: None, needs: None, report }));
        }
    }
}

fn source_stop(e: SourceError) -> Stop {
    match e {
        SourceError::Stopped => Stop::Stopped { step: "files", unfinished: false },
        SourceError::Download { .. } => fail_continue("files", "download", e.to_string(), false),
        SourceError::Damaged(_) => fail("files", "damaged", e.to_string()),
        SourceError::UnknownBootloader => fail("files", "unknown_bootloader", e.to_string()),
        SourceError::Missing(_) => fail("files", "missing", e.to_string()),
        // the release has no firmware for this model (the Video's only, 1.4)
        SourceError::NotFound(ref n) if Model::ALL.iter().any(|m| m.firmware_zip() == n) => {
            fail("files", "no_build", e.to_string())
        }
        _ => fail("files", "files", e.to_string()),
    }
}

/// The files of the run's source for `model`, with the download's progress
fn files_for(cx: &mut Ctx, src: &Src, model: Model, cache: &std::path::Path, stop: &AtomicBool) -> Result<Files, Stop> {
    match src {
        Src::Release(tag) => {
            let mut each = |p: &source::Fetching| {
                if p.file == model.firmware_zip() {
                    cx.progress("files", p.done, p.total.unwrap_or(0), (0, 0));
                }
            };
            source::fetch_release(&source::Http, &crate::origin(), tag, model, cache, stop, &mut each).map_err(source_stop)
        }
        Src::Folder(p) => source::from_folder(p, model).map_err(source_stop),
    }
}

/// The one FAT32 iPod with a mounted volume, or why not
pub(crate) fn one_ipod() -> Result<IpodDisk, Stop> {
    let found = find_ipods().map_err(|e| fail("ipod", "no_ipod", e))?;
    match found.as_slice() {
        [] => Err(fail_continue("ipod", "no_ipod", "no iPod connected", false)),
        [one] if one.format == DiskFormat::Fat32 && one.mount_point.is_some() => Ok(one.clone()),
        [one] if one.format == DiskFormat::MacHfs => Err(fail("ipod", "mac_formatted", "the iPod is formatted for Mac")),
        [_] => Err(fail_continue("ipod", "no_volume", "the iPod's music volume isn't mounted", false)),
        _ => Err(fail("ipod", "more_than_one", "more than one iPod is connected")),
    }
}

/// What tells one music volume from another beyond discovery's disk number
/// and mount point: on a Mac its partition and VolumeUUID, which MacVolume
/// keeps across the check's remount; on Windows its FAT serial, which the
/// run compares after the helper's write. Taken before and after something
/// slow, such as reading Music, and compared whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VolumeId {
    disk: String,
    partition: Option<String>,
    mount: Option<PathBuf>,
    uuid: Option<String>,
    serial: Option<u32>,
}

pub(crate) fn volume_id(ipod: &IpodDisk) -> Result<VolumeId, String> {
    #[allow(unused_mut)]
    let mut id = VolumeId {
        disk: ipod.disk.clone(),
        partition: ipod.partition.clone(),
        mount: ipod.mount_point.clone(),
        uuid: None,
        serial: ipod.volume_serial,
    };
    #[cfg(target_os = "macos")]
    if dev_volume().is_none() {
        let part = ipod.partition.as_deref().ok_or("the iPod's volume has no partition id")?;
        let v = rw_core::mac_volume::MacVolume::new(&ipod.disk, part).map_err(|e| e.to_string())?;
        if Some(v.mount_point()) != ipod.mount_point.as_deref() {
            return Err("the iPod's volume moved".into());
        }
        id.uuid = v.uuid().map(str::to_string);
    }
    Ok(id)
}

#[cfg(target_os = "macos")]
fn open_volume(ipod: &IpodDisk) -> Result<Box<dyn Volume>, String> {
    if let Some(dev) = dev_volume() {
        return Ok(Box::new(DirVolume::new(dev)));
    }
    let part = ipod.partition.as_deref().ok_or("the iPod's volume has no partition id")?;
    let v = rw_core::mac_volume::MacVolume::new(&ipod.disk, part).map_err(|e| e.to_string())?;
    if Some(v.mount_point()) != ipod.mount_point.as_deref() {
        return Err("the iPod's volume moved".into());
    }
    Ok(Box::new(v))
}

#[cfg(not(target_os = "macos"))]
fn open_volume(ipod: &IpodDisk) -> Result<Box<dyn Volume>, String> {
    match ipod.mount_point.clone() {
        Some(m) => Ok(Box::new(DirVolume::new(m))),
        None => Err("the iPod's volume isn't mounted".into()),
    }
}

fn engine_stop(step: &'static str, e: EngineError) -> Stop {
    let detail = e.to_string();
    match e {
        EngineError::Stopped => Stop::Stopped { step, unfinished: true },
        EngineError::NoRoom(s) => Stop::Failed {
            step,
            code: "no_room".into(),
            detail,
            can_continue: false,
            check_only: false,
            short_mb: Some(s.short_mb()),
            by: None,
        },
        EngineError::Read { .. } => fail_continue(step, "read", detail, true),
        EngineError::Reload(ref err) => {
            let msg = err.to_string();
            let by = msg.strip_suffix(" is using the iPod").map(str::to_string);
            Stop::Failed { step, code: "remount".into(), detail, can_continue: true, check_only: true, short_mb: None, by }
        }
        EngineError::Mismatch { .. } => fail_continue(step, "mismatch", detail, false),
        EngineError::Full { .. } => fail_continue(step, "full", detail, false),
        EngineError::Write { .. } => fail_continue(step, "write", detail, false),
        EngineError::Archive { .. } => fail(step, "archive", detail),
    }
}

/// The room on the volume for these files, before any password and before
/// a bootloader is written
fn room_for(mount: &std::path::Path, fw: &Archive, games: Option<&Archive>, choice: GamesChoice) -> Result<(), Stop> {
    let dir = DirVolume::new(mount);
    let plan = install::plan(&dir, fw, games, choice).map_err(|e| fail_continue("ipod", "unreadable", e.to_string(), false))?;
    let room = install::space(&dir, &plan, fw, games).map_err(|e| fail_continue("ipod", "unreadable", e.to_string(), false))?;
    if room.short_by() > 0 {
        return Err(engine_stop("ipod", EngineError::NoRoom(room)));
    }
    Ok(())
}

/// The run's files, for the report
fn installing(files: &Files) -> String {
    format!("{}, {} {}", files.version_text(), files.model.firmware_zip(), files.firmware_sha256)
}

fn flow(cx: &mut Ctx, src: Src, asked: Option<GamesChoice>, stop: &AtomicBool, check_only: bool, after_fda: bool, hwnd: isize) -> Result<Event, Stop> {
    // 1. The files
    cx.step("files", "now", None);
    let cache = cache_dir(cx.app).map_err(|e| fail("files", "files", e))?;
    let data = cx.app.path().app_data_dir().map_err(|e| fail("files", "files", e.to_string()))?;
    let from_folder = matches!(src, Src::Folder(_));
    // the model the volume says, without a password; the Video's otherwise
    let said = one_ipod().ok().and_then(|i| i.mount_point).and_then(|m| model_of(&m));
    let mut files = files_for(cx, &src, said.unwrap_or(Model::Video), &cache, stop)?;
    let version = files.version_text();
    cx.details.push(("Installing".into(), installing(&files)));
    cx.emit(Event::Begin { version: version.clone(), from_folder, model: files.model });
    cx.step("files", "done", None);

    // 2. The iPod, and the room on it: before any password
    let ipod = one_ipod()?;
    let mount = ipod.mount_point.clone().expect("one_ipod");
    cx.private.push(mount.to_string_lossy().into_owned());
    cx.private.extend(ipod.volume_name.clone());
    // No RockWheel on the volume: likely a first install, so the password
    // asks to write as well as to read
    let want_write = match read_installed(&mount) {
        Installed::OtherModel { target } => return Err(fail("ipod", "other_model", target)),
        Installed::Unreadable { error } => return Err(fail_continue("ipod", "unreadable", error, false)),
        i => {
            cx.details.push(("On the iPod".into(), format!("{i:?}")));
            matches!(i, Installed::StockOnly | Installed::Rockbox { .. })
        }
    };
    cx.details.push((
        "iPod".into(),
        format!(
            "{} GB disk, {} MB free",
            ipod.disk_bytes.unwrap_or(0) / 1_000_000_000,
            ipod.free_bytes.unwrap_or(0) / 1_000_000
        ),
    ));
    let mut fw = Archive::open_firmware(&files.firmware, files.model).map_err(|e| fail("files", "archive", e.to_string()))?;
    let mut games = files.games.as_deref().map(Archive::open).transpose().map_err(|e| fail("files", "archive", e.to_string()))?;
    // the Options column's choice, or the iPod's own: an update keeps what it has
    let choice = read_games(&mount).choice(asked);
    cx.details.push(("Games".into(), format!("{choice:?}{}", if asked.is_some() { ", chosen" } else { "" })));
    let mut games_missing = asked.is_some() && games.is_none();
    room_for(&mount, &fw, games.as_ref(), choice)?;

    // 3. The disk check: a Video or a photo, FAT32, with a bootloader,
    // written now for a first install
    cx.step("ipod", "now", None);
    let first_install = if dev_volume().is_none() {
        match crate::prepare::check_and_prepare(cx, &ipod, want_write, after_fda, &files, &data, &cache, hwnd) {
            // the volume said nothing, or something else than the disk:
            // nothing was written; that model's files, and the check again
            Err(Stop::WrongModel(model)) => {
                cx.details.push(("Model".into(), format!("the disk says {model:?}, the volume {said:?}")));
                cx.step("files", "now", None);
                files = files_for(cx, &src, model, &cache, stop)?;
                if files.version_text() != version {
                    return Err(fail("files", "files", "the other model's files are another version"));
                }
                cx.details.push(("Installing".into(), installing(&files)));
                cx.emit(Event::Begin { version: version.clone(), from_folder, model: files.model });
                fw = Archive::open_firmware(&files.firmware, files.model).map_err(|e| fail("files", "archive", e.to_string()))?;
                games = files.games.as_deref().map(Archive::open).transpose().map_err(|e| fail("files", "archive", e.to_string()))?;
                games_missing = asked.is_some() && games.is_none();
                cx.step("files", "done", None);
                // the room for these files, before their bootloader is written
                room_for(&mount, &fw, games.as_ref(), choice)?;
                cx.step("ipod", "now", None);
                crate::prepare::check_and_prepare(cx, &ipod, want_write, after_fda, &files, &data, &cache, hwnd)?
            }
            r => r?,
        }
    } else {
        cx.step("ipod", "done", None);
        false
    };
    // the same iPod as before the password; after the bootloader's write
    // its volume was mounted again, perhaps elsewhere
    let again = one_ipod()?;
    let moved = again.mount_point != ipod.mount_point && !first_install;
    // Windows: the volume's serial number too (the helper's write was tied to it)
    let other_volume = matches!((ipod.volume_serial, again.volume_serial), (Some(a), Some(b)) if a != b);
    if again.disk != ipod.disk || again.partition != ipod.partition || moved || other_volume {
        return Err(fail_continue("ipod", "ipod_changed", "the iPod changed during the check", false));
    }
    let ipod = again;

    // 4. The copy
    let mut vol = open_volume(&ipod).map_err(|e| fail_continue("copy", "ipod_changed", e, false))?;
    let plan = install::plan(&*vol, &fw, games.as_ref(), choice).map_err(|e| engine_stop("copy", EngineError::Write { path: String::new(), error: e }))?;
    cx.details.push(("Plan".into(), format!("{plan:?}")));
    // Continue after a failed read only checks, when the mark is this run's
    let resume_check = check_only && plan.unfinished.as_ref().is_some_and(|m| m.to == version);
    let games_action = plan.games;
    let mut job = Job { firmware: &mut fw, games: games.as_mut(), plan, to: version.clone(), tag: files.tag.clone() };
    let mut outcome = install::Outcome::default();
    let app = cx.app;
    {
        let mut each = |p: &Progress| {
            let step = match p.phase {
                install::Phase::Copy => "copy",
                install::Phase::Check => "check",
            };
            cx.progress(step, p.bytes_done, p.bytes_total, (p.files_done, p.files_total));
        };
        if !resume_check {
            app.emit("install", Event::Step { step: "copy", state: "now", detail: None }).ok();
            let room = install::space(&*vol, &job.plan, job.firmware, job.games.as_deref())
                .map_err(|e| engine_stop("copy", EngineError::Read { path: String::new(), error: e }))?;
            if room.short_by() > 0 {
                return Err(engine_stop("copy", EngineError::NoRoom(room)));
            }
            outcome = install::copy(&*vol, &mut job, stop, &mut each).map_err(|e| engine_stop("copy", e))?;
            app.emit("install", Event::Step { step: "copy", state: "done", detail: None }).ok();
        } else {
            app.emit("install", Event::Step { step: "copy", state: "done", detail: None }).ok();
        }

        // 5. The check of the copy
        app.emit("install", Event::Step { step: "check", state: "now", detail: None }).ok();
        outcome.rewritten = install::check(&mut *vol, &mut job, stop, &mut each).map_err(|e| engine_stop("check", e))?;
    }
    install::finish(&*vol).map_err(|e| engine_stop("check", e))?;
    cx.step("check", "done", None);

    // 6. Eject
    cx.step("eject", "now", None);
    drop(vol);
    let ejected = if dev_volume().is_some() {
        EjectOutcome::Ejected
    } else {
        rw_core::eject::eject(&ipod.disk)
    };
    cx.step("eject", "done", None);
    Ok(Event::Done {
        version,
        model: files.model,
        ejected,
        moved_aside: outcome.moved_aside,
        rewritten: outcome.rewritten.len(),
        first_install,
        games: games_action,
        games_missing,
    })
}
