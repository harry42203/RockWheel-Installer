//! Start times to UTC.
//!
//! RockWheel writes `#TZ/UNKNOWN`: the iPod's clock holds local time and has no
//! zone, so a start time is a local date and time written as if it were UTC.
//! It becomes UTC with the computer's zone and that zone's offset *on the
//! play's own date* (summer or winter time then, not now), from the zone
//! database: the system's on a Mac (/usr/share/zoneinfo), on Windows the
//! system zone's IANA name with jiff's bundled database.
//!
//! A local time that happens twice (the hour the clocks go back) is read as
//! the first one; one that doesn't exist (the hour the clocks go forward) is
//! moved forward by the gap. This is the "compatible" rule of RFC 5545 and
//! JavaScript's Temporal.

use crate::log::TzMode;
use jiff::tz::TimeZone;
use jiff::Timestamp;

/// Last.fm takes plays up to about 14 days old (not documented; widely
/// observed). Older ones are counted and reported, not sent.
pub const MAX_AGE_SECS: i64 = 14 * 86_400;
/// A start this far past the computer's clock means the iPod's clock is
/// ahead: the play waits in the log until its time has passed.
pub const FUTURE_SLACK_SECS: i64 = 10 * 60;
/// Beyond this the iPod's clock is plainly wrong: the plays still wait (none is
/// dropped), and the report says to check the clock.
pub const FUTURE_CAP_SECS: i64 = 86_400;

/// The computer's zone. Without it `#TZ/UNKNOWN` plays can't be converted:
/// they wait in the log rather than go out at a guessed time.
pub fn system_zone() -> Result<TimeZone, String> {
    TimeZone::try_system().map_err(|e| format!("the computer's time zone is unknown ({e})"))
}

/// The zone's name for reports, e.g. `Europe/Berlin`
pub fn zone_name(tz: &TimeZone) -> String {
    tz.iana_name().map(str::to_string).unwrap_or_else(|| "(unnamed zone)".to_string())
}

/// A log's start time in seconds since 1970, UTC
pub fn to_utc(timestamp: i64, mode: TzMode, zone: &TimeZone) -> Result<i64, String> {
    match mode {
        TzMode::Utc => Ok(timestamp),
        TzMode::Unknown => {
            let as_if_utc = Timestamp::from_second(timestamp).map_err(|e| e.to_string())?;
            let local = TimeZone::UTC.to_datetime(as_if_utc);
            let ts = zone.to_ambiguous_timestamp(local).compatible().map_err(|e| e.to_string())?;
            Ok(ts.as_second())
        }
    }
}

pub fn now() -> i64 {
    Timestamp::now().as_second()
}

/// `2026-11-15 11:17:29 UTC`, for reports
pub fn format_utc(secs: i64) -> String {
    match Timestamp::from_second(secs) {
        Ok(ts) => ts.strftime("%Y-%m-%d %H:%M:%S UTC").to_string(),
        Err(_) => format!("{secs}"),
    }
}

/// `20261115T111729Z`, for file names
pub fn file_stamp(secs: i64) -> String {
    match Timestamp::from_second(secs) {
        Ok(ts) => ts.strftime("%Y%m%dT%H%M%SZ").to_string(),
        Err(_) => format!("{secs}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    /// Seconds since 1970 of a wall-clock reading, as the iPod writes it
    fn wall(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> i64 {
        date(y, mo, d).at(h, mi, 0, 0).to_zoned(TimeZone::UTC).unwrap().timestamp().as_second()
    }

    #[test]
    fn utc_logs_are_taken_as_they_are() {
        let ny = TimeZone::get("America/New_York").unwrap();
        assert_eq!(to_utc(1794741049, TzMode::Utc, &ny).unwrap(), 1794741049);
    }

    #[test]
    fn summer_and_winter_offsets_by_the_plays_own_date() {
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        // 2026-03-29 02:00 CET → 03:00 CEST. 01:30 is still winter time (+1)
        assert_eq!(
            to_utc(wall(2026, 3, 29, 1, 30), TzMode::Unknown, &berlin).unwrap(),
            wall(2026, 3, 29, 0, 30)
        );
        // 03:30 the same night is summer time (+2)
        assert_eq!(
            to_utc(wall(2026, 3, 29, 3, 30), TzMode::Unknown, &berlin).unwrap(),
            wall(2026, 3, 29, 1, 30)
        );
        // 02:30 doesn't exist that night: moved forward by the gap, 03:30 CEST
        assert_eq!(
            to_utc(wall(2026, 3, 29, 2, 30), TzMode::Unknown, &berlin).unwrap(),
            wall(2026, 3, 29, 1, 30)
        );
        // 2026-10-25 03:00 CEST → 02:00 CET: 02:30 happens twice; the first (+2)
        assert_eq!(
            to_utc(wall(2026, 10, 25, 2, 30), TzMode::Unknown, &berlin).unwrap(),
            wall(2026, 10, 25, 0, 30)
        );
        // A week later it's winter time (+1)
        assert_eq!(
            to_utc(wall(2026, 11, 1, 2, 30), TzMode::Unknown, &berlin).unwrap(),
            wall(2026, 11, 1, 1, 30)
        );
    }

    #[test]
    fn historical_rules_not_todays() {
        // The US moved the start of summer time in 2007. On 2006-03-20 New York
        // was on winter time (-5); under today's rules the same date would
        // be summer time (-4).
        let ny = TimeZone::get("America/New_York").unwrap();
        assert_eq!(
            to_utc(wall(2006, 3, 20, 12, 0), TzMode::Unknown, &ny).unwrap(),
            wall(2006, 3, 20, 17, 0)
        );
        assert_eq!(
            to_utc(wall(2026, 3, 20, 12, 0), TzMode::Unknown, &ny).unwrap(),
            wall(2026, 3, 20, 16, 0)
        );
        // Moscow: +4 all year in 2012, +3 since October 2014
        let msk = TimeZone::get("Europe/Moscow").unwrap();
        assert_eq!(
            to_utc(wall(2012, 7, 1, 12, 0), TzMode::Unknown, &msk).unwrap(),
            wall(2012, 7, 1, 8, 0)
        );
        assert_eq!(
            to_utc(wall(2026, 7, 1, 12, 0), TzMode::Unknown, &msk).unwrap(),
            wall(2026, 7, 1, 9, 0)
        );
    }

    #[test]
    fn a_posix_zone_without_the_database() {
        // The same rule written out, for a computer without a zone database
        let tz = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(
            to_utc(wall(2026, 7, 1, 12, 0), TzMode::Unknown, &tz).unwrap(),
            wall(2026, 7, 1, 10, 0)
        );
    }

    #[test]
    fn formats_utc() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(file_stamp(1794741049), "20261115T111049Z");
    }
}
