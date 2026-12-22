//! When something is to be done: "every 30m", "daily 07:00", "mon-fri 07:00",
//! "2026-12-24 15:00", or the five fields of cron. By the clock on the wall.

use std::{fmt, str::FromStr};

use jiff::{ToSpan, ZonedDateTime, civil::DateTime};
use serde::{Deserialize, Serialize};

use crate::words::{swedish, tr};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum When {
    /// So many minutes after the last time.
    Every(u32),
    Clock(Clock),
    Once(DateTime),
}

/// The minutes, hours and days that are meant, a bit for each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    /// Sunday is 0.
    weekdays: u64,
    /// As it was written, when it was written as cron.
    cron: Option<String>,
}

const EVERY_DAY: u64 = 0b111_1111;
const DAYS: [(&str, &str); 7] =
    [("sun", "sön"), ("mon", "mån"), ("tue", "tis"), ("wed", "ons"), ("thu", "tor"), ("fri", "fre"), ("sat", "lör")];
/// Anything more often would only burn tokens.
const SHORTEST: u32 = 5;

fn bits(from: u32, to: u32) -> u64 {
    (from..=to).fold(0, |b, n| b | 1 << n)
}

fn not_understood() -> String {
    tr(
        "skriv t.ex. every 30m, daily 07:00, mon-fri 07:00, 2026-12-24 15:00 eller cron: 0 7 * * 1-5",
        "write for example every 30m, daily 07:00, mon-fri 07:00, 2026-12-24 15:00, or cron: 0 7 * * 1-5",
    )
    .into()
}

impl FromStr for When {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let text = text.trim().to_lowercase();
        let words: Vec<&str> = text.split_whitespace().collect();
        match words[..] {
            ["every" | "var" | "varje", much] if much.starts_with(|c: char| c.is_ascii_digit()) => {
                let m = minutes(much).ok_or_else(not_understood)?;
                if m < SHORTEST {
                    return Err(format!("{} {SHORTEST} min", tr("det tätaste är", "the shortest is")));
                }
                Ok(When::Every(m))
            }
            [date, time] if date.len() == 10 => {
                format!("{date}T{time}").parse().map(When::Once).map_err(|_| not_understood())
            }
            [a, b, c, d, e] => cron([a, b, c, d, e]).map(When::Clock).ok_or_else(not_understood),
            // "varje dag 07:00"
            ["every" | "varje", "day" | "dag", time] => clock("daily", time),
            [days, time] => clock(days, time),
            _ => Err(not_understood()),
        }
    }
}

/// "30m", "2h", "1h30m", "1d".
fn minutes(text: &str) -> Option<u32> {
    let mut all = 0u32;
    let mut rest = text;
    while !rest.is_empty() {
        let n = rest.find(|c: char| !c.is_ascii_digit())?;
        let number: u32 = rest[..n].parse().ok()?;
        let unit = rest[n..].find(|c: char| c.is_ascii_digit()).map_or(rest.len(), |i| n + i);
        let each = match &rest[n..unit] {
            "m" | "min" => 1,
            "h" | "t" => 60,
            "d" => 24 * 60,
            _ => return None,
        };
        all = all.checked_add(number.checked_mul(each)?)?;
        rest = &rest[unit..];
    }
    (1..=366 * 24 * 60).contains(&all).then_some(all)
}

fn clock(days: &str, time: &str) -> Result<When, String> {
    let read = || {
        let weekdays = match days {
            "daily" | "dagligen" => EVERY_DAY,
            "weekdays" | "vardagar" => bits(1, 5),
            "weekends" | "helger" => 1 | 1 << 6,
            d => named_days(d)?,
        };
        let (h, m) = time.split_once([':', '.'])?;
        let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60).then_some(When::Clock(Clock {
            minutes: 1 << m,
            hours: 1 << h,
            days: bits(1, 31),
            months: bits(1, 12),
            weekdays,
            cron: None,
        }))
    };
    read().ok_or_else(not_understood)
}

fn day(name: &str) -> Option<u32> {
    let short: String = name.chars().take(3).collect();
    DAYS.iter().position(|(en, sv)| *en == short || *sv == short).map(|i| i as u32)
}

/// "mon-fri", "mon,thu", "sat".
fn named_days(text: &str) -> Option<u64> {
    let mut all = 0;
    for part in text.split(',') {
        match part.split_once('-') {
            Some((a, b)) => {
                let (mut at, end) = (day(a)?, day(b)?);
                // "sat-mon" goes over the end of the week.
                while at != end {
                    all |= 1 << at;
                    at = (at + 1) % 7;
                }
                all |= 1 << end;
            }
            None => all |= 1 << day(part)?,
        }
    }
    Some(all)
}

fn cron(fields: [&str; 5]) -> Option<Clock> {
    let field = |text: &str, low: u32, high: u32| -> Option<u64> {
        let mut all = 0;
        for part in text.split(',') {
            let (range, step) = match part.split_once('/') {
                Some((r, s)) => (r, s.parse::<u32>().ok().filter(|s| *s > 0)?),
                None => (part, 1),
            };
            let (from, to) = match range.split_once('-') {
                _ if range == "*" => (low, high),
                Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
                None => {
                    let n = range.parse().ok()?;
                    (n, if part.contains('/') { high } else { n })
                }
            };
            if from < low || to > high || from > to {
                return None;
            }
            all |= (from..=to).step_by(step as usize).fold(0, |b, n| b | 1u64 << n);
        }
        Some(all)
    };
    let weekdays = field(fields[4], 0, 7)?;
    Some(Clock {
        minutes: field(fields[0], 0, 59)?,
        hours: field(fields[1], 0, 23)?,
        days: field(fields[2], 1, 31)?,
        months: field(fields[3], 1, 12)?,
        // Sunday is 0 and 7.
        weekdays: (weekdays | weekdays >> 7) & EVERY_DAY,
        cron: Some(fields.join(" ")),
    })
}

impl Clock {
    fn is_day(&self, d: jiff::civil::Date) -> bool {
        let of_month = self.days >> d.day() & 1 == 1;
        let of_week = self.weekdays >> d.weekday().to_sunday_zero_offset() & 1 == 1;
        // As cron does it: when both are given, either will do.
        let any = self.days != bits(1, 31) && self.weekdays != EVERY_DAY;
        self.months >> d.month() & 1 == 1 && if any { of_month || of_week } else { of_month && of_week }
    }

    fn next(&self, after: &ZonedDateTime) -> Option<ZonedDateTime> {
        let mut date = after.date();
        // The 29th of February may be eight years away.
        for _ in 0..366 * 8 + 2 {
            if self.is_day(date) {
                for h in (0..24).filter(|h| self.hours >> h & 1 == 1) {
                    for m in (0..60).filter(|m| self.minutes >> m & 1 == 1) {
                        // A time that the summer time jumps over comes an hour later.
                        let at = date.at(h, m, 0, 0).to_zoned_datetime(after.time_zone().clone()).ok()?;
                        if at > *after {
                            return Some(at);
                        }
                    }
                }
            }
            date = date.tomorrow().ok()?;
        }
        None
    }

    fn days_as(&self, name: impl Fn(usize) -> &'static str, all: &str) -> String {
        if self.weekdays == EVERY_DAY {
            return all.into();
        }
        // From Monday on.
        let order = [1, 2, 3, 4, 5, 6, 0];
        let on: Vec<usize> = (0..7).filter(|i| self.weekdays >> order[*i] & 1 == 1).collect();
        let row = on.windows(2).all(|w| w[1] == w[0] + 1);
        match on[..] {
            [first, .., last] if row && on.len() > 2 => format!("{}-{}", name(order[first]), name(order[last])),
            _ => on.iter().map(|i| name(order[*i])).collect::<Vec<_>>().join(","),
        }
    }

    fn time(&self) -> String {
        format!("{:02}:{:02}", self.hours.trailing_zeros(), self.minutes.trailing_zeros())
    }
}

impl When {
    /// The first time after this one. None: never again.
    pub fn next(&self, after: &ZonedDateTime) -> Option<ZonedDateTime> {
        match self {
            When::Every(m) => after.checked_add(i64::from(*m).minutes()).ok(),
            When::Clock(c) => c.next(after),
            When::Once(at) => at.to_zoned_datetime(after.time_zone().clone()).ok().filter(|at| at > after),
        }
    }

    /// As it is said to people: "varje dag 07:00".
    pub fn words(&self) -> String {
        match self {
            When::Every(m) if m % (24 * 60) == 0 => match m / (24 * 60) {
                1 => tr("en gång om dygnet", "once a day").into(),
                d => every(d, "vart", "dygn", "days"),
            },
            When::Every(60) => tr("en gång i timmen", "once an hour").into(),
            When::Every(m) if m % 60 == 0 => every(m / 60, "var", "timme", "hours"),
            When::Every(m) => every(*m, "var", "minut", "minutes"),
            When::Clock(Clock { cron: Some(c), .. }) => c.clone(),
            When::Clock(c) if c.weekdays == bits(1, 5) => format!("{} {}", tr("vardagar", "weekdays"), c.time()),
            When::Clock(c) => {
                let days = c.days_as(|d| tr(DAYS[d].1, DAYS[d].0), tr("varje dag", "every day"));
                format!("{days} {}", c.time())
            }
            When::Once(at) => at.strftime("%Y-%m-%d %H:%M").to_string(),
        }
    }
}

/// "every 6 hours", which in Swedish is every sixth hour.
fn every(n: impl Into<u64>, word: &str, one: &str, many: &str) -> String {
    let n = n.into();
    if !swedish() {
        return format!("every {n} {many}");
    }
    // 1:a, 2:a, 21:a and 22:a, but 11:e and 12:e.
    let end = if matches!(n % 10, 1 | 2) && !matches!(n % 100, 11 | 12) { "a" } else { "e" };
    format!("{word} {n}:{end} {one}")
}

/// As it is saved, always in English.
impl fmt::Display for When {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            When::Every(m) if m % 60 == 0 => write!(f, "every {}h", m / 60),
            When::Every(m) => write!(f, "every {m}m"),
            When::Clock(Clock { cron: Some(c), .. }) => f.write_str(c),
            When::Clock(c) => write!(f, "{} {}", c.days_as(|d| DAYS[d].0, "daily"), c.time()),
            When::Once(at) => write!(f, "{}", at.strftime("%Y-%m-%d %H:%M")),
        }
    }
}

impl TryFrom<String> for When {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<When> for String {
    fn from(w: When) -> Self {
        w.to_string()
    }
}

/// "in 30m" or a time that comes once, for a reminder.
pub fn at(text: &str, now: &ZonedDateTime) -> Result<ZonedDateTime, String> {
    let text = text.trim().to_lowercase();
    let wrong = || "write \"in 30m\", \"in 2h\", \"15:00\" or \"2026-12-24 15:00\"".to_string();
    if let Some(much) = text.strip_prefix("in ").or(text.strip_prefix("om ")) {
        let m = minutes(&much.replace(' ', "")).ok_or_else(wrong)?;
        return now.checked_add(i64::from(m).minutes()).map_err(|_| wrong());
    }
    let when: When = if text.contains(' ') { text.parse() } else { format!("daily {text}").parse() }.map_err(|_: String| wrong())?;
    when.next(now).ok_or_else(|| "that time has passed".into())
}

/// "today 07:00", "tomorrow 07:00", "2027-01-15 12:00".
pub fn spoken(at: &ZonedDateTime, now: &ZonedDateTime) -> String {
    let day = |z: &ZonedDateTime| z.strftime("%Y-%m-%d").to_string();
    let clock = at.strftime("%H:%M");
    if at <= now {
        tr("nu", "now").into()
    } else if day(at) == day(now) {
        format!("{} {clock}", tr("i dag", "today"))
    } else if now.tomorrow().is_ok_and(|t| day(&t) == day(at)) {
        format!("{} {clock}", tr("i morgon", "tomorrow"))
    } else {
        format!("{} {clock}", day(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(text: &str) -> ZonedDateTime {
        text.parse().unwrap()
    }

    fn next(when: &str, after: &str) -> String {
        let w: When = when.parse().unwrap();
        w.next(&time(after)).map_or("never".into(), |z| z.strftime("%Y-%m-%d %H:%M").to_string())
    }

    #[test]
    fn times() {
        // A Tuesday.
        let now = "2026-12-22T07:00:00+01:00[Europe/Stockholm]";
        assert_eq!(next("every 30m", now), "2026-12-22 07:30");
        assert_eq!(next("every 1h30m", now), "2026-12-22 08:30");
        assert_eq!(next("daily 07:00", now), "2026-12-23 07:00");
        assert_eq!(next("daily 7.05", now), "2026-12-22 07:05");
        assert_eq!(next("mon-fri 06:00", "2026-12-25T07:00:00+01:00[Europe/Stockholm]"), "2026-12-28 06:00");
        assert_eq!(next("lör,sön 09:00", now), "2026-12-26 09:00");
        assert_eq!(next("sat-mon 09:00", now), "2026-12-26 09:00");
        assert_eq!(next("2026-12-24 15:00", now), "2026-12-24 15:00");
        assert_eq!(next("2026-12-21 15:00", now), "never");
        assert_eq!(next("0 9 * * 1-5", now), "2026-12-22 09:00");
        assert_eq!(next("*/20 * * * *", now), "2026-12-22 07:20");
        assert_eq!(next("0 0 1 * 0", now), "2026-12-27 00:00");
        assert_eq!(next("0 0 29 2 *", now), "2028-02-29 00:00");
        assert_eq!(next("0 0 31 2 *", now), "never");
    }

    #[test]
    fn summer_time() {
        // The clock goes from 02:00 to 03:00.
        assert_eq!(next("daily 02:30", "2027-03-28T00:00:00+01:00[Europe/Stockholm]"), "2027-03-28 03:30");
        assert_eq!(next("daily 07:00", "2027-03-27T08:00:00+01:00[Europe/Stockholm]"), "2027-03-28 07:00");
        // From 03:00 to 02:00: it is not done twice.
        assert_eq!(next("daily 02:30", "2027-10-31T02:30:00+02:00[Europe/Stockholm]"), "2027-11-01 02:30");
    }

    #[test]
    fn written_and_read() {
        for (from, to, said) in [
            ("every 90m", "every 90m", "every 90 minutes"),
            ("var 2h", "every 2h", "every 2 hours"),
            ("every 1d", "every 24h", "once a day"),
            ("varje dag 07:00", "daily 07:00", "every day 07:00"),
            ("vardagar 7:30", "mon-fri 07:30", "weekdays 07:30"),
            ("måndag,torsdag 18:00", "mon,thu 18:00", "mon,thu 18:00"),
            ("0 9 * * 1-5", "0 9 * * 1-5", "0 9 * * 1-5"),
            ("2026-12-24 15:00", "2026-12-24 15:00", "2026-12-24 15:00"),
        ] {
            let w: When = from.parse().unwrap();
            assert_eq!((w.to_string().as_str(), w.words().as_str()), (to, said));
            assert_eq!(to.parse::<When>().unwrap(), w);
        }
        for no in ["", "every", "every 2m", "every x", "daily", "daily 25:00", "foo 07:00", "60 * * * *", "1 2 3 4", "2026-13-01 10:00", "*/0 * * * *"] {
            assert!(no.parse::<When>().is_err(), "{no}");
        }
    }

    #[test]
    fn reminders() {
        let now = time("2026-12-22T07:00:00+01:00[Europe/Stockholm]");
        let on = |t: &str| at(t, &now).map(|z| z.strftime("%d %H:%M").to_string());
        assert_eq!(on("in 45 min").unwrap(), "22 07:45");
        assert_eq!(on("06:00").unwrap(), "23 06:00");
        assert_eq!(on("2026-12-24 15:00").unwrap(), "24 15:00");
        assert!(on("2026-12-20 15:00").is_err() && on("soon").is_err());
    }

    #[test]
    fn times_as_people_say_them() {
        let z = |t: &str| format!("{t}[Europe/Stockholm]").parse::<ZonedDateTime>().unwrap();
        let now = z("2026-12-31T22:00");
        assert_eq!(spoken(&z("2026-12-31T23:10"), &now), "today 23:10");
        assert_eq!(spoken(&z("2027-01-01T07:00"), &now), "tomorrow 07:00");
        assert_eq!(spoken(&z("2027-01-02T07:00"), &now), "2027-01-02 07:00");
        assert_eq!(spoken(&now, &now), "now");
    }
}
