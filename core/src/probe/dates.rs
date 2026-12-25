//! Dates as cameras write them, to milliseconds since 1970.

/// Milliseconds since 1970 of a date and time, or `None` when no calendar has it.
pub fn civil_ms(date: [i64; 3], time: [i64; 3]) -> Option<i64> {
    let ([year, month, day], [hour, minute, second]) = (date, time);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    // Cameras with no clock set write year 0 or 1.
    if !(1800..=9999).contains(&year)
        || !(1..=days_in_month).contains(&day)
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    // Days since 1970, counting years from March so that a leap day comes last.
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year / 4 - year / 100 + year / 400 + day_of_year - 719_468;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

/// Milliseconds since 1970, unless they are 0 (an unset clock) or past the year 9999.
pub fn unix_ms(ms: i64) -> Option<i64> {
    (1..253_402_300_800_000).contains(&ms).then_some(ms)
}

/// `2019:05:01 12:34:56`, and the variants with other separators.
pub fn exif_ms(text: &str) -> Option<i64> {
    let (date, time, _) = split(text)?;
    civil_ms(date, time)
}

/// EXIF's fraction of a second (`5` is half a second) in milliseconds.
pub fn fraction_ms(text: &str) -> i64 {
    let digits = text
        .trim()
        .bytes()
        .take_while(u8::is_ascii_digit)
        .chain(*b"000");
    digits
        .take(3)
        .fold(0, |ms, digit| ms * 10 + i64::from(digit - b'0'))
}

/// `2019-05-01T12:34:56+0200` (offset optional, `Z` for none), in UTC.
pub fn iso_ms(text: &str) -> Option<i64> {
    let (date, time, rest) = split(text)?;
    let ms = civil_ms(date, time)?;
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let sign = match rest.as_bytes().first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return Some(ms),
    };
    let digits: Vec<i64> = rest
        .bytes()
        .filter(u8::is_ascii_digit)
        .take(4)
        .map(|digit| i64::from(digit - b'0'))
        .collect();
    let [h1, h2, minutes @ ..] = digits.as_slice() else {
        return Some(ms);
    };
    let minutes = minutes.iter().fold(0, |all, digit| all * 10 + digit);
    Some(ms - sign * ((h1 * 10 + h2) * 60 + minutes) * 60_000)
}

/// `Mon Mar  3 10:12:45 2008`, as cameras write it into AVI files.
pub fn asctime_ms(text: &str) -> Option<i64> {
    const MONTHS: &str = "janfebmaraprmayjunjulaugsepoctnovdec";
    let words: Vec<&str> = text.split_whitespace().collect();
    let [_, month, day, time, year] = words.as_slice() else {
        return None;
    };
    let month = MONTHS.find(&month.get(..3)?.to_ascii_lowercase())?;
    if month % 3 != 0 {
        return None;
    }
    let time: Vec<i64> = time.split(':').map_while(|n| n.parse().ok()).collect();
    civil_ms(
        [year.parse().ok()?, month as i64 / 3 + 1, day.parse().ok()?],
        time.try_into().ok()?,
    )
}

/// The first six numbers in `text`, and what follows them.
fn split(text: &str) -> Option<([i64; 3], [i64; 3], &str)> {
    let mut numbers = [0; 6];
    let mut rest = text;
    for number in &mut numbers {
        rest = rest.trim_start_matches(|c: char| !c.is_ascii_digit());
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        *number = rest[..end].parse().ok()?;
        rest = &rest[end..];
    }
    let [year, month, day, hour, minute, second] = numbers;
    Some(([year, month, day], [hour, minute, second], rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_match_the_calendar() {
        assert_eq!(civil_ms([1970, 1, 1], [0, 0, 0]), Some(0));
        assert_eq!(civil_ms([2000, 2, 29], [23, 59, 59]), Some(951_868_799_000));
        assert_eq!(civil_ms([1969, 12, 31], [23, 59, 59]), Some(-1000));
        assert_eq!(civil_ms([2100, 2, 29], [0, 0, 0]), None);
        assert_eq!(civil_ms([2019, 13, 1], [0, 0, 0]), None);
        assert_eq!(civil_ms([0, 0, 0], [0, 0, 0]), None);
    }

    #[test]
    fn exif_dates_are_read_leniently() {
        let expected = civil_ms([2019, 5, 1], [9, 4, 6]);
        assert!(expected.is_some());
        assert_eq!(exif_ms("2019:05:01 09:04:06"), expected);
        assert_eq!(exif_ms("2019-05-01T09:04:06"), expected);
        assert_eq!(exif_ms("2019: 5: 1  9: 4: 6"), expected);
        assert_eq!(exif_ms("0000:00:00 00:00:00"), None);
        assert_eq!(exif_ms("    :  :     :  :  "), None);
        assert_eq!(exif_ms("99999999999999999999:05:01 09:04:06"), None);
    }

    #[test]
    fn fractions_count_as_decimals() {
        assert_eq!(fraction_ms("5"), 500);
        assert_eq!(fraction_ms("05"), 50);
        assert_eq!(fraction_ms("123456"), 123);
        assert_eq!(fraction_ms(""), 0);
        assert_eq!(fraction_ms("  "), 0);
    }

    #[test]
    fn iso_dates_are_brought_to_utc() {
        let utc = civil_ms([2019, 5, 1], [10, 34, 56]);
        for text in [
            "2019-05-01T10:34:56Z",
            "2019-05-01T10:34:56",
            "2019-05-01T12:34:56+0200",
            "2019-05-01T12:34:56.250+02:00",
            "2019-05-01T05:04:56-0530",
        ] {
            assert_eq!(iso_ms(text), utc, "{text}");
        }
    }

    #[test]
    fn asctime_dates_are_read() {
        let expected = civil_ms([2008, 3, 3], [10, 12, 45]);
        assert_eq!(asctime_ms("Mon Mar 03 10:12:45 2008"), expected);
        assert_eq!(asctime_ms("MON MAR  3 10:12:45 2008\n"), expected);
        assert_eq!(asctime_ms("Mon arm 03 10:12:45 2008"), None);
        assert_eq!(asctime_ms("2008-03-03 10:12:45"), None);
    }
}
