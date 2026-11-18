//! RockWheel, the app (the RockWheel-Installer repository): the window. It shows the iPod's state and the latest
//! release, checks the iPod's disk ("Check iPod"), and updates RockWheel:
//! the files by exact tag or from a folder, the room check, the disk check,
//! the bootloader for a first install, the copy, the check of the copy, and
//! the eject (plan §3.3). The Options sheet chooses the extra games for the
//! next run and brings playlist folders over from Music or iTunes (§6).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod covers;
mod elevate;
mod flow;
mod lastfm;
#[cfg(target_os = "macos")]
mod menu;
mod prepare;
mod texts;

use rw_core::inspect::{Platform, Summary};
use rw_core::release::{self, Latest};
use rw_core::install::GamesChoice;
use rw_core::state::{decide, offer, read_games, read_installed, GamesFound, IpodDisk, IpodState, Offer};
use rw_core::itunesdb::read_name;
use rw_core::sysinfo::{read_family, Family};
use rw_core::version::Version;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

/// The last state, so that polling doesn't read the iPod's volume again
/// while the same disk stays connected; with the extra games it has
#[derive(Default)]
struct Last(Mutex<Option<Seen>>);

/// The disks discovery gave, the state they made, and what the volume says
/// of the extra games, of the iPod's family and of its name
type Seen = (Vec<IpodDisk>, IpodState, Option<GamesFound>, Option<Family>, Option<String>);

/// The run in progress, if any: its Stop flag
#[derive(Default)]
pub(crate) struct Running(pub(crate) Mutex<Option<Arc<AtomicBool>>>);

/// Playlist folders are being brought over: no run starts meanwhile
#[derive(Default)]
pub(crate) struct BringingFolders(pub(crate) AtomicBool);

#[derive(Serialize)]
struct StateView {
    platform: &'static str,
    state: IpodState,
    offer: Option<Offer>,
    /// The extra games on the one iPod's volume, for the Options sheet
    games: Option<GamesFound>,
    /// The iPod's family from its SysInfoExtended, for the device card
    model: Option<Family>,
    /// The iPod's name from its iTunesDB, for the device card
    name: Option<String>,
    /// A run is going on: the window shows its screen, not the main one
    running: bool,
}

fn same_disks(a: &[IpodDisk], b: &[IpodDisk]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.disk == y.disk && x.format == y.format && x.mount_point == y.mount_point
        })
}

fn platform_name() -> &'static str {
    match Platform::current() {
        Platform::Mac => "mac",
        Platform::Windows => "windows",
    }
}

/// Debug builds only: RW_DEV_VOLUME=<folder> stands for one FAT32 iPod
/// mounted there, and no disk is looked at. For trying the window without an
/// iPod, or with one connected that must be left alone.
pub(crate) fn dev_volume() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        std::env::var_os("RW_DEV_VOLUME").map(PathBuf::from)
    } else {
        None
    }
}

pub(crate) fn find_ipods() -> Result<Vec<IpodDisk>, String> {
    match dev_volume() {
        Some(folder) => Ok(vec![IpodDisk {
            disk: "disk99".into(),
            format: rw_core::state::DiskFormat::Fat32,
            volume_name: Some("IPOD".into()),
            free_bytes: rw_core::discover::free_bytes(&folder),
            mount_point: Some(folder),
            partition: None,
            volume_serial: None,
            disk_bytes: Some(30_000_000_000),
        }]),
        None => rw_core::discover::find_ipods(),
    }
}

#[tauri::command]
async fn ipod_state(
    last: State<'_, Last>,
    running: State<'_, Running>,
    latest: Option<String>,
    reread: bool,
) -> Result<StateView, String> {
    let busy = running.0.lock().unwrap().is_some();
    let found = tauri::async_runtime::spawn_blocking(find_ipods)
        .await
        .map_err(|e| e.to_string())??;
    let kept = {
        let guard = last.0.lock().unwrap();
        match &*guard {
            Some((disks, state, games, model, name)) if !reread && same_disks(disks, &found) => {
                Some((state.clone(), *games, *model, name.clone()))
            }
            _ => None,
        }
    };
    let (state, games, model, name) = match kept {
        Some((mut s, games, model, name)) => {
            // free space is cheap to ask again; the volume isn't read
            if let (IpodState::One { ipod, .. }, Some(new)) = (&mut s, found.first()) {
                ipod.free_bytes = new.free_bytes;
            }
            (s, games, model, name)
        }
        None => {
            let disks = found.clone();
            let (s, games, model, name) = tauri::async_runtime::spawn_blocking(move || {
                let s = decide(disks, read_installed);
                let games = match &s {
                    IpodState::One { ipod, .. } => ipod.mount_point.as_deref().map(read_games),
                    _ => None,
                };
                // any mounted volume: a Mac-formatted iPod's too
                let mount = match &s {
                    IpodState::One { ipod, .. } | IpodState::MacFormatted { ipod } | IpodState::NoMusicVolume { ipod } => {
                        ipod.mount_point.as_deref()
                    }
                    _ => None,
                };
                let model = mount.and_then(read_family);
                let name = mount.and_then(read_name);
                (s, games, model, name)
            })
            .await
            .map_err(|e| e.to_string())?;
            *last.0.lock().unwrap() = Some((found, s.clone(), games, model, name.clone()));
            (s, games, model, name)
        }
    };
    let latest = latest.as_deref().and_then(Version::parse);
    let offer = match &state {
        IpodState::One { installed, .. } => Some(offer_for(installed, latest.as_ref())),
        _ => None,
    };
    Ok(StateView { platform: platform_name(), state, offer, games, model, name, running: busy })
}

/// The downloads and the latest release's answer. A test build keeps its
/// own, so that a served test release and GitHub's never share a cache.
pub(crate) fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    Ok(match cache_dir_name() {
        Some(sub) => dir.join(sub),
        None => dir,
    })
}

fn cache_dir_name() -> Option<&'static str> {
    cfg!(feature = "test-release-source").then_some("test-release-source")
}

/// Where releases come from: GitHub. A build with the test-release-source
/// feature (never a release) takes them from RW_TEST_RELEASES, an http
/// address, or http://127.0.0.1:8765 (README, "A test build with a local
/// release").
pub(crate) fn origin() -> release::Origin {
    #[cfg(feature = "test-release-source")]
    {
        release::Origin::Local(test_base(std::env::var("RW_TEST_RELEASES").ok().as_deref()))
    }
    #[cfg(not(feature = "test-release-source"))]
    {
        release::GITHUB
    }
}

#[cfg(feature = "test-release-source")]
const TEST_BASE: &str = "http://127.0.0.1:8765";

/// An http(s) address with nothing after its path, without its last `/`;
/// else the default
#[cfg(feature = "test-release-source")]
fn test_base(asked: Option<&str>) -> String {
    let ok = |a: &str| {
        (a.starts_with("http://") || a.starts_with("https://")) && a.len() < 200 && a.bytes().all(|b| b.is_ascii_graphic() && b != b'?' && b != b'#')
    };
    match asked.map(|a| a.trim().trim_end_matches('/')) {
        Some(a) if ok(a) => a.to_string(),
        _ => TEST_BASE.to_string(),
    }
}

/// A test build's release address, for the window to say so; None in a
/// real build
#[tauri::command]
fn test_source() -> Option<String> {
    match origin() {
        release::Origin::GitHub(_) => None,
        #[cfg(feature = "test-release-source")]
        release::Origin::Local(base) => Some(base),
    }
}

/// A test build offers the served release to a development build (an
/// ipod-native one, as the owner's iPods have), so that the online update
/// can be tried on such an iPod; a real build offers it nothing
fn offer_for(installed: &rw_core::state::Installed, latest: Option<&Version>) -> Offer {
    let o = offer(installed, latest);
    #[cfg(feature = "test-release-source")]
    if let (Offer::DevelopmentBuild { raw }, Some(l)) = (&o, latest) {
        return Offer::Update { from: raw.clone(), to: l.to_string() };
    }
    o
}

#[tauri::command]
async fn latest_release(app: AppHandle) -> Result<Latest, String> {
    let cache = cache_dir(&app)?.join("latest-release.json");
    tauri::async_runtime::spawn_blocking(move || {
        release::latest(&origin(), &cache, release::now(), &release::Http::default())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum CheckResult {
    /// The disk was read
    Done { summary: Box<Summary>, report: String },
    /// The password or UAC dialog was cancelled
    Cancelled,
    /// macOS's privacy control refused the disk: Full Disk Access is needed
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NeedsFullDiskAccess { detail: String },
    Failed { error: String },
    /// Nothing to check: the window says why in its language, by this code
    /// (its errors' heads: no_ipod, more_than_one)
    Refused { code: &'static str },
}

/// "Check iPod": reads the one iPod discovery finds now. The window doesn't
/// choose the disk. `after_fda` is Try Again on the Full Disk Access screen:
/// a refusal then is an error, not the same screen again.
#[tauri::command]
async fn check_ipod(app: AppHandle, after_fda: bool) -> Result<CheckResult, String> {
    let base = cache_dir(&app)?;
    let hwnd = window_handle(&app);
    tauri::async_runtime::spawn_blocking(move || {
        if dev_volume().is_some() {
            return CheckResult::Failed { error: "RW_DEV_VOLUME is set: there is no disk to check".into() };
        }
        let found = match rw_core::discover::find_ipods() {
            Ok(f) => f,
            Err(e) => return CheckResult::Failed { error: e },
        };
        match found.as_slice() {
            [one] => check_disk(&base, hwnd, one, after_fda),
            [] => CheckResult::Refused { code: "no_ipod" },
            _ => CheckResult::Refused { code: "more_than_one" },
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(windows)]
pub(crate) fn window_handle(app: &AppHandle) -> isize {
    app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize).unwrap_or(0)
}

#[cfg(not(windows))]
pub(crate) fn window_handle(_: &AppHandle) -> isize {
    0
}

/// The disk check. On a Mac: authopen, read in this process. On Windows:
/// the helper with UAC, as in stage 0.
pub(crate) fn check_disk(base: &std::path::Path, hwnd: isize, ipod: &IpodDisk, after_fda: bool) -> CheckResult {
    #[cfg(target_os = "macos")]
    {
        let _ = (base, hwnd);
        use rw_core::authopen::{inspect, CheckError, OpenError, Via};
        let prompt = texts::text("prompt_check", "RockWheel wants to read your iPod’s disk, to see which firmware it starts.");
        match inspect(&ipod.disk, ipod.disk_bytes, &prompt) {
            Ok((info, via)) => {
                let method = if via == Via::Direct { "direct" } else { "authopen" };
                let mut summary = Summary::from_disk_info(&ipod.disk, &info, method);
                if rw_core::diskinfo::readiness(&info) == rw_core::diskinfo::Readiness::Unusual {
                    summary.direct_error = Some("the firmware directory isn't laid out as ipodpatcher expects".into());
                }
                let report = serde_json::to_string_pretty(&serde_json::json!({
                    "method": method,
                    "disk": ipod.disk,
                    "info": info,
                    "readiness": rw_core::diskinfo::readiness(&info),
                }))
                .unwrap_or_default();
                CheckResult::Done { summary: Box::new(summary), report }
            }
            Err(CheckError::Open(OpenError::Cancelled)) => CheckResult::Cancelled,
            Err(CheckError::Open(OpenError::Denied { detail })) if after_fda => {
                CheckResult::Failed { error: format!("macOS still refuses the iPod's disk with Full Disk Access on: {detail}") }
            }
            Err(CheckError::Open(OpenError::Denied { detail })) => CheckResult::NeedsFullDiskAccess { detail },
            Err(e) => CheckResult::Failed { error: e.to_string() },
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = after_fda;
        use rw_core::inspect::{summarize, RESULT_FILE};
        let helper = match elevate::helper_path() {
            Ok(p) => p,
            Err(e) => return CheckResult::Failed { error: e },
        };
        let run = match elevate::RunDir::create(base) {
            Ok(r) => r,
            Err(e) => return CheckResult::Failed { error: format!("couldn't make a launch folder: {e}") },
        };
        let outcome = elevate::run_elevated(&helper, run.path(), &["inspect", &ipod.disk], hwnd);
        let report = std::fs::read_to_string(run.path().join(RESULT_FILE));
        match (outcome, report) {
            (elevate::Outcome::Cancelled, _) => CheckResult::Cancelled,
            (_, Ok(json)) => match summarize(&json) {
                Ok(summary) => CheckResult::Done { summary: Box::new(summary), report: json },
                Err(e) => CheckResult::Failed { error: e },
            },
            (elevate::Outcome::Failed(e), Err(_)) => CheckResult::Failed { error: e },
            (elevate::Outcome::Exited(code), Err(e)) => CheckResult::Failed {
                error: format!("the helper ended ({code}) without a report: {e}"),
            },
        }
    }
}

/// Starts an install or update in the background; its progress comes as
/// "install" events. `tag` is the release to install (the latest, or the
/// mark's for Finish); `folder` takes the files from a folder instead.
/// `check_only` is Continue after a failed read of the copy; `after_fda` is
/// Try Again on the Full Disk Access screen. `games` is the Options sheet's
/// switch, "add" or "remove", when the person changed it.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn start_install(
    app: AppHandle,
    running: State<'_, Running>,
    bringing: State<'_, BringingFolders>,
    tag: Option<String>,
    folder: Option<String>,
    games: Option<String>,
    check_only: bool,
    after_fda: bool,
) -> Result<(), String> {
    let src = match (tag, folder) {
        (_, Some(f)) => flow::Src::Folder(PathBuf::from(f)),
        (Some(t), None) => flow::Src::Release(t),
        (None, None) => return Err("nothing to install".into()),
    };
    let games = match games.as_deref() {
        None => None,
        Some("add") => Some(GamesChoice::Add),
        Some("remove") => Some(GamesChoice::Remove),
        Some(other) => return Err(format!("unknown games choice {other}")),
    };
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut r = running.0.lock().unwrap();
        if r.is_some() {
            return Err("already running".into());
        }
        if bringing.0.load(Ordering::SeqCst) {
            return Err("playlist folders are being brought over".into());
        }
        *r = Some(stop.clone());
    }
    let hwnd = window_handle(&app);
    std::thread::spawn(move || {
        // cleared however the run ends; a panic only in a debug build, since
        // a release build aborts on one (Cargo.toml, panic = "abort")
        let _done = Done(app.clone());
        // the Last.fm helper doesn't send while the iPod is being written:
        // a send that finds this held tries again a minute later
        let _lastfm = rw_agent::files::data_dir().and_then(|d| rw_agent::files::hold_runs(&d));
        flow::run(&app, src, games, &stop, check_only, after_fda, hwnd);
    });
    Ok(())
}

/// At the end of a run: no run is going on, and the volume is read again
pub(crate) struct Done(pub(crate) AppHandle);

impl Drop for Done {
    fn drop(&mut self) {
        if let Some(r) = self.0.try_state::<Running>() {
            *r.0.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        if let Some(l) = self.0.try_state::<Last>() {
            *l.0.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        if std::thread::panicking() {
            // to whichever run it was: the window listens only to its own
            let _ = self.0.emit("install", serde_json::json!({
                "kind": "failed", "step": "files", "code": "generic", "detail": "the app stopped unexpectedly",
                "can_continue": false, "check_only": false, "report": "the run's thread panicked"
            }));
            let _ = self.0.emit("covers", serde_json::json!({
                "kind": "failed", "code": "generic", "detail": "the app stopped unexpectedly"
            }));
        }
    }
}

/// Stop: after the current file
#[tauri::command]
fn stop_install(running: State<'_, Running>) {
    if let Some(stop) = &*running.0.lock().unwrap() {
        stop.store(true, Ordering::SeqCst);
    }
}

/// "Install from a folder…": a release folder, or a build folder with
/// rockbox.zip in it
#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title(texts::text("picker_title", "Choose a RockWheel release folder, or a build folder with rockbox.zip"))
            .blocking_pick_folder()
            .and_then(|p| p.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())
}

/// System Settings › Privacy & Security: Full Disk Access, or with
/// `pane: "automation"`, Automation (where Music's permission is)
#[tauri::command]
fn open_privacy_settings(pane: Option<String>) -> Result<(), String> {
    let anchor = match pane.as_deref() {
        None | Some("full_disk_access") => "Privacy_AllFiles",
        Some("automation") => "Privacy_Automation",
        Some(other) => return Err(format!("unknown pane {other}")),
    };
    open_url(&format!("x-apple.systempreferences:com.apple.preference.security?{anchor}"))
}

/// A page of the README, by a fixed name: the window never passes a URL
#[tauri::command]
fn open_help(topic: String) -> Result<(), String> {
    let section = match topic.as_str() {
        // a Mac-formatted iPod: what converting means, and install.sh's way
        "mac_format" => "before-you-install",
        _ => return Err(format!("unknown topic {topic}")),
    };
    open_url(&format!("https://github.com/{}#{section}", release::FIRMWARE_REPO))
}

fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(0x0800_0000)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = url;
        Err("not on this system".into())
    }
}

/// What bringing the playlist folders over did
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FoldersResult {
    Done { folders: usize, playlists: usize },
    /// Music or iTunes answered with no folders: nothing was written, and
    /// the iPod keeps the folders it has
    NoFolders,
    /// By this key in strings.js; nothing was written
    Failed { code: String, detail: String },
}

fn folders_failed(code: &str, detail: impl Into<String>) -> FoldersResult {
    FoldersResult::Failed { code: code.into(), detail: detail.into() }
}

/// Playlist folders (plan §6): reads them from Music (osascript) or iTunes
/// (COM through PowerShell), then writes `.rockbox/playlist_folders.txt` on
/// the one iPod with RockWheel. Nothing is written unless all of it was read.
#[tauri::command]
async fn bring_folders(
    app: AppHandle,
    running: State<'_, Running>,
    bringing: State<'_, BringingFolders>,
) -> Result<FoldersResult, String> {
    {
        let r = running.0.lock().unwrap();
        if r.is_some() {
            return Err("an install is running".into());
        }
        if bringing.0.swap(true, Ordering::SeqCst) {
            return Err("already bringing playlist folders over".into());
        }
    }
    // Windows: read-folders.ps1 beside the app, in Program Files
    let resources = app.path().resource_dir().ok();
    let res = tauri::async_runtime::spawn_blocking(move || bring_folders_now(resources.as_deref())).await;
    bringing.0.store(false, Ordering::SeqCst);
    res.map_err(|e| e.to_string())
}

fn bring_folders_now(resources: Option<&std::path::Path>) -> FoldersResult {
    use rw_core::folders::{self, ReadError, WriteError};
    let ipod = match flow::one_ipod() {
        Ok(i) => i,
        Err(flow::Stop::Failed { code, detail, .. }) => return folders_failed(&code, detail),
        Err(_) => return folders_failed("generic", "the iPod couldn't be found"),
    };
    let Some(mount) = ipod.mount_point.clone() else {
        return folders_failed("no_volume", "the iPod's music volume isn't mounted");
    };
    // before Music is asked: no prompt for an iPod the file can't go on
    if !mount.join(".rockbox").is_dir() {
        return folders_failed("no_rockwheel", "no .rockbox folder on the iPod");
    }
    let before = match flow::volume_id(&ipod) {
        Ok(id) => id,
        Err(e) => return folders_failed("no_volume", e),
    };
    let found = match folders::read_current(resources) {
        Ok(f) => f,
        Err(ReadError::NotAllowed) => return folders_failed("not_allowed", ReadError::NotAllowed.to_string()),
        Err(e @ ReadError::NoAnswer) => return folders_failed("no_answer", e.to_string()),
        Err(e @ ReadError::NoITunes { .. }) => return folders_failed("no_itunes", e.to_string()),
        Err(e @ ReadError::Unreadable(_)) => return folders_failed("unreadable", e.to_string()),
        Err(e @ ReadError::Failed { .. }) => return folders_failed("failed", e.to_string()),
    };
    // the same volume as before Music answered, which may have taken a
    // while: disk, mount point, and the partition's UUID or the FAT serial
    let same = flow::one_ipod().ok().and_then(|again| flow::volume_id(&again).ok()).is_some_and(|after| after == before);
    if !same {
        return folders_failed("ipod_changed", "the iPod changed while the playlists were read");
    }
    match folders::bring(&rw_core::volume::DirVolume::new(&mount), folders::Source::current(), &found) {
        Ok(folders::Brought::Written { folders, playlists }) => FoldersResult::Done { folders, playlists },
        Ok(folders::Brought::NoFolders) => FoldersResult::NoFolders,
        Err(WriteError::NoRockbox) => folders_failed("no_rockwheel", "no .rockbox folder on the iPod"),
        Err(e @ WriteError::Io(_)) => {
            let detail = rw_core::report::scrub(&e.to_string(), None, &[mount.to_string_lossy().into_owned()]);
            folders_failed("write", detail)
        }
    }
}

/// The system's preferred languages, for the window's catalog
#[tauri::command]
fn system_languages() -> Vec<String> {
    texts::system_languages()
}

/// The window's language for the texts the Rust side shows (texts.rs), and
/// on a Mac the menu bar in it. A sync command: it runs on the main thread,
/// where macOS's menus are made.
#[tauri::command]
fn set_texts(app: AppHandle, texts: std::collections::HashMap<String, String>) {
    texts::set(texts);
    #[cfg(target_os = "macos")]
    if let Err(e) = menu::apply(&app) {
        eprintln!("the menu bar couldn't be built: {e}");
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

#[derive(Serialize)]
struct About {
    version: &'static str,
    system: String,
}

#[tauri::command]
fn about() -> About {
    About { version: env!("CARGO_PKG_VERSION"), system: rw_core::report::system() }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Last::default())
        .manage(Running::default())
        .manage(covers::CoversStop::default())
        .manage(BringingFolders::default())
        .manage(lastfm::SigningIn::default())
        .setup(|_| {
            std::thread::spawn(lastfm::start_if_due);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ipod_state,
            latest_release,
            check_ipod,
            start_install,
            stop_install,
            pick_folder,
            open_privacy_settings,
            open_help,
            bring_folders,
            covers::start_covers,
            covers::stop_covers,
            system_languages,
            set_texts,
            test_source,
            about,
            lastfm::lastfm_state,
            lastfm::lastfm_set,
            lastfm::lastfm_start,
            lastfm::lastfm_texts,
            lastfm::lastfm_sign_in,
            lastfm::lastfm_cancel_sign_in,
            lastfm::lastfm_sign_out,
            lastfm::lastfm_set_aside,
            lastfm::lastfm_open_page,
            lastfm::lastfm_move_to_applications
        ])
        .run(tauri::generate_context!())
        .expect("error while running the app");
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_core::state::Installed;
    use rw_core::version::VersionKind;

    fn dev() -> Installed {
        Installed::RockWheel { version: Some(VersionKind::Development { raw: "cf470a2529-261116".into() }) }
    }

    /// A build without the test feature asks GitHub only, and offers a
    /// development build nothing
    #[test]
    #[cfg(not(feature = "test-release-source"))]
    fn a_real_build_asks_github_only() {
        std::env::set_var("RW_TEST_RELEASES", "http://127.0.0.1:1");
        assert_eq!(origin(), release::GITHUB);
        assert_eq!(test_source(), None);
        assert!(matches!(offer_for(&dev(), Version::parse("1.4.2").as_ref()), Offer::DevelopmentBuild { .. }));
        assert_eq!(cache_dir_name(), None);
    }

    #[test]
    #[cfg(feature = "test-release-source")]
    fn a_test_build_asks_the_served_folder() {
        assert_eq!(test_base(None), "http://127.0.0.1:8765");
        assert_eq!(test_base(Some("http://192.168.1.20:8765/")), "http://192.168.1.20:8765");
        for bad in ["ftp://x", "file:///tmp", "http://x/?a", "http://a b", ""] {
            assert_eq!(test_base(Some(bad)), "http://127.0.0.1:8765", "{bad}");
        }
        match offer_for(&dev(), Version::parse("1.4.2").as_ref()) {
            Offer::Update { from, to } => assert_eq!((from.as_str(), to.as_str()), ("cf470a2529-261116", "1.4.2")),
            o => panic!("{o:?}"),
        }
        // with no release served, still nothing
        assert!(matches!(offer_for(&dev(), None), Offer::DevelopmentBuild { .. }));
        assert_eq!(cache_dir_name(), Some("test-release-source"));
    }
}
