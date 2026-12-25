//! When a routine runs next. Days are counted from 1970-01-01, and a wall time
//! is the seconds its clock would read had it no offset.

use crate::{Error, ONCE, Routine, WEEKDAYS, WEEKLY, fail};
use gostd::{Time, time::days};
use jiff::{
    Timestamp,
    tz::{TimeZone, TimeZoneDatabase},
};

const DAY: i64 = 86_400;

/// The hour and minute of HH:MM, where the hour may be one digit.
pub(crate) fn clock(text: &str) -> Option<(i64, i64)> {
    let (h, m) = text.split_once(':')?;
    if h.len() > 2 || m.len() != 2 {
        return None;
    }
    Some((number(h)?, number(m)?)).filter(|(h, m)| *h < 24 && *m < 60)
}

/// The day a YYYY-MM-DD date names.
pub(crate) fn calendar(text: &str) -> Option<i64> {
    let mut parts = text.split('-').map(|p| Some((p.len(), number(p)?)));
    let (Some(Some((4, y))), Some(Some((2, m))), Some(Some((2, d))), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    jiff::civil::Date::new(y as i16, m as i8, d as i8).ok()?;
    Some(days(y, m, d))
}

fn number(text: &str) -> Option<i64> {
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse().ok())?
}

fn offset(zone: &TimeZone, at: i64) -> i64 {
    let at = Timestamp::from_second(at).unwrap_or(if at < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    });
    i64::from(zone.to_offset(at).seconds())
}

/// The instant the clocks in a zone read a wall time. A time the clocks skip is
/// read with the offset before the change, so it lands as far past the change
/// as it was meant to. A time they read twice is the first.
fn wall_clock(wall: i64, zone: &TimeZone) -> i64 {
    let near = [wall - DAY, wall + DAY].map(|t| wall - offset(zone, t));
    let read = |t: i64| (t + offset(zone, t)).div_euclid(60) * 60;
    near.into_iter()
        .filter(|t| read(*t) == wall)
        .min()
        .unwrap_or(near[0])
}

impl Routine {
    /// The time zone the routine's time is read in.
    pub(crate) fn location(&self) -> Result<TimeZone, Error> {
        let known = match self.zone.as_str() {
            "" | "Local" => return Ok(TimeZone::try_system().unwrap_or(TimeZone::UTC)),
            "UTC" => return Ok(TimeZone::UTC),
            // Zones load from the binary where the system has no zone database.
            name => TimeZone::get(name).or_else(|_| TimeZoneDatabase::bundled().get(name)),
        };
        known.or_else(|_| fail(format!("No time zone is named {}", self.zone)))
    }

    /// The first occurrence later than a time, or None when none is left. The
    /// day is chosen by its date, so a time the clocks push past midnight still
    /// belongs to the day it was set for.
    pub(crate) fn after(&self, t: Time) -> Option<Time> {
        let (h, m) = clock(&self.time)?;
        let zone = self.location().ok()?;
        let at = |day: i64| {
            let secs = wall_clock(day * DAY + h * 3600 + m * 60, &zone);
            Time::from_unix(secs, 0, offset(&zone, secs) as i32)
        };
        if self.repeat == ONCE {
            return calendar(&self.date).map(at).filter(|next| *next > t);
        }
        let today = (t.unix() + offset(&zone, t.unix())).div_euclid(DAY);
        // The day before is read too, for a time pushed past midnight into today.
        // The first day of the count was a Thursday.
        (today - 1..=today + 7)
            .map(|day| ((day + 4).rem_euclid(7), at(day)))
            .find_map(|(weekday, next)| {
                let runs = match self.repeat.as_str() {
                    WEEKDAYS => (1..6).contains(&weekday),
                    WEEKLY => weekday == self.day,
                    _ => true,
                };
                (runs && next > t).then_some(next)
            })
    }
}
