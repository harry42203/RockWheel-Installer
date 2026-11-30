//! "Start at login", as the system keeps it, so that the window, the menu
//! and the system's own list always agree:
//!
//! - macOS 13 and later: the helper app as a login item through
//!   SMAppService (System Settings › General › Login Items, with its name
//!   and icon). The helper registers itself, so the window asks it with
//!   `rw-lastfm-agent login-item on|off|status`.
//! - macOS 11 and 12: a LaunchAgent in ~/Library/LaunchAgents.
//! - Windows: a value in the user's Run key (Task Manager › Startup); one
//!   that Task Manager has disabled counts as off.
//! - Linux: a desktop entry in the user's autostart folder
//!   (`~/.config/autostart`, XDG Autostart), which GNOME's and KDE's
//!   settings list and switch; one they have turned off (`Hidden=true`,
//!   `X-GNOME-Autostart-enabled=false`) counts as off, and so does one that
//!   starts another copy of the helper.

/// The helper's identifier: its bundle's, and the LaunchAgent's label
pub const ID: &str = "io.github.ssarkisy.rockwheel-installer.lastfm";
/// The Run key's value on Windows: the name Task Manager falls back to
pub const RUN_NAME: &str = "RockWheel Last.fm";

#[cfg(target_os = "macos")]
mod imp {
    use super::ID;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::msg_send;
    use std::path::PathBuf;

    #[link(name = "ServiceManagement", kind = "framework")]
    extern "C" {}

    /// SMAppService.mainApp, on macOS 13 and later
    fn service() -> Option<*mut AnyObject> {
        let cls = AnyClass::get(c"SMAppService")?;
        // SAFETY: a class method of SMAppService returning an object
        let svc: *mut AnyObject = unsafe { msg_send![cls, mainAppService] };
        (!svc.is_null()).then_some(svc)
    }

    fn agent_plist() -> Option<PathBuf> {
        dirs_home().map(|h| h.join("Library/LaunchAgents").join(format!("{ID}.plist")))
    }

    fn dirs_home() -> Option<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from)
    }

    fn exe() -> Result<String, String> {
        std::env::current_exe().map(|p| p.display().to_string()).map_err(|e| e.to_string())
    }

    fn escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }

    pub fn status() -> Result<bool, String> {
        if let Some(svc) = service() {
            // SMAppServiceStatusEnabled = 1; NotRegistered 0, RequiresApproval 2, NotFound 3
            // SAFETY: an SMAppService instance; `status` returns NSInteger
            let st: isize = unsafe { msg_send![svc, status] };
            return Ok(st == 1);
        }
        let Some(p) = agent_plist() else { return Ok(false) };
        let exe = escape(&exe()?);
        Ok(std::fs::read_to_string(p).map(|t| t.contains(&exe)).unwrap_or(false))
    }

    /// On macOS 13 and later: a LaunchAgent left from 11 or 12 becomes the
    /// login item it stood for, and goes
    pub fn migrate() {
        let Some(p) = agent_plist() else { return };
        if service().is_none() || !p.is_file() {
            return;
        }
        let ours = exe().is_ok_and(|e| std::fs::read_to_string(&p).is_ok_and(|t| t.contains(&escape(&e))));
        let _ = std::fs::remove_file(&p);
        if ours {
            let _ = set(true, false);
        }
    }

    pub fn set(on: bool, ask: bool) -> Result<(), String> {
        if let Some(svc) = service() {
            let mut err: *mut AnyObject = std::ptr::null_mut();
            // SAFETY: an SMAppService instance; the methods take an NSError** out-parameter
            let ok: Bool = unsafe {
                if on {
                    msg_send![svc, registerAndReturnError: &mut err]
                } else {
                    msg_send![svc, unregisterAndReturnError: &mut err]
                }
            };
            if ok.as_bool() {
                return Ok(());
            }
            // turned off in System Settings: only the person can allow it there
            // SAFETY: an SMAppService instance; `status` returns NSInteger
            let st: isize = unsafe { msg_send![svc, status] };
            if on && st == 2 {
                // only when the person asked for it with the switch
                if ask {
                    if let Some(cls) = AnyClass::get(c"SMAppService") {
                        // SAFETY: a class method with no arguments and no result
                        let () = unsafe { msg_send![cls, openSystemSettingsLoginItems] };
                    }
                }
                return Err("requires approval in System Settings › General › Login Items".into());
            }
            let code: isize = if err.is_null() { 0 } else { unsafe { msg_send![err, code] } };
            // unregistering what was never registered is no error
            if !on && st == 0 {
                return Ok(());
            }
            return Err(format!("SMAppService error {code}"));
        }
        let p = agent_plist().ok_or("no home folder")?;
        if !on {
            return match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\
             \t<key>Label</key><string>{ID}</string>\n\
             \t<key>ProgramArguments</key><array><string>{}</string></array>\n\
             \t<key>RunAtLoad</key><true/>\n\
             \t<key>LimitLoadToSessionType</key><string>Aqua</string>\n\
             \t<key>ProcessType</key><string>Interactive</string>\n\
             </dict>\n</plist>\n",
            escape(&exe()?)
        );
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, plist).map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
mod imp {
    use super::RUN_NAME;

    pub fn migrate() {}
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn command() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(format!("\"{}\"", exe.display()))
    }

    /// A value of the user's key, or `None`
    fn read(key: &str, kind: u32) -> Option<Vec<u8>> {
        let (k, n) = (wide(key), wide(RUN_NAME));
        let mut len = 0u32;
        // SAFETY: valid strings; a null buffer asks for the size
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), kind, std::ptr::null_mut(), std::ptr::null_mut(), &mut len) };
        if r != ERROR_SUCCESS || len == 0 || len > 65536 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        // SAFETY: the buffer has the size asked
        let r = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), kind, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
        };
        (r == ERROR_SUCCESS).then(|| {
            buf.truncate(len as usize);
            buf
        })
    }

    fn delete(key: &str) -> Result<(), String> {
        let (k, n) = (wide(key), wide(RUN_NAME));
        // SAFETY: valid strings
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
        // ERROR_FILE_NOT_FOUND: there was none
        if r == ERROR_SUCCESS || r == 2 {
            Ok(())
        } else {
            Err(format!("registry error {r}"))
        }
    }

    pub fn status() -> Result<bool, String> {
        let Some(v) = read(RUN, RRF_RT_REG_SZ) else { return Ok(false) };
        let text: Vec<u16> = v.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0).collect();
        if String::from_utf16_lossy(&text) != command()? {
            return Ok(false);
        }
        // Task Manager's switch: an odd first byte is "disabled"
        Ok(!read(APPROVED, RRF_RT_REG_BINARY).is_some_and(|b| b.first().is_some_and(|x| x & 1 == 1)))
    }

    pub fn set(on: bool, _ask: bool) -> Result<(), String> {
        if !on {
            delete(RUN)?;
            return delete(APPROVED);
        }
        let k = wide(RUN);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: valid strings and out-parameter
        let r = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        if r != ERROR_SUCCESS {
            return Err(format!("registry error {r}"));
        }
        let value = wide(&command()?);
        let n = wide(RUN_NAME);
        // SAFETY: an open key; the data is the UTF-16 string with its 0
        let r = unsafe { RegSetValueExW(key, n.as_ptr(), 0, REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32) };
        // SAFETY: the key opened above
        unsafe { RegCloseKey(key) };
        if r != ERROR_SUCCESS {
            return Err(format!("registry error {r}"));
        }
        // turned on here: Task Manager's "disabled" no longer stands
        delete(APPROVED)
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{entry, entry_starts, ID};
    use std::path::PathBuf;

    /// `$XDG_CONFIG_HOME/autostart`, `~/.config/autostart` by default
    fn folder() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(config.join("autostart"))
    }

    fn file() -> Option<PathBuf> {
        folder().map(|f| f.join(format!("{ID}.desktop")))
    }

    /// What starts this helper at login: the AppImage it came in, which
    /// starts it again with `--lastfm-helper` (its own files are mounted
    /// somewhere new each time), or the installed program itself
    fn command() -> Result<Vec<String>, String> {
        if let Some(image) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
            return Ok(vec![image.display().to_string(), "--lastfm-helper".into()]);
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(vec![exe.display().to_string()])
    }

    pub fn migrate() {}

    pub fn status() -> Result<bool, String> {
        let Some(f) = file() else { return Ok(false) };
        match std::fs::read_to_string(f) {
            Ok(text) => Ok(entry_starts(&text, &command()?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn set(on: bool, _ask: bool) -> Result<(), String> {
        let f = file().ok_or("no home folder")?;
        if !on {
            return match std::fs::remove_file(&f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        if let Some(dir) = f.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        rw_lastfm::fsutil::replace_file(&f, entry(&command()?).as_bytes()).map_err(|e| e.to_string())
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod imp {
    pub fn migrate() {}
    pub fn status() -> Result<bool, String> {
        Ok(false)
    }
    pub fn set(_: bool, _: bool) -> Result<(), String> {
        Err("not on this system".into())
    }
}

/// One argument of a desktop entry's `Exec`, as the Desktop Entry
/// Specification has it: quoted, with `"`, `` ` ``, `$` and `\` escaped
/// inside the quotes, then `\` escaped again as the file's strings are
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
fn exec_arg(s: &str) -> String {
    let mut quoted = String::from("\"");
    for c in s.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\")
}

/// The autostart entry that runs `command`: the helper's name as the
/// desktop's settings list it, and the command
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
fn entry(command: &[String]) -> String {
    let exec: Vec<String> = command.iter().map(|a| exec_arg(a)).collect();
    format!(
        "[Desktop Entry]\nType=Application\nName={RUN_NAME}\nComment=Sends a RockWheel iPod's plays to Last.fm when it's connected\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec.join(" ")
    )
}

/// An autostart entry that runs `command` at login: its main group's
/// `Exec` is exactly that, and the desktop hasn't turned it off
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
fn entry_starts(text: &str, command: &[String]) -> bool {
    let want: Vec<String> = command.iter().map(|a| exec_arg(a)).collect();
    let (mut main, mut exec, mut off) = (false, false, false);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if !main {
            continue;
        }
        match (key.trim(), value.trim()) {
            ("Exec", v) => exec = v == want.join(" "),
            ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false") => off = true,
            _ => {}
        }
    }
    exec && !off
}

/// Whether the helper starts at login, as the system has it
pub fn status() -> Result<bool, String> {
    imp::status()
}

/// Start at login on or off. `ask`: the person turned it on with a switch,
/// so where the system wants their approval, its settings may open.
pub fn set(on: bool, ask: bool) -> Result<(), String> {
    imp::set(on, ask)
}

/// A start at login kept the old way (macOS 11–12) moves to the new
pub fn migrate() {
    imp::migrate()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    /// A path with spaces, quotes, a dollar sign and a backslash comes back
    /// as the Desktop Entry Specification's quoting and escaping make it
    #[test]
    fn exec_quoting() {
        assert_eq!(exec_arg("/usr/bin/rw-lastfm-agent"), r#""/usr/bin/rw-lastfm-agent""#);
        assert_eq!(exec_arg("/home/a b/RockWheel.AppImage"), r#""/home/a b/RockWheel.AppImage""#);
        // escaped in the quotes, and that backslash again in the file
        assert_eq!(exec_arg(r#"/x/"$`"#), r#""/x/\\"\\$\\`""#);
        // a backslash: four, as the specification says
        assert_eq!(exec_arg(r"/x\y"), r#""/x\\\\y""#);
    }

    #[test]
    fn our_entry_starts_us() {
        let c = cmd(&["/home/a b/Apps/RockWheel.AppImage", "--lastfm-helper"]);
        let e = entry(&c);
        assert!(e.starts_with("[Desktop Entry]\n"));
        assert!(e.contains("\nName=RockWheel Last.fm\n"));
        assert!(e.contains("\nExec=\"/home/a b/Apps/RockWheel.AppImage\" \"--lastfm-helper\"\n"));
        assert!(entry_starts(&e, &c));
        // another copy of the helper, or the same one moved
        assert!(!entry_starts(&e, &cmd(&["/usr/bin/rw-lastfm-agent"])));
        assert!(!entry_starts(&e, &cmd(&["/home/a b/RockWheel.AppImage", "--lastfm-helper"])));
    }

    /// Turned off in GNOME's or KDE's settings: the entry stays, marked
    #[test]
    fn turned_off_by_the_desktop() {
        let c = cmd(&["/usr/bin/rw-lastfm-agent"]);
        let e = entry(&c);
        assert!(!entry_starts(&format!("{e}Hidden=true\n"), &c));
        assert!(!entry_starts(&e.replace("X-GNOME-Autostart-enabled=true", "X-GNOME-Autostart-enabled=false"), &c));
        assert!(entry_starts(&format!("{e}Hidden=false\n"), &c));
        // keys of another group don't count, nor an entry with no Exec
        assert!(entry_starts(&format!("{e}[Desktop Action x]\nHidden=true\n"), &c));
        assert!(!entry_starts("[Desktop Entry]\nName=RockWheel Last.fm\n", &c));
        assert!(!entry_starts("", &c));
    }
}
