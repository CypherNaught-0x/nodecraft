//! When a file was last written, in the person's own time zone, for questions that compare two
//! versions of their work.
use std::time::{SystemTime, UNIX_EPOCH};

/// `at` in local time as "22 Dec 2026, 14:03", or in UTC and saying so where the system doesn't
/// tell its zone. `None` for a time no calendar holds, which a damaged or foreign
/// file system can report.
pub(super) fn date(at: SystemTime) -> Option<String> {
    local(at, "%-d %b %Y, %H:%M")
}

/// [`date`] with the seconds, to tell two in the same minute apart.
pub(super) fn date_to_the_second(at: SystemTime) -> Option<String> {
    local(at, "%-d %b %Y, %H:%M:%S")
}

fn local(at: SystemTime, format: &str) -> Option<String> {
    if at < UNIX_EPOCH {
        return None;
    }
    let at = jiff::Timestamp::try_from(at).ok()?;
    let (zone, utc) = match jiff::tz::TimeZone::try_system() {
        Ok(zone) => (zone, ""),
        Err(_) => (jiff::tz::TimeZone::UTC, " UTC"),
    };
    Some(jiff::fmt::strtime::format(format, &at.to_zoned_datetime(zone)).ok()? + utc)
}

/// When the file at `path` was last written, if it is there and says.
pub(super) fn written(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_date_is_short_and_hostile_times_have_none() {
        // The zone moves the day by at most one.
        let shown = date(UNIX_EPOCH + Duration::from_secs(1_782_000_000)).unwrap();
        assert!(shown.contains(" Jun 2026, ") && shown.len() <= 22, "{shown}");
        let exact = date_to_the_second(UNIX_EPOCH + Duration::from_secs(1_782_000_007)).unwrap();
        assert!(exact.starts_with(shown.trim_end_matches(" UTC")) && exact.contains(":07"), "{exact}");
        assert_eq!(date(UNIX_EPOCH - Duration::from_secs(1)), None);
        if let Some(far) = UNIX_EPOCH.checked_add(Duration::from_secs(1 << 61)) {
            assert_eq!(date(far), None);
        }
    }
}
