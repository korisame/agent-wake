//! Local CLI durations. Store deadlines as Unix seconds and send integer
//! seconds to clients, independent of the machine's language and time zone.

/// Accept the existing integer syntax and a single lowercase unit.
pub(super) fn seconds<const MIN: u64, const MAX: u64>(input: &str) -> Result<u64, String> {
    let (digits, weight) = match input.as_bytes().last() {
        Some(b's') => (&input[..input.len() - 1], 1),
        Some(b'm') => (&input[..input.len() - 1], 60),
        Some(b'h') => (&input[..input.len() - 1], 3600),
        Some(b'd') => (&input[..input.len() - 1], 86400),
        _ => (input, 1),
    };
    let plain = digits.strip_prefix('+').unwrap_or(digits);
    if plain.is_empty() || !plain.bytes().all(|c| c.is_ascii_digit()) {
        return Err("use whole seconds or a duration like 30s, 15m, 2h or 1d".into());
    }
    digits
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(weight))
        .filter(|value| (MIN..=MAX).contains(value))
        .ok_or_else(|| format!("duration must be between {MIN} and {MAX} seconds"))
}

pub(super) fn deadline(start: i64, span: u64) -> anyhow::Result<i64> {
    i64::try_from(span)
        .ok()
        .and_then(|delta| start.checked_add(delta))
        .filter(|end| *end > start)
        .ok_or_else(|| anyhow::anyhow!("use a positive duration within the Unix timestamp range"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_units_respect_command_bounds() {
        for (input, value) in [
            ("0", 0),
            ("45s", 45),
            ("007", 7),
            ("+11", 11),
            ("35m", 2100),
            ("1h", 3600),
            ("24h", 86400),
            ("1d", 86400),
        ] {
            assert_eq!(seconds::<0, 86400>(input).unwrap(), value);
        }
        for bad in [
            "",
            "s",
            "+h",
            "01:02",
            "1.1d",
            "-2m",
            "1H",
            "m1",
            " 1m",
            "1m ",
            "2h5m",
            "3ms",
            "1e1",
            "２s",
            "0m",
            "25h",
            "2d",
            "1441m",
            "86401",
            "18446744073709551615d",
            "18446744073709551616",
        ] {
            assert!(seconds::<1, 86400>(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn relative_deadline_is_checked_in_seconds() {
        assert_eq!(deadline(100, 60).unwrap(), 160);
        assert!(deadline(100, 0).is_err());
        assert!(deadline(100, u64::MAX).is_err());
        assert!(deadline(i64::MAX, 1).is_err());
    }
}
