//! The helper on Windows: an icon in the notification area with its menu,
//! on a hidden top-level window that also gets WM_DEVICECHANGE (which is
//! sent to top-level windows only). A send's notification is the icon's
//! balloon, which Windows 10 and 11 show as a notification of this program.

use crate::{open_window, plain_when, Action};
use rw_agent::files::{self, Alive};
use rw_agent::login;
use rw_agent::texts::{Texts, When, NAME};
use rw_agent::work::{self, Cmd, Shown, Update, World};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SYSTEMTIME, WPARAM};
use windows_sys::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, DATE_MONTHDAY, DATE_SHORTDATE, TIME_NOSECONDS};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetCursorPos, GetMessageW, GetSystemMetrics, LoadIconW, LoadImageW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, HICON,
    IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG,
    SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_CONTEXTMENU, WM_DESTROY, WM_DEVICECHANGE, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
};

/// The icon's messages
const WM_TRAY: u32 = WM_APP + 1;
/// The loop has updates in [`UI`]
const WM_WORK: u32 = WM_APP + 2;
const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
const ID_SEND: usize = 10;
const ID_OPEN: usize = 11;
const ID_LOGIN: usize = 12;
const ID_QUIT: usize = 13;

struct Ui {
    dir: PathBuf,
    tx: Sender<Cmd>,
    shown: Option<Shown>,
    queue: Vec<Update>,
    icon: HICON,
}

// SAFETY: HICON is a handle the window's thread alone uses; the loop's thread
// only queues updates
unsafe impl Send for Ui {}

static UI: Mutex<Option<Ui>> = Mutex::new(None);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicIsize = AtomicIsize::new(0);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// `s` into a fixed UTF-16 field, cut to fit with its 0
fn put(field: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(field.len() - 1).collect();
    field[..w.len()].copy_from_slice(&w);
    field[w.len()] = 0;
}

fn hwnd() -> HWND {
    WINDOW.load(Ordering::SeqCst) as HWND
}

fn icon_data(icon: HICON) -> NOTIFYICONDATAW {
    // SAFETY: a plain C struct, all zeros is its empty value
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd();
    nid.uID = 1;
    nid.hIcon = icon;
    nid
}

fn add_icon(icon: HICON, tip: &str) {
    let mut nid = icon_data(icon);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    put(&mut nid.szTip, tip);
    // SAFETY: a filled-in structure
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
}

fn set_tip(icon: HICON, tip: &str) {
    let mut nid = icon_data(icon);
    nid.uFlags = NIF_TIP;
    put(&mut nid.szTip, tip);
    // SAFETY: a filled-in structure
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn balloon(icon: HICON, text: &str) {
    let mut nid = icon_data(icon);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    put(&mut nid.szInfoTitle, NAME);
    put(&mut nid.szInfo, text);
    // SAFETY: a filled-in structure
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

/// Whether a balloon would be seen now: notifications on for the user, and
/// no full screen, presentation or Focus Assist (quiet hours)
fn notifications_shown() -> bool {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_ACCEPTS_NOTIFICATIONS};
    let mut state = 0;
    // SAFETY: an out-parameter
    if unsafe { SHQueryUserNotificationState(&mut state) } != 0 || state != QUNS_ACCEPTS_NOTIFICATIONS {
        return false;
    }
    let dword = |key: &str, name: &str| -> Option<u32> {
        let (k, n) = (wide(key), wide(name));
        let mut value = 0u32;
        let mut len = 4u32;
        // SAFETY: valid strings and a 4-byte buffer
        let r = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut value as *mut u32).cast(), &mut len)
        };
        (r == 0).then_some(value)
    };
    // Settings › System › Notifications turned off: ToastEnabled = 0
    if dword(r"Software\Microsoft\Windows\CurrentVersion\PushNotifications", "ToastEnabled") == Some(0) {
        return false;
    }
    // this program's own switch there. A desktop program without an app id
    // is listed under its path, the Program Files part written as its known
    // folder's id (untested on a real Windows: a guess at the key's name;
    // where it's wrong this check finds nothing and the balloon is tried)
    if let Ok(exe) = std::env::current_exe() {
        let path = exe.display().to_string();
        let mut ids = vec![path.clone()];
        for (base, id) in [
            (std::env::var("ProgramFiles").unwrap_or_default(), "{6D809377-6AF0-444B-8957-A3773F02200E}"),
            (std::env::var("ProgramFiles(x86)").unwrap_or_default(), "{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}"),
        ] {
            if !base.is_empty() && path.to_lowercase().starts_with(&base.to_lowercase()) {
                ids.push(format!("{id}{}", &path[base.len()..]));
            }
        }
        for id in ids {
            let key = format!(r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\{id}");
            if dword(&key, "Enabled") == Some(0) {
                return false;
            }
        }
    }
    true
}

/// Send Now's answer: the icon's balloon when it would be seen, else a
/// small message box with the same text and the system's OK
fn answer(w: HWND, icon: HICON, text: &str) {
    if notifications_shown() {
        balloon(icon, text);
        return;
    }
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND};
    // SAFETY: valid strings; the box is modal to the helper's hidden window
    unsafe { MessageBoxW(w, wide(text).as_ptr(), wide(NAME).as_ptr(), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND) };
}

fn load_icon() -> HICON {
    // SAFETY: the program's own icon resource (build.rs: id 1), at the
    // notification area's size; the system's default icon if it's missing
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let h = LoadImageW(inst, 1 as _, IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR);
        if h.is_null() {
            LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
        } else {
            h as HICON
        }
    }
}

/// A moment in the language's own formats
fn when(at: i64, tag: &str) -> When {
    let (day, dt) = crate::day_of(at, rw_lastfm::time::now());
    let Some(d) = dt else { return plain_when(day, None) };
    let st = SYSTEMTIME {
        wYear: d.year() as u16,
        wMonth: d.month() as u16,
        wDayOfWeek: 0,
        wDay: d.day() as u16,
        wHour: d.hour() as u16,
        wMinute: d.minute() as u16,
        wSecond: d.second() as u16,
        wMilliseconds: 0,
    };
    let locale = wide(tag);
    let mut buf = [0u16; 128];
    // SAFETY: valid strings and buffer sizes
    let n = unsafe { GetTimeFormatEx(locale.as_ptr(), TIME_NOSECONDS, &st, std::ptr::null(), buf.as_mut_ptr(), buf.len() as i32) };
    let time = if n > 1 { String::from_utf16_lossy(&buf[..n as usize - 1]) } else { String::new() };
    let mut date = String::new();
    for flags in [DATE_MONTHDAY, DATE_SHORTDATE] {
        // SAFETY: as above
        let n = unsafe {
            GetDateFormatEx(locale.as_ptr(), flags, &st, std::ptr::null(), buf.as_mut_ptr(), buf.len() as i32, std::ptr::null())
        };
        if n > 1 {
            date = String::from_utf16_lossy(&buf[..n as usize - 1]);
            break;
        }
    }
    if time.is_empty() || date.is_empty() {
        return plain_when(day, dt);
    }
    When { day, time, date }
}

fn act(a: Action) {
    let (dir, tx) = {
        let g = UI.lock().unwrap();
        let Some(ui) = g.as_ref() else { return };
        (ui.dir.clone(), ui.tx.clone())
    };
    match a {
        Action::SendNow => {
            let _ = tx.send(Cmd::SendNow);
        }
        Action::Open => open_window(),
        Action::AtLogin => {
            let on = !login::status().unwrap_or(false);
            let _ = login::set(on, true);
        }
        Action::Quit => {
            let _ = files::set_stopped(&dir, true);
            files::log(&dir, "Quit from the menu");
            let _ = tx.send(Cmd::Quit);
            // SAFETY: our own window
            unsafe { DestroyWindow(hwnd()) };
        }
    }
}

fn show_menu(w: HWND) {
    let (shown, dir) = {
        let g = UI.lock().unwrap();
        let Some(ui) = g.as_ref() else { return };
        (ui.shown.clone(), ui.dir.clone())
    };
    let settings = shown.as_ref().map(|s| s.settings.clone()).unwrap_or_else(|| files::settings(&dir));
    let t = Texts::new(&settings);
    let (sending, ipod, last, denied) = match &shown {
        Some(s) => (s.sending, s.ipod, s.last.clone(), s.denied),
        None => (false, false, None, false),
    };
    let status = t.status(sending, denied, last.as_ref(), &|at| when(at, t.tag()));
    let at_login = login::status().unwrap_or(false);
    // SAFETY: a menu made, shown and destroyed here, on the window's thread
    unsafe {
        let m = CreatePopupMenu();
        AppendMenuW(m, MF_STRING | MF_GRAYED, 1, wide(&status).as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(m, MF_STRING | if ipod && !sending { 0 } else { MF_GRAYED }, ID_SEND, wide(&t.get("sendNow")).as_ptr());
        AppendMenuW(m, MF_STRING, ID_OPEN, wide(&t.get("open")).as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(m, MF_STRING | if at_login { MF_CHECKED } else { 0 }, ID_LOGIN, wide(&t.get("atLogin")).as_ptr());
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(m, MF_STRING, ID_QUIT, wide(&t.get("quit")).as_ptr());
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // without it the menu doesn't close when clicking elsewhere
        SetForegroundWindow(w);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, w, std::ptr::null());
        PostMessageW(w, WM_NULL, 0, 0);
        DestroyMenu(m);
        match cmd as usize {
            ID_SEND => act(Action::SendNow),
            ID_OPEN => act(Action::Open),
            ID_LOGIN => act(Action::AtLogin),
            ID_QUIT => act(Action::Quit),
            _ => {}
        }
    }
}

/// The loop's updates, on the window's thread
fn take_updates(w: HWND) {
    let (updates, icon) = {
        let mut g = UI.lock().unwrap();
        let Some(ui) = g.as_mut() else { return };
        (std::mem::take(&mut ui.queue), ui.icon)
    };
    for u in updates {
        match u {
            Update::Show(s) => {
                let t = Texts::new(&s.settings);
                let status = t.status(s.sending, s.denied, s.last.as_ref(), &|at| when(at, t.tag()));
                set_tip(icon, &format!("{NAME}\n{status}"));
                if let Some(ui) = UI.lock().unwrap().as_mut() {
                    ui.shown = Some(s);
                }
            }
            Update::Notify(text) => balloon(icon, &text),
            Update::Answer(text) => answer(w, icon, &text),
            Update::Quit => {
                // SAFETY: our own window
                unsafe { DestroyWindow(w) };
                return;
            }
        }
    }
}

unsafe extern "system" fn window_proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = lp as u32;
            if event == WM_LBUTTONUP || event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                show_menu(w);
            }
            0
        }
        WM_WORK => {
            take_updates(w);
            0
        }
        WM_DEVICECHANGE => {
            if wp == DBT_DEVICEARRIVAL || wp == DBT_DEVICEREMOVECOMPLETE {
                if let Some(ui) = UI.lock().unwrap().as_ref() {
                    let _ = ui.tx.send(Cmd::Disks);
                }
            }
            1
        }
        WM_DESTROY => {
            if let Some(ui) = UI.lock().unwrap().as_ref() {
                let nid = icon_data(ui.icon);
                // SAFETY: the icon added at the start
                unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
            }
            // SAFETY: ends this thread's message loop
            unsafe { PostQuitMessage(0) };
            0
        }
        m if m != 0 && m as isize == TASKBAR_CREATED.load(Ordering::SeqCst) => {
            // Explorer restarted: the icon is added again
            let icon = UI.lock().unwrap().as_ref().map(|u| u.icon);
            if let Some(i) = icon {
                add_icon(i, NAME);
            }
            0
        }
        // SAFETY: the default handling of everything else
        _ => unsafe { DefWindowProcW(w, msg, wp, lp) },
    }
}

pub fn run(dir: PathBuf, alive: Alive) {
    let (tx, rx) = channel::<Cmd>();
    let icon = load_icon();
    *UI.lock().unwrap() = Some(Ui { dir: dir.clone(), tx: tx.clone(), shown: None, queue: Vec::new(), icon });
    let class = wide("RockWheelLastfm");
    // SAFETY: a window class and a hidden top-level window of this program
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: inst,
            lpszClassName: class.as_ptr(),
            // SAFETY: the rest empty
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let w = CreateWindowExW(
            0,
            class.as_ptr(),
            wide(NAME).as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            inst,
            std::ptr::null(),
        );
        if w.is_null() {
            return;
        }
        WINDOW.store(w as isize, Ordering::SeqCst);
        TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) as isize, Ordering::SeqCst);
    }
    add_icon(icon, NAME);

    let wdir = dir.clone();
    std::thread::spawn(move || {
        let me = match std::env::current_exe() {
            Ok(exe) => files::Helper::of(&exe, rw_lastfm::api::ApiConfig::from_env().is_ok()),
            Err(_) => files::Helper { exe: String::new(), version: String::new(), api: false, build: String::new() },
        };
        let send = |i: &work::Ipod| work::send_one(i, &wdir, false);
        let has = |i: &work::Ipod| work::plays_in(&i.volume);
        let settle = || std::thread::sleep(work::SETTLE);
        let world = World {
            data: &wdir,
            scan: &work::connected,
            plays: &has,
            send: &send,
            clock: &rw_lastfm::time::now,
            settle: &settle,
            tick: work::TICK,
            when: &when,
            me: &me,
            turn: &|| {},
        };
        let tell = |u: Update| {
            if let Some(ui) = UI.lock().unwrap().as_mut() {
                ui.queue.push(u);
            }
            // SAFETY: posting to our window from another thread is allowed
            unsafe { PostMessageW(hwnd(), WM_WORK, 0, 0) };
        };
        work::run(&world, &rx, &tell);
        tell(Update::Quit);
    });

    // SAFETY: this thread's message loop
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(alive);
}
