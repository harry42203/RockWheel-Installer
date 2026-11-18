//! The files the window and the helper share, in rw-lastfm's data folder.
//! Every file is written whole (a temporary file renamed over it), so a
//! reader never sees half of one; who writes what:
//!
//! - `agent.json` ([`Settings`]): the window's choices and the texts of its
//!   language; only the window writes it;
//! - `account.json` ([`Account`]): the signed-in account's name, written by
//!   `sign-in` and removed by `sign-out` (the session itself is in the
//!   Keychain or Credential Manager);
//! - `last.json` ([`LastSend`]): the last send's result, written after a
//!   run by the helper or by the window's `send-now`; of two runs close
//!   together, the later write wins;
//! - `helper.json` ([`Helper`]): the running helper's program, version and
//!   API account, written when it starts;
//! - `quit-request`: the program of a helper another build's window asked
//!   to make way;
//! - `stopped`: there after the menu's Quit (the helper writes it), until
//!   the window or the helper starts again (both remove it);
//! - `sending`: there while the helper sends or, after Send Now, looks;
//! - `agent.lock`: held by the running helper;
//! - `agent.log`: what the helper and `send-now` noticed and did, for a
//!   report; it starts over past 256 KB, and lines of two processes at the
//!   same instant may interleave.

use rw_lastfm::fsutil::replace_file;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

const SETTINGS: &str = "agent.json";
const ACCOUNT: &str = "account.json";
const LAST: &str = "last.json";
const STOPPED: &str = "stopped";
const HELPER: &str = "helper.json";
const QUIT_REQUEST: &str = "quit-request";
const SENDING: &str = "sending";
const ALIVE: &str = "agent.lock";
const LOG: &str = "agent.log";
const LOG_MAX: u64 = 256 * 1024;
/// None of these files is ever larger; a bigger one is not read
const MAX_BYTES: u64 = 1 << 20;

/// rw-lastfm's data folder: the ledger, the archive, and these files
pub fn data_dir() -> Option<PathBuf> {
    rw_lastfm::default_data_dir()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// "Send my plays to Last.fm": the helper runs only while it is on
    pub enabled: bool,
    /// A notification after a send
    pub notify: bool,
    /// The window's language (a catalog's tag), for the times the helper shows
    pub language: String,
    /// The helper's texts in that language: the catalog's `lastfm.agent`
    /// messages, as written ([`crate::texts`])
    pub texts: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: false, notify: true, language: String::new(), texts: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
}

/// Why a send ended early or didn't start
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    /// No session on this computer
    NotSignedIn,
    /// Last.fm no longer takes the session
    SignInAgain,
    /// No connection, Last.fm busy, or a request went unanswered
    Network,
    /// The account's daily limit
    DailyLimit,
    /// This build has no Last.fm API account
    NoApiAccount,
    /// Anything else: the detail says what
    Failed,
}

/// A play logged more than a day ahead of the computer's clock
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AheadPlay {
    pub artist: String,
    pub title: String,
    /// The start it was logged at, UTC seconds
    pub utc: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastSend {
    /// When the run ended, UTC seconds
    pub at: i64,
    /// The iPod's name, as Finder or File Explorer shows it
    pub ipod: String,
    /// Plays Last.fm took on this run
    pub accepted: usize,
    /// Plays left in the log for a later send
    pub waiting: usize,
    /// Plays older than Last.fm takes, not sent
    pub too_old: usize,
    /// Some plays wait for an answer or a retry: send again while connected
    pub again: bool,
    /// Send Now found nothing new in the log: everything was sent before
    pub nothing_new: bool,
    /// The plays went, but the log couldn't be emptied (a read-only
    /// volume…): why, in English. The same lines are checked again next
    /// time, and never sent twice.
    pub log_kept: Option<String>,
    pub trouble: Option<Trouble>,
    /// What went wrong, in English, for the report
    pub detail: String,
    /// Plays logged more than a day ahead, waiting
    pub ahead: Vec<AheadPlay>,
    /// The computer's zone the log's local times were read in
    pub zone: String,
}

impl LastSend {
    /// Whether nothing stood in the way
    pub fn ok(&self) -> bool {
        self.trouble.is_none()
    }
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let f = File::open(path).ok()?;
    if f.metadata().ok()?.len() > MAX_BYTES {
        return None;
    }
    serde_json::from_reader(io::BufReader::new(f)).ok()
}

fn write_json<T: Serialize>(dir: &Path, name: &str, value: &T) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    replace_file(&dir.join(name), &bytes)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The settings; their defaults when there are none yet or they can't be read
pub fn settings(dir: &Path) -> Settings {
    read_json(&dir.join(SETTINGS)).unwrap_or_default()
}

pub fn save_settings(dir: &Path, s: &Settings) -> io::Result<()> {
    write_json(dir, SETTINGS, s)
}

/// When the settings last changed: the helper reads them again then
pub fn settings_stamp(dir: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(dir.join(SETTINGS)).and_then(|m| m.modified()).ok()
}

pub fn account(dir: &Path) -> Option<Account> {
    read_json(&dir.join(ACCOUNT))
}

pub fn save_account(dir: &Path, a: Option<&Account>) -> io::Result<()> {
    match a {
        Some(a) => write_json(dir, ACCOUNT, a),
        None => remove(&dir.join(ACCOUNT)),
    }
}

pub fn last_send(dir: &Path) -> Option<LastSend> {
    read_json(&dir.join(LAST))
}

pub fn save_last_send(dir: &Path, l: &LastSend) -> io::Result<()> {
    write_json(dir, LAST, l)
}

pub fn last_send_stamp(dir: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(dir.join(LAST)).and_then(|m| m.modified()).ok()
}

/// Whether the helper was quit from its menu since it last started
pub fn stopped(dir: &Path) -> bool {
    dir.join(STOPPED).is_file()
}

pub fn set_stopped(dir: &Path, on: bool) -> io::Result<()> {
    if on {
        fs::create_dir_all(dir)?;
        fs::write(dir.join(STOPPED), b"")
    } else {
        remove(&dir.join(STOPPED))
    }
}

/// One line in `agent.log`, with the time (UTC). Never fails the caller.
pub fn log(dir: &Path, what: &str) {
    use std::io::Write;
    let p = dir.join(LOG);
    if fs::metadata(&p).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = fs::rename(&p, dir.join("agent.old.log"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {what}", rw_lastfm::time::format_utc(rw_lastfm::time::now()));
    }
}

/// The running helper's hold on `agent.lock`: one helper per user. Released
/// when dropped and when the process ends.
pub struct Alive {
    _file: File,
}

fn open_alive(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let mut o = OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // no sharing: a second open fails while the helper runs
        o.share_mode(0);
    }
    o.open(dir.join(ALIVE))
}

impl Alive {
    /// The hold, or `None` while another helper has it
    pub fn take(dir: &Path) -> io::Result<Option<Alive>> {
        let f = match open_alive(dir) {
            Ok(f) => f,
            #[cfg(windows)]
            Err(e) if e.raw_os_error() == Some(32) => return Ok(None), // ERROR_SHARING_VIOLATION
            Err(e) => return Err(e),
        };
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            // SAFETY: a valid descriptor; flock has no memory effects
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Ok(None);
            }
        }
        Ok(Some(Alive { _file: f }))
    }
}

/// The running helper: which program it is, so that a window can tell
/// its own build's helper from another's
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Helper {
    pub exe: String,
    pub version: String,
    /// Built with a Last.fm API account
    pub api: bool,
    /// The program's SHA-256 ([`build_id`]): two builds at one path (an
    /// update in place, a copy replaced by Move to Applications) differ here
    #[serde(default)]
    pub build: String,
}

impl Helper {
    /// The helper the program at `exe` would be
    pub fn of(exe: &Path, api: bool) -> Helper {
        Helper {
            exe: exe.display().to_string(),
            version: env!("CARGO_PKG_VERSION").into(),
            api,
            build: build_id(exe).unwrap_or_default(),
        }
    }

    /// Whether `other` is this same program: path, version and build
    pub fn same(&self, other: &Helper) -> bool {
        self.exe == other.exe && self.version == other.version && self.build == other.build
    }
}

/// A program's SHA-256, as hex
pub fn build_id(exe: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let bytes = fs::read(exe).ok()?;
    Some(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

pub fn helper(dir: &Path) -> Option<Helper> {
    read_json(&dir.join(HELPER))
}

pub fn save_helper(dir: &Path, h: &Helper) -> io::Result<()> {
    write_json(dir, HELPER, h)
}

fn quit_line(h: &Helper) -> String {
    format!("{}\n{}\n{}", h.exe, h.version, h.build)
}

/// Asks the helper `h` (as its helper.json says) to end: another build's
/// window replaces it. The helper that starts next, at the same path or
/// not, is another build and doesn't take it for itself.
pub fn request_quit(dir: &Path, h: &Helper) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    // a helper from before build ids (r2) reads its path alone
    let line = if h.build.is_empty() { h.exe.clone() } else { quit_line(h) };
    replace_file(&dir.join(QUIT_REQUEST), line.as_bytes())
}

/// Whether a window asked the helper `me` to end
pub fn quit_requested(dir: &Path, me: &Helper) -> bool {
    fs::read(dir.join(QUIT_REQUEST)).is_ok_and(|b| b == quit_line(me).as_bytes())
}

pub fn clear_quit_request(dir: &Path) -> io::Result<()> {
    remove(&dir.join(QUIT_REQUEST))
}

/// Whether the helper is sending (the window shows it only while a helper
/// runs: one that ended mid-send leaves the marker behind)
pub fn sending(dir: &Path) -> bool {
    dir.join(SENDING).is_file()
}

pub fn set_sending(dir: &Path, on: bool) -> io::Result<()> {
    if on {
        fs::create_dir_all(dir)?;
        fs::write(dir.join(SENDING), b"")
    } else {
        remove(&dir.join(SENDING))
    }
}

/// rw-lastfm's run lock on the data folder, held by the installer while it
/// writes to an iPod: a send meanwhile is told the folder is busy. A send
/// already under way is waited for up to 10 s; past that, `None`, and the
/// install goes ahead (the send only touches the log).
pub fn hold_runs(dir: &Path) -> Option<rw_lastfm::fsutil::RunLock> {
    // nobody has used Last.fm here: no folder to make
    if !dir.is_dir() {
        return None;
    }
    // a send that holds it is let finish first, for a while: the install's
    // eject would fail on the log's temporary file it has open
    for _ in 0..20 {
        match rw_lastfm::fsutil::RunLock::acquire(dir) {
            Ok(l) => return Some(l),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(500)),
            Err(_) => return None,
        }
    }
    None
}

/// Whether a helper is running for this user: its hold can't be taken
pub fn running(dir: &Path) -> bool {
    // no folder: nobody has used Last.fm here, and none is made for asking
    dir.is_dir() && matches!(Alive::take(dir), Ok(None))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rw-agent-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn settings_default_and_round_trip() {
        let d = scratch("settings");
        assert_eq!(settings(&d), Settings::default());
        assert!(settings(&d).notify, "notifications are on until turned off");
        let mut s = Settings { enabled: true, language: "ru".into(), ..Settings::default() };
        s.texts.insert("waiting".into(), "Ждём iPod".into());
        save_settings(&d, &s).unwrap();
        assert_eq!(settings(&d), s);
        // an older or damaged file gives the defaults for what it lacks
        fs::write(d.join(SETTINGS), br#"{"enabled": true}"#).unwrap();
        assert_eq!(settings(&d), Settings { enabled: true, ..Settings::default() });
        fs::write(d.join(SETTINGS), b"{not json").unwrap();
        assert_eq!(settings(&d), Settings::default());
    }

    #[test]
    fn account_last_and_stopped() {
        let d = scratch("account");
        assert_eq!(account(&d), None);
        save_account(&d, Some(&Account { name: "sergei".into() })).unwrap();
        assert_eq!(account(&d).unwrap().name, "sergei");
        save_account(&d, None).unwrap();
        save_account(&d, None).unwrap();
        assert_eq!(account(&d), None);

        let l = LastSend { at: 1, accepted: 12, trouble: Some(Trouble::Network), ..LastSend::default() };
        save_last_send(&d, &l).unwrap();
        assert_eq!(last_send(&d), Some(l));

        assert!(!stopped(&d));
        set_stopped(&d, true).unwrap();
        assert!(stopped(&d));
        set_stopped(&d, false).unwrap();
        set_stopped(&d, false).unwrap();
        assert!(!stopped(&d));
    }

    #[test]
    fn helper_identity_and_quit_requests() {
        let d = scratch("identity");
        assert_eq!(helper(&d), None);
        let h = Helper { exe: "/a/rw-lastfm-agent".into(), version: "0.1.0".into(), api: true, build: "aa".into() };
        save_helper(&d, &h).unwrap();
        assert_eq!(helper(&d), Some(h.clone()));
        assert!(!quit_requested(&d, &h));
        let b = Helper { exe: "/b/rw-lastfm-agent".into(), ..h.clone() };
        request_quit(&d, &b).unwrap();
        assert!(!quit_requested(&d, &h), "another program's request");
        assert!(quit_requested(&d, &b));
        // the same path, another build (an update in place, a replaced copy)
        let newer = Helper { build: "bb".into(), ..b.clone() };
        assert!(!quit_requested(&d, &newer), "the helper that comes next isn't asked");
        assert!(!b.same(&newer) && b.same(&b.clone()));
        clear_quit_request(&d).unwrap();
        assert!(!quit_requested(&d, &b));
        // an r2 helper: no build in its helper.json, and it reads its path alone
        let r2 = Helper { build: String::new(), ..h.clone() };
        request_quit(&d, &r2).unwrap();
        assert_eq!(fs::read(d.join(QUIT_REQUEST)).unwrap(), h.exe.as_bytes());
        assert!(!quit_requested(&d, &h), "a build-id helper at that path isn't asked");
    }

    #[test]
    fn asking_whether_a_helper_runs_makes_no_folder() {
        let d = scratch("ask").join("lastfm");
        assert!(!running(&d));
        assert!(!d.exists());
    }

    #[test]
    fn a_program_s_build_id() {
        let d = scratch("build");
        fs::write(d.join("a"), b"one").unwrap();
        fs::write(d.join("b"), b"two").unwrap();
        let (a, b) = (build_id(&d.join("a")).unwrap(), build_id(&d.join("b")).unwrap());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_eq!(build_id(&d.join("missing")), None);
    }

    #[test]
    fn an_install_makes_no_folder_and_waits_for_a_send() {
        let d = scratch("hold").join("lastfm");
        assert!(hold_runs(&d).is_none() && !d.exists(), "no Last.fm folder: nothing made");
        fs::create_dir_all(&d).unwrap();
        let send = rw_lastfm::fsutil::RunLock::acquire(&d).unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(700));
            drop(send);
        });
        let held = hold_runs(&d);
        t.join().unwrap();
        assert!(held.is_some(), "taken once the send let go");
    }

    #[test]
    fn a_large_file_is_not_read() {
        let d = scratch("large");
        fs::write(d.join(ACCOUNT), vec![b' '; (MAX_BYTES + 1) as usize]).unwrap();
        assert_eq!(account(&d), None);
    }

    #[test]
    fn one_helper_at_a_time() {
        let d = scratch("alive");
        assert!(!running(&d));
        let held = Alive::take(&d).unwrap().expect("free");
        assert!(running(&d));
        assert!(Alive::take(&d).unwrap().is_none());
        drop(held);
        assert!(!running(&d));
    }
}
