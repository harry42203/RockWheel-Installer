//! The text "Copy report" puts on the clipboard, for an issue (plan §7.6):
//! the installer's version and the system, the iPod's state, the step and the
//! error, and what the disk check said. Never the iPod's serial number, the
//! computer's name or paths in the home folder: home paths become `~`, other
//! users' folders `<user>`, and the iPod's own name and mount point `<iPod>`.

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub installer: String,
    pub system: String,
    /// The step that failed: "download", "check", "copy", "verify", "eject"
    pub step: String,
    pub code: String,
    pub error: String,
    /// `key: value` lines about the iPod and the run
    pub details: Vec<(String, String)>,
}

/// macOS's version ("15.6.1"), from the kernel: None elsewhere, or unknown
pub fn macos_version() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; 64];
        let mut len = buf.len();
        let name = c"kern.osproductversion";
        // SAFETY: a NUL-terminated name and a buffer of the length given
        let ok = unsafe {
            libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0)
        } == 0;
        ok.then(|| String::from_utf8_lossy(&buf[..len.saturating_sub(1)]).into_owned())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// macOS's major version: 13 and later have System Settings, 11 and 12
/// System Preferences, and their privacy panes are named after them
pub fn macos_major() -> Option<u32> {
    macos_version()?.split('.').next()?.parse().ok()
}

/// The system's name and version, without anything that identifies it
pub fn system() -> String {
    #[cfg(target_os = "macos")]
    {
        let v = macos_version().unwrap_or_else(|| "?".into());
        format!("macOS {v} ({})", std::env::consts::ARCH)
    }
    #[cfg(not(target_os = "macos"))]
    {
        format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
    }
}

/// Removes what identifies the person or the computer from `text`
pub fn scrub(text: &str, home: Option<&Path>, private: &[String]) -> String {
    let mut s = text.to_string();
    // longest first, so that a mount point goes before the name inside it
    let mut private: Vec<&String> = private.iter().filter(|p| p.len() >= 2).collect();
    private.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for p in private {
        s = s.replace(p.as_str(), "<iPod>");
    }
    if let Some(h) = home.map(|h| h.to_string_lossy().into_owned()).filter(|h| h.len() > 1) {
        s = s.replace(&h, "~");
    }
    for root in ["/Users/", "\\Users\\", "/home/"] {
        s = mask_after(&s, root);
    }
    s
}

/// `<root><name>` becomes `<root><user>`
fn mask_after(s: &str, root: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(root) {
        out.push_str(&rest[..i + root.len()]);
        rest = &rest[i + root.len()..];
        let end = rest.find(['/', '\\', ' ', '"', '\'', '\n', ')', ':']).unwrap_or(rest.len());
        if end > 0 && &rest[..end] != "Shared" && &rest[..end] != "<user>" {
            out.push_str("<user>");
        } else {
            out.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

impl Report {
    pub fn render(&self, home: Option<&Path>, private: &[String]) -> String {
        let mut t = String::new();
        t += "RockWheel app report\n";
        t += &format!("App: {}\n", self.installer);
        t += &format!("System: {}\n", self.system);
        t += &format!("Step: {}\n", self.step);
        t += &format!("Error: {} ({})\n", self.error, self.code);
        for (k, v) in &self.details {
            if v.contains('\n') {
                t += &format!("{k}:\n");
                for line in v.lines() {
                    t += &format!("    {line}\n");
                }
            } else {
                t += &format!("{k}: {v}\n");
            }
        }
        scrub(&t, home, private)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_macos_major_version() {
        #[cfg(target_os = "macos")]
        assert!(macos_major().is_some_and(|m| m >= 11), "{:?}", macos_version());
        #[cfg(not(target_os = "macos"))]
        assert_eq!(macos_major(), None);
    }

    #[test]
    fn scrubs_paths_and_names() {
        let home = Path::new("/Users/alex");
        let private = vec!["/Volumes/Alex's iPod".to_string(), "Alex's iPod".to_string()];
        let text = "couldn't open /Users/alex/Library/Caches/x/rockbox.zip; \
                    /Volumes/Alex's iPod/.rockbox/rockbox.ipod; Alex's iPod; \
                    /Users/someone/Downloads; C:\\Users\\Bob\\AppData\\Local; /Users/Shared/x";
        let s = scrub(text, Some(home), &private);
        assert!(!s.contains("alex") && !s.contains("Alex"), "{s}");
        assert!(!s.contains("someone") && !s.contains("Bob"), "{s}");
        assert!(s.contains("~/Library/Caches/x/rockbox.zip"), "{s}");
        assert!(s.contains("<iPod>/.rockbox/rockbox.ipod"), "{s}");
        assert!(s.contains("/Users/<user>/Downloads"), "{s}");
        assert!(s.contains("C:\\Users\\<user>\\AppData"), "{s}");
        assert!(s.contains("/Users/Shared/x"), "{s}");
    }

    #[test]
    fn renders_lines() {
        let r = Report {
            installer: "0.1.0".into(),
            system: "macOS 26.1 (aarch64)".into(),
            step: "verify".into(),
            code: "read".into(),
            error: "reading .rockbox/rockbox.ipod back failed".into(),
            details: vec![("iPod".into(), "Video, winpod".into()), ("Output".into(), "a\nb".into())],
        };
        let t = r.render(None, &[]);
        assert!(t.contains("Step: verify\n"));
        assert!(t.contains("Error: reading .rockbox/rockbox.ipod back failed (read)\n"));
        assert!(t.contains("Output:\n    a\n    b\n"));
        assert!(!system().is_empty());
    }
}
