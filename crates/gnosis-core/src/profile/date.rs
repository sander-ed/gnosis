//! Gregorian dates and RFC 3339 timestamps, compared at UTC midnight.

fn months(year: u32) -> [u32; 12] {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let feb = if leap { 29 } else { 28 };
    [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
}

fn year_start(year: u32) -> u32 {
    year * 365 + year.div_ceil(4) - year.div_ceil(100) + year.div_ceil(400)
}

/// Format the UTC day supplied by the host, without consulting a clock.
pub fn utc_date(days_since_epoch: u32) -> String {
    // The Gregorian calendar repeats every 400 years.
    let cycles = days_since_epoch / 146_097;
    let ordinal = year_start(1970) + days_since_epoch % 146_097;
    let mut year = 1970;
    while year_start(year + 1) <= ordinal {
        year += 1;
    }
    let mut day = ordinal - year_start(year);
    for (i, length) in months(year).into_iter().enumerate() {
        if day < length {
            return format!("{:04}-{:02}-{:02}", year + 400 * cycles, i + 1, day + 1);
        }
        day -= length;
    }
    unreachable!()
}

fn number(s: &str, width: usize) -> Option<u32> {
    if s.len() != width || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn day(s: &str) -> Option<i64> {
    let (year, rest) = s.split_once('-')?;
    let (month, date) = rest.split_once('-')?;
    let year = number(year, 4)?;
    let month = number(month, 2)?.checked_sub(1)? as usize;
    let date = number(date, 2)?;
    let lengths = months(year);
    (1..=*lengths.get(month)?)
        .contains(&date)
        .then(|| i64::from(year_start(year) + lengths[..month].iter().sum::<u32>() + date))
}

fn hours_minutes(s: &str) -> Option<i64> {
    let (hours, minutes) = s.split_once(':')?;
    let (h, m) = (number(hours, 2)?, number(minutes, 2)?);
    (h < 24 && m < 60).then_some(i64::from(h * 3600 + m * 60))
}

pub(super) fn due(value: &str, today: &str) -> Option<bool> {
    let (date, time) = value.split_at_checked(10)?;
    let delta = (day(date)? - day(today)?) * 86_400;
    if time.is_empty() {
        return Some(delta <= 0);
    }
    let time = time.strip_prefix(['T', 't'])?;
    let (clock, zone) = time.split_at_checked(time.find(['Z', 'z', '+', '-'])?)?;
    let offset = match zone {
        "Z" | "z" => 0,
        _ if zone.starts_with('+') => hours_minutes(&zone[1..])?,
        _ if zone.starts_with('-') => -hours_minutes(&zone[1..])?,
        _ => return None,
    };
    let (clock, fractional) = match clock.split_once('.') {
        Some((_, "")) => return None,
        Some((clock, digits)) if digits.bytes().all(|c| c.is_ascii_digit()) => {
            (clock, digits.bytes().any(|c| c != b'0'))
        }
        Some(_) => return None,
        None => (clock, false),
    };
    let (hm, seconds) = clock.rsplit_once(':')?;
    let seconds = number(seconds, 2)?;
    let instant = delta + hours_minutes(hm)? + i64::from(seconds) - offset;
    let leap_second = seconds == 60 && instant.rem_euclid(86_400) == 0;
    (seconds < 60 || leap_second).then_some(instant < 0 || instant == 0 && !fractional)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_boundaries_and_malformed_dates() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(11016), "2000-02-29");
        let check = |s| due(s, "2024-03-01");
        assert_eq!(check("2024-03-01"), Some(true));
        assert_eq!(check("2024-03-01T01:00:00+01:00"), Some(true));
        assert_eq!(check("2024-02-29T23:30:00-01:00"), Some(false));
        assert_eq!(check("2024-03-01T00:00:00.01Z"), Some(false));
        for invalid in [
            "2100-02-29",
            "2024-02-30",
            "2024-03-01T99:01:02Z",
            "2024-03-01T10:01:02Z00:00",
            "invalid",
        ] {
            assert_eq!(check(invalid), None);
        }
    }
}
