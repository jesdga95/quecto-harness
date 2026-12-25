//! Clock times and dates, in the system's zone.

use jiff::{Timestamp, Zoned, tz::TimeZone};

fn at(ms: i64) -> Option<Zoned> {
    Some(
        Timestamp::from_millisecond(ms)
            .ok()?
            .to_zoned(TimeZone::system()),
    )
}

pub use state::format::time_of;

/// The whole date and time, for a tooltip.
pub fn full_stamp(ms: i64) -> String {
    at(ms).map_or_else(String::new, |when| {
        when.strftime("%-m/%-d/%Y, %-I:%M:%S %p").to_string()
    })
}
