//! The few texts the app's Rust side shows the person itself, in the
//! window's language: the password dialog's prompts, the folder picker's
//! title and the Mac's menu bar. The window sends them with each change of language
//! (`set_texts`); until it has, or for a key it didn't send, the English
//! default is used. Errors' details and Copy Report stay English: they are
//! technical, for an issue.

use std::collections::HashMap;
use std::sync::Mutex;

static TEXTS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// The keys the window may set; anything else is ignored
pub const KEYS: &[&str] = &[
    "prompt_check",
    "prompt_install",
    "prompt_prepare",
    "prompt_convert",
    "prompt_admin_read",
    "prompt_admin_convert",
    "prompt_admin_prepare",
    "picker_title",
];

/// The Mac's menu bar (menu.rs): (key, English)
pub const MENU: &[(&str, &str)] = &[
    ("menu_about", "About RockWheel"),
    ("menu_services", "Services"),
    ("menu_hide", "Hide RockWheel"),
    ("menu_hide_others", "Hide Others"),
    ("menu_show_all", "Show All"),
    ("menu_quit", "Quit RockWheel"),
    ("menu_file", "File"),
    ("menu_close_window", "Close Window"),
    ("menu_edit", "Edit"),
    ("menu_undo", "Undo"),
    ("menu_redo", "Redo"),
    ("menu_cut", "Cut"),
    ("menu_copy", "Copy"),
    ("menu_paste", "Paste"),
    ("menu_select_all", "Select All"),
    ("menu_view", "View"),
    ("menu_fullscreen", "Enter Full Screen"),
    ("menu_window", "Window"),
    ("menu_minimize", "Minimise"),
    ("menu_zoom", "Zoom"),
    ("menu_help", "Help"),
];

/// A text by its key, or `default` (English)
pub fn text(key: &str, default: &str) -> String {
    let guard = TEXTS.lock().unwrap_or_else(|p| p.into_inner());
    guard
        .as_ref()
        .and_then(|m| m.get(key))
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

/// From the window: only the known keys, each at most 300 characters and
/// without control characters (they go into a system dialog)
pub fn set(texts: HashMap<String, String>) {
    let clean: HashMap<String, String> = texts
        .into_iter()
        .filter(|(k, v)| {
            (KEYS.contains(&k.as_str()) || MENU.iter().any(|(m, _)| m == k)) && v.chars().count() <= 300 && !v.chars().any(char::is_control)
        })
        .collect();
    *TEXTS.lock().unwrap_or_else(|p| p.into_inner()) = Some(clean);
}

/// The system's preferred languages, most preferred first, as BCP 47 tags
/// ("ru-RU", "zh-Hans-CN"): the window picks its catalog from them
pub fn system_languages() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        use core_foundation::array::CFArray;
        use core_foundation::base::TCFType;
        use core_foundation::string::CFString;
        // SAFETY: a Copy function: we own the array it returns, wrapped once
        let langs: CFArray<CFString> = unsafe {
            let r = core_foundation_sys::locale::CFLocaleCopyPreferredLanguages();
            if r.is_null() {
                return Vec::new();
            }
            CFArray::wrap_under_create_rule(r)
        };
        langs.iter().map(|s| s.to_string()).collect()
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
        let mut count = 0u32;
        let mut len = 0u32;
        // SAFETY: the first call only measures; the second fills a buffer of that size
        unsafe {
            if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut len) == 0 || len == 0 {
                return Vec::new();
            }
            let mut buf = vec![0u16; len as usize];
            if GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buf.as_mut_ptr(), &mut len) == 0 {
                return Vec::new();
            }
            buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_keys_only_and_english_by_default() {
        assert_eq!(text("prompt_check", "English"), "English");
        let mut m = HashMap::new();
        m.insert("prompt_check".to_string(), "RockWheel хочет прочитать диск iPod.".to_string());
        m.insert("other".to_string(), "x".to_string());
        m.insert("picker_title".to_string(), "two\nlines".to_string());
        m.insert("prompt_install".to_string(), "  ".to_string());
        set(m);
        assert_eq!(text("prompt_check", "English"), "RockWheel хочет прочитать диск iPod.");
        assert_eq!(text("other", "English"), "English");
        assert_eq!(text("picker_title", "English"), "English", "a control character refuses it");
        assert_eq!(text("prompt_install", "English"), "English", "blank is no text");
        let mut m = HashMap::new();
        m.insert("menu_quit".to_string(), "RockWheel beenden".to_string());
        set(m);
        assert_eq!(text("menu_quit", "Quit RockWheel"), "RockWheel beenden", "a menu text");
        set(HashMap::new());
    }

    #[test]
    fn the_systems_languages_are_tags() {
        for l in system_languages() {
            assert!(!l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'), "{l}");
        }
    }
}
