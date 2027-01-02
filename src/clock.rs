//! Dates and times as this computer's clock shows them, in the formats xtermium writes them.

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// In names of files that are saved once a day, and a log path's `{date}`.
pub const DAY: &str = "%Y-%m-%d";
/// A log path's `{time}`: no colons, which a file's name can't have on Windows.
pub const TIME: &str = "%H-%M-%S";
/// The start of a log's, a screenshot's or a saved output's name.
pub const FILE: &str = "%Y-%m-%d %H-%M-%S";
/// In the name of the troubleshooting bundle, which has no spaces.
pub const BUNDLE: &str = "%Y-%m-%d_%H-%M-%S";
/// A log's first line.
pub const LOG: &str = "%Y-%m-%d %H:%M:%S (UTC%:z)";
/// When a certificate starts or ends.
pub const MINUTE: &str = "%Y-%m-%d %H:%M";
/// The line between two connections of a terminal.
pub const CLOCK: &str = "%H:%M:%S";
/// RFC 3339 with the offset, also at UTC (+00:00): an exported ring log.
pub const ISO: &str = "%Y-%m-%dT%H:%M:%S%:z";

pub fn now() -> ZonedDateTime {
    local(Timestamp::now())
}

pub fn local(at: Timestamp) -> ZonedDateTime {
    at.to_zoned_datetime(zone(at))
}

/// What Windows' own clock is ahead of UTC at that moment. Not jiff's zone of the same name: its rules are as
/// old as this build, while Windows Update brings a country's new ones, and it would take a `TZ` a Unix tool left
/// in the environment, and change the clock in spring and autumn for who switched that off.
#[cfg(windows)]
fn zone(at: Timestamp) -> TimeZone {
    let mut set = Default::default();
    // SAFETY: it writes the struct it is given.
    unsafe { windows::Win32::System::Time::GetDynamicTimeZoneInformation(&mut set) };
    TimeZone::fixed(offset(&set, at))
}

#[cfg(windows)]
fn offset(set: &windows::Win32::System::Time::DYNAMIC_TIME_ZONE_INFORMATION, at: Timestamp) -> jiff::tz::Offset {
    use jiff::tz::Offset;
    use windows::Win32::{Foundation::SYSTEMTIME, System::Time::*};
    let d = Offset::UTC.to_datetime(at);
    let utc = SYSTEMTIME {
        wYear: d.year() as u16,
        wMonth: d.month() as u16,
        wDay: d.day() as u16,
        wHour: d.hour() as u16,
        wMinute: d.minute() as u16,
        wSecond: d.second() as u16,
        ..Default::default()
    };
    let mut rules = TIME_ZONE_INFORMATION { Bias: set.Bias, StandardBias: set.StandardBias, ..Default::default() };
    if !set.DynamicDaylightTimeDisabled {
        (rules.StandardDate, rules.DaylightDate, rules.DaylightBias) = (set.StandardDate, set.DaylightDate, set.DaylightBias);
    }
    let mut own = SYSTEMTIME::default();
    // The first knows the rules of each year, but not that summer time is switched off, nor a zone without a name.
    // SAFETY: both read the first two structs and write the third.
    let known = !set.DynamicDaylightTimeDisabled && unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(set), &utc, &mut own) }.is_ok();
    (known || unsafe { SystemTimeToTzSpecificLocalTime(Some(&rules), &utc, &mut own) }.is_ok())
        .then(|| {
            let day = jiff::civil::Date::new(own.wYear as i16, own.wMonth as i8, own.wDay as i8).ok()?;
            let own = day.at(own.wHour as i8, own.wMinute as i8, own.wSecond as i8, 0);
            Offset::UTC.to_timestamp(own).ok()
        })
        .flatten()
        .and_then(|own| Offset::from_seconds((own.as_second() - at.as_second()) as i32).ok())
        // Before 1601 Windows has no dates.
        .or_else(|| Offset::from_seconds(set.Bias * -60).ok())
        .unwrap_or(Offset::UTC)
}

/// `TZ` (UTC when empty, as for `date`), or the system's own zone when that is nonsense. Asked each time: jiff
/// would keep the answer for five minutes after the zone changed.
#[cfg(not(windows))]
fn zone(_: Timestamp) -> TimeZone {
    zone_for(std::env::var_os("TZ").as_deref())
}

#[cfg(not(windows))]
fn zone_for(tz: Option<&std::ffi::OsStr>) -> TimeZone {
    TimeZone::try_system_with_tz_env(tz.map(|t| t.as_encoded_bytes()))
        .or_else(|_| TimeZone::try_system_with_tz_env(None))
        // A slim Linux without /etc/localtime may still name its zone here.
        .or_else(|_| TimeZone::get(std::fs::read_to_string("/etc/timezone").unwrap_or_default().trim()))
        .unwrap_or(TimeZone::UTC)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// File names, logs and exports people keep and sort by: these don't change.
    #[test]
    fn formats_stay_as_they_are() {
        let at = |secs: i64, tz: &str| Timestamp::from_second(secs).unwrap().in_tz(tz).unwrap();
        let winter = at(1_767_323_045, "Europe/Athens");
        for (format, text) in [
            (DAY, "2026-01-02"),
            (TIME, "05-04-05"),
            (FILE, "2026-01-02 05-04-05"),
            (BUNDLE, "2026-01-02_05-04-05"),
            (LOG, "2026-01-02 05:04:05 (UTC+02:00)"),
            (MINUTE, "2026-01-02 05:04"),
            (CLOCK, "05:04:05"),
            (ISO, "2026-01-02T05:04:05+02:00"),
        ] {
            assert_eq!(winter.strftime(format).to_string(), text, "{format}");
        }
        // In summer, west of Greenwich by half an hour more, and at UTC.
        assert_eq!(at(1_785_000_000, "Europe/Athens").strftime(LOG).to_string(), "2026-07-25 20:20:00 (UTC+03:00)");
        assert_eq!(at(1_767_323_045, "America/St_Johns").strftime(ISO).to_string(), "2026-01-01T23:34:05-03:30");
        assert_eq!(at(1_767_323_045, "UTC").strftime(ISO).to_string(), "2026-01-02T03:04:05+00:00");
    }

    /// The zone is the system's: a clock that fell back to UTC would be an hour or more off.
    #[cfg(windows)]
    #[test]
    fn the_clock_is_windows_own() {
        // SAFETY: it takes nothing and returns a struct.
        let own = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let ours = now();
        let minutes = |d: i32, h: i32, m: i32| (d * 24 + h) * 60 + m;
        let apart = minutes(ours.day().into(), ours.hour().into(), ours.minute().into()) - minutes(own.wDay.into(), own.wHour.into(), own.wMinute.into());
        assert!((0..=1).contains(&apart) || ours.day() == 1, "{ours} {own:?}");
    }

    /// The rules are the ones Windows has: here those of a country that gave summer time up after this build.
    #[cfg(windows)]
    #[test]
    fn summer_time_follows_windows_rules() {
        use windows::Win32::{Foundation::SYSTEMTIME, System::Time::DYNAMIC_TIME_ZONE_INFORMATION};
        let hours = |set: &DYNAMIC_TIME_ZONE_INFORMATION| [1_767_323_045, 1_785_000_000].map(|t| offset(set, Timestamp::from_second(t).unwrap()).seconds() / 3600);
        // The last Sunday of October and of March, as in Athens.
        let mut set = DYNAMIC_TIME_ZONE_INFORMATION {
            Bias: -120,
            StandardDate: SYSTEMTIME { wMonth: 10, wDay: 5, wHour: 4, ..Default::default() },
            DaylightDate: SYSTEMTIME { wMonth: 3, wDay: 5, wHour: 3, ..Default::default() },
            DaylightBias: -60,
            ..Default::default()
        };
        assert_eq!(hours(&set), [2, 3]);
        let name = "GTB Standard Time".encode_utf16().collect::<Vec<_>>();
        set.TimeZoneKeyName[..name.len()].copy_from_slice(&name);
        assert_eq!(hours(&set), [2, 3]);
        // Switched off in Windows' settings.
        set.DynamicDaylightTimeDisabled = true;
        assert_eq!(hours(&set), [2, 2]);
        set.DynamicDaylightTimeDisabled = false;
        set.TimeZoneKeyName = [0; 128];
        (set.StandardDate, set.DaylightDate) = Default::default();
        assert_eq!(hours(&set), [2, 2]);
        // A date Windows can't work out.
        assert_eq!(offset(&set, Timestamp::MIN).seconds(), 7200);
    }

    /// As `date` has it, and chrono had.
    #[cfg(not(windows))]
    #[test]
    fn the_zone_is_tz_or_the_systems() {
        let zone = |tz: &str| zone_for(Some(tz.as_ref()));
        assert_eq!(zone(""), TimeZone::UTC);
        assert_eq!(zone("Asia/Tokyo").iana_name(), Some("Asia/Tokyo"));
        assert_eq!(zone("No/Such"), zone_for(None));
        // Only a system without the usual file (a container with it deleted) gets to the other one.
        if let (false, Ok(name)) = (std::path::Path::new("/etc/localtime").exists(), std::fs::read_to_string("/etc/timezone")) {
            assert_eq!(zone_for(None).iana_name(), Some(name.trim()));
        }
    }
}
