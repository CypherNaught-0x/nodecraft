//! The person's own calendar: which day a charge was made on, and when a day begins. The system's
//! time zone on the desktop, the page's in the browser, and UTC where neither says.

const DAY_MS: i64 = 86_400_000;
/// No zone is further from UTC, so a day begins within this of where it does there.
const FURTHEST_MS: i64 = 15 * 3_600_000;

#[derive(Clone, Debug)]
pub struct Calendar {
    #[cfg(not(target_arch = "wasm32"))]
    zone: jiff::tz::TimeZone,
}

impl Calendar {
    pub fn here() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            zone: jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC),
        }
    }

    #[cfg(test)]
    pub(crate) fn of(zone: jiff::tz::TimeZone) -> Self {
        Self { zone }
    }

    /// How far the clock on the wall is ahead of UTC at `at_ms`, summer time included.
    #[cfg(not(target_arch = "wasm32"))]
    fn ahead_ms(&self, at_ms: i64) -> i64 {
        jiff::Timestamp::from_millisecond(at_ms).map_or(0, |at| i64::from(self.zone.to_offset(at).seconds()).saturating_mul(1_000))
    }
    #[cfg(target_arch = "wasm32")]
    fn ahead_ms(&self, at_ms: i64) -> i64 {
        let minutes = js_sys::Date::new(&js_sys::wasm_bindgen::JsValue::from_f64(at_ms as f64)).get_timezone_offset();
        if minutes.is_finite() { -(minutes as i64).saturating_mul(60_000) } else { 0 }
    }

    pub fn today(&self) -> i64 {
        #[cfg(not(target_arch = "wasm32"))]
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX));
        #[cfg(target_arch = "wasm32")]
        let now = js_sys::Date::now().max(0.0) as u64;
        self.day_of(now)
    }

    /// The day `at_ms` falls on, counted from 1970-01-01.
    pub fn day_of(&self, at_ms: u64) -> i64 {
        let at = i64::try_from(at_ms).unwrap_or(i64::MAX);
        at.saturating_add(self.ahead_ms(at)).div_euclid(DAY_MS)
    }

    /// The first moment of `day`: a day of a change to summer time isn't 24 hours long.
    pub fn start_of(&self, day: i64) -> u64 {
        let middle = day.saturating_mul(DAY_MS);
        let time = |ms: i64| u64::try_from(ms).unwrap_or(0);
        let (mut before, mut from) = (middle.saturating_sub(FURTHEST_MS), middle.saturating_add(FURTHEST_MS));
        while from.saturating_sub(before) > 1 {
            let half = before.saturating_add(from.saturating_sub(before) / 2);
            if self.day_of(time(half)) >= day { from = half } else { before = half }
        }
        time(from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_begins_at_local_midnight_whatever_the_clocks_do() {
        let utc = Calendar::of(jiff::tz::TimeZone::UTC);
        assert_eq!((utc.day_of(0), utc.day_of(86_399_999), utc.day_of(86_400_000)), (0, 0, 1));
        assert_eq!(utc.start_of(20_000), 20_000 * 86_400_000);
        let east = Calendar::of(jiff::tz::TimeZone::fixed(jiff::tz::offset(14)));
        assert_eq!(east.start_of(20_000), 20_000 * 86_400_000 - 14 * 3_600_000);
        // Central Europe, by its rule: 2026-03-29 has 23 hours, 2026-10-25 has 25.
        let berlin = Calendar::of(jiff::tz::TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap());
        for (day, hours) in [(20_541, 23), (20_751, 25), (20_600, 24)] {
            let (start, next) = (berlin.start_of(day), berlin.start_of(day + 1));
            assert_eq!(next - start, hours * 3_600_000, "{day}");
            assert_eq!((berlin.day_of(start), berlin.day_of(start - 1), berlin.day_of(next - 1)), (day, day - 1, day));
        }
        assert_eq!(utc.start_of(-5), 0, "nothing was charged before 1970");
        let _ = (utc.day_of(u64::MAX), utc.start_of(i64::MAX), utc.start_of(i64::MIN));
    }
}
