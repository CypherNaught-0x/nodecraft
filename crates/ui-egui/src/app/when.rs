//! When a file was last written, in the person's own time zone, for questions that compare two
//! versions of their work.
use std::time::{SystemTime, UNIX_EPOCH};

/// `at` as "22 Dec 2026, 14:03". `None` for a time no calendar holds, which a damaged or foreign
/// file system can report.
pub(super) fn date(at: SystemTime) -> Option<String> {
    let since = at.duration_since(UNIX_EPOCH).ok()?;
    let utc = chrono::DateTime::from_timestamp(i64::try_from(since.as_secs()).ok()?, since.subsec_nanos())?;
    Some(utc.with_timezone(&chrono::Local).format("%-d %b %Y, %H:%M").to_string())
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
        assert!(shown.contains(" Jun 2026, ") && shown.len() <= 18, "{shown}");
        assert_eq!(date(UNIX_EPOCH - Duration::from_secs(1)), None);
        if let Some(far) = UNIX_EPOCH.checked_add(Duration::from_secs(1 << 61)) {
            assert_eq!(date(far), None);
        }
    }
}
