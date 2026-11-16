//! Playlist folders (plan §6). Finder and iTunes leave playlist folders out of
//! what they sync to an iPod Video. Music and iTunes know them, by the same
//! persistent IDs the iPod's iTunesDB has for the playlists, so the installer
//! reads them there and writes `.rockbox/playlist_folders.txt`, which RockWheel
//! reads at the import after the next sync. The file's format is install.sh's
//! and install.ps1's: a line for each folder and for each playlist in one,
//!
//! ```text
//! folder <id> <parent id or -> <name>
//! playlist <id> <parent id>
//! ```
//!
//! with 16 hex digits for an id, in UTF-8 without a byte order mark, with LF.
//!
//! - **Mac:** install.sh's AppleScript, run by `osascript` ([`APPLESCRIPT`]).
//! - **Windows:** install.ps1's iTunes COM code in PowerShell 5.1
//!   ([`POWERSHELL`], shipped as `read-folders.ps1` beside the app in Program
//!   Files and run with `-File`), read-only, releasing the COM object; it
//!   prints the text as hex digits, so that no console code page can change a
//!   name.
//!
//! Nothing is written unless the whole answer was read and parsed: a refusal,
//! a timeout or an answer that doesn't parse leave the iPod as it was. An
//! answer without folders writes nothing either ([`bring`]).

use crate::volume::Volume;
use std::fmt;
use std::io::{self, Write};

pub const FILE: &str = ".rockbox/playlist_folders.txt";
/// Written whole beside the file, then renamed over it, as the scripts do
pub const TEMP: &str = ".rockbox/playlist_folders.tmp";

/// install.sh's `read_folders`, unchanged: every folder with its parent, and
/// every playlist that has a parent folder
pub const APPLESCRIPT: &str = r#"tell application "Music"
    set out to ""
    repeat with f in (every folder playlist)
        set par to "-"
        try
            set par to persistent ID of (parent of f)
        end try
        set out to out & "folder " & (persistent ID of f) & " " & par & " " & (name of f) & linefeed
    end repeat
    repeat with p in (every user playlist)
        try
            set par to persistent ID of (parent of p)
            set out to out & "playlist " & (persistent ID of p) & " " & par & linefeed
        end try
    end repeat
    return out
end tell
"#;

/// install.ps1's `Get-Id` and `Read-Folders`, for PowerShell 5.1: the file
/// the Windows setup puts beside the app ([`SCRIPT_NAME`]). The changes:
/// exit codes instead of `Die` (10: iTunes can't be reached; 11: reading
/// failed), the release of the COM object before the exit, and the text
/// printed as hex digits of its UTF-8 bytes. ASCII only: PowerShell 5.1 reads
/// a script without a byte order mark in the system's code page.
pub const POWERSHELL: &str = include_str!("folders/read-folders.ps1");

/// The script's name in the app's resource folder (Program Files on Windows)
pub const SCRIPT_NAME: &str = "read-folders.ps1";

/// Where the folders came from: the header line names it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Music,
    ITunes,
}

impl Source {
    pub fn current() -> Source {
        if cfg!(windows) {
            Source::ITunes
        } else {
            Source::Music
        }
    }

    pub fn header(self) -> &'static str {
        match self {
            Source::Music => "# Playlist folders from Music, written by the RockWheel app\n",
            Source::ITunes => "# Playlist folders from iTunes, written by the RockWheel app\n",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// A folder: its id, its parent folder's (none at the top), its name
    Folder { id: String, parent: Option<String>, name: String },
    /// A playlist in a folder
    Playlist { id: String, parent: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    pub lines: Vec<Line>,
}

impl Folders {
    pub fn folder_count(&self) -> usize {
        self.lines.iter().filter(|l| matches!(l, Line::Folder { .. })).count()
    }

    pub fn playlist_count(&self) -> usize {
        self.lines.iter().filter(|l| matches!(l, Line::Playlist { .. })).count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// A line that is neither a folder, a playlist, nor the rest of a
    /// folder's name: the answer isn't the scripts' format
    Unexpected { line: usize },
    /// Not text
    NotUtf8,
    /// PowerShell's hex digits didn't decode
    BadHex,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Unexpected { line } => write!(f, "line {line} of the answer isn't a folder or a playlist"),
            ParseError::NotUtf8 => f.write_str("the answer isn't UTF-8 text"),
            ParseError::BadHex => f.write_str("the answer isn't hex digits"),
        }
    }
}

impl std::error::Error for ParseError {}

/// 16 hex digits, as Music and iTunes give a persistent ID
fn is_id(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn record(line: &str) -> Option<Line> {
    if let Some(rest) = line.strip_prefix("folder ") {
        let mut parts = rest.splitn(3, ' ');
        let id = parts.next()?;
        let parent = parts.next()?;
        // a name may be empty: "folder <id> <parent> " splits into an empty third
        let name = parts.next().unwrap_or("");
        if !is_id(id) || !(parent == "-" || is_id(parent)) {
            return None;
        }
        return Some(Line::Folder {
            id: id.to_string(),
            parent: (parent != "-").then(|| parent.to_string()),
            name: name.replace('\r', " "),
        });
    }
    if let Some(rest) = line.strip_prefix("playlist ") {
        let mut parts = rest.split(' ');
        let (id, parent) = (parts.next()?, parts.next()?);
        if parts.next().is_some() || !is_id(id) || !is_id(parent) {
            return None;
        }
        return Some(Line::Playlist { id: id.to_string(), parent: parent.to_string() });
    }
    None
}

/// The scripts' lines, as osascript prints them. A folder's name with a line
/// break in it (AppleScript leaves those in) continues on the next line: that
/// rest joins the name with a space, as install.ps1 replaces the break. So a
/// name whose break is followed by text shaped like a record reads as that
/// record, or makes the answer refused: the price of reading AppleScript's
/// raw text, with no effect beyond the person's own folder list.
pub fn parse(text: &str) -> Result<Folders, ParseError> {
    let mut out = Folders::default();
    for (n, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        if let Some(l) = record(line) {
            out.lines.push(l);
            continue;
        }
        match out.lines.last_mut() {
            Some(Line::Folder { name, .. }) => {
                name.push(' ');
                name.push_str(&line.replace('\r', " "));
            }
            _ => return Err(ParseError::Unexpected { line: n + 1 }),
        }
    }
    Ok(out)
}

/// PowerShell's answer: the UTF-8 text's bytes as hex digits
pub fn parse_hex(answer: &str) -> Result<Folders, ParseError> {
    let digits = answer.trim();
    if !digits.len().is_multiple_of(2) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ParseError::BadHex);
    }
    let bytes: Vec<u8> = (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| ParseError::BadHex))
        .collect::<Result<_, _>>()?;
    parse(std::str::from_utf8(&bytes).map_err(|_| ParseError::NotUtf8)?)
}

/// RockWheel reads a line into 260 bytes and skips one that fills them
/// (`read_list_line` in apps/itunesdb.c): 258 bytes at most, without the LF
pub const MAX_LINE: usize = 258;

/// The longest start of `name` that keeps the line within [`MAX_LINE`],
/// cut between characters
fn fit(prefix: usize, name: &str) -> &str {
    let room = MAX_LINE.saturating_sub(prefix);
    if name.len() <= room {
        return name;
    }
    let mut end = room;
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// The file's bytes: the header, then a line each, each ending in LF
pub fn render(source: Source, folders: &Folders) -> Vec<u8> {
    let mut s = String::from(source.header());
    for l in &folders.lines {
        match l {
            Line::Folder { id, parent, name } => {
                let start = format!("folder {id} {} ", parent.as_deref().unwrap_or("-"));
                let name = fit(start.len(), name);
                s.push_str(&start);
                s.push_str(name);
            }
            Line::Playlist { id, parent } => s.push_str(&format!("playlist {id} {parent}")),
        }
        s.push('\n');
    }
    s.into_bytes()
}

/// What bringing the folders over did
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brought {
    /// The file was written
    Written { folders: usize, playlists: usize },
    /// The answer had no folders: nothing was written, and the iPod keeps the
    /// file it has. A library that hasn't loaded yet, or another library,
    /// answers so, and must not take the iPod's folders away.
    NoFolders,
}

/// The file for an answer, or nothing for an answer without folders
pub fn bring(vol: &dyn Volume, source: Source, folders: &Folders) -> Result<Brought, WriteError> {
    if folders.folder_count() == 0 {
        return Ok(Brought::NoFolders);
    }
    write(vol, &render(source, folders))?;
    Ok(Brought::Written { folders: folders.folder_count(), playlists: folders.playlist_count() })
}

#[derive(Debug)]
pub enum WriteError {
    /// No `.rockbox` folder: RockWheel isn't on this iPod
    NoRockbox,
    Io(io::Error),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::NoRockbox => f.write_str("RockWheel isn't on this iPod"),
            WriteError::Io(e) => write!(f, "writing {FILE} failed: {e}"),
        }
    }
}

impl std::error::Error for WriteError {}

/// Writes the file: whole under its temporary name, flushed, then renamed
/// over the old one. A cut leaves the old file, or the new one, or (a cut
/// inside the rename, which FAT does in two directory writes) the new one
/// whole under its temporary name with the old one gone; RockWheel then shows
/// no folders until they are brought over again. The `._` files a Mac leaves
/// beside them go too.
pub fn write(vol: &dyn Volume, bytes: &[u8]) -> Result<(), WriteError> {
    match vol.stat(".rockbox").map_err(WriteError::Io)? {
        Some(m) if m.is_dir => {}
        _ => return Err(WriteError::NoRockbox),
    }
    let res = (|| {
        let mut w = vol.create(TEMP)?;
        w.write_all(bytes)?;
        w.finish()?;
        vol.rename(TEMP, FILE)
    })();
    if let Err(e) = res {
        // A partial temporary file goes where it still can. Without the old
        // file it stays: after a cut inside the rename it is the whole new
        // one; after a first write that failed it may be partial. Nothing
        // reads it, and the next write replaces it.
        if matches!(vol.stat(FILE), Ok(Some(_))) {
            let _ = vol.remove_file(TEMP);
        }
        return Err(WriteError::Io(e));
    }
    for dot in [".rockbox/._playlist_folders.txt", ".rockbox/._playlist_folders.tmp"] {
        if vol.stat(dot).map_err(WriteError::Io)?.is_some() {
            vol.remove_file(dot).map_err(WriteError::Io)?;
        }
    }
    vol.sync().map_err(WriteError::Io)
}

/// Why the folders couldn't be read
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// Mac: Music refused (Privacy & Security › Automation)
    NotAllowed,
    /// Music or iTunes didn't answer in time
    NoAnswer,
    /// Windows: iTunes.Application couldn't be created: no iTunes, or the
    /// Microsoft Store's, which scripts can't reach
    NoITunes { detail: String },
    /// The answer didn't parse
    Unreadable(ParseError),
    Failed { detail: String },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::NotAllowed => f.write_str("Music refused: the installer isn't allowed to control it"),
            ReadError::NoAnswer => f.write_str("no answer in time"),
            ReadError::NoITunes { detail } => write!(f, "iTunes couldn't be reached: {detail}"),
            ReadError::Unreadable(e) => write!(f, "the answer couldn't be read: {e}"),
            ReadError::Failed { detail } => f.write_str(detail),
        }
    }
}

impl std::error::Error for ReadError {}

/// The number at the end of osascript's error, `… (-1743)`
pub fn osascript_error_number(stderr: &str) -> Option<i32> {
    let s = stderr.trim_end();
    let inner = s.strip_suffix(')')?;
    let open = inner.rfind('(')?;
    inner[open + 1..].parse().ok()
}

/// What osascript's failure means
pub fn osascript_failure(stderr: &str) -> ReadError {
    match osascript_error_number(stderr) {
        // errAEEventNotPermitted: refused in Privacy & Security › Automation
        Some(-1743) => ReadError::NotAllowed,
        // errAETimeout: Music didn't reply, as when a dialog of its own waits
        Some(-1712) => ReadError::NoAnswer,
        _ => ReadError::Failed { detail: short(stderr) },
    }
}

/// What PowerShell's failure means, by the snippet's exit codes
pub fn powershell_failure(code: Option<i32>, stderr: &str) -> ReadError {
    match code {
        Some(10) => ReadError::NoITunes { detail: short(stderr) },
        Some(11) => ReadError::Failed { detail: format!("reading iTunes' playlists failed: {}", short(stderr)) },
        Some(c) => ReadError::Failed { detail: format!("PowerShell ended with {c}: {}", short(stderr)) },
        None => ReadError::Failed { detail: format!("PowerShell was stopped: {}", short(stderr)) },
    }
}

fn short(s: &str) -> String {
    let t = s.trim();
    match t.char_indices().nth(400) {
        Some((i, _)) => format!("{}…", &t[..i]),
        None => t.to_string(),
    }
}

/// A program's output, or why there is none
#[derive(Debug)]
pub struct Ran {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// It ran out of time and this process ended it
    pub timed_out: bool,
}

/// Runs a program with `input` on its stdin and waits at most `limit`, then
/// ends it (our own child, by its handle). The input is written and both
/// outputs are read on threads of their own, so neither a full pipe nor a
/// child that never reads holds it up past the limit.
pub fn run_with_limit(
    mut cmd: std::process::Command,
    input: &[u8],
    limit: std::time::Duration,
) -> io::Result<Ran> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let stdin = child.stdin.take();
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let t_out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let t_err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let input = input.to_vec();
    let t_in = std::thread::spawn(move || {
        if let Some(mut s) = stdin {
            // a program that doesn't read its input closes the pipe: not an
            // error here; dropping `s` closes it for one that reads to the end
            let _ = s.write_all(&input);
        }
    });
    let start = std::time::Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => {
                // never leave it running behind an error
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
        if start.elapsed() >= limit {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    // the child is gone: its pipes are closed, so these all end
    let _ = t_in.join();
    Ok(Ran {
        code: status.code(),
        stdout: t_out.join().unwrap_or_default(),
        stderr: t_err.join().unwrap_or_default(),
        timed_out,
    })
}

/// How long Music or iTunes gets, the permission dialog included
pub const LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

/// Runs an AppleScript through osascript and parses its answer as the
/// scripts' lines. [`read_from_music`] passes [`APPLESCRIPT`]; the tests pass
/// scripts that don't talk to Music.
#[cfg(target_os = "macos")]
pub fn read_with_osascript(script: &str, limit: std::time::Duration) -> Result<Folders, ReadError> {
    let mut cmd = std::process::Command::new("/usr/bin/osascript");
    cmd.arg("-");
    let ran = run_with_limit(cmd, script.as_bytes(), limit).map_err(|e| ReadError::Failed { detail: format!("osascript: {e}") })?;
    if ran.timed_out {
        return Err(ReadError::NoAnswer);
    }
    if ran.code != Some(0) {
        return Err(osascript_failure(&String::from_utf8_lossy(&ran.stderr)));
    }
    let text = String::from_utf8(ran.stdout).map_err(|_| ReadError::Unreadable(ParseError::NotUtf8))?;
    parse(&text).map_err(ReadError::Unreadable)
}

/// The folders in Music. macOS asks the person once whether the installer
/// may control Music, and Music opens if it isn't open.
#[cfg(target_os = "macos")]
pub fn read_from_music() -> Result<Folders, ReadError> {
    read_with_osascript(APPLESCRIPT, LIMIT)
}

/// PowerShell 5.1, by its full path under the system folder that
/// GetSystemDirectoryW gives (not the environment's SystemRoot, not PATH)
#[cfg(windows)]
fn powershell_exe() -> Result<std::path::PathBuf, ReadError> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    // SAFETY: a buffer of the length given; the result is its used length
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(ReadError::Failed { detail: "the system folder couldn't be found".into() });
    }
    let system = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    Ok(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

/// The script file must hold exactly the text this app was built with: a
/// damaged or stale install refuses rather than run something else. (It sits
/// in Program Files, where only administrators write: this checks for
/// damage, it isn't the boundary.)
pub fn check_script(path: &std::path::Path) -> Result<(), ReadError> {
    use std::io::Read;
    let damaged = |why: String| ReadError::Failed {
        detail: format!("the installer's {SCRIPT_NAME} {why}: reinstall the RockWheel app"),
    };
    let f = std::fs::File::open(path).map_err(|e| damaged(format!("can't be read ({e})")))?;
    let mut bytes = Vec::new();
    f.take(POWERSHELL.len() as u64 + 1).read_to_end(&mut bytes).map_err(|e| damaged(format!("can't be read ({e})")))?;
    if bytes != POWERSHELL.as_bytes() {
        return Err(damaged("isn't the one it was built with".into()));
    }
    Ok(())
}

/// Runs a PowerShell script file that prints hex digits, as [`POWERSHELL`]
/// does: `-NoProfile -NonInteractive -ExecutionPolicy Bypass -File <script>`
pub fn read_with_powershell(
    exe: &std::path::Path,
    script: &std::path::Path,
    limit: std::time::Duration,
) -> Result<Folders, ReadError> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]);
    cmd.arg(script);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let ran = run_with_limit(cmd, b"", limit).map_err(|e| ReadError::Failed { detail: format!("PowerShell: {e}") })?;
    if ran.timed_out {
        return Err(ReadError::NoAnswer);
    }
    if ran.code != Some(0) {
        return Err(powershell_failure(ran.code, &String::from_utf8_lossy(&ran.stderr)));
    }
    parse_hex(&String::from_utf8_lossy(&ran.stdout)).map_err(ReadError::Unreadable)
}

/// The folders in iTunes, through its COM object (iTunes from Apple's
/// website; the Microsoft Store's can't be reached), by the script the setup
/// put at `script`. iTunes opens if it isn't open.
#[cfg(windows)]
pub fn read_from_itunes(script: &std::path::Path) -> Result<Folders, ReadError> {
    check_script(script)?;
    read_with_powershell(&powershell_exe()?, script, LIMIT)
}

/// The folders where this system keeps them. `resources` is the app's
/// resource folder, where the Windows setup puts [`SCRIPT_NAME`]; a Mac
/// doesn't use it.
pub fn read_current(resources: Option<&std::path::Path>) -> Result<Folders, ReadError> {
    #[cfg(target_os = "macos")]
    {
        let _ = resources;
        read_from_music()
    }
    #[cfg(windows)]
    {
        match resources {
            Some(dir) => read_from_itunes(&dir.join(SCRIPT_NAME)),
            None => Err(ReadError::Failed { detail: "the installer's own folder couldn't be found".into() }),
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = resources;
        Err(ReadError::Failed { detail: "only on a Mac or on Windows".into() })
    }
}

#[cfg(test)]
mod tests;
