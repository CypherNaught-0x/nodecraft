//! A calendar day, for the dates catalog entries carry: when a model stops working and when its
//! price was last checked. Days are compared in UTC; providers name a day, not a time.
use nodecraft_types::{Error, ErrorKind};
use serde::{Deserialize, Deserializer};

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAY_MS: u64 = 86_400_000;

/// A day in the Gregorian calendar, written `YYYY-MM-DD` in catalog files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

fn leap(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

impl Date {
    /// `None` when there is no such day, or it is outside 1970 to 9999.
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let last = match month {
            2 if leap(year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return None,
        };
        ((1970..=9999).contains(&year) && (1..=last).contains(&day)).then_some(Self { year, month, day })
    }

    /// The UTC day `ms` milliseconds after the Unix epoch falls on; 9999-12-31 past that year.
    pub fn from_unix_ms(ms: u64) -> Self {
        let mut days = ms / DAY_MS;
        let mut year = 1970u16;
        loop {
            let length = if leap(year) { 366 } else { 365 };
            if days < length {
                break;
            }
            if year == 9999 {
                return Self { year, month: 12, day: 31 };
            }
            days -= length;
            year += 1;
        }
        let mut month = 1u8;
        while let Some(next) = month.checked_add(1).and_then(|next| Self::new(year, next, 1)) {
            let length = next.days_since_epoch().saturating_sub(Self { year, month, day: 1 }.days_since_epoch());
            if days < length {
                break;
            }
            days -= length;
            month = next.month;
        }
        Self { year, month, day: u8::try_from(days).unwrap_or(30).saturating_add(1) }
    }

    /// Whole days from 1970-01-01.
    pub fn days_since_epoch(self) -> u64 {
        // Counted from 1 March, so a leap day is the last day of its year.
        let (year, month) = if self.month > 2 { (self.year, self.month - 3) } else { (self.year - 1, self.month + 9) };
        let year = u64::from(year);
        let from_march = (153 * u64::from(month) + 2) / 5 + u64::from(self.day) - 1;
        (365 * year + year / 4 - year / 100 + year / 400 + from_march).saturating_sub(719_468)
    }

    /// Days from `earlier` to this day; 0 when `earlier` is later.
    pub fn days_after(self, earlier: Self) -> u64 {
        self.days_since_epoch().saturating_sub(earlier.days_since_epoch())
    }

    /// As catalog files write it: `2027-01-06`.
    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// For a narrow place that needs no year: `6 Jan`.
    pub fn short(self) -> String {
        let month = MONTHS.get(usize::from(self.month).saturating_sub(1)).copied().unwrap_or_default();
        format!("{} {}", self.day, month.get(..3).unwrap_or(month))
    }
}

impl std::str::FromStr for Date {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self, Error> {
        let bad = || Error::new(ErrorKind::InvalidInput, "a date is written as \"YYYY-MM-DD\", e.g. \"2027-01-06\"");
        let mut parts = text.split('-');
        let mut part = |digits: usize| {
            parts.next().filter(|part| part.len() == digits && part.bytes().all(|b| b.is_ascii_digit())).and_then(|part| part.parse::<u16>().ok())
        };
        let (year, month, day) = (part(4), part(2), part(2));
        let (Some(year), Some(month), Some(day), None) = (year, month, day, parts.next()) else { return Err(bad()) };
        let (Ok(month), Ok(day)) = (u8::try_from(month), u8::try_from(day)) else { return Err(bad()) };
        Self::new(year, month, day).ok_or_else(bad)
    }
}

/// As a person reads it: `6 January 2027`.
impl std::fmt::Display for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let month = MONTHS.get(usize::from(self.month).saturating_sub(1)).copied().unwrap_or_default();
        write!(f, "{} {month} {}", self.day, self.year)
    }
}

impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(|error: Error| serde::de::Error::custom(error.message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_parse_strictly_and_read_naturally() {
        let date: Date = "2027-01-06".parse().unwrap();
        assert_eq!(date, Date::new(2027, 1, 6).unwrap());
        assert_eq!((date.to_string(), date.short(), date.iso()), ("6 January 2027".into(), "6 Jan".into(), "2027-01-06".into()));
        assert!("2028-02-29".parse::<Date>().is_ok());
        for bad in
            ["", "2027-1-6", "2027-02-29", "2100-02-29", "2027-13-01", "2027-00-10", "2027-01-00", "1969-12-31", "2027-01-06-01", "2027/01/06", "٢٠٢٧-01-06"]
        {
            assert!(bad.parse::<Date>().is_err(), "{bad}");
        }
    }

    #[test]
    fn every_day_counts_back_to_itself() {
        // Every day from 1970 to past 2100, over leap years and a century that isn't one.
        let mut last = None;
        for days in 0..50_000u64 {
            let date = Date::from_unix_ms(days * DAY_MS + DAY_MS - 1);
            assert_eq!(date.days_since_epoch(), days, "{date}");
            assert_eq!(Date::new(date.year, date.month, date.day), Some(date), "a real day");
            assert!(last < Some(date));
            last = Some(date);
        }
        assert_eq!(Date::from_unix_ms(0).to_string(), "1 January 1970");
        assert_eq!(Date::from_unix_ms(1_799_193_600_000), Date::new(2027, 1, 6).unwrap());
        assert_eq!(Date::from_unix_ms(u64::MAX).to_string(), "31 December 9999");
        let (a, b) = (Date::new(2026, 9, 23).unwrap(), Date::new(2026, 12, 22).unwrap());
        assert_eq!((b.days_after(a), a.days_after(b)), (90, 0));
    }
}
