//! Times on the command line.

use std::time::Duration;

/// `90s`, `10m`, `2h` or `1h30m`; `0` needs no unit.
pub fn parse(s: &str) -> Result<Duration, String> {
    let bad = || "give a unit: 90s, 10m, 2h or 1h30m".to_string();
    if s == "0" {
        return Ok(Duration::ZERO);
    }
    let mut total = 0u64;
    let mut rest = s;
    while !rest.is_empty() {
        let (n, after) = rest.split_at(rest.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?);
        let mut chars = after.chars();
        let unit = match chars.next() {
            Some('s') => 1,
            Some('m') => 60,
            Some('h') => 3600,
            _ => return Err(bad()),
        };
        let n: u64 = n.parse().map_err(|_| bad())?;
        total = n
            .checked_mul(unit)
            .and_then(|n| total.checked_add(n))
            .ok_or("too long")?;
        rest = chars.as_str();
    }
    if s.is_empty() {
        return Err(bad());
    }
    Ok(Duration::from_secs(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_need_a_unit() {
        for (s, secs) in [
            ("0", 0),
            ("90s", 90),
            ("10m", 600),
            ("1h30m", 5400),
            ("0s", 0),
        ] {
            assert_eq!(parse(s), Ok(Duration::from_secs(secs)), "{s}");
        }
        for s in [
            "",
            "30",
            "m",
            "10x",
            "10m5",
            "-1s",
            "1.5h",
            "10é",
            "99999999999999999999s",
        ] {
            assert!(parse(s).is_err(), "{s}");
        }
        assert_eq!(parse("9999999999999999999h"), Err("too long".into()));
    }
}
