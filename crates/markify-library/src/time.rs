//! Timestamps. Everything in the store is milliseconds since the Unix epoch
//! (UTC). Spotify sends ISO 8601 strings (`2024-03-01T12:34:56Z`, and
//! `2024-03-01T12:34:56.789Z` for plays); this parses them without a date crate.

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch, UTC
pub type Millis = i64;

pub fn now_ms() -> Millis {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Parses `YYYY-MM-DD`, `YYYY-MM-DDTHH:MM:SS`, optional fraction, and `Z` or
/// `±HH:MM`. A bare date is midnight UTC. Returns `None` for anything else.
pub fn parse_timestamp(s: &str) -> Option<Millis> {
    let s = s.trim();
    let b = s.as_bytes();
    let num = |from: usize, to: usize| -> Option<i64> {
        let part = s.get(from..to)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, mo, d) * 86_400;
    let mut millis = 0i64;
    if b.len() > 10 {
        if b[10] != b'T' && b[10] != b' ' {
            return None;
        }
        if b.len() < 19 || b[13] != b':' || b[16] != b':' {
            return None;
        }
        let (h, mi, se) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
        if h > 23 || mi > 59 || se > 60 {
            return None;
        }
        secs += h * 3600 + mi * 60 + se;
        let mut i = 19;
        if b.get(i) == Some(&b'.') {
            i += 1;
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let frac = &s[start..i];
            if frac.is_empty() {
                return None;
            }
            let mut ms = 0i64;
            for (k, c) in frac.bytes().take(3).enumerate() {
                ms += (c - b'0') as i64 * [100, 10, 1][k];
            }
            millis = ms;
        }
        match b.get(i) {
            None => {}
            Some(b'Z') | Some(b'z') if i + 1 == b.len() => {}
            Some(&sign @ (b'+' | b'-')) if b.len() == i + 6 && b[i + 3] == b':' => {
                let off = num(i + 1, i + 3)? * 3600 + num(i + 4, i + 6)? * 60;
                secs -= if sign == b'+' { off } else { -off };
            }
            _ => return None,
        }
    }
    Some(secs * 1000 + millis)
}

/// `2024-03-01T12:34:56Z`, with `.789` when there are milliseconds
pub fn format_timestamp(ms: Millis) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    let (h, mi, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
    if millis == 0 {
        format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
    } else {
        format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}Z")
    }
}

/// The year of a Spotify `release_date` (`1997`, `1997-05`, `1997-05-21`)
pub fn release_year(release_date: &str) -> Option<u16> {
    release_date.get(0..4)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spotify_timestamps() {
        assert_eq!(parse_timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_timestamp("2024-03-01T12:34:56Z"),
            Some(1_709_296_496_000)
        );
        assert_eq!(
            parse_timestamp("2024-03-01T12:34:56.789Z"),
            Some(1_709_296_496_789)
        );
        assert_eq!(
            parse_timestamp("2024-03-01T12:34:56.7Z"),
            Some(1_709_296_496_700)
        );
        assert_eq!(
            parse_timestamp("2024-03-01T14:34:56+02:00"),
            Some(1_709_296_496_000)
        );
        assert_eq!(parse_timestamp("2024-03-01"), Some(1_709_251_200_000));
        assert_eq!(parse_timestamp("1969-12-31T23:59:59Z"), Some(-1000));
        assert_eq!(parse_timestamp(""), None);
        assert_eq!(parse_timestamp("yesterday"), None);
        assert_eq!(parse_timestamp("2024-13-01T00:00:00Z"), None);
        assert_eq!(parse_timestamp("2024-03-01T12:34:56Zjunk"), None);
    }

    #[test]
    fn round_trips() {
        for ms in [
            0,
            1_709_296_496_000,
            1_709_296_496_789,
            951_782_400_000,
            4_102_444_800_000,
        ] {
            assert_eq!(
                parse_timestamp(&format_timestamp(ms)),
                Some(ms),
                "{}",
                format_timestamp(ms)
            );
        }
        assert_eq!(format_timestamp(951_782_400_000), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn years() {
        assert_eq!(release_year("1997"), Some(1997));
        assert_eq!(release_year("1997-05-21"), Some(1997));
        assert_eq!(release_year("0000"), Some(0));
        assert_eq!(release_year(""), None);
    }
}
