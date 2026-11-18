//! The disk check and, for a first install, the bootloader (plan §3.3 step
//! 4), within a run.
//!
//! Mac: one authopen session. When the iPod looks like a first install (no
//! RockWheel on its volume), the one password asks for both rights, to read
//! and to write `/dev/rdiskN`, so the check and the bootloader take one
//! dialog. The bootloader is written by rw_core::bootwrite: plan, backup on
//! this computer, `diskutil unmountDisk`, the read-write descriptor, the
//! identity check, the write with read-back, `diskutil mountDisk`. If macOS
//! refuses the read-write descriptor, the Full Disk Access screen; after it,
//! the fallback: the root helper's `add-bootloader`, which runs the same
//! writer on its own descriptor (osascript, a checked private copy of the
//! helper). A refusal after Full Disk Access is otherwise reported, not
//! asked about again.
//!
//! Windows: the helper's `inspect` with UAC, then for a first install its
//! `add-bootloader`, a second UAC, as install.ps1 asks twice (three times
//! when the disk turns out the other model than the files: flow.rs). A backup of
//! this volume's whose write didn't finish (a cut cable) goes into that
//! launch folder, and the helper settles it first, as a Mac's run does: a
//! write that moved images (the photo's) can't simply be planned afresh,
//! since the move overwrote the old images' bytes before the directory.
//!
//! The disk check reads the iPod's model from its firmware partition; when
//! it isn't the model the files are for, nothing is written, and the run
//! takes that model's files (flow.rs, Stop::WrongModel).
//!
//! The helper ties its write to the music volume the app checked by that
//! volume's serial number, and returns its plan; the app keeps it with its
//! own backups.
//!
//! On a Mac, a backup whose write didn't finish (a cut cable) is found here
//! on the next run and settled by rw_core::bootwrite::recovery's decision,
//! before anything else.

#[cfg(target_os = "macos")]
use crate::flow::one_ipod;
use crate::flow::{fail, fail_continue, Ctx, Stop};
use rw_core::bootwrite::{self, HelperOutcome, Plan};
#[cfg(target_os = "macos")]
use rw_core::bootwrite::BootFile;
use rw_core::diskinfo::Readiness;
use rw_core::inspect::{Report, PENDING_DIR, RESULT_FILE};
#[cfg(not(target_os = "macos"))]
use rw_core::model::Model;
use rw_core::source::Files;
use rw_core::state::IpodDisk;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

/// The backups' folder in the app's data folder (Application Support,
/// AppData): never the cache, which the system may empty
pub const BACKUPS: &str = "bootloader-backups";

pub(crate) fn backups(data: &Path) -> PathBuf {
    data.join(BACKUPS)
}

/// The bootloader for the files' model (the disk's: the check compared
/// them): the one built into the app, or else the release's file; either
/// must be in the app's table for that model. Read once, into memory.
/// (Windows: the helper writes the one built into it.)
#[cfg(target_os = "macos")]
fn boot_file(files: &Files) -> Result<BootFile, Stop> {
    if let Some(b) = rw_core::bootloaders::embedded(files.model) {
        return bootwrite::known_file(b).map_err(|e| fail("prepare", "unknown_bootloader", e.to_string()));
    }
    let path = files.bootloader.clone().ok_or_else(|| {
        fail("prepare", "no_bootloader_file", format!("the files have no {}", files.model.bootloader_file()))
    })?;
    let bytes = std::fs::read(&path).map_err(|e| fail("prepare", "no_bootloader_file", e.to_string()))?;
    bootwrite::known_file(&bytes).map_err(|e| fail("prepare", "unknown_bootloader", e.to_string()))
}

#[cfg(target_os = "macos")]
fn plan_stop(e: bootwrite::BootError) -> Stop {
    match e {
        bootwrite::BootError::NoRoom { .. } | bootwrite::BootError::TooBig | bootwrite::BootError::TooMuchToMove { .. } => {
            fail("prepare", "no_room_bootloader", e.to_string())
        }
        bootwrite::BootError::Read(_) => fail_continue("prepare", "check_failed", e.to_string(), false),
        bootwrite::BootError::OldFirmware { has, needs } => Stop::OldFirmware { has, needs },
        _ => fail("prepare", "prepare_refused", e.to_string()),
    }
}

/// Waits for the iPod's music volume to be mounted again
#[cfg(target_os = "macos")]
fn wait_for_volume(disk: &str) -> Result<IpodDisk, Stop> {
    let start = Instant::now();
    loop {
        if let Ok(i) = one_ipod() {
            if i.disk == disk {
                return Ok(i);
            }
        }
        if start.elapsed() > Duration::from_secs(30) {
            return Err(fail_continue("prepare", "no_volume", "the iPod's volume didn't come back", false));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// A helper's plan, kept with the app's backups: `keep` reads it back, so a
/// copy that didn't take is an error
fn store(plan: &Plan, data: &Path, status: &str) -> Result<PathBuf, String> {
    let root = backups(data);
    let stamp = rw_core::install::stamp();
    let dir = (0..100)
        .map(|i| root.join(if i == 0 { format!("{stamp}-helper") } else { format!("{stamp}-helper-{i}") }))
        .find(|d| !d.exists())
        .ok_or("no free folder name")?;
    bootwrite::keep(plan, &dir).map_err(|e| e.to_string())?;
    bootwrite::set_status(&dir, status).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// The newest backup of this volume's whose write may not have finished
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn pending_for(data: &Path, serial: Option<u32>) -> Option<PathBuf> {
    let serial = serial?;
    bootwrite::pending(&backups(data))
        .into_iter()
        .find(|d| bootwrite::load(d).is_ok_and(|p| p.volume_serial() == Some(serial)))
}

/// The helper's `add-bootloader`, elevated: Windows, and a Mac where authopen
/// can't write even after Full Disk Access. On a Mac the disk must be
/// unmounted already. `pending`: a backup of this volume's whose write
/// didn't finish, for the helper to settle first. True when the helper
/// wrote a bootloader; false when the disk had one it keeps.
fn by_helper(cx: &mut Ctx, ipod: &IpodDisk, serial: u32, data: &Path, cache: &Path, hwnd: isize, pending: Option<&Path>) -> Result<bool, Stop> {
    let helper = crate::elevate::helper_path().map_err(|e| fail("prepare", "prepare_failed", e))?;
    let run = crate::elevate::RunDir::create(cache).map_err(|e| fail("prepare", "prepare_failed", e.to_string()))?;
    if let Some(dir) = pending {
        let plan = bootwrite::load(dir).map_err(|e| fail("prepare", "backup", e.to_string()))?;
        bootwrite::keep(&plan, &run.path().join(PENDING_DIR)).map_err(|e| fail("prepare", "backup", e.to_string()))?;
    }
    let serial = format!("{serial:08x}");
    let outcome = crate::elevate::run_elevated(&helper, run.path(), &["add-bootloader", &ipod.disk, &serial], hwnd);
    if matches!(outcome, crate::elevate::Outcome::Cancelled) {
        return Err(Stop::Cancelled);
    }
    let report: Option<Report> = std::fs::read_to_string(run.path().join(RESULT_FILE))
        .ok()
        .and_then(|j| serde_json::from_str(&j).ok());
    // The helper's own result. Without one: if it kept a backup in the launch
    // folder, its write may have been cut; without a backup it never got as
    // far as writing (keep comes before any write), whatever stopped it.
    let w: HelperOutcome = match (&report, bootwrite::load(run.path()).ok()) {
        (Some(r), _) => r.write.clone().unwrap_or_default(),
        (None, Some(plan)) => HelperOutcome {
            outcome: "restore_failed".into(),
            detail: Some(format!("the helper ended without a report ({})", describe(&outcome))),
            plan: Some(plan),
        },
        (None, None) => {
            return Err(fail_continue(
                "prepare",
                "prepare_failed",
                format!("nothing was written: {}", describe(&outcome)),
                false,
            ))
        }
    };
    cx.details.push(("Helper".into(), format!("{} {:?} {:?}", w.outcome, w.detail, report.as_ref().and_then(|r| r.refused.clone()))));
    // the pending backup first: its new status, kept with the app's backups
    if let (Some(dir), Some(s)) = (pending, report.as_ref().and_then(|r| r.settled.clone())) {
        cx.details.push(("Recovery".into(), format!("{}: {} {:?}", dir.display(), s.outcome, s.detail)));
        if let Some(status) = &s.status {
            bootwrite::set_status(dir, status)
                .map_err(|e| fail("prepare", "backup", format!("couldn't set {}'s status to {status}: {e}", dir.display())))?;
        }
        if s.outcome == "put_back_failed" {
            return Err(fail_continue("prepare", "restore_failed", s.detail.unwrap_or_default(), false));
        }
    }
    if let Some(plan) = &w.plan {
        let status = match w.outcome.as_str() {
            "written" => "done",
            "rolled_back" => "restored",
            "restore_failed" => "writing",
            _ => "unused",
        };
        match store(plan, data, status) {
            Ok(dir) => cx.details.push(("Backup".into(), dir.display().to_string())),
            Err(e) => {
                // the launch folder holds the only copy: it stays
                let kept = run.keep();
                return Err(fail_continue(
                    "prepare",
                    "backup_copy",
                    format!("couldn't copy the backup out ({e}); it stays in {}", kept.display()),
                    false,
                ));
            }
        }
    }
    if let Some(r) = report.as_ref().and_then(|r| r.refused.clone()) {
        return Err(fail("prepare", "prepare_refused", r));
    }
    let detail = w.detail.clone().unwrap_or_default();
    match w.outcome.as_str() {
        "written" => Ok(true),
        "kept" => Ok(false),
        "rolled_back" => Err(fail_continue("prepare", "rolled_back", detail, false)),
        "restore_failed" => Err(fail_continue("prepare", "restore_failed", detail, false)),
        "refused" => Err(fail("prepare", "prepare_refused", detail)),
        _ => Err(fail_continue("prepare", "prepare_failed", describe(&outcome), false)),
    }
}

fn describe(o: &crate::elevate::Outcome) -> String {
    match o {
        crate::elevate::Outcome::Exited(c) => match crate::elevate::exit_words(*c) {
            Some(w) => format!("{w} (exit {c})"),
            None if *c == 3 => "the helper refused its launch folder (exit 3)".into(),
            None => format!("the helper ended with exit {c}"),
        },
        crate::elevate::Outcome::Cancelled => "cancelled".into(),
        crate::elevate::Outcome::Failed(e) => e.clone(),
    }
}

/// Checks the disk, settles an earlier cut write, and writes the bootloader
/// for a first install. True when the bootloader was written now.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_and_prepare(
    cx: &mut Ctx,
    ipod: &IpodDisk,
    want_write: bool,
    after_fda: bool,
    files: &Files,
    data: &Path,
    cache: &Path,
    hwnd: isize,
) -> Result<bool, Stop> {
    #[cfg(target_os = "macos")]
    {
        let _ = hwnd;
        mac::run(cx, ipod, want_write, after_fda, files, data, cache)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = want_write;
        use crate::CheckResult;
        let summary = match crate::check_disk(cache, hwnd, ipod, after_fda) {
            CheckResult::Done { summary, .. } => summary,
            CheckResult::Cancelled => return Err(Stop::Cancelled),
            CheckResult::NeedsFullDiskAccess { detail } => return Err(Stop::NeedsFda(detail)),
            CheckResult::Failed { error } => return Err(fail_continue("ipod", "check_failed", error, false)),
            // check_disk itself never refuses; check_ipod does, before it
            CheckResult::Refused { code } => return Err(fail_continue("ipod", code, code, false)),
        };
        cx.details.push(("Disk check".into(), format!("{summary:?}")));
        let unusual = summary.direct_error.is_some();
        // the files must be for the disk's model before anything is written
        if let Some(m) = summary.model_number.and_then(|n| Model::from_fw_model(n as u32)) {
            if m != files.model {
                return Err(Stop::WrongModel(m));
            }
        }
        let pending = pending_for(data, ipod.volume_serial);
        match summary.readiness() {
            Some(Readiness::Ready) if !unusual && pending.is_none() => {
                cx.step("ipod", "done", None);
                Ok(false)
            }
            Some(Readiness::Ready | Readiness::NeedsBootloader) if !unusual => {
                cx.step("ipod", "done", None);
                cx.step("prepare", "now", None);
                // the helper settles a cut write first, then writes the
                // bootloader built into it for the disk's model, if needed
                let serial = ipod
                    .volume_serial
                    .ok_or_else(|| fail("prepare", "prepare_refused", "Windows gave no serial number for the iPod's volume"))?;
                let written = by_helper(cx, ipod, serial, data, cache, hwnd, pending.as_deref())?;
                cx.step("prepare", "done", None);
                Ok(written)
            }
            other => Err(readiness_stop(other, summary.direct_error.or(summary.patcher_error))),
        }
    }
}

fn readiness_stop(r: Option<Readiness>, why: Option<String>) -> Stop {
    match r {
        Some(Readiness::NotSupported) => fail("ipod", "not_supported", "neither an iPod Video nor an iPod photo"),
        Some(Readiness::OldFirmware { has, needs }) => Stop::OldFirmware { has, needs },
        Some(Readiness::MacFormatted) => fail("ipod", "mac_formatted", "macpod"),
        Some(Readiness::Unusual) => fail("ipod", "check_unknown", "the firmware directory isn't laid out as ipodpatcher expects"),
        _ => fail_continue("ipod", "check_unknown", why.unwrap_or_default(), false),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use rw_core::authopen::{inspect_with, CheckError, OpenError, Opened, Session};
    use rw_core::bootwrite::{Recovery, WriteError};
    use rw_core::mac_volume::{mount_disk, unmount_disk};

    const PROMPT_CHECK: &str = "RockWheel wants to read your iPod’s disk, to see which firmware it starts.";
    const PROMPT_INSTALL: &str = "RockWheel wants to check your iPod’s disk and prepare it to start RockWheel.";
    const PROMPT_PREPARE: &str = "RockWheel wants to prepare your iPod’s disk to start RockWheel.";

    /// macOS's refusal asks for Full Disk Access once; after it, it's an error
    fn open_stop(step: &'static str, after_fda: bool) -> impl Fn(OpenError) -> Stop {
        move |e| match e {
            OpenError::Cancelled => Stop::Cancelled,
            OpenError::Denied { detail } if after_fda => fail(step, "fda_refused", detail),
            OpenError::Denied { detail } => Stop::NeedsFda(detail),
            OpenError::NotAllowed => fail(step, "not_allowed", "the password wasn't accepted"),
            e => fail_continue(step, "check_failed", e.to_string(), false),
        }
    }

    fn check_stop(after_fda: bool) -> impl Fn(CheckError) -> Stop {
        move |e| match e {
            CheckError::Open(o) => open_stop("ipod", after_fda)(o),
            e => fail_continue("ipod", "check_failed", e.to_string(), false),
        }
    }

    /// The session can write, asking again if it couldn't
    fn writable(s: &mut Session, disk: &str, after_fda: bool) -> Result<(), Stop> {
        if !s.can_write() {
            *s = Session::begin(disk, true, &crate::texts::text("prompt_prepare", PROMPT_PREPARE)).map_err(open_stop("prepare", after_fda))?;
        }
        Ok(())
    }

    fn unmount(disk: &str) -> Result<(), Stop> {
        unmount_disk(disk).map_err(|e| {
            let msg = e.to_string();
            let mut st = fail_continue("prepare", "unmount", msg.clone(), false);
            if let Stop::Failed { by, .. } = &mut st {
                *by = msg.strip_suffix(" is using the iPod").map(str::to_string);
            }
            st
        })
    }

    /// Unmounts the disk, runs `f` with a read-write descriptor, and mounts
    /// it again whatever happened
    fn with_writer<T>(
        s: &mut Session,
        disk: &str,
        f: impl FnOnce(&mut Opened) -> T,
    ) -> Result<Result<T, OpenError>, Stop> {
        unmount(disk)?;
        let r = s.open(true).map(|mut w| f(&mut w));
        let _ = mount_disk(disk);
        Ok(r)
    }

    /// A backup's new status; a status that can't be set would keep the
    /// backup pending, and every run would read the iPod for it again
    fn settle(dir: &Path, status: &str) -> Result<(), Stop> {
        bootwrite::set_status(dir, status).map_err(|e| {
            fail("prepare", "backup", format!("couldn't set {}'s status to {status}: {e}", dir.display()))
        })
    }

    /// Backups of this disk whose write may not have finished, settled as
    /// rw_core::bootwrite::recovery decides. True if the disk changed.
    fn recover(cx: &mut Ctx, s: &mut Session, rd: &mut Opened, disk: &str, data: &Path, after_fda: bool) -> Result<bool, Stop> {
        let mut changed = false;
        for dir in bootwrite::pending(&backups(data)) {
            let Ok(plan) = bootwrite::load(&dir) else {
                settle(&dir, "stale")?;
                continue;
            };
            let bytes = rd.bytes;
            match bootwrite::recovery(rd, &plan, bytes) {
                Recovery::NotThisDisk => {}
                Recovery::Stale { why } => {
                    cx.details.push(("Recovery".into(), format!("{}: no longer applies ({why})", dir.display())));
                    settle(&dir, "stale")?;
                }
                Recovery::Settle { status } => settle(&dir, &status)?,
                Recovery::PutBack => {
                    cx.details.push(("Recovery".into(), format!("{} put back", dir.display())));
                    cx.step("prepare", "now", None);
                    writable(s, disk, after_fda)?;
                    let r = with_writer(s, disk, |w| {
                        let bytes = w.bytes;
                        bootwrite::restore(w, &plan, bytes)
                    })?;
                    match r {
                        Ok(Ok(_)) => {
                            settle(&dir, "restored")?;
                            changed = true;
                        }
                        Ok(Err(e)) => return Err(fail_continue("prepare", "restore_failed", e, false)),
                        Err(e) => return Err(open_stop("prepare", after_fda)(e)),
                    }
                    wait_for_volume(disk)?;
                }
            }
        }
        Ok(changed)
    }

    pub(super) fn run(
        cx: &mut Ctx,
        ipod: &IpodDisk,
        want_write: bool,
        after_fda: bool,
        files: &Files,
        data: &Path,
        cache: &Path,
    ) -> Result<bool, Stop> {
        let prompt = if want_write {
            crate::texts::text("prompt_install", PROMPT_INSTALL)
        } else {
            crate::texts::text("prompt_check", PROMPT_CHECK)
        };
        let mut s = Session::begin(&ipod.disk, want_write, &prompt).map_err(open_stop("ipod", after_fda))?;
        let (mut info, mut rd) = inspect_with(&mut s, ipod.disk_bytes).map_err(check_stop(after_fda))?;
        if recover(cx, &mut s, &mut rd, &ipod.disk, data, after_fda)? {
            (info, rd) = inspect_with(&mut s, ipod.disk_bytes).map_err(check_stop(after_fda))?;
        }
        cx.details.push(("Disk check".into(), format!("via {:?}: {:?} {:?}", rd.via, info.model, info.bootloader)));
        // the files must be for the disk's model before anything is written
        if let Some(m) = info.model {
            if m != files.model {
                return Err(Stop::WrongModel(m));
            }
        }
        match rw_core::diskinfo::readiness(&info) {
            Readiness::Ready => {
                cx.step("ipod", "done", None);
                return Ok(false);
            }
            Readiness::NeedsBootloader => {}
            other => return Err(readiness_stop(Some(other), None)),
        }
        cx.step("ipod", "done", None);
        cx.step("prepare", "now", None);

        // the right to write first: a second dialog when the iPod didn't look
        // like a first install, where Cancel leaves nothing behind
        writable(&mut s, &ipod.disk, after_fda)?;

        // plan and backup, through the read-only descriptor
        let boot = boot_file(files)?;
        let (sector, bytes) = (rd.sector, rd.bytes);
        let plan = bootwrite::plan(&mut rd, sector, bytes, &boot, bootwrite::Policy::Replaceable).map_err(plan_stop)?;
        drop(rd);
        let dir = backups(data).join(rw_core::install::stamp());
        let kept = bootwrite::keep(&plan, &dir).map_err(|e| fail("prepare", "backup", e.to_string()))?;
        cx.details.push(("Backup".into(), format!("{} ({})", kept.dir().display(), kept.sha256())));

        let r = match with_writer(&mut s, &ipod.disk, |w| {
            let bytes = w.bytes;
            let r = bootwrite::write(w, &plan, bytes, &kept);
            (r, w.flush_note.take())
        }) {
            Ok(Ok((r, note))) => {
                if let Some(n) = note {
                    cx.details.push(("Cache flush".into(), n));
                }
                Ok(r)
            }
            Ok(Err(e)) => Err(e),
            Err(stop) => {
                // the disk couldn't be unmounted: nothing was written
                let _ = bootwrite::set_status(&dir, "unused");
                return Err(stop);
            }
        };
        match r {
            Ok(Ok(())) => {
                let _ = bootwrite::set_status(&dir, "done");
            }
            Ok(Err(e)) => {
                let detail = e.to_string();
                return Err(match e {
                    WriteError::NotTheSameDisk(_) | WriteError::Backup(_) => {
                        let _ = bootwrite::set_status(&dir, "unused");
                        let code = if matches!(e, WriteError::Backup(_)) { "backup" } else { "ipod_changed" };
                        fail_continue("prepare", code, detail, false)
                    }
                    WriteError::RolledBack(_) => {
                        let _ = bootwrite::set_status(&dir, "restored");
                        fail_continue("prepare", "rolled_back", detail, false)
                    }
                    // the backup stays pending: the next run settles it
                    WriteError::RestoreFailed { .. } => fail_continue("prepare", "restore_failed", detail, false),
                });
            }
            Err(OpenError::Denied { detail }) => {
                let _ = bootwrite::set_status(&dir, "unused");
                if !after_fda {
                    return Err(Stop::NeedsFda(detail));
                }
                // Full Disk Access was given and authopen still can't write:
                // the root helper, with the same writer, on this volume
                let serial = plan
                    .volume_serial()
                    .ok_or_else(|| fail("prepare", "prepare_refused", "no volume serial in the plan"))?;
                wait_for_volume(&ipod.disk)?;
                unmount(&ipod.disk)?;
                let r = by_helper(cx, ipod, serial, data, cache, 0, None);
                let _ = mount_disk(&ipod.disk);
                r?;
            }
            Err(e) => {
                let _ = bootwrite::set_status(&dir, "unused");
                return Err(open_stop("prepare", after_fda)(e));
            }
        }
        wait_for_volume(&ipod.disk)?;
        cx.step("prepare", "done", None);
        Ok(true)
    }
}
