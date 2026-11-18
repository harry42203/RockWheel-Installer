//! The helper's texts. The window writes its catalog's `lastfm.agent`
//! messages into the settings whenever its language is set; until then, and
//! for any message that is missing or doesn't parse, the helper uses
//! English (UK), the catalogs' source (a test checks these against it).

use crate::files::{LastSend, Settings, Trouble};
use crate::message::{self, Value, Values};

/// The catalog's `lastfm.agent` messages in English (UK)
pub const ENGLISH: &[(&str, &str)] = &[
    ("waiting", "Waiting for an iPod"),
    ("sending", "Sending plays to Last.fm…"),
    ("sent", "{n, plural, one {Sent # play, {when}} other {Sent # plays, {when}}}"),
    ("nothing", "Nothing new to send, {when}"),
    ("allSent", "No new plays: everything is already sent (checked {when})"),
    ("when", "{day, select, today {today at {time}} yesterday {yesterday at {time}} other {{date} at {time}}}"),
    ("notSignedIn", "Sign in to Last.fm in RockWheel"),
    ("signInAgain", "Last.fm asks you to sign in again"),
    ("network", "Couldn’t reach Last.fm: trying again later"),
    ("dailyLimit", "Last.fm’s daily limit is reached: the rest goes tomorrow"),
    ("noApi", "This build can’t send to Last.fm"),
    ("failed", "Sending didn’t work: see RockWheel"),
    ("sendNow", "Send Now"),
    ("open", "Open RockWheel…"),
    ("atLogin", "Start at Login"),
    ("quit", "Quit"),
    ("notifySent", "{n, plural, one {Sent # play to Last.fm} other {Sent # plays to Last.fm}}"),
    ("notifySignIn", "Last.fm asks you to sign in again: open RockWheel"),
    ("notifyAllSent", "No new plays: everything is already sent to Last.fm"),
    ("busy", "RockWheel is busy with the iPod: try again in a minute"),
    ("noIpod", "No RockWheel iPod is connected"),
    ("unreadable", "The iPod’s log couldn’t be read: try again in a moment"),
    ("notAllowed", "macOS doesn’t let RockWheel Last.fm read the iPod: allow it in System Settings › Privacy & Security › Files and Folders › RockWheel Last.fm › Removable Volumes"),
    ("notAllowedOld", "macOS doesn’t let RockWheel Last.fm read the iPod: allow it in System Preferences › Security & Privacy › Privacy › Files and Folders › RockWheel Last.fm › Removable Volumes"),
];

/// Where to allow the helper removable volumes: System Settings' pane on
/// macOS 13 and later, System Preferences' on 11 and 12
pub fn not_allowed_key() -> &'static str {
    if rw_core::report::macos_major().is_some_and(|m| m < 13) {
        "notAllowedOld"
    } else {
        "notAllowed"
    }
}

/// The helper's name, in the notification area's tooltip and as the
/// notifications' title: not translated, like RockWheel's own name
pub const NAME: &str = "RockWheel Last.fm";

pub struct Texts {
    tag: String,
    settings: Settings,
}

/// Which day a time falls on, as the computer's clock and zone see it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Day {
    Today,
    Yesterday,
    Earlier,
}

/// A moment as the helper shows it: its day, and its time and date written
/// the language's way by the system
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct When {
    pub day: Day,
    pub time: String,
    pub date: String,
}

impl Texts {
    pub fn new(settings: &Settings) -> Texts {
        let tag = if settings.language.is_empty() { "en-GB".to_string() } else { settings.language.clone() };
        Texts { tag, settings: settings.clone() }
    }

    /// The language's tag, for the system's time formats
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The message, and the language whose plural rules it takes: English's
    /// for the English fallback
    fn text(&self, key: &str) -> (&str, &str) {
        let english = ENGLISH.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("");
        match self.settings.texts.get(key) {
            Some(t) if !t.is_empty() && message::valid(t) => (t, &self.tag),
            _ => (english, "en-GB"),
        }
    }

    fn raw(&self, key: &str, values: &[(&'static str, Value)]) -> String {
        let v: Values = values.iter().cloned().collect();
        let (text, tag) = self.text(key);
        message::format(text, &v, tag)
    }

    /// Hebrew and Arabic start with a right-to-left mark: the system would
    /// otherwise take the direction from a first Latin word (Last.fm…) or
    /// show the line left to right
    fn directed(&self, s: String) -> String {
        let lang = self.tag.split('-').next().unwrap_or("");
        if matches!(lang, "he" | "ar") && !s.is_empty() {
            format!("\u{200F}{s}")
        } else {
            s
        }
    }

    pub fn get(&self, key: &str) -> String {
        self.directed(self.raw(key, &[]))
    }

    pub fn format(&self, key: &str, values: &[(&'static str, Value)]) -> String {
        self.directed(self.raw(key, values))
    }

    /// "today at 15:40", for use inside another message
    pub fn when(&self, w: &When) -> String {
        let day = match w.day {
            Day::Today => "today",
            Day::Yesterday => "yesterday",
            Day::Earlier => "earlier",
        };
        self.raw("when", &[("day", day.into()), ("time", w.time.clone().into()), ("date", w.date.clone().into())])
    }

    /// The menu's first line: what the helper is doing, where to allow it
    /// the iPod the system refuses it (`denied`), or how the last send went
    pub fn status(&self, sending: bool, denied: bool, last: Option<&LastSend>, when: &dyn Fn(i64) -> When) -> String {
        if sending {
            return self.get("sending");
        }
        if denied {
            return self.get(not_allowed_key());
        }
        let Some(l) = last else { return self.get("waiting") };
        match l.trouble {
            Some(Trouble::NotSignedIn) => return self.get("notSignedIn"),
            Some(Trouble::SignInAgain) => return self.get("signInAgain"),
            Some(Trouble::NoApiAccount) => return self.get("noApi"),
            Some(Trouble::Network) => return self.get("network"),
            Some(Trouble::DailyLimit) => return self.get("dailyLimit"),
            Some(Trouble::Failed) => return self.get("failed"),
            None => {}
        }
        if l.at == 0 {
            return self.get("waiting");
        }
        let w = self.when(&when(l.at));
        if l.nothing_new {
            self.format("allSent", &[("when", w.into())])
        } else if l.accepted > 0 {
            self.format("sent", &[("n", l.accepted.into()), ("when", w.into())])
        } else {
            self.format("nothing", &[("when", w.into())])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: Day) -> impl Fn(i64) -> When {
        move |_| When { day, time: "15:40".into(), date: "14 November".into() }
    }

    #[test]
    fn the_status_line() {
        let en = Texts::new(&Settings::default());
        let today = at(Day::Today);
        assert_eq!(en.status(false, false, None, &today), "Waiting for an iPod");
        assert_eq!(en.status(true, false, None, &today), "Sending plays to Last.fm…");
        let sent = LastSend { at: 1, accepted: 12, ..LastSend::default() };
        assert_eq!(en.status(false, false, Some(&sent), &today), "Sent 12 plays, today at 15:40");
        let one = LastSend { accepted: 1, ..sent.clone() };
        assert_eq!(en.status(false, false, Some(&one), &at(Day::Yesterday)), "Sent 1 play, yesterday at 15:40");
        let none = LastSend { accepted: 0, ..sent.clone() };
        assert_eq!(en.status(false, false, Some(&none), &at(Day::Earlier)), "Nothing new to send, 14 November at 15:40");
        let net = LastSend { trouble: Some(Trouble::Network), ..sent.clone() };
        assert_eq!(en.status(false, false, Some(&net), &today), "Couldn’t reach Last.fm: trying again later");
        let again = LastSend { trouble: Some(Trouble::SignInAgain), ..sent };
        assert_eq!(en.status(false, false, Some(&again), &today), "Last.fm asks you to sign in again");
    }

    #[test]
    fn the_window_s_texts_and_their_fallback() {
        let mut s = Settings { language: "ru".into(), ..Settings::default() };
        s.texts.insert(
            "sent".into(),
            "{n, plural, one {Отправлена # песня, {when}} few {Отправлены # песни, {when}} many {Отправлено # песен, {when}} other {Отправлено # песни, {when}}}".into(),
        );
        s.texts.insert("when".into(), "{day, select, today {сегодня в {time}} yesterday {вчера в {time}} other {{date} в {time}}}".into());
        // broken: English instead
        s.texts.insert("waiting".into(), "{n, plural, one {x}".into());
        let ru = Texts::new(&s);
        let last = LastSend { at: 1, accepted: 22, ..LastSend::default() };
        assert_eq!(ru.status(false, false, Some(&last), &at(Day::Today)), "Отправлены 22 песни, сегодня в 15:40");
        assert_eq!(ru.get("waiting"), "Waiting for an iPod");
        // a missing one: English, with English plurals
        assert_eq!(ru.format("notifySent", &[("n", 21usize.into())]), "Sent 21 plays to Last.fm");
        assert_eq!(ru.tag(), "ru");
    }

    #[test]
    fn right_to_left_texts_start_with_a_mark() {
        let he = Texts::new(&Settings { language: "he".into(), ..Settings::default() });
        assert!(he.get("signInAgain").starts_with('\u{200F}'));
        let l = LastSend { at: 1, accepted: 2, ..LastSend::default() };
        let line = he.status(false, false, Some(&l), &at(Day::Today));
        assert_eq!(line.matches('\u{200F}').count(), 1, "{line:?}");
        let ru = Texts::new(&Settings { language: "ru".into(), ..Settings::default() });
        assert!(!ru.get("signInAgain").starts_with('\u{200F}'));
    }

    /// The English fallback takes English plurals, not the language's
    #[test]
    fn the_fallback_counts_in_english() {
        let mut s = Settings { language: "ru".into(), ..Settings::default() };
        s.texts.insert("notifySent".into(), "{n, plural, one {x}".into());
        assert_eq!(Texts::new(&s).format("notifySent", &[("n", 21usize.into())]), "Sent 21 plays to Last.fm");
    }

    #[test]
    fn every_english_text_parses() {
        for (k, v) in ENGLISH {
            assert!(message::valid(v), "{k}");
        }
    }
}
