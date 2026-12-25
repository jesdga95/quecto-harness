use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A time as Go writes it, RFC 3339 with trailing zeros of the fraction removed.
/// The text is kept, so a time read and written again is unchanged.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub String);

/// Go's zero time, which an unset time is written as.
const ZERO: &str = "0001-01-01T00:00:00Z";

impl Default for Timestamp {
    fn default() -> Self {
        Timestamp(ZERO.to_owned())
    }
}

/// Days from 1970-01-01 to a civil date in the proleptic Gregorian calendar.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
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
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

impl Timestamp {
    /// Milliseconds since the Unix epoch, or None for a text that is not a time.
    pub fn millis(&self) -> Option<i64> {
        let s = self.0.as_str();
        let num = |from: usize, to: usize| -> Option<i64> {
            let part = s.get(from..to)?;
            part.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| part.parse().ok())?
        };
        let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
        let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
        let mut rest = s.get(19..)?;
        let mut ms = 0;
        if let Some(frac) = rest.strip_prefix('.') {
            let n = frac.bytes().take_while(u8::is_ascii_digit).count();
            let digits: String = frac[..n].chars().chain("000".chars()).take(3).collect();
            ms = digits.parse().ok()?;
            rest = &frac[n..];
        }
        let offset = match rest.as_bytes().first() {
            Some(b'Z' | b'z') => 0,
            Some(sign @ (b'+' | b'-')) => {
                let minutes = rest.get(1..3)?.parse::<i64>().ok()? * 60
                    + rest.get(4..6)?.parse::<i64>().ok()?;
                if *sign == b'+' { minutes } else { -minutes }
            }
            _ => return None,
        };
        let secs = days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + sec - offset * 60;
        Some(secs * 1000 + ms)
    }

    /// The text Go writes for an instant in a zone this many minutes east of UTC.
    pub fn from_unix(secs: i64, nanos: u32, offset_minutes: i32) -> Self {
        let local = secs + i64::from(offset_minutes) * 60;
        let (y, mo, d) = civil_from_days(local.div_euclid(86400));
        let day = local.rem_euclid(86400);
        let mut out = format!(
            "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}",
            day / 3600,
            day / 60 % 60,
            day % 60
        );
        if nanos != 0 {
            let frac = format!("{nanos:09}");
            out.push('.');
            out.push_str(frac.trim_end_matches('0'));
        }
        if offset_minutes == 0 {
            out.push('Z');
        } else {
            let sign = if offset_minutes < 0 { '-' } else { '+' };
            let m = offset_minutes.unsigned_abs();
            out.push_str(&format!("{sign}{:02}:{:02}", m / 60, m % 60));
        }
        Timestamp(out)
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Option::<String>::deserialize(d)?
            .map(Timestamp)
            .unwrap_or_default())
    }
}

impl crate::Lenient for Timestamp {
    fn from_value(v: serde_json::Value) -> Option<Self> {
        v.as_str().map(|s| Timestamp(s.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for (text, ms) in [
            ("2026-12-24T12:00:00Z", 1798113600000),
            ("1970-01-01T00:00:00.5Z", 500),
            ("2026-03-01T09:30:00.123456789-06:00", 1772379000123),
        ] {
            assert_eq!(Timestamp(text.into()).millis(), Some(ms), "{text}");
        }
        assert_eq!(
            Timestamp::from_unix(1772379000, 120000000, -360).0,
            "2026-03-01T09:30:00.12-06:00"
        );
        assert_eq!(
            Timestamp::from_unix(1798113600, 0, 0).0,
            "2026-12-24T12:00:00Z"
        );
        assert_eq!(Timestamp("soon".into()).millis(), None);
    }
}
