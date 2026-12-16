//! Time math, one to one with the PHP twin: ISO-8601 durations, calendar offsets on the app
//! timezone's wall clock, repeating slots, quiet hours and digest slots (pinned by `time.json`).

use std::fmt;

use laravel::time::civil::{Date, DateTime, Weekday};
use laravel::time::tz::TimeZone;
use laravel::time::{Span, Timestamp, ZonedDateTime};

/// A duration in calendar parts, as PHP's `CarbonInterval` holds it: years and months have no
/// fixed length until they are applied to a date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Duration {
    /// Years.
    pub years: i64,
    /// Months.
    pub months: i64,
    /// Days (weeks count as seven days).
    pub days: i64,
    /// Hours.
    pub hours: i64,
    /// Minutes.
    pub minutes: i64,
    /// Seconds.
    pub seconds: i64,
}

impl Duration {
    /// A duration of `seconds` seconds.
    #[must_use]
    pub const fn from_seconds(seconds: i64) -> Self {
        Self {
            years: 0,
            months: 0,
            days: 0,
            hours: 0,
            minutes: 0,
            seconds,
        }
    }

    /// A strict ISO-8601 duration (`P1D`, `PT10M`, `P1Y2M3W4DT5H6M7S`), or `None`.
    #[must_use]
    pub fn iso(value: &str) -> Option<Self> {
        let rest = value.strip_prefix('P')?;
        if rest.is_empty() {
            return None;
        }
        let (date, time) = match rest.split_once('T') {
            Some((date, time)) => {
                // `T` must be followed by a digit.
                if !time.starts_with(|c: char| c.is_ascii_digit()) {
                    return None;
                }
                (date, Some(time))
            }
            None => (rest, None),
        };
        let mut duration = Self::default();
        let mut weeks = 0;
        parse_parts(
            date,
            &mut [
                ('Y', &mut duration.years),
                ('M', &mut duration.months),
                ('W', &mut weeks),
                ('D', &mut duration.days),
            ],
        )?;
        if let Some(time) = time {
            parse_parts(
                time,
                &mut [
                    ('H', &mut duration.hours),
                    ('M', &mut duration.minutes),
                    ('S', &mut duration.seconds),
                ],
            )?;
        }
        duration.days = duration.days.checked_add(weeks.checked_mul(7)?)?;
        Some(duration)
    }

    /// A positive duration written as ISO-8601 or as friendly text (`10 minutes`, `2 days`,
    /// `1 week 2 days`), or `None` when unreadable or not positive.
    #[must_use]
    pub fn lenient(value: &str) -> Option<Self> {
        let duration = Self::iso(value).or_else(|| Self::friendly(value))?;
        (duration.total_seconds() > 0).then_some(duration)
    }

    /// Friendly text: `<n> <unit>` pairs.
    fn friendly(value: &str) -> Option<Self> {
        let words: Vec<&str> = value.split_whitespace().collect();
        if words.is_empty() || !words.len().is_multiple_of(2) {
            return None;
        }
        let mut duration = Self::default();
        for pair in words.chunks(2) {
            let [amount, unit] = pair else { return None };
            let amount: i64 = amount.parse().ok()?;
            let unit = unit.to_ascii_lowercase();
            let unit = unit.trim_end_matches('s');
            let slot = match unit {
                "year" | "y" => &mut duration.years,
                "month" => &mut duration.months,
                "week" | "w" => {
                    duration.days = duration.days.checked_add(amount.checked_mul(7)?)?;
                    continue;
                }
                "day" | "d" => &mut duration.days,
                "hour" | "h" => &mut duration.hours,
                "minute" | "min" | "m" => &mut duration.minutes,
                "second" | "sec" | "" => &mut duration.seconds,
                _ => return None,
            };
            *slot = slot.checked_add(amount)?;
        }
        Some(duration)
    }

    /// The length in seconds, measured from 2000-01-01 UTC so months and years have a length.
    #[must_use]
    pub fn total_seconds(&self) -> i64 {
        let from = Timestamp::from_second(946_684_800).unwrap_or(Timestamp::UNIX_EPOCH);
        add_utc(from, *self).map_or(i64::MAX, |to| to.as_second() - from.as_second())
    }

    /// The canonical ISO-8601 form (`P1DT2H`, `PT0S` for nothing).
    #[must_use]
    pub fn to_iso(&self) -> String {
        let part = |value: i64, unit: char| {
            if value > 0 {
                format!("{value}{unit}")
            } else {
                String::new()
            }
        };
        let date = format!(
            "{}{}{}",
            part(self.years, 'Y'),
            part(self.months, 'M'),
            part(self.days, 'D')
        );
        let time = format!(
            "{}{}{}",
            part(self.hours, 'H'),
            part(self.minutes, 'M'),
            part(self.seconds, 'S')
        );
        let iso = if time.is_empty() {
            format!("P{date}")
        } else {
            format!("P{date}T{time}")
        };
        if iso == "P" { "PT0S".to_owned() } else { iso }
    }

    /// The parts of `self` + `k` × `every`, component by component (a repeating slot's offset).
    #[must_use]
    pub fn plus_times(&self, k: i64, every: &Self) -> Self {
        Self {
            years: self.years.saturating_add(k.saturating_mul(every.years)),
            months: self.months.saturating_add(k.saturating_mul(every.months)),
            days: self.days.saturating_add(k.saturating_mul(every.days)),
            hours: self.hours.saturating_add(k.saturating_mul(every.hours)),
            minutes: self.minutes.saturating_add(k.saturating_mul(every.minutes)),
            seconds: self.seconds.saturating_add(k.saturating_mul(every.seconds)),
        }
    }

    /// The time part in seconds (hours, minutes, seconds).
    fn clock_seconds(&self) -> i64 {
        self.hours
            .saturating_mul(3600)
            .saturating_add(self.minutes.saturating_mul(60))
            .saturating_add(self.seconds)
    }

    /// As a framework span of whole seconds (for cache and lock lifetimes).
    #[must_use]
    pub fn as_span(&self) -> Span {
        Span::new().seconds(self.total_seconds().clamp(0, 631_107_417_600))
    }
}

impl fmt::Display for Duration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_iso())
    }
}

impl std::str::FromStr for Duration {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::iso(value.trim())
            .ok_or_else(|| format!("expected an ISO-8601 duration such as P1D or PT10M, got [{value}]"))
    }
}

impl From<&str> for Duration {
    fn from(value: &str) -> Self {
        match value.parse() {
            Ok(duration) => duration,
            Err(error) => panic!("the default `{value}` is invalid: {error}"),
        }
    }
}

fn parse_parts(text: &str, units: &mut [(char, &mut i64)]) -> Option<()> {
    let mut rest = text;
    let mut next = 0;
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit())?;
        if digits == 0 {
            return None;
        }
        let unit = rest[digits..].chars().next()?;
        let value: i64 = rest[..digits].parse().ok()?;
        let position = units.iter().skip(next).position(|(name, _)| *name == unit)? + next;
        *units[position].1 = value;
        next = position + 1;
        rest = &rest[digits + unit.len_utf8()..];
    }
    Some(())
}

/// `at` + `duration` in UTC, months clamped to the month's end.
fn add_utc(at: Timestamp, duration: Duration) -> Option<Timestamp> {
    let zoned = at.to_zoned_datetime(TimeZone::UTC);
    let months = duration.years.checked_mul(12)?.checked_add(duration.months)?;
    let zoned = zoned.checked_add(Span::new().try_months(months).ok()?).ok()?;
    let zoned = zoned.checked_add(Span::new().try_days(duration.days).ok()?).ok()?;
    let seconds = duration.clock_seconds();
    zoned
        .timestamp()
        .checked_add(Span::new().try_seconds(seconds).ok()?)
        .ok()
}

/// The time zone named `name`, or `None` for an unknown name. A name of PHP's `ALL_WITH_BC` list
/// resolves on every host (a link the host's tz database lacks comes from the bundled IANA copy).
#[must_use]
pub fn zone(name: &str) -> Option<TimeZone> {
    if name.is_empty() {
        return None;
    }
    package_toolkit_for_rust_laravel::timezone::get_with_bc(name).or_else(|| TimeZone::get(name).ok())
}

/// The zone named `name`, or UTC.
pub(crate) fn zone_or_utc(name: &str) -> TimeZone {
    zone(name).unwrap_or(TimeZone::UTC)
}

/// Whether `value` is a local time such as `22:00` (`HH:MM`, 24 hours).
#[must_use]
pub fn is_time(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 5
        && bytes[2] == b':'
        && matches!((bytes[0], bytes[1]), (b'0' | b'1', b'0'..=b'9') | (b'2', b'0'..=b'3'))
        && matches!(bytes[3], b'0'..=b'5')
        && bytes[4].is_ascii_digit()
}

fn hours_minutes(value: &str) -> (i8, i8) {
    let hours = value.get(0..2).and_then(|hours| hours.parse().ok()).unwrap_or(0);
    let minutes = value.get(3..5).and_then(|minutes| minutes.parse().ok()).unwrap_or(0);
    (hours, minutes)
}

/// `date` at the local time `time` (`HH:MM`) in `zone` (a time in a DST gap moves forward).
fn at_time(date: Date, time: &str, zone: &TimeZone) -> ZonedDateTime {
    let (hours, minutes) = hours_minutes(time);
    let wall = DateTime::new(date.year(), date.month(), date.day(), hours, minutes, 0, 0)
        .unwrap_or(date.to_datetime(laravel::time::civil::Time::midnight()));
    zone.to_ambiguous_zoned_datetime(wall)
        .compatible()
        .unwrap_or_else(|_| Timestamp::UNIX_EPOCH.to_zoned_datetime(zone.clone()))
}

/// `Y-m-d H:i:s` of `at` in UTC (the stored form).
#[must_use]
pub fn format_utc(at: Timestamp) -> String {
    at.to_zoned_datetime(TimeZone::UTC)
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// Parses `Y-m-d H:i:s` (UTC), or an RFC 3339 instant.
#[must_use]
pub fn parse_utc(value: &str) -> Option<Timestamp> {
    if let Ok(at) = value.parse::<Timestamp>() {
        return Some(at);
    }
    let wall: DateTime = value.trim().replacen(' ', "T", 1).parse().ok()?;
    wall.to_zoned_datetime(TimeZone::UTC)
        .ok()
        .map(|zoned| zoned.timestamp())
}

/// ISO-8601 with the offset, as Carbon's `toIso8601String()` in UTC (`2026-03-28T06:00:00+00:00`).
#[must_use]
pub fn iso8601(at: Timestamp) -> String {
    at.to_zoned_datetime(TimeZone::UTC)
        .strftime("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

/// The due instant for an anchor and a signed offset (`-P7D`, `PT4H`). Time parts are absolute;
/// calendar parts apply on the anchor's wall clock in `app_zone`, so "7 days before 09:00" stays
/// 09:00 local across a DST change. Months and years clamp to the month's last day.
#[must_use]
pub fn due_at(anchor: Timestamp, signed_offset: &str, app_zone: &TimeZone) -> Timestamp {
    let before = signed_offset.starts_with('-');
    let interval = Duration::iso(signed_offset.trim_start_matches(['-', '+'])).unwrap_or_default();
    let sign = if before { -1 } else { 1 };
    let local = anchor.to_zoned_datetime(app_zone.clone());
    let months = interval.years.saturating_mul(12).saturating_add(interval.months);
    let local = Span::new()
        .try_months(sign * months)
        .ok()
        .and_then(|span| local.checked_add(span).ok())
        .unwrap_or(local);
    let local = Span::new()
        .try_days(sign * interval.days)
        .ok()
        .and_then(|span| local.checked_add(span).ok())
        .unwrap_or(local);
    let seconds = sign * interval.clock_seconds();
    Span::new()
        .try_seconds(seconds)
        .ok()
        .and_then(|span| local.timestamp().checked_add(span).ok())
        .unwrap_or_else(|| local.timestamp())
}

/// A quiet-hours window: local `start` to `end` (`HH:MM`), across midnight when `end < start`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QuietHours {
    /// When it starts (`22:00`).
    pub start: String,
    /// When it ends (`07:00`).
    pub end: String,
}

impl QuietHours {
    /// The window, when both are `HH:MM` times and differ.
    #[must_use]
    pub fn new(start: &str, end: &str) -> Option<Self> {
        (is_time(start) && is_time(end) && start != end).then(|| Self {
            start: start.to_owned(),
            end: end.to_owned(),
        })
    }

    /// Whether `now` falls in the window in `zone`.
    #[must_use]
    pub fn is_quiet(&self, now: Timestamp, zone: &TimeZone) -> bool {
        let time = now.to_zoned_datetime(zone.clone()).strftime("%H:%M").to_string();
        let (start, end) = (self.start.as_str(), self.end.as_str());
        if start < end {
            time.as_str() >= start && time.as_str() < end
        } else {
            time.as_str() >= start || time.as_str() < end
        }
    }

    /// When the window containing `now` ends.
    #[must_use]
    pub fn end_after(&self, now: Timestamp, zone: &TimeZone) -> Timestamp {
        let local = now.to_zoned_datetime(zone.clone());
        let time = local.strftime("%H:%M").to_string();
        let date = if time.as_str() >= self.end.as_str() {
            local.date().tomorrow().unwrap_or(local.date())
        } else {
            local.date()
        };
        at_time(date, &self.end, zone).timestamp()
    }

    /// `at` itself, or the end of the window it falls in.
    #[must_use]
    pub fn after(quiet: Option<&Self>, at: Timestamp, zone: &TimeZone) -> Timestamp {
        match quiet {
            Some(quiet) if quiet.is_quiet(at, zone) => quiet.end_after(at, zone),
            _ => at,
        }
    }
}

/// The weekday named in English (`monday`).
pub(crate) fn weekday(name: &str) -> Option<Weekday> {
    Some(match name {
        "monday" => Weekday::Monday,
        "tuesday" => Weekday::Tuesday,
        "wednesday" => Weekday::Wednesday,
        "thursday" => Weekday::Thursday,
        "friday" => Weekday::Friday,
        "saturday" => Weekday::Saturday,
        "sunday" => Weekday::Sunday,
        _ => return None,
    })
}

/// The next digest slot after `now`: the due instant (moved past quiet hours) and its period
/// (`2026-03-28` daily, `2026-W14` weekly).
#[must_use]
pub fn digest_slot(
    now: Timestamp,
    zone: &TimeZone,
    weekly: bool,
    time: &str,
    weekly_day: Weekday,
    quiet: Option<&QuietHours>,
) -> (Timestamp, String) {
    let local = now.to_zoned_datetime(zone.clone());
    let mut slot = at_time(local.date(), time, zone);

    let period = if weekly {
        if slot.date().weekday() != weekly_day || slot.timestamp() <= local.timestamp() {
            // Carbon's `next(day)`: the first such weekday strictly after today.
            let mut date = local.date().tomorrow().unwrap_or(local.date());
            while date.weekday() != weekly_day {
                date = date.tomorrow().unwrap_or(date);
            }
            slot = at_time(date, time, zone);
        }
        let week = slot.date().iso_week_date();
        format!("{}-W{:02}", week.year(), week.week())
    } else {
        if slot.timestamp() <= local.timestamp() {
            // Re-set the time after moving the day: a DST change keeps the local slot.
            slot = at_time(local.date().tomorrow().unwrap_or(local.date()), time, zone);
        }
        slot.date().strftime("%Y-%m-%d").to_string()
    };
    (QuietHours::after(quiet, slot.timestamp(), zone), period)
}

/// The one-off period of a flush when a user switches digests off (`off-202603280607`).
#[must_use]
pub fn flush_period(now: Timestamp) -> String {
    format!("off-{}", now.to_zoned_datetime(TimeZone::UTC).strftime("%Y%m%d%H%M"))
}

/// A repeating schedule: every `every`, the first slot after `starting_after` (default `every`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repeat {
    /// The interval.
    pub every: Duration,
    /// The first delay, when not `every`.
    pub starting_after: Option<Duration>,
}

impl Repeat {
    /// The first slot after `after`, counted from `anchor`.
    #[must_use]
    pub fn next_due(&self, anchor: Timestamp, after: Timestamp, app_zone: &TimeZone) -> Timestamp {
        self.first_slot_after(anchor, after, false, app_zone)
    }

    /// The first slot after `after`, counted from `from` without the first delay (a snooze).
    #[must_use]
    pub fn next_snoozed(&self, from: Timestamp, after: Timestamp, app_zone: &TimeZone) -> Timestamp {
        self.first_slot_after(from, after, true, app_zone)
    }

    fn slot_offset(&self, k: i64, skips_first_delay: bool) -> String {
        let start = if skips_first_delay {
            Duration::default()
        } else {
            self.starting_after.unwrap_or(self.every)
        };
        start.plus_times(k, &self.every).to_iso()
    }

    fn first_slot_after(&self, anchor: Timestamp, after: Timestamp, skips: bool, zone: &TimeZone) -> Timestamp {
        let first = due_at(anchor, &self.slot_offset(0, skips), zone);
        if first > after {
            return first;
        }
        let step = self.every.total_seconds().max(1);
        let mut k = ((after.as_second() - first.as_second()) / step).max(1);
        while k > 1 && due_at(anchor, &self.slot_offset(k - 1, skips), zone) > after {
            k -= 1;
        }
        loop {
            let due = due_at(anchor, &self.slot_offset(k, skips), zone);
            if due > after {
                return due;
            }
            k += 1;
        }
    }
}

/// `at` + `duration`, calendar parts in UTC (Carbon's `add` on a UTC instant).
#[must_use]
pub fn add(at: Timestamp, duration: &Duration) -> Timestamp {
    add_utc(at, *duration).unwrap_or(at)
}

/// `at` − `duration`, calendar parts in UTC.
#[must_use]
pub fn sub(at: Timestamp, duration: &Duration) -> Timestamp {
    let negated = Duration {
        years: -duration.years,
        months: -duration.months,
        days: -duration.days,
        hours: -duration.hours,
        minutes: -duration.minutes,
        seconds: -duration.seconds,
    };
    add_utc(at, negated).unwrap_or(at)
}
