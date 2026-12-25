//! Local time, for log entries. The backend stamps everything in UTC.

use std::process::Command;

/// How many seconds local time is ahead of UTC. Zero, so UTC, if the `date` tool is missing.
pub fn utc_offset() -> i64 {
    let output = Command::new("date").arg("+%z").output();
    output
        .ok()
        .and_then(|output| parse_offset(&String::from_utf8(output.stdout).ok()?))
        .unwrap_or(0)
}

/// Reads `+0330`.
fn parse_offset(text: &str) -> Option<i64> {
    let text = text.trim();
    let (sign, digits) = match text.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (hours, minutes) = digits.split_at(2);
    let minutes = hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?;
    Some(sign * minutes * 60)
}

/// `16:04:59` for a Unix time, in the time zone that is `offset` seconds ahead of UTC.
pub fn time_of_day(unix_seconds: i64, offset: i64) -> String {
    let seconds = (unix_seconds + offset).rem_euclid(24 * 60 * 60);
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    format!("{hours:02}:{minutes:02}:{:02}", seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_offsets() {
        assert_eq!(parse_offset("+0300\n"), Some(10800));
        assert_eq!(parse_offset("-0330"), Some(-12600));
        assert_eq!(parse_offset("+0000"), Some(0));
        for text in ["", "+", "0300", "+3", "+03:00", "é300", "UTC"] {
            assert_eq!(parse_offset(text), None, "{text:?}");
        }
    }

    #[test]
    fn tells_the_time() {
        assert_eq!(time_of_day(0, 0), "00:00:00");
        assert_eq!(time_of_day(86_399, 0), "23:59:59");
        assert_eq!(time_of_day(86_399, 1), "00:00:00", "the next day");
        assert_eq!(time_of_day(0, -3600), "23:00:00", "the day before");
    }
}
