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
    at.to_zoned_datetime(zone())
}

/// The time zone set on Windows, and nothing else: jiff alone would take a `TZ` a Unix tool left in the
/// environment before it, and change the clock in spring and autumn for who switched that off.
#[cfg(windows)]
fn zone() -> TimeZone {
    use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation};
    let mut set = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: it writes the struct it is given.
    let summer = unsafe { GetDynamicTimeZoneInformation(&mut set) } == 2; // TIME_ZONE_ID_DAYLIGHT
    let bias = set.Bias + if summer { set.DaylightBias } else { set.StandardBias };
    // Also for a zone of Windows' that jiff doesn't know.
    let fixed = || jiff::tz::Offset::from_seconds(bias * -60).map_or(TimeZone::UTC, TimeZone::fixed);
    if set.DynamicDaylightTimeDisabled { fixed() } else { TimeZone::try_system_with_tz_env(None).unwrap_or_else(|_| fixed()) }
}

/// `TZ`, or the system's own zone when that is empty or nonsense. Asked each time: jiff would keep the
/// answer for five minutes after the zone changed.
#[cfg(not(windows))]
fn zone() -> TimeZone {
    let tz = std::env::var_os("TZ").filter(|t| !t.is_empty());
    TimeZone::try_system_with_tz_env(tz.as_ref().map(|t| t.as_encoded_bytes()))
        .or_else(|_| TimeZone::try_system_with_tz_env(None))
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
}
