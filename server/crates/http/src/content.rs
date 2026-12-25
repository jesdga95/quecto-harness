//! A file sent with its date, its ranges and its conditions.

use crate::reply::{self, Body, Reply};
use crate::request::Req;
use hyper::header::{self, HeaderName};
use hyper::{Method, StatusCode};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

const CHUNK: u64 = 64 << 10;
const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Whole seconds as an HTTP date.
pub fn http_date(secs: u64) -> String {
    let days = secs / 86400;
    let (hour, minute, second) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    // Civil from days, in years that start in March.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{}, {day:02} {} {year} {hour:02}:{minute:02}:{second:02} GMT",
        DAYS[(days % 7) as usize],
        MONTHS[month as usize - 1],
    )
}

fn parse_date(text: &str) -> Option<u64> {
    let mut parts = text.split_once(", ")?.1.split(' ');
    let day: u64 = parts.next()?.parse().ok()?;
    let month = parts.next()?;
    let month = MONTHS.iter().position(|m| *m == month)? as u64 + 1;
    let year: u64 = parts.next()?.parse().ok()?;
    if !(1970..=9999).contains(&year) || !(1..=31).contains(&day) {
        return None;
    }
    let mut clock = parts.next()?.split(':').map(|p| p.parse::<u64>().ok());
    let (h, m, s) = (clock.next()??, clock.next()??, clock.next()??);
    if h > 23 || m > 59 || s > 60 || parts.next() != Some("GMT") {
        return None;
    }
    let y = year - u64::from(month <= 2);
    let era = y / 400;
    let yoe = y % 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86400 + h * 3600 + m * 60 + s)
}

/// The ranges of a Range header as (start, length), or the refusal.
fn ranges(header: &str, size: u64) -> Result<Vec<(u64, u64)>, &'static str> {
    const INVALID: &str = "invalid range";
    if header.is_empty() {
        return Ok(Vec::new());
    }
    let list = header.strip_prefix("bytes=").ok_or(INVALID)?;
    let mut out = Vec::new();
    let mut past_end = false;
    for spec in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (from, to) = spec.split_once('-').ok_or(INVALID)?;
        let number = |s: &str| {
            let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            digits
                .then(|| s.parse::<u64>().ok())
                .flatten()
                .ok_or(INVALID)
        };
        let (from, to) = (from.trim(), to.trim());
        if from.is_empty() {
            let last = number(to)?.min(size);
            out.push((size - last, last));
            continue;
        }
        let start = number(from)?;
        if start >= size {
            past_end = true;
            continue;
        }
        let end = if to.is_empty() {
            size - 1
        } else {
            let end = number(to)?;
            if start > end {
                return Err(INVALID);
            }
            end.min(size - 1)
        };
        out.push((start, end - start + 1));
    }
    if past_end && out.is_empty() && size > 0 {
        return Err("invalid range: failed to overlap");
    }
    Ok(out)
}

/// Sends a file as `kind`. The caller adds its own headers to what comes back.
pub fn serve(req: &Req, mut file: File, kind: &str, modified: Option<SystemTime>) -> Reply {
    let size = file.metadata().map_or(0, |m| m.len());
    let modified = modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .filter(|s| *s > 0);
    let reading = req.method == Method::GET || req.method == Method::HEAD;
    let dated = |name: HeaderName| parse_date(req.header(name));
    let with_date = |mut out: Reply| {
        if let Some(secs) = modified {
            reply::set(&mut out, header::LAST_MODIFIED, &http_date(secs));
        }
        out
    };

    // No entity tag is sent, so only "*" can match one.
    let if_match = req.header(header::IF_MATCH).trim().to_owned();
    let failed = if !if_match.is_empty() {
        if_match != "*"
    } else {
        matches!((dated(header::IF_UNMODIFIED_SINCE), modified), (Some(t), Some(m)) if m > t)
    };
    if failed {
        return with_date(reply::empty(StatusCode::PRECONDITION_FAILED));
    }
    let if_none = req.header(header::IF_NONE_MATCH).trim().to_owned();
    let not_modified = if !if_none.is_empty() {
        if_none == "*"
    } else {
        reading
            && matches!((dated(header::IF_MODIFIED_SINCE), modified), (Some(t), Some(m)) if m <= t)
    };
    if not_modified {
        return with_date(reply::empty(StatusCode::NOT_MODIFIED));
    }

    let mut wanted = req.header(header::RANGE).to_owned();
    if !req.header(header::IF_RANGE).is_empty() && dated(header::IF_RANGE) != modified {
        wanted.clear();
    }
    let found = match ranges(&wanted, size) {
        Ok(found) => found,
        Err(message) => {
            let mut out = reply::respond(StatusCode::RANGE_NOT_SATISFIABLE, format!("{message}\n"));
            reply::set(&mut out, header::CONTENT_TYPE, "text/plain; charset=utf-8");
            reply::set(&mut out, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
            if message.ends_with("overlap") {
                reply::set(&mut out, header::CONTENT_RANGE, &format!("bytes */{size}"));
            }
            return out;
        }
    };
    // Several ranges are answered with the whole file.
    let part = match found[..] {
        [(start, length)] if length <= size => Some((start, length)),
        _ => None,
    };
    let (start, length) = part.unwrap_or((0, size));

    let mut out = reply::empty(if part.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    });
    reply::set(&mut out, header::CONTENT_TYPE, kind);
    reply::set(&mut out, header::ACCEPT_RANGES, "bytes");
    reply::set(&mut out, header::CONTENT_LENGTH, &length.to_string());
    if part.is_some() {
        let end = (start + length).saturating_sub(1);
        let range = format!("bytes {start}-{end}/{size}");
        reply::set(&mut out, header::CONTENT_RANGE, &range);
    }
    if req.method != Method::HEAD && length > 0 {
        let (tx, rx) = mpsc::channel(2);
        *out.body_mut() = Body::Stream(rx);
        tokio::task::spawn_blocking(move || {
            if file.seek(SeekFrom::Start(start)).is_err() {
                return;
            }
            let mut left = length;
            while left > 0 {
                let mut chunk = vec![0; left.min(CHUNK) as usize];
                // A file that shrank ends the body early.
                let Ok(n @ 1..) = file.read(&mut chunk) else {
                    return;
                };
                chunk.truncate(n);
                left -= n as u64;
                if tx.blocking_send(chunk.into()).is_err() {
                    return;
                }
            }
        });
    }
    with_date(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        for secs in [0, 1, 951_782_400, 1_700_000_000, 4_102_444_799] {
            assert_eq!(parse_date(&http_date(secs)), Some(secs));
        }
        assert_eq!(http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT");
    }

    #[test]
    fn range_headers() {
        assert_eq!(ranges("bytes=0-3", 10), Ok(vec![(0, 4)]));
        assert_eq!(ranges("bytes=4-", 10), Ok(vec![(4, 6)]));
        assert_eq!(ranges("bytes=-3", 10), Ok(vec![(7, 3)]));
        assert_eq!(ranges("bytes=-30", 10), Ok(vec![(0, 10)]));
        assert_eq!(ranges("bytes=2-99", 10), Ok(vec![(2, 8)]));
        assert!(ranges("bytes=10-", 10).is_err());
        assert!(ranges("bytes=3-1", 10).is_err());
        assert!(ranges("lines=1-2", 10).is_err());
        assert!(ranges("bytes=+1-2", 10).is_err());
        assert!(ranges("bytes=99999999999999999999-", 10).is_err());
    }
}
