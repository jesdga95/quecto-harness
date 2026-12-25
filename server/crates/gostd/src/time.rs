//! An instant with the offset it is shown in, read and written as Go does.

use serde::de::{Deserialize, Deserializer, Error};
use serde::{Serialize, Serializer};
use std::cmp::Ordering;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// An instant and its offset from UTC. Comparison is of the instant alone. The
/// default is Go's zero time, the start of the year 1.
#[derive(Debug, Clone, Copy)]
pub struct Time {
    secs: i64,
    nanos: u32,
    offset: i32,
}

const ZERO: i64 = -62_135_596_800;

impl Default for Time {
    fn default() -> Self {
        Time {
            secs: ZERO,
            nanos: 0,
            offset: 0,
        }
    }
}

impl PartialEq for Time {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Time {}
impl PartialOrd for Time {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Time {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.secs, self.nanos).cmp(&(other.secs, other.nanos))
    }
}

/// Seconds east of UTC the local clocks stand at an instant.
fn local_offset(secs: i64) -> i32 {
    // SAFETY: tm is plain data, and both pointers are live for the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = secs as libc::time_t;
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    tm.tm_gmtoff as i32
}

/// Days from 1970-01-01 to a date, by the Gregorian calendar.
pub fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, doy - (153 * mp + 2) / 5 + 1)
}

impl Time {
    /// Now, shown in local time.
    pub fn now() -> Self {
        let now = Self::now_utc();
        Time {
            offset: local_offset(now.secs),
            ..now
        }
    }

    pub fn now_utc() -> Self {
        SystemTime::now().into()
    }

    pub fn from_unix(secs: i64, nanos: u32, offset: i32) -> Self {
        Time {
            secs,
            nanos,
            offset,
        }
    }

    pub fn unix(self) -> i64 {
        self.secs
    }
    pub fn nanos(self) -> u32 {
        self.nanos
    }
    pub fn unix_millis(self) -> i64 {
        self.secs * 1000 + i64::from(self.nanos / 1_000_000)
    }
    pub fn local(self) -> Self {
        Time {
            offset: local_offset(self.secs),
            ..self
        }
    }

    pub fn is_zero(self) -> bool {
        self.secs == ZERO && self.nanos == 0
    }

    /// Year, month, day, hour, minute and second as this time shows them.
    pub fn civil(self) -> (i64, u32, u32, u32, u32, u32) {
        let local = self.secs + i64::from(self.offset);
        let (y, m, d) = date(local.div_euclid(86_400));
        let s = local.rem_euclid(86_400) as u32;
        (y, m as u32, d as u32, s / 3600, s / 60 % 60, s % 60)
    }

    /// How long after an earlier time this is, or zero when it is not after it.
    pub fn since(self, earlier: Time) -> Duration {
        let nanos = i128::from(self.secs - earlier.secs) * 1_000_000_000 + i128::from(self.nanos)
            - i128::from(earlier.nanos);
        Duration::from_nanos(u64::try_from(nanos.max(0)).unwrap_or(u64::MAX))
    }

    /// Reads RFC 3339.
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        let num = |from: usize, to: usize, min: i64, max: i64| -> Option<i64> {
            let part = b.get(from..to)?;
            let v = part.iter().try_fold(0i64, |v, c| {
                c.is_ascii_digit().then(|| v * 10 + i64::from(c - b'0'))
            })?;
            (min..=max).contains(&v).then_some(v)
        };
        let (y, m) = (num(0, 4, 0, 9999)?, num(5, 7, 1, 12)?);
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let month_days = match m {
            2 => 28 + i64::from(leap),
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        let d = num(8, 10, 1, month_days)?;
        let (h, mi, sec) = (
            num(11, 13, 0, 23)?,
            num(14, 16, 0, 59)?,
            num(17, 19, 0, 59)?,
        );
        if (b[4], b[7], b[10], b[13], b[16]) != (b'-', b'-', b'T', b':', b':') {
            return None;
        }
        let mut at = 19;
        let mut nanos = 0u32;
        if b.get(19) == Some(&b'.') {
            let digits = b[20..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 {
                return None;
            }
            for i in 0..9 {
                let digit = if i < digits { b[20 + i] - b'0' } else { 0 };
                nanos = nanos * 10 + u32::from(digit);
            }
            at = 20 + digits;
        }
        let offset = match b.get(at)? {
            b'Z' if b.len() == at + 1 => 0,
            sign @ (b'+' | b'-') if b.len() == at + 6 && b[at + 3] == b':' => {
                let v = num(at + 1, at + 3, 0, 23)? * 3600 + num(at + 4, at + 6, 0, 59)? * 60;
                if *sign == b'-' { -v } else { v }
            }
            _ => return None,
        };
        Some(Time {
            secs: days(y, m, d) * 86_400 + h * 3600 + mi * 60 + sec - offset,
            nanos,
            offset: offset as i32,
        })
    }
}

impl From<SystemTime> for Time {
    fn from(t: SystemTime) -> Self {
        let (secs, nanos) = match t.duration_since(UNIX_EPOCH) {
            Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
            Err(e) => {
                let d = e.duration();
                match d.subsec_nanos() {
                    0 => (-(d.as_secs() as i64), 0),
                    n => (-(d.as_secs() as i64) - 1, 1_000_000_000 - n),
                }
            }
        };
        Time::from_unix(secs, nanos, 0)
    }
}

impl std::ops::Add<Duration> for Time {
    type Output = Time;
    fn add(self, d: Duration) -> Time {
        let nanos = self.nanos + d.subsec_nanos();
        Time {
            secs: self.secs + d.as_secs() as i64 + i64::from(nanos / 1_000_000_000),
            nanos: nanos % 1_000_000_000,
            ..self
        }
    }
}

impl std::ops::Sub<Duration> for Time {
    type Output = Time;
    fn sub(self, d: Duration) -> Time {
        let borrow = self.nanos < d.subsec_nanos();
        Time {
            secs: self.secs - d.as_secs() as i64 - i64::from(borrow),
            nanos: self.nanos + u32::from(borrow) * 1_000_000_000 - d.subsec_nanos(),
            ..self
        }
    }
}

/// RFC 3339 with the trailing zeros of the fraction removed.
impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (y, m, d, h, mi, s) = self.civil();
        write!(f, "{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}")?;
        if self.nanos != 0 {
            let frac = format!("{:09}", self.nanos);
            write!(f, ".{}", frac.trim_end_matches('0'))?;
        }
        if self.offset == 0 {
            return f.write_str("Z");
        }
        let sign = if self.offset < 0 { '-' } else { '+' };
        let m = self.offset.unsigned_abs() / 60;
        write!(f, "{sign}{:02}:{:02}", m / 60, m % 60)
    }
}

impl Serialize for Time {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl crate::Field for Time {
    fn decode<'de, D: Deserializer<'de>>(&mut self, d: D) -> Result<(), D::Error> {
        let mut text: Option<String> = None;
        text.decode(d)?;
        if let Some(text) = text {
            *self = Time::parse(&text)
                .ok_or_else(|| D::Error::custom(format!("{text:?} is not a time")))?;
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for Time {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut out = Time::default();
        crate::Field::decode(&mut out, d)?;
        Ok(out)
    }
}

/// A duration to the millisecond as Go prints it, such as 500ms, 1.5s or 1m0s.
pub fn duration_text(d: std::time::Duration) -> String {
    if d.is_zero() {
        return "0s".into();
    }
    if d < std::time::Duration::from_secs(1) {
        return format!("{}ms", d.as_millis());
    }
    let secs = d.as_secs();
    let (hours, minutes) = (secs / 3600, secs / 60 % 60);
    let mut out = String::new();
    if hours > 0 {
        out += &format!("{hours}h");
    }
    if hours > 0 || minutes > 0 {
        out += &format!("{minutes}m");
    }
    out += &(secs % 60).to_string();
    let millis = d.subsec_millis();
    if millis > 0 {
        out.push('.');
        out += format!("{millis:03}").trim_end_matches('0');
    }
    out + "s"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_times() {
        for (text, want) in [
            ("0001-01-01T00:00:00Z", "0001-01-01T00:00:00Z"),
            (
                "2026-01-02T03:04:05.120000000+02:00",
                "2026-01-02T03:04:05.12+02:00",
            ),
            (
                "2024-02-29T23:59:59.000000001-09:30",
                "2024-02-29T23:59:59.000000001-09:30",
            ),
            ("2026-01-02T03:04:05+00:00", "2026-01-02T03:04:05Z"),
            ("9999-12-31T23:59:59Z", "9999-12-31T23:59:59Z"),
        ] {
            assert_eq!(Time::parse(text).unwrap().to_string(), want);
        }
        for bad in [
            "",
            "2026-02-29T00:00:00Z",
            "2026-01-02 03:04:05Z",
            "2026-01-02T03:04:05",
            "2026-01-02T03:04:05.Z",
            "2026-01-02T24:00:00Z",
            "2026-01-02T03:04:05Zé",
        ] {
            assert!(Time::parse(bad).is_none(), "{bad}");
        }
        assert!(Time::default().is_zero());
        assert!(Time::parse("0001-01-01T00:00:00Z").unwrap().is_zero());
        let t = Time::parse("2026-01-01T00:00:00.5Z").unwrap();
        let d = Duration::from_millis(700);
        assert_eq!((t - d).to_string(), "2025-12-31T23:59:59.8Z");
        assert_eq!((t - d) + d, t);
        assert_eq!((t.since(t - d), (t - d).since(t)), (d, Duration::ZERO));
        assert_eq!(t, Time::parse("2026-01-01T02:00:00.5+02:00").unwrap());
        assert!(Time::now().since(t) > Duration::ZERO);
        assert_eq!(Time::now().local().unix(), Time::now_utc().unix());
    }
}
