//! Time as microseconds since the Unix epoch (UTC), with the parsing and formatting the Go
//! version did with its `time` package (which in turn mimicked Python's `fromisoformat` and
//! `isoformat`).

use std::time::{SystemTime, UNIX_EPOCH};

/// Microseconds since 1970-01-01T00:00:00Z.
pub type Micros = i64;

pub const SECOND: Micros = 1_000_000;
pub const MINUTE: Micros = 60 * SECOND;
pub const HOUR: Micros = 60 * MINUTE;

pub fn now() -> Micros {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_micros() as Micros,
        Err(e) => -(e.duration().as_micros() as Micros),
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

fn days_in(month: i64, year: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The calendar fields of a time in UTC.
pub struct Civil {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub micro: i64,
}

pub fn civil(t: Micros) -> Civil {
    let days = t.div_euclid(86_400 * SECOND);
    let rest = t.rem_euclid(86_400 * SECOND);
    let (year, month, day) = civil_from_days(days);
    Civil {
        year,
        month,
        day,
        hour: rest / HOUR,
        minute: rest % HOUR / MINUTE,
        second: rest % MINUTE / SECOND,
        micro: rest % SECOND,
    }
}

/// Go's layout "2006": at least four digits, with the sign first.
fn year4(y: i64) -> String {
    if y < 0 { format!("-{:04}", -y) } else { format!("{y:04}") }
}

/// Like Python's `datetime.isoformat()` in UTC with Z: microseconds only when not zero.
pub fn iso_time(t: Micros) -> String {
    let c = civil(t);
    let base = format!("{}-{:02}-{:02}T{:02}:{:02}:{:02}", year4(c.year), c.month, c.day, c.hour, c.minute, c.second);
    if c.micro != 0 { format!("{base}.{:06}Z", c.micro) } else { format!("{base}Z") }
}

/// Whole seconds: "2006-01-02T15:04:05Z".
pub fn iso_seconds(t: Micros) -> String {
    iso_time(t - civil(t).micro)
}

/// The time in a log line, like Go's slog: "2006-01-02T15:04:05.000Z".
pub fn log_time(t: Micros) -> String {
    let c = civil(t);
    format!(
        "{}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year4(c.year),
        c.month,
        c.day,
        c.hour,
        c.minute,
        c.second,
        c.micro / 1000
    )
}

/// The layouts `parse_datetime` accepted in the Go version, in order.
#[derive(Clone, Copy)]
enum Tok {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Frac,
    Zone,
    Lit(u8),
}

use Tok::*;

const LAYOUTS: [&[Tok]; 8] = [
    // 2006-01-02T15:04:05.999999999Z07:00
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day, Lit(b'T'), Hour, Lit(b':'), Minute, Lit(b':'), Second, Frac, Zone],
    // 2006-01-02 15:04:05.999999999Z07:00
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day, Lit(b' '), Hour, Lit(b':'), Minute, Lit(b':'), Second, Frac, Zone],
    // 2006-01-02T15:04:05.999999999
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day, Lit(b'T'), Hour, Lit(b':'), Minute, Lit(b':'), Second, Frac],
    // 2006-01-02 15:04:05.999999999
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day, Lit(b' '), Hour, Lit(b':'), Minute, Lit(b':'), Second, Frac],
    // 2006-01-02T15:04Z07:00
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day, Lit(b'T'), Hour, Lit(b':'), Minute, Zone],
    // 2006-01-02T15:04
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day, Lit(b'T'), Hour, Lit(b':'), Minute],
    // 2006-01-02 15:04
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day, Lit(b' '), Hour, Lit(b':'), Minute],
    // 2006-01-02
    &[Year, Lit(b'-'), Month, Lit(b'-'), Day],
];

/// `parse_datetime`: ISO 8601 in the variants Karakeep may send. A time without a zone is read
/// as UTC. Anything else gives `now`. The result is truncated to microseconds.
pub fn parse_time(s: Option<&str>, now: Micros) -> Micros {
    let Some(s) = s.map(crate::text::py_strip).filter(|s| !s.is_empty()) else {
        return now;
    };
    LAYOUTS.iter().find_map(|l| parse_layout(l, s.as_bytes())).unwrap_or(now)
}

fn digit(v: &[u8], i: usize) -> bool {
    v.get(i).is_some_and(u8::is_ascii_digit)
}

/// Go's getnum: one or two digits (exactly two if `fixed`).
fn getnum(v: &[u8], fixed: bool) -> Option<(i64, &[u8])> {
    if !digit(v, 0) {
        return None;
    }
    if !digit(v, 1) {
        return if fixed { None } else { Some(((v[0] - b'0') as i64, &v[1..])) };
    }
    Some((((v[0] - b'0') * 10 + v[1] - b'0') as i64, &v[2..]))
}

/// Go's parseNanoseconds for `v[..n]`, which starts with '.' or ','.
fn nanos(v: &[u8], n: usize) -> i64 {
    let n = n.min(10);
    let mut ns: i64 = 0;
    for &c in &v[1..n] {
        ns = ns * 10 + (c - b'0') as i64;
    }
    for _ in n..10 {
        ns *= 10;
    }
    ns
}

/// One of Go's `time.Parse` layouts above, with its rules: a space matches one or more spaces,
/// the hour may have one digit, a fractional second is accepted after the seconds even when
/// the layout lacks one, and the offset hour may be up to 24.
fn parse_layout(layout: &[Tok], mut v: &[u8]) -> Option<Micros> {
    let (mut year, mut month, mut day, mut hour, mut minute, mut second, mut nsec) = (0, 1, 1, 0, 0, 0, 0);
    let mut offset: i64 = 0;
    for (k, tok) in layout.iter().enumerate() {
        match *tok {
            Lit(b' ') => {
                if !v.is_empty() && v[0] != b' ' {
                    return None;
                }
                while v.first() == Some(&b' ') {
                    v = &v[1..];
                }
            }
            Lit(c) => {
                if v.first() != Some(&c) {
                    return None;
                }
                v = &v[1..];
            }
            Year => {
                if v.len() < 4 || !v[..4].iter().all(u8::is_ascii_digit) {
                    return None;
                }
                year = std::str::from_utf8(&v[..4]).ok()?.parse().ok()?;
                v = &v[4..];
            }
            Month => {
                (month, v) = getnum(v, true)?;
                if !(1..=12).contains(&month) {
                    return None;
                }
            }
            Day => (day, v) = getnum(v, true)?,
            Hour => {
                (hour, v) = getnum(v, false)?;
                if hour >= 24 {
                    return None;
                }
            }
            Minute => {
                (minute, v) = getnum(v, true)?;
                if minute >= 60 {
                    return None;
                }
            }
            Second => {
                (second, v) = getnum(v, true)?;
                if second >= 60 {
                    return None;
                }
                let frac_next = matches!(layout.get(k + 1), Some(Frac));
                if !frac_next && v.len() >= 2 && matches!(v[0], b'.' | b',') && digit(v, 1) {
                    let mut n = 2;
                    while digit(v, n) {
                        n += 1;
                    }
                    nsec = nanos(v, n);
                    v = &v[n..];
                }
            }
            Frac => {
                if v.len() >= 2 && matches!(v[0], b'.' | b',') && digit(v, 1) {
                    let mut i = 0;
                    while digit(v, i + 1) {
                        i += 1;
                    }
                    nsec = nanos(v, 1 + i);
                    v = &v[1 + i..];
                }
            }
            Zone => {
                if v.first() == Some(&b'Z') {
                    v = &v[1..];
                    continue;
                }
                if v.len() < 6 || v[3] != b':' {
                    return None;
                }
                let (hr, _) = getnum(&v[1..3], true)?;
                let (mm, _) = getnum(&v[4..6], true)?;
                if hr > 24 || mm > 60 {
                    return None;
                }
                offset = match v[0] {
                    b'+' => hr * 3600 + mm * 60,
                    b'-' => -(hr * 3600 + mm * 60),
                    _ => return None,
                };
                v = &v[6..];
            }
        }
    }
    if !v.is_empty() || day < 1 || day > days_in(month, year) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    Some(secs * SECOND + nsec / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        let now = days_from_civil(2026, 1, 1) * 86_400 * SECOND;
        for (input, want) in [
            (Some("2026-11-12T05:57:47.000Z"), "2026-11-12T05:57:47Z"),
            (Some("2026-11-12T05:57:47.123Z"), "2026-11-12T05:57:47.123000Z"),
            (Some("2026-11-12T05:57:47.1234567Z"), "2026-11-12T05:57:47.123456Z"),
            (Some("2026-11-09T10:15:30+02:00"), "2026-11-09T08:15:30Z"),
            (Some("2026-11-07T11:00:00"), "2026-11-07T11:00:00Z"),
            (Some("2026-11-07 11:00:00"), "2026-11-07T11:00:00Z"),
            (Some("2026-11-07"), "2026-11-07T00:00:00Z"),
            (Some("  2026-11-07T11:00:00.5+00:00  "), "2026-11-07T11:00:00.500000Z"),
            (Some("not a date"), "2026-01-01T00:00:00Z"),
            (None, "2026-01-01T00:00:00Z"),
            (Some("2024-02-29T1:02"), "2024-02-29T01:02:00Z"),
            (Some("2023-02-29"), "2026-01-01T00:00:00Z"),
            (Some("2026-11-07   11:00"), "2026-11-07T11:00:00Z"),
            (Some("2026-11-07T11:00:00,25"), "2026-11-07T11:00:00.250000Z"),
            (Some("0000-01-01T00:00:00+01:00"), "-0001-12-31T23:00:00Z"),
        ] {
            assert_eq!(iso_time(parse_time(input, now)), want, "{input:?}");
        }
    }

    #[test]
    fn civil_roundtrip() {
        for days in [-1_000_000, -1, 0, 1, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(log_time(1_767_323_045_678_901), "2026-01-02T03:04:05.678Z");
    }
}
