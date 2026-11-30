//! The helper on Linux: an icon in the panel with its menu, udisks2's
//! signals for mounts, and notifications through the desktop's notification
//! service.
//!
//! The icon is a StatusNotifierItem, which KDE Plasma, Xfce, Cinnamon, MATE,
//! LXQt and GNOME with the AppIndicator extension (Ubuntu's default) show.
//! tray-icon's ksni backend speaks it over the session bus itself, in a
//! thread of its own, so the helper needs neither GTK nor an appindicator
//! library: an AppImage's helper runs on any desktop. Without a panel that
//! shows it (GNOME without the extension), the helper still sends; the
//! window's Options show and change everything the menu does.
//!
//! The loop here is a channel: the menu, the icon's clicks and the work
//! thread all send to it.

use crate::{open_window, plain_when};
use rw_agent::files::{self, Alive};
use rw_agent::login;
use rw_agent::texts::{Texts, When, NAME};
use rw_agent::work::{self, Cmd, Update, World};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder, TrayIconEvent};

enum UserEvent {
    Work(Update),
    Menu(MenuEvent),
    Clicked,
}

/// The icon's size: panels draw it at 16 to 32 pixels and scale this one
const ICON: u32 = 32;
/// How long a notification stays, as the desktop's default is for others
const SHOWN_FOR: i32 = -1;
/// How long the notification service may take to answer
const NOTIFY_WAIT: Duration = Duration::from_secs(5);

/// udisks2's signals for disks and volumes coming and going and being
/// mounted, in a thread of their own, until the loop ends. Without udisks2
/// the work loop still looks every few seconds (work::TICK).
fn watch_disks(dir: PathBuf, tx: Sender<Cmd>) {
    std::thread::spawn(move || {
        let res = rw_core::udisks::watch(|came| !came || tx.send(Cmd::Disks).is_ok());
        if let Err(e) = res {
            files::log(&dir, &format!("udisks2's signals aren't heard: {e}"));
        }
    });
}

/// A moment in the computer's own time and date formats: its locale for
/// times (LC_TIME, which the desktop's regional settings set), as other
/// programs on the desktop write them, else [`plain_when`]
fn when(at: i64, _tag: &str) -> When {
    let (day, dt) = crate::day_of(at, rw_lastfm::time::now());
    match system_formats(at) {
        Some((time, date)) => When { day, time, date },
        None => plain_when(day, dt),
    }
}

/// The locale the environment names for times, as the C library takes it:
/// LC_ALL, then LC_TIME, then LANG; none for the C locale, which has no
/// formats of its own
fn time_locale() -> Option<String> {
    let name = ["LC_ALL", "LC_TIME", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))?;
    let base = name.split(['.', '@']).next().unwrap_or("");
    (!matches!(base, "" | "C" | "POSIX")).then_some(name)
}

/// The time without its seconds (24-hour, or with AM and PM where the
/// locale's own time format has them) and the date in the locale's numeric
/// form; none in the C locale, or one the system doesn't have
fn system_formats(at: i64) -> Option<(String, String)> {
    use std::ffi::{CStr, CString};
    let name = CString::new(time_locale()?).ok()?;
    // SAFETY: a new locale object, freed below; localtime_r and strftime_l
    // fill a struct and buffers of the given sizes
    unsafe {
        let loc = libc::newlocale(libc::LC_TIME_MASK, name.as_ptr(), std::ptr::null_mut());
        if loc.is_null() {
            return None;
        }
        let t_fmt = CStr::from_ptr(libc::nl_langinfo_l(libc::T_FMT, loc)).to_string_lossy().into_owned();
        let has_ampm = !CStr::from_ptr(libc::nl_langinfo_l(libc::AM_STR, loc)).to_bytes().is_empty();
        let twelve = has_ampm && ["%I", "%r", "%l"].iter().any(|f| t_fmt.contains(f));
        let time_fmt: &CStr = if twelve { c"%l:%M %p" } else { c"%H:%M" };
        let t: libc::time_t = at as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        let out = if libc::localtime_r(&t, &mut tm).is_null() {
            None
        } else {
            let format = |f: &CStr| {
                let mut buf = [0 as libc::c_char; 128];
                let n = libc::strftime_l(buf.as_mut_ptr(), buf.len(), f.as_ptr(), &tm, loc);
                (n > 0).then(|| CStr::from_ptr(buf.as_ptr()).to_string_lossy().trim().to_string())
            };
            format(time_fmt).zip(format(c"%x"))
        };
        libc::freelocale(loc);
        out
    }
}

/// The last line about notifications in the log: each is logged once per
/// change, not at every send
static NOTIFY_FAILED: Mutex<Option<String>> = Mutex::new(None);

/// A notification through the desktop's service
/// (org.freedesktop.Notifications), with the helper's name as its app's.
/// False when there is none to show it.
fn notify(dir: &Path, text: &str) -> bool {
    let sent = (|| -> Result<u32, dbus::Error> {
        let c = dbus::blocking::Connection::new_session()?;
        let p = c.with_proxy("org.freedesktop.Notifications", "/org/freedesktop/Notifications", NOTIFY_WAIT);
        let hints: dbus::arg::PropMap = dbus::arg::PropMap::new();
        let (id,): (u32,) = p.method_call(
            "org.freedesktop.Notifications",
            "Notify",
            (NAME, 0u32, "", NAME, text, Vec::<String>::new(), hints, SHOWN_FOR),
        )?;
        Ok(id)
    })();
    let mut last = NOTIFY_FAILED.lock().unwrap_or_else(|p| p.into_inner());
    match sent {
        Ok(_) => {
            *last = None;
            true
        }
        Err(e) => {
            let line = format!("a notification wasn't shown: {}", e.message().unwrap_or("no notification service"));
            if last.as_deref() != Some(line.as_str()) {
                files::log(dir, &line);
                *last = Some(line);
            }
            false
        }
    }
}

pub fn run(dir: PathBuf, alive: Alive) {
    let (tx, rx) = channel::<Cmd>();
    let (events, inbox) = channel::<UserEvent>();
    watch_disks(dir.clone(), tx.clone());

    let e = events.clone();
    MenuEvent::set_event_handler(Some(move |m| {
        let _ = e.send(UserEvent::Menu(m));
    }));
    let e = events.clone();
    TrayIconEvent::set_event_handler(Some(move |t| {
        if matches!(t, TrayIconEvent::Click { .. }) {
            let _ = e.send(UserEvent::Clicked);
        }
    }));

    let e = events.clone();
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
        work::run(&world, &rx, &|u| {
            let _ = e.send(UserEvent::Work(u));
        });
        let _ = e.send(UserEvent::Work(Update::Quit));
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
    let icon = Icon::from_rgba(rw_agent::glyph::wheel_outlined(ICON), ICON, ICON).expect("the glyph's size");
    let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_icon(icon).with_title(NAME).with_tooltip(NAME).build();
    let mut tray = match tray {
        Ok(t) => Some(t),
        Err(e) => {
            // no session bus: the helper still sends, with no icon
            files::log(&dir, &format!("the icon couldn't be shown: {e}"));
            None
        }
    };

    for event in inbox {
        // held until the loop ends with the process
        let _ = &alive;
        match event {
            UserEvent::Work(Update::Show(s)) => {
                let t = Texts::new(&s.settings);
                status.set_text(t.status(s.sending, s.denied, s.last.as_ref(), &|at| when(at, t.tag())));
                send_now.set_text(t.get("sendNow"));
                send_now.set_enabled(s.ipod && !s.sending);
                open.set_text(t.get("open"));
                at_login.set_text(t.get("atLogin"));
                at_login.set_checked(login::status().unwrap_or(false));
                quit.set_text(t.get("quit"));
            }
            UserEvent::Work(Update::Notify(text)) => {
                notify(&dir, &text);
            }
            // Send Now always answers: a notification, which every desktop
            // with a panel shows; with no notification service the menu's
            // first line still says how the send went
            UserEvent::Work(Update::Answer(text)) => {
                notify(&dir, &text);
            }
            UserEvent::Work(Update::Quit) => break,
            UserEvent::Clicked => {
                // the desktop's settings may have changed it
                at_login.set_checked(login::status().unwrap_or(false));
            }
            UserEvent::Menu(m) => {
                if m.id == *send_now.id() {
                    let _ = tx.send(Cmd::SendNow);
                } else if m.id == *open.id() {
                    open_window();
                } else if m.id == *at_login.id() {
                    let on = !login::status().unwrap_or(false);
                    let _ = login::set(on, true);
                    at_login.set_checked(login::status().unwrap_or(false));
                } else if m.id == *quit.id() {
                    let _ = files::set_stopped(&dir, true);
                    files::log(&dir, "Quit from the menu");
                    let _ = tx.send(Cmd::Quit);
                    break;
                }
            }
        }
    }
    tray.take();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A notification reaches the desktop's service; with none on the bus
    /// it's logged once, not at every send. Takes a session bus with a
    /// notification service (a desktop session).
    /// `cargo test -p rw-lastfm-agent --bin rw-lastfm-agent notify -- --ignored`
    #[test]
    #[ignore = "needs a notification service on the session bus"]
    fn notify_reaches_the_desktop() {
        let dir = std::env::temp_dir().join(format!("rw-notify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(notify(&dir, "Sent 3 plays to Last.fm"));
        assert!(!dir.join("agent.log").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The locale's own forms, where the system has the locale: run with
    /// `LANG=en_US.UTF-8` or another generated locale to see them. The C
    /// locale has none, and the helper writes its plain ones.
    #[test]
    fn times_in_the_systems_formats() {
        // 2026-11-30 18:42:00 UTC
        let at = 1_796_064_120;
        match time_locale() {
            None => assert_eq!(system_formats(at), None),
            Some(l) => {
                if let Some((time, date)) = system_formats(at) {
                    eprintln!("{l}: {time} / {date}");
                    assert!(time.contains(':') || !time.is_empty());
                    assert!(!date.is_empty());
                    assert!(!time.contains("42:"), "no seconds: {time}");
                }
            }
        }
    }
}
