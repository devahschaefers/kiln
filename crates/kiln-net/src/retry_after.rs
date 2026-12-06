//! `Retry-After` (RFC 9110 §10.2.3): a number of seconds, or an HTTP-date.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The wait a `Retry-After` value asks for. Accepts delay-seconds (`"120"`)
/// and the three HTTP-date forms (`"Sun, 06 Nov 1994 08:49:37 GMT"`,
/// `"Sunday, 06-Nov-94 08:49:37 GMT"`, `"Sun Nov  6 08:49:37 1994"`). A
/// date in the past is a wait of zero. Anything else is `None`.
pub fn parse(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if let Some(secs) = seconds(value) {
        return Some(Duration::from_secs(secs));
    }
    let at = UNIX_EPOCH + Duration::from_secs(http_date(value)?);
    Some(at.duration_since(now).unwrap_or(Duration::ZERO))
}

/// The delay-seconds form only, as the apps have always read it
pub fn seconds(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()
}

/// Seconds since the Unix epoch for an HTTP-date
fn http_date(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let (day, month, year, time) = match parts.as_slice() {
        // IMF-fixdate: Sun, 06 Nov 1994 08:49:37 GMT
        [wd, d, m, y, t, "GMT"] if wd.ends_with(',') && y.len() == 4 => (num(d)?, month(m)?, num(y)?, *t),
        // RFC 850: Sunday, 06-Nov-94 08:49:37 GMT
        [wd, dmy, t, "GMT"] if wd.ends_with(',') => {
            let mut it = dmy.split('-');
            let (d, m, y) = (it.next()?, it.next()?, it.next()?);
            if it.next().is_some() || y.len() != 2 {
                return None;
            }
            // Two-digit years: RFC 9110 says read 50 years or more ahead as the past
            let y = num(y)?;
            (num(d)?, month(m)?, if y < 70 { 2000 + y } else { 1900 + y }, *t)
        }
        // asctime: Sun Nov  6 08:49:37 1994
        [_, m, d, t, y] if y.len() == 4 => (num(d)?, month(m)?, num(y)?, *t),
        _ => return None,
    };
    let mut hms = time.split(':');
    let (h, mi, sec) = (num(hms.next()?)?, num(hms.next()?)?, num(hms.next()?)?);
    if hms.next().is_some() || !(1..=31).contains(&day) || h > 23 || mi > 59 || sec > 60 || year < 1970 {
        return None;
    }
    let days = days_from_civil(year as i64, month as i64, day as i64);
    u64::try_from(days * 86_400 + (h * 3600 + mi * 60 + sec) as i64).ok()
}

fn num(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn month(s: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    MONTHS.iter().position(|m| *m == s).map(|i| i as u64 + 1)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm)
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn seconds_form() {
        assert_eq!(parse("120", at(0)), Some(Duration::from_secs(120)));
        assert_eq!(parse(" 0 ", at(0)), Some(Duration::ZERO));
        assert_eq!(parse("-1", at(0)), None);
        assert_eq!(parse("1.5", at(0)), None);
        assert_eq!(parse("", at(0)), None);
        assert_eq!(seconds(" 7"), Some(7));
        assert_eq!(seconds("Sun, 06 Nov 1994 08:49:37 GMT"), None);
    }

    #[test]
    fn all_three_date_forms() {
        // 1994-11-06T08:49:37Z
        let t = 784_111_777;
        for s in ["Sun, 06 Nov 1994 08:49:37 GMT", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun Nov  6 08:49:37 1994"] {
            assert_eq!(parse(s, at(t - 90)), Some(Duration::from_secs(90)), "{s}");
            assert_eq!(parse(s, at(t + 5)), Some(Duration::ZERO), "{s}: a past date is no wait");
        }
        assert_eq!(parse("Wed, 21 Oct 2015 07:28:00 GMT", at(1_445_412_480 - 1)), Some(Duration::from_secs(1)));
        assert_eq!(parse("Thu, 29 Feb 2024 00:00:00 GMT", at(1_709_164_800)), Some(Duration::ZERO));
    }

    #[test]
    fn junk_is_none() {
        for s in ["soon", "Sun, 06 Nov 1994 08:49:37 PST", "Sun, 06 Foo 1994 08:49:37 GMT", "Sun, 32 Nov 1994 08:49:37 GMT", "Sun, 06 Nov 1994 25:00:00 GMT", "Sun, 06 Nov 1994 08:49 GMT"] {
            assert_eq!(parse(s, at(0)), None, "{s}");
        }
    }
}
