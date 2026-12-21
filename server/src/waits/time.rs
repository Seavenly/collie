//! Elapsed durations and calendar expressions use the Rex host's clock.
use anyhow::{Context, Result, bail, ensure};
use jiff::{
    Timestamp, Zoned,
    civil::{Date, Time},
    tz::AmbiguousOffset,
};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

const MAX: i64 = 31 * 86400;
const INVALID: &str = "Enter a duration or a date and time.";
const BAD_DATE: &str = "Enter a valid calendar date.";
const RANGE: &str = "A duration must be between one second and 31 days.";
const WEEK: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

static SPAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:in )?(?:([0-9]+) *(?:weeks?|wks?|w) *)?",
        r"(?:([0-9]+(?:\.[0-9]+)?) *(?:days?|d) *)?",
        r"(?:([0-9]+(?:\.[0-9]+)?) *(?:hours?|hrs?|h) *)?",
        r"(?:([0-9]+) *(?:minutes?|mins?|m))?$"
    ))
    .unwrap()
});
static CLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{1,2})(?::([0-9]{2}))? *(am|pm|a|p)?$").unwrap());
static ISO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$").unwrap());
static SHORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{1,2})/([0-9]{1,2})$").unwrap());
static ORDINAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{1,2})(?:st|nd|rd|th)?$").unwrap());

fn duration(text: &str) -> Result<Option<i64>> {
    let Some(parts) = SPAN
        .captures(text)
        .filter(|c| c.iter().skip(1).any(|s| s.is_some()))
    else {
        return Ok(None);
    };
    // Keep decimal digits until the final ceiling. A fractional day and
    // fractional hour can add up to an exact whole second.
    let mut total = 0;
    let mut fraction = [0i64; 128];
    for (index, unit) in [604800, 86400, 3600, 60].into_iter().enumerate() {
        let Some(value) = parts.get(index + 1) else {
            continue;
        };
        let (whole, tail) = value
            .as_str()
            .split_once('.')
            .unwrap_or((value.as_str(), ""));
        let n = whole
            .parse::<i64>()
            .ok()
            .filter(|v| *v <= MAX)
            .context(RANGE)?;
        total += n * unit;
        for (digit, byte) in fraction.iter_mut().zip(tail.bytes()) {
            *digit += i64::from(byte - b'0') * unit;
        }
    }
    let (mut carry, mut remainder) = (0, false);
    for column in fraction.into_iter().rev() {
        let sum = column + carry;
        remainder |= sum % 10 != 0;
        carry = sum / 10;
    }
    total += carry + i64::from(remainder);
    ensure!((1..=MAX).contains(&total), RANGE);
    Ok(Some(total))
}

fn clock(text: &str) -> Option<Time> {
    match text {
        "noon" => return Time::new(12, 0, 0, 0).ok(),
        "midnight" => return Time::new(0, 0, 0, 0).ok(),
        _ => (),
    }
    if matches!(text.len(), 3 | 4) && text.bytes().all(|b| b.is_ascii_digit()) {
        let (h, m) = text.split_at(text.len() - 2);
        return Time::new(h.parse().ok()?, m.parse().ok()?, 0, 0).ok();
    }
    let parts = CLOCK.captures(text)?;
    let mut hour = parts[1].parse::<i8>().ok()?;
    let minute = parts.get(2).map_or("0", |p| p.as_str()).parse().ok()?;
    if let Some(suffix) = parts.get(3) {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12
            + if suffix.as_str().starts_with('p') {
                12
            } else {
                0
            };
    }
    Time::new(hour, minute, 0, 0).ok()
}

fn prefix(word: &str, names: &[&str]) -> Option<i8> {
    let word = word.strip_suffix('.').unwrap_or(word);
    if word.len() < 3 {
        return None;
    }
    names
        .iter()
        .position(|s| s.starts_with(word))
        .map(|i| i as i8 + 1)
}

fn month_day(today: Date, month: i8, day: i8) -> Result<Date> {
    Date::new(2000, month, day).context(BAD_DATE)?;
    (today.year()..=(today.year() + 8).min(9999))
        .filter_map(|year| Date::new(year, month, day).ok())
        .find(|date| *date >= today)
        .context("That date is outside the supported calendar.")
}

struct Day(Date, i64);

fn day(mut text: &str, today: Date) -> Result<Option<Day>> {
    if text == "today" {
        return Ok(Some(Day(today, 0)));
    }
    if matches!(text, "tomorrow" | "tmr" | "tmrw") {
        return Ok(Some(Day(today.tomorrow()?, 0)));
    }
    if let Some(n) = prefix(text, &WEEK) {
        let delta = (n - today.weekday().to_monday_one_offset()).rem_euclid(7);
        return Ok(Some(Day(
            today.checked_add(jiff::Span::new().days(delta))?,
            7,
        )));
    }
    if let Some((first, rest)) = text.split_once(' ')
        && prefix(first, &WEEK).is_some()
    {
        text = rest;
    }
    if ISO.is_match(text) {
        ensure!(!text.starts_with("0000"), BAD_DATE);
        return Ok(Some(Day(text.parse().context(BAD_DATE)?, 0)));
    }
    if let Some(parts) = SHORT.captures(text) {
        return Ok(Some(Day(
            month_day(today, parts[1].parse()?, parts[2].parse()?)?,
            0,
        )));
    }
    if let Some((left, right)) = text.split_once(' ') {
        for (name, n) in [(left, right), (right, left)] {
            if let Some(month) = prefix(name, &MONTHS)
                && let Some(n) = ORDINAL.captures(n)
            {
                return Ok(Some(Day(month_day(today, month, n[1].parse()?)?, 0)));
            }
        }
    }
    Ok(None)
}

fn wall(Day(date, repeat): Day, time: Time, now: &Zoned) -> Result<i64> {
    for offset in [0, repeat] {
        let local = date
            .checked_add(jiff::Span::new().days(offset))?
            .to_datetime(time);
        let choice = now.time_zone().to_ambiguous_timestamp(local);
        if matches!(choice.offset(), AmbiguousOffset::Gap { .. }) {
            if repeat == 0 || local > now.datetime() {
                bail!("That time is skipped by the Rex host's clock. Choose another time.");
            }
            continue;
        }
        for stamp in [choice.earlier()?, choice.later()?] {
            if stamp > now.timestamp() {
                return Ok(stamp.as_second());
            }
        }
        if repeat == 0 {
            return Ok(choice.later()?.as_second());
        }
    }
    bail!("Choose a future time.")
}

fn parse(text: &str, now: &Zoned) -> Result<(i64, bool)> {
    ensure!((1..=128).contains(&text.chars().count()), INVALID);
    let normalized = text
        .to_lowercase()
        .replace(',', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(seconds) = duration(&normalized)? {
        let stamp = now.timestamp();
        return Ok((
            stamp.as_second() + seconds + i64::from(stamp.subsec_nanosecond() != 0),
            false,
        ));
    }
    let parts: Vec<_> = normalized
        .split_whitespace()
        .filter(|s| !matches!(*s, "at" | "on"))
        .collect();
    let subject = parts.join(" ");
    let today = now.date();
    if let Some(time) = clock(&subject) {
        return Ok((wall(Day(today, 1), time, now)?, true));
    }
    if let Some(date) = day(&subject, today)? {
        return Ok((wall(date, Time::new(9, 0, 0, 0)?, now)?, true));
    }
    for pivot in 1..parts.len() {
        let (a, b) = (parts[..pivot].join(" "), parts[pivot..].join(" "));
        for (date, time) in [(&a, &b), (&b, &a)] {
            if let Some(time) = clock(time)
                && let Some(date) = day(date, today)?
            {
                return Ok((wall(date, time, now)?, true));
            }
        }
    }
    bail!("Use a duration like 2h30m or a Rex host time like Friday 3pm.")
}

pub fn deadline(data: &Value, now: &Zoned) -> Result<(i64, bool)> {
    let current = now.timestamp().as_second();
    if !data["when"].is_null() {
        ensure!(data["seconds"].is_null(), "Choose one time for this wait.");
        let (until, calendar) = parse(data["when"].as_str().context(INVALID)?, now)?;
        ensure!(
            until > current,
            "That time has already passed in the Rex host's timezone."
        );
        Ok((until, calendar))
    } else {
        let seconds = data["seconds"]
            .as_i64()
            .filter(|n| (1..=MAX).contains(n))
            .context("Use a duration between one second and 31 days.")?;
        Ok((current + seconds, false))
    }
}

fn fields(t: &Zoned) -> Value {
    json!({"year":t.year(),"month":t.month(),"day":t.day(),"hour":t.hour(),"minute":t.minute()})
}

pub fn preview(data: &Value, now: &Zoned) -> Result<Value> {
    let mut value = json!({"host_time":fields(now)});
    if data["clock_only"] == true && data["seconds"].is_null() && data["when"].is_null() {
        return Ok(value);
    }
    match deadline(data, now) {
        Ok((ts, calendar)) => {
            let deadline = Timestamp::from_second(ts)?.to_zoned(now.time_zone().clone());
            value["deadline_time"] = fields(&deadline);
            crate::projection::waits::present(&mut value, &deadline, calendar, now)?;
        }
        Err(error) => value["message"] = error.to_string().into(),
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_clock() -> Result<()> {
        let zone = "America/New_York";
        let local = |s: &str| {
            s.parse::<jiff::civil::DateTime>()
                .unwrap()
                .in_tz(zone)
                .unwrap()
        };
        let now = local("2026-11-12 11:20:00");
        for (input, result) in [
            ("9", "2026-11-13 09:00"),
            ("3:15pm", "2026-11-12 15:15"),
            ("Friday", "2026-11-13 09:00"),
            ("thu", "2026-11-19 09:00"),
            ("thu. 5pm", "2026-11-12 17:00"),
            ("jan 5", "2027-01-05 09:00"),
            ("nov 12", "2026-11-12 09:00"),
            ("2026-11-03", "2026-11-03 09:00"),
            ("today 8am", "2026-11-12 08:00"),
            ("AT 1430", "2026-11-12 14:30"),
            ("12am", "2026-11-13 00:00"),
            ("noon", "2026-11-12 12:00"),
            ("midnight", "2026-11-13 00:00"),
            ("2:30 p, Fri", "2026-11-13 14:30"),
            ("tmrw at 9am", "2026-11-13 09:00"),
            ("fri nov 20", "2026-11-20 09:00"),
            ("20th nov at 14:30", "2026-11-20 14:30"),
            ("11/20", "2026-11-20 09:00"),
        ] {
            assert_eq!(
                parse(input, &now)?,
                (local(result).timestamp().as_second(), true),
                "{input}"
            );
        }
        for (input, seconds) in [
            ("in 2h", 7200),
            ("90m", 5400),
            ("1h30m", 5400),
            ("in 3d", 259200),
            ("2w", 1209600),
            ("1.5 hours", 5400),
            ("1 wk 2 days 3 hr 4 min", 788640),
            ("0.00001d 0.0001h", 2),
        ] {
            assert_eq!(
                parse(input, &now)?,
                (now.timestamp().as_second() + seconds, false),
                "{input}"
            );
        }
        for bad in [
            "", "blah", "fri 25", "feb 30", "13/1", "25:00", "13pm", "in h", "14:3", "0pm", "24",
            "9:60", "32d", "1m 1h", "0m",
        ] {
            assert!(parse(bad, &now).is_err(), "{bad}");
        }
        let spring = local("2026-03-08 01:30");
        assert!(
            parse("today 2:30am", &spring)
                .unwrap_err()
                .to_string()
                .contains("skipped")
        );
        assert_eq!(
            parse("in 2h", &spring)?.0,
            local("2026-03-08 04:30").timestamp().as_second()
        );
        let fall = local("2026-11-01 01:45");
        assert_eq!(
            parse("today 1:30am", &fall)?.0,
            fall.timestamp().as_second() + 2700
        );
        Ok(())
    }
}
