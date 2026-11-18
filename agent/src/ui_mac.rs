//! The helper on a Mac: a template icon in the menu bar with its menu,
//! DiskArbitration for mounts, and notifications through the User
//! Notifications framework. The helper is its own small app inside
//! RockWheel.app (Contents/Library/LoginItems), with LSUIElement set, so it
//! has no Dock icon and the system lists it under its own name.

use crate::{open_window, plain_when};
use objc2::AnyThread;
use objc2_foundation::{NSDate, NSDateFormatter, NSDateFormatterStyle, NSLocale, NSString};
use rw_agent::files::{self, Alive};
use rw_agent::texts::{Texts, When, NAME};
use rw_agent::work::{self, Cmd, Shown, Update, World};
use rw_agent::login;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder, TrayIconEvent};

enum UserEvent {
    Work(Update),
    Menu(MenuEvent),
    Clicked,
}

/// Where DiskArbitration's callbacks tell the loop
static DISKS: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();

#[link(name = "DiskArbitration", kind = "framework")]
extern "C" {
    fn DASessionCreate(allocator: *const c_void) -> *mut c_void;
    fn DARegisterDiskAppearedCallback(
        session: *mut c_void,
        match_: *const c_void,
        callback: extern "C" fn(*mut c_void, *mut c_void),
        context: *mut c_void,
    );
    fn DARegisterDiskDisappearedCallback(
        session: *mut c_void,
        match_: *const c_void,
        callback: extern "C" fn(*mut c_void, *mut c_void),
        context: *mut c_void,
    );
    fn DARegisterDiskDescriptionChangedCallback(
        session: *mut c_void,
        match_: *const c_void,
        watch: *const c_void,
        callback: extern "C" fn(*mut c_void, *const c_void, *mut c_void),
        context: *mut c_void,
    );
    fn DASessionScheduleWithRunLoop(session: *mut c_void, run_loop: *mut c_void, mode: *const c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRunLoopGetMain() -> *mut c_void;
    static kCFRunLoopCommonModes: *const c_void;
}

fn disks_changed() {
    if let Some(tx) = DISKS.get() {
        let _ = tx.lock().map(|t| t.send(Cmd::Disks));
    }
}

extern "C" fn disk_came_or_went(_disk: *mut c_void, _ctx: *mut c_void) {
    disks_changed();
}

extern "C" fn disk_changed(_disk: *mut c_void, _keys: *const c_void, _ctx: *mut c_void) {
    // a volume's path set (mounted) or cleared (unmounted), among others
    disks_changed();
}

/// Mounts and unmounts, on the main run loop. The session lives as long as
/// the process.
fn watch_disks() {
    // SAFETY: the documented calls in order; the callbacks only send on a channel
    unsafe {
        let session = DASessionCreate(std::ptr::null());
        if session.is_null() {
            return;
        }
        DARegisterDiskAppearedCallback(session, std::ptr::null(), disk_came_or_went, std::ptr::null_mut());
        DARegisterDiskDisappearedCallback(session, std::ptr::null(), disk_came_or_went, std::ptr::null_mut());
        DARegisterDiskDescriptionChangedCallback(session, std::ptr::null(), std::ptr::null(), disk_changed, std::ptr::null_mut());
        DASessionScheduleWithRunLoop(session, CFRunLoopGetMain(), kCFRunLoopCommonModes);
    }
}

/// The menu bar's glyph: a click wheel, black on clear, which the system
/// draws in the menu bar's own colour (a template image). 36 pixels for
/// the bar's 18 points on a Retina screen.
pub fn wheel_glyph(size: u32) -> Vec<u8> {
    let s = size as f64;
    let (c, outer, inner, button) = (s / 2.0, s * 0.44, s * 0.22, s * 0.12);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    const N: u32 = 4;
    for y in 0..size {
        for x in 0..size {
            let mut hits = 0;
            for sy in 0..N {
                for sx in 0..N {
                    let px = x as f64 + (sx as f64 + 0.5) / N as f64 - c;
                    let py = y as f64 + (sy as f64 + 0.5) / N as f64 - c;
                    let r = (px * px + py * py).sqrt();
                    if (r <= outer && r >= inner) || r <= button {
                        hits += 1;
                    }
                }
            }
            let i = ((y * size + x) * 4) as usize;
            rgba[i + 3] = (hits * 255 / (N * N)) as u8;
        }
    }
    rgba
}

/// A moment in the language's own time and date formats
fn when(at: i64, tag: &str) -> When {
    let (day, dt) = crate::day_of(at, rw_lastfm::time::now());
    let f = NSDateFormatter::new();
    let locale = NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &NSString::from_str(&tag.replace('-', "_")));
    f.setLocale(Some(&locale));
    let date = NSDate::dateWithTimeIntervalSince1970(at as f64);
    f.setDateStyle(NSDateFormatterStyle::NoStyle);
    f.setTimeStyle(NSDateFormatterStyle::ShortStyle);
    let time = f.stringFromDate(&date).to_string();
    f.setLocalizedDateFormatFromTemplate(&NSString::from_str("dMMMM"));
    let day_text = f.stringFromDate(&date).to_string();
    if time.is_empty() || day_text.is_empty() {
        return plain_when(day, dt);
    }
    When { day, time, date: day_text }
}

/// The last of each kind of line about notifications in the log: each is
/// logged once per change, not at every look
static ASKED: Mutex<Option<String>> = Mutex::new(None);
static ADD_FAILED: Mutex<Option<String>> = Mutex::new(None);
static SAVE_FAILED: Mutex<Option<String>> = Mutex::new(None);
/// The state last logged (written or not)
static ASKED_STATE: Mutex<Option<String>> = Mutex::new(None);
/// The notification state last written to the shared folder
static STATE: Mutex<Option<files::Notifications>> = Mutex::new(None);
/// How often the helper looks whether the state changed (System Settings
/// tells it nothing)
const LOOK_EVERY: Duration = Duration::from_secs(10);

fn log_once(slot: &Mutex<Option<String>>, dir: &std::path::Path, line: String) {
    let mut last = slot.lock().unwrap_or_else(|p| p.into_inner());
    if last.as_deref() != Some(line.as_str()) {
        files::log(dir, &line);
        *last = Some(line);
    }
}

/// An NSError's domain, code and description
fn error_text(err: *mut objc2_foundation::NSError) -> Option<String> {
    // SAFETY: the framework's error, or null
    let e = unsafe { err.as_ref() }?;
    Some(format!("{} {}: {}", e.domain(), e.code(), e.localizedDescription()))
}

/// macOS's word on the helper's notifications, written to the shared folder
/// when it changed (and logged then)
fn look_at_notifications(dir: PathBuf) {
    use objc2_user_notifications::{UNAlertStyle, UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter};
    // the User Notifications framework needs the helper's own bundle
    let Some(bundle) = objc2_foundation::NSBundle::mainBundle().bundleIdentifier().map(|b| b.to_string()) else {
        return;
    };
    let seen = block2::RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
        // SAFETY: the settings object the framework hands the handler
        let s = unsafe { settings.as_ref() };
        let status = match s.authorizationStatus() {
            UNAuthorizationStatus::NotDetermined => "not_determined",
            UNAuthorizationStatus::Denied => "denied",
            UNAuthorizationStatus::Authorized => "authorized",
            UNAuthorizationStatus::Provisional => "provisional",
            UNAuthorizationStatus::Ephemeral => "ephemeral",
            _ => "unknown",
        };
        let style = match s.alertStyle() {
            UNAlertStyle::None => "none",
            UNAlertStyle::Banner => "banner",
            UNAlertStyle::Alert => "alert",
            _ => "unknown",
        };
        let n = files::Notifications { status: status.into(), alert_style: style.into(), bundle: bundle.clone() };
        let mut last = STATE.lock().unwrap_or_else(|p| p.into_inner());
        if last.as_ref() != Some(&n) {
            log_once(&ASKED_STATE, &dir, format!("notifications: {status}, alert style {style}"));
            // not written: tried again at the next look, logged once per
            // state and error
            if let Err(e) = files::save_notifications(&dir, &n) {
                log_once(&SAVE_FAILED, &dir, format!("the notifications' state ({status}, {style}) couldn't be written: {e}"));
                return;
            }
            *SAVE_FAILED.lock().unwrap_or_else(|p| p.into_inner()) = None;
            *last = Some(n);
        }
    });
    UNUserNotificationCenter::currentNotificationCenter().getNotificationSettingsWithCompletionHandler(&seen);
}

fn notify(dir: &std::path::Path, text: &str) {
    use objc2_user_notifications::{UNMutableNotificationContent, UNNotificationRequest, UNUserNotificationCenter};
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(NAME));
    content.setBody(&NSString::from_str(text));
    let id = NSString::from_str(&format!("send-{}", rw_lastfm::time::now()));
    let req = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
    let d = dir.to_path_buf();
    let done = block2::RcBlock::new(move |err: *mut objc2_foundation::NSError| match error_text(err) {
        Some(e) => log_once(&ADD_FAILED, &d, format!("a notification wasn't added: {e}")),
        None => *ADD_FAILED.lock().unwrap_or_else(|p| p.into_inner()) = None,
    });
    center.addNotificationRequest_withCompletionHandler(&req, Some(&done));
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithBytes(alloc: *const c_void, bytes: *const u8, len: isize, encoding: u32, external: u8) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFUserNotificationDisplayNotice(
        timeout: f64,
        flags: usize,
        icon: *const c_void,
        sound: *const c_void,
        localization: *const c_void,
        header: *const c_void,
        message: *const c_void,
        button: *const c_void,
    ) -> i32;
}

fn cf_string(s: &str) -> *const c_void {
    // SAFETY: UTF-8 bytes with their length; kCFStringEncodingUTF8
    unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, 0x0800_0100, 0) }
}

/// A small alert with the system's own OK, shown by the system's user
/// notification agent from a thread of its own: no modal loop on the main
/// thread inside tao's event handler (review r2, R2-5)
fn alert(text: String) {
    std::thread::spawn(move || {
        let (header, message) = (cf_string(NAME), cf_string(&text));
        // SAFETY: two CF strings, released after the call; no icon, sound,
        // localization or button title (the system's OK); note level
        unsafe {
            CFUserNotificationDisplayNotice(0.0, 1, std::ptr::null(), std::ptr::null(), std::ptr::null(), header, message, std::ptr::null());
            for s in [header, message] {
                if !s.is_null() {
                    CFRelease(s);
                }
            }
        }
    });
}

/// Send Now's answer: a notification when one would be seen, else an alert
/// with the same text. Seen means allowed and shown as a banner or an
/// alert; a style of None goes silently to Notification Center. (Focus
/// can't be asked: a notification during Focus waits in Notification
/// Center.) Asking for permission when it was given or refused before asks
/// nothing and gives the stored answer.
fn answer(dir: PathBuf, text: String) {
    use objc2_user_notifications::{UNAlertStyle, UNAuthorizationOptions, UNNotificationSettings, UNUserNotificationCenter};
    // the User Notifications framework needs the helper's own bundle
    if objc2_foundation::NSBundle::mainBundle().bundleIdentifier().is_none() {
        alert(text);
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let done = block2::RcBlock::new(move |granted: objc2::runtime::Bool, _err: *mut objc2_foundation::NSError| {
        if !granted.as_bool() {
            alert(text.clone());
            return;
        }
        let t = text.clone();
        let d = dir.clone();
        let seen = block2::RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
            // SAFETY: the settings object the framework hands the handler
            let style = unsafe { settings.as_ref() }.alertStyle();
            if style == UNAlertStyle::None {
                alert(t.clone());
            } else {
                notify(&d, &t);
            }
        });
        UNUserNotificationCenter::currentNotificationCenter().getNotificationSettingsWithCompletionHandler(&seen);
    });
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &done);
}

/// Asks whether the helper may show notifications: the system shows its
/// question the first time and remembers the answer, or answers at once,
/// without a question, when they are off in System Settings. The answer and
/// its error go to the log (once per change), and the state to the shared
/// folder.
fn ask_for_notifications(dir: PathBuf) {
    use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};
    if objc2_foundation::NSBundle::mainBundle().bundleIdentifier().is_none() {
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let done = block2::RcBlock::new(move |granted: objc2::runtime::Bool, err: *mut objc2_foundation::NSError| {
        let line = match error_text(err) {
            Some(e) => format!("notifications asked for: granted {}, error {e}", granted.as_bool()),
            None => format!("notifications asked for: granted {}", granted.as_bool()),
        };
        log_once(&ASKED, &dir, line);
        look_at_notifications(dir.clone());
    });
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &done);
}

pub fn run(dir: PathBuf, alive: Alive) {
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    event_loop.set_activation_policy(ActivationPolicy::Accessory);
    let proxy = event_loop.create_proxy();
    let (tx, rx) = channel::<Cmd>();
    let _ = DISKS.set(Mutex::new(tx.clone()));
    watch_disks();

    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::Menu(e));
    }));
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        if matches!(e, TrayIconEvent::Click { .. }) {
            let _ = p.send_event(UserEvent::Clicked);
        }
    }));

    let p = proxy.clone();
    let wdir = dir.clone();
    std::thread::spawn(move || {
        let me = match std::env::current_exe() {
            Ok(exe) => files::Helper::of(&exe, rw_lastfm::api::ApiConfig::from_env().is_ok()),
            Err(_) => files::Helper { exe: String::new(), version: String::new(), api: false, build: String::new() },
        };
        let send = |i: &work::Ipod| work::send_one(i, &wdir, false);
        let has = |i: &work::Ipod| work::plays_in(&i.volume);
        let settle = || std::thread::sleep(work::SETTLE);
        // whether notifications were turned on or off in System Settings
        let ndir = wdir.clone();
        let looked = Mutex::new(Instant::now());
        let turn = move || {
            let mut l = looked.lock().unwrap_or_else(|p| p.into_inner());
            if l.elapsed() >= LOOK_EVERY {
                *l = Instant::now();
                look_at_notifications(ndir.clone());
            }
        };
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
            turn: &turn,
        };
        work::run(&world, &rx, &|u| {
            let _ = p.send_event(UserEvent::Work(u));
        });
        let _ = p.send_event(UserEvent::Work(Update::Quit));
    });

    let texts0 = Texts::new(&files::settings(&dir));
    let status = MenuItem::new(texts0.get("waiting"), false, None);
    let send_now = MenuItem::new(texts0.get("sendNow"), false, None);
    let open = MenuItem::new(texts0.get("open"), true, None);
    let at_login = CheckMenuItem::new(texts0.get("atLogin"), true, login::status().unwrap_or(false), None);
    let quit = MenuItem::new(texts0.get("quit"), true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &send_now,
        &open,
        &PredefinedMenuItem::separator(),
        &at_login,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    let mut menu = Some(menu);
    let mut tray = None;
    let mut shown: Option<Shown> = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        // held until the loop ends with the process
        let _ = &alive;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let icon = Icon::from_rgba(wheel_glyph(36), 36, 36).expect("the glyph's size");
                if let Some(m) = menu.take() {
                    tray = TrayIconBuilder::new()
                        .with_menu(Box::new(m))
                        .with_icon(icon)
                        .with_icon_as_template(true)
                        .with_tooltip(NAME)
                        .build()
                        .ok();
                }
                if files::settings(&dir).notify {
                    ask_for_notifications(dir.clone());
                } else {
                    look_at_notifications(dir.clone());
                }
            }
            Event::UserEvent(UserEvent::Work(Update::Show(s))) => {
                // notifications turned on in the window since: ask (once;
                // the system keeps the answer)
                if s.settings.notify && shown.as_ref().is_some_and(|o| !o.settings.notify) {
                    ask_for_notifications(dir.clone());
                }
                let t = Texts::new(&s.settings);
                status.set_text(t.status(s.sending, s.denied, s.last.as_ref(), &|at| when(at, t.tag())));
                send_now.set_text(t.get("sendNow"));
                send_now.set_enabled(s.ipod && !s.sending);
                open.set_text(t.get("open"));
                at_login.set_text(t.get("atLogin"));
                at_login.set_checked(login::status().unwrap_or(false));
                quit.set_text(t.get("quit"));
                shown = Some(s);
            }
            Event::UserEvent(UserEvent::Work(Update::Notify(text))) => notify(&dir, &text),
            Event::UserEvent(UserEvent::Work(Update::Answer(text))) => answer(dir.clone(), text),
            Event::UserEvent(UserEvent::Work(Update::Quit)) => {
                tray = None;
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::Clicked) => {
                // the system's list may have changed it
                at_login.set_checked(login::status().unwrap_or(false));
            }
            Event::UserEvent(UserEvent::Menu(e)) => {
                if e.id == *send_now.id() {
                    let _ = tx.send(Cmd::SendNow);
                } else if e.id == *open.id() {
                    open_window();
                } else if e.id == *at_login.id() {
                    let on = !login::status().unwrap_or(false);
                    let _ = login::set(on, true);
                    at_login.set_checked(login::status().unwrap_or(false));
                } else if e.id == *quit.id() {
                    let _ = files::set_stopped(&dir, true);
                    files::log(&dir, "Quit from the menu");
                    let _ = tx.send(Cmd::Quit);
                    tray = None;
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
        let _ = (&tray, &shown);
    });
}
