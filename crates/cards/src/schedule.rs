//! When a scheduled board card runs. An agent proposes the times in a few words, such as
//! `weekdays 07:30`; the user's press signs them as a [`Schedule`] in the user's zone, and the
//! Bridge Service starts the card at each time it names.

use jiff::{civil, tz::TimeZone, Timestamp};
use unimatrix_protocol::{Schedule, When};

/// A known provider reset in UTC, independent of the schedule owner's zone.
pub fn utc(at: i64) -> String {
    Timestamp::from_second(at).map(|t| t.to_string()).unwrap_or_else(|_| format!("{at} Unix UTC"))
}

/// The days of the week, in order, as a schedule names them.
pub const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
/// The longest gap between runs of a schedule that repeats by the hour: a week.
const MOST_HOURS: u32 = 168;
/// How the last line of a plan or a brief proposes its times.
const LABEL: &str = "schedule:";

/// Reads the times an agent wrote, such as `2026-12-10 07:30`, `daily 07:30`, `weekdays 07:30`,
/// `mon wed fri 18:00` or `every 3 hours`. The zone is left for the user's press.
pub fn parse(text: &str) -> Result<Schedule, String> {
    let lowered = text.trim().trim_end_matches('.').to_lowercase().replace([',', ';'], " ");
    let words: Vec<&str> = lowered.split_whitespace().filter(|word| !matches!(*word, "at" | "and" | "on" | "once")).collect();
    let refused = || format!("\u{201c}{}\u{201d} is not a schedule. Write it as 2026-12-10 07:30, daily 07:30, weekdays 07:30, mon wed fri 18:00 or every 3 hours.", text.trim());
    if words.is_empty() {
        return Err(refused());
    }
    // Every few hours, or every day at a time.
    if words[0] == "every" {
        match words.get(1..).unwrap_or_default() {
            ["day", time] => return checked(days_at(&DAYS, time).ok_or_else(refused)?),
            ["hour"] | ["h"] => return checked(When::Every { hours: 1 }),
            [count, unit] if matches!(*unit, "hours" | "hour" | "h") => {
                let hours: u32 = count.parse().map_err(|_| refused())?;
                return checked(When::Every { hours });
            }
            [joined] if joined.ends_with('h') => {
                let hours: u32 = joined.trim_end_matches('h').parse().map_err(|_| refused())?;
                return checked(When::Every { hours });
            }
            _ => return Err(refused()),
        }
    }
    let (time, rest) = words.split_last().expect("not empty");
    match rest {
        [date] if date.parse::<civil::Date>().is_ok() => {
            let at = time_of(time).ok_or_else(refused)?;
            checked(When::Once { date: (*date).to_string(), at })
        }
        ["daily"] => checked(days_at(&DAYS, time).ok_or_else(refused)?),
        ["weekdays"] => checked(days_at(&DAYS[..5], time).ok_or_else(refused)?),
        ["weekends"] => checked(days_at(&DAYS[5..], time).ok_or_else(refused)?),
        names if !names.is_empty() => {
            let days: Option<Vec<&str>> = names.iter().map(|name| day_of(name)).collect();
            checked(days_at(&days.ok_or_else(refused)?, time).ok_or_else(refused)?)
        }
        _ => Err(refused()),
    }
}

fn days_at(days: &[&str], time: &str) -> Option<When> {
    Some(When::Days { days: days.iter().map(|day| day.to_string()).collect(), at: time_of(time)? })
}

fn checked(when: When) -> Result<Schedule, String> {
    let schedule = Schedule { when, zone: String::new() };
    let schedule = tidy(&schedule);
    check(&schedule, false)?;
    Ok(schedule)
}

/// A day's name, short or long, as a schedule names it.
fn day_of(name: &str) -> Option<&'static str> {
    const NAMES: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    // Fridays is Friday.
    let name = name.strip_suffix('s').filter(|single| NAMES.contains(single)).unwrap_or(name);
    NAMES.iter().position(|full| name.len() >= 3 && full.starts_with(name)).map(|index| DAYS[index])
}

/// A time of day as HH:MM, from `7:30`, `07:30`, `7pm` or `7:30pm`.
fn time_of(text: &str) -> Option<String> {
    let (clock, afternoon) = match text.strip_suffix("pm") {
        Some(clock) => (clock, Some(true)),
        None => match text.strip_suffix("am") {
            Some(clock) => (clock, Some(false)),
            None => (text, None),
        },
    };
    let (hour, minute) = match clock.split_once(':') {
        Some((hour, minute)) => (hour.parse::<u8>().ok()?, minute.parse::<u8>().ok()?),
        None if afternoon.is_some() => (clock.parse::<u8>().ok()?, 0),
        None => return None,
    };
    let hour = match afternoon {
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(true) => hour % 12 + 12,
        Some(false) => hour % 12,
        None => hour,
    };
    (hour < 24 && minute < 60).then(|| format!("{hour:02}:{minute:02}"))
}

/// The same schedule written one way: its days in week order, once each, and its time as HH:MM.
pub fn tidy(schedule: &Schedule) -> Schedule {
    let when = match &schedule.when {
        When::Days { days, at } => When::Days {
            days: DAYS.iter().filter(|day| days.iter().any(|named| named.eq_ignore_ascii_case(day))).map(|day| day.to_string()).collect(),
            at: time_of(at).unwrap_or_else(|| at.clone()),
        },
        When::Once { date, at } => When::Once { date: date.clone(), at: time_of(at).unwrap_or_else(|| at.clone()) },
        every => every.clone(),
    };
    Schedule { when, zone: schedule.zone.trim().to_string() }
}

/// Whether a schedule can run: a real date and time, a day of the week at least, a sensible number
/// of hours, and a zone this machine knows. `signed` asks for the zone the user's press adds.
pub fn check(schedule: &Schedule, signed: bool) -> Result<(), String> {
    match &schedule.when {
        When::Once { date, at } => {
            date.parse::<civil::Date>().map_err(|_| format!("{date} is not a date"))?;
            clock(at)?;
        }
        When::Days { days, at } => {
            if days.is_empty() {
                return Err("pick a day of the week at least".into());
            }
            if let Some(day) = days.iter().find(|day| !DAYS.contains(&day.as_str())) {
                return Err(format!("{day} is not a day of the week"));
            }
            clock(at)?;
        }
        When::Every { hours } => {
            if !(1..=MOST_HOURS).contains(hours) {
                return Err(format!("every 1 to {MOST_HOURS} hours"));
            }
        }
    }
    if signed && schedule.zone.is_empty() {
        return Err("the schedule names no time zone".into());
    }
    if !schedule.zone.is_empty() {
        zone(&schedule.zone)?;
    }
    Ok(())
}

fn clock(at: &str) -> Result<civil::Time, String> {
    let (hour, minute) = at.split_once(':').ok_or_else(|| format!("{at} is not a time of day"))?;
    let (Ok(hour), Ok(minute)) = (hour.parse::<i8>(), minute.parse::<i8>()) else { return Err(format!("{at} is not a time of day")) };
    civil::Time::new(hour, minute, 0, 0).map_err(|_| format!("{at} is not a time of day"))
}

fn zone(name: &str) -> Result<TimeZone, String> {
    if name.is_empty() {
        return Ok(TimeZone::system());
    }
    TimeZone::get(name).map_err(|_| format!("{name} is not a time zone this machine knows"))
}

/// The moment a date and time of day fall on in a zone. A time skipped by daylight saving is taken
/// as the moment just after the gap, and a time that comes twice as the first.
fn moment(date: civil::Date, at: civil::Time, zone: &TimeZone) -> Option<i64> {
    Some(date.to_datetime(at).to_zoned(zone.clone()).ok()?.timestamp().as_second())
}

/// The first time after `after` (seconds since 1970) that the schedule names, if there is one:
/// a one-off's own time once, the next of its days at its time, or the hours from `after`.
pub fn next_run(schedule: &Schedule, after: i64) -> Result<Option<i64>, String> {
    check(schedule, false)?;
    let zone = zone(&schedule.zone)?;
    Ok(match &schedule.when {
        When::Once { date, at } => {
            let date: civil::Date = date.parse().map_err(|_| format!("{date} is not a date"))?;
            moment(date, clock(at)?, &zone).filter(|at| *at > after)
        }
        When::Days { days, at } => {
            let at = clock(at)?;
            let start = Timestamp::from_second(after).map_err(|error| error.to_string())?.to_zoned(zone.clone()).date();
            (0..=7)
                .filter_map(|ahead| start.checked_add(jiff::Span::new().days(ahead)).ok())
                .filter(|date| days.iter().any(|day| day == DAYS[date.weekday().to_monday_zero_offset() as usize]))
                .filter_map(|date| moment(date, at, &zone))
                .find(|moment| *moment > after)
        }
        When::Every { hours } => Some(after + i64::from(*hours) * 3600),
    })
}

/// A schedule in an agent's words, as [`parse`] reads it: `weekdays 07:30`, `mon wed fri 18:00`,
/// `daily 07:30`, `2026-12-10 07:30` or `every 3 hours`.
pub fn words(schedule: &Schedule) -> String {
    match &schedule.when {
        When::Once { date, at } => format!("{date} {at}"),
        When::Days { days, at } if days.len() == 7 => format!("daily {at}"),
        When::Days { days, at } if days.iter().map(String::as_str).eq(DAYS[..5].iter().copied()) => format!("weekdays {at}"),
        When::Days { days, at } if days.iter().map(String::as_str).eq(DAYS[5..].iter().copied()) => format!("weekends {at}"),
        When::Days { days, at } => format!("{} {at}", days.join(" ")),
        When::Every { hours: 1 } => "every hour".to_string(),
        When::Every { hours } => format!("every {hours} hours"),
    }
}

/// A moment as the schedule's zone shows it, such as `2026-12-10 07:30`.
pub fn local(at: i64, schedule: &Schedule) -> String {
    let Ok(zone) = zone(&schedule.zone) else { return at.to_string() };
    Timestamp::from_second(at).map(|moment| moment.to_zoned(zone).strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|_| at.to_string())
}

/// Splits the times a plan or a brief proposes on its last line, `Schedule: weekdays 07:30`, from
/// the rest. A last line that does not read as a schedule stays where it is.
pub fn split(text: &str) -> (String, Option<Schedule>) {
    let trimmed = text.trim_end();
    let (rest, last) = match trimmed.rfind('\n') {
        Some(at) => (&trimmed[..at], &trimmed[at + 1..]),
        None => ("", trimmed),
    };
    let line = last.trim().trim_matches(['*', '_', '`']).trim();
    let Some(said) = line.get(..LABEL.len()).filter(|label| label.eq_ignore_ascii_case(LABEL)).map(|_| &line[LABEL.len()..]) else {
        return (text.to_string(), None);
    };
    match parse(said.trim_matches(['*', '_', '`', ' '])) {
        Ok(schedule) => (rest.trim_end().to_string(), Some(schedule)),
        Err(_) => (text.to_string(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(names: &[&str], at: &str) -> Schedule {
        Schedule { when: When::Days { days: names.iter().map(|day| day.to_string()).collect(), at: at.into() }, zone: String::new() }
    }

    #[test]
    fn reads_what_agents_write() {
        assert_eq!(parse("weekdays 07:30").unwrap(), days(&DAYS[..5], "07:30"));
        assert_eq!(parse("Daily at 7:30").unwrap(), days(&DAYS, "07:30"));
        assert_eq!(parse("every day 18:00").unwrap(), days(&DAYS, "18:00"));
        assert_eq!(parse("Mon, Wed and Fri at 6pm").unwrap(), days(&["mon", "wed", "fri"], "18:00"));
        assert_eq!(parse("fridays 09:00").unwrap(), days(&["fri"], "09:00"));
        assert_eq!(parse("sunday monday 12am").unwrap(), days(&["mon", "sun"], "00:00"));
        assert_eq!(parse("2026-12-10 07:30").unwrap().when, When::Once { date: "2026-12-10".into(), at: "07:30".into() });
        assert_eq!(parse("once 2026-12-10 at 7:05").unwrap().when, When::Once { date: "2026-12-10".into(), at: "07:05".into() });
        assert_eq!(parse("every 3 hours").unwrap().when, When::Every { hours: 3 });
        assert_eq!(parse("every hour").unwrap().when, When::Every { hours: 1 });
        assert_eq!(parse("every 2h").unwrap().when, When::Every { hours: 2 });
        for refused in ["", "soon", "tomorrow morning", "weekdays", "mon 25:00", "every 0 hours", "every 400 hours", "2026-13-40 07:00", "funday 07:00"] {
            assert!(parse(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn words_read_back_the_same() {
        for said in ["weekdays 07:30", "daily 07:30", "weekends 10:00", "mon wed fri 18:00", "2026-12-10 07:30", "every hour", "every 3 hours"] {
            let schedule = parse(said).unwrap();
            assert_eq!(words(&schedule), said);
            assert_eq!(parse(&words(&schedule)).unwrap(), schedule);
        }
    }

    #[test]
    fn a_signed_schedule_names_a_known_zone() {
        let mut schedule = parse("weekdays 07:30").unwrap();
        assert!(check(&schedule, true).is_err());
        schedule.zone = "Europe/Amsterdam".into();
        assert!(check(&schedule, true).is_ok());
        schedule.zone = "Mars/Olympus".into();
        assert!(check(&schedule, true).is_err());
    }

    fn at(zone: &str, text: &str) -> i64 {
        text.parse::<civil::DateTime>().unwrap().to_zoned(TimeZone::get(zone).unwrap()).unwrap().timestamp().as_second()
    }

    #[test]
    fn the_next_run_follows_the_days_in_the_users_zone() {
        let mut schedule = parse("weekdays 07:30").unwrap();
        schedule.zone = "Europe/Amsterdam".into();
        // A Friday evening runs next on Monday morning.
        let friday = at("Europe/Amsterdam", "2026-12-11T20:00");
        assert_eq!(next_run(&schedule, friday).unwrap(), Some(at("Europe/Amsterdam", "2026-12-14T07:30")));
        // Before its time on a weekday, the same day; at its time exactly, the next.
        assert_eq!(next_run(&schedule, at("Europe/Amsterdam", "2026-12-14T07:00")).unwrap(), Some(at("Europe/Amsterdam", "2026-12-14T07:30")));
        assert_eq!(next_run(&schedule, at("Europe/Amsterdam", "2026-12-14T07:30")).unwrap(), Some(at("Europe/Amsterdam", "2026-12-15T07:30")));
        // The same wall-clock time in another zone is another moment.
        schedule.zone = "America/New_York".into();
        assert_eq!(next_run(&schedule, friday).unwrap(), Some(at("America/New_York", "2026-12-14T07:30")));
    }

    #[test]
    fn daylight_saving_keeps_the_time_of_day() {
        let mut schedule = parse("daily 07:30").unwrap();
        schedule.zone = "Europe/Amsterdam".into();
        // Clocks go forward on 29 March 2026 at 02:00.
        let before = at("Europe/Amsterdam", "2026-03-28T08:00");
        assert_eq!(next_run(&schedule, before).unwrap(), Some(at("Europe/Amsterdam", "2026-03-29T07:30")));
        // A time inside the gap runs just after it, once.
        let mut gap = parse("daily 02:30").unwrap();
        gap.zone = "Europe/Amsterdam".into();
        assert_eq!(next_run(&gap, before).unwrap(), Some(at("Europe/Amsterdam", "2026-03-29T03:30")));
    }

    #[test]
    fn a_one_off_runs_once_and_hours_count_on() {
        let mut once = parse("2026-12-10 07:30").unwrap();
        once.zone = "Europe/Amsterdam".into();
        let moment = at("Europe/Amsterdam", "2026-12-10T07:30");
        assert_eq!(next_run(&once, moment - 60).unwrap(), Some(moment));
        assert_eq!(next_run(&once, moment).unwrap(), None);
        let every = parse("every 3 hours").unwrap();
        assert_eq!(next_run(&every, 1_000).unwrap(), Some(1_000 + 3 * 3600));
    }

    #[test]
    fn a_last_line_proposes_the_times() {
        let (rest, schedule) = split("## Check the build\n\nLook at CI and tell me.\n\nSchedule: weekdays 07:30\n");
        assert_eq!(rest, "## Check the build\n\nLook at CI and tell me.");
        assert_eq!(schedule, Some(parse("weekdays 07:30").unwrap()));
        assert_eq!(split("Do it.\n**Schedule:** every 2 hours").1, Some(parse("every 2 hours").unwrap()));
        // Anything else stays as it was.
        let plain = "## Fix it\n\nSchedule: whenever you like";
        assert_eq!(split(plain), (plain.to_string(), None));
        assert_eq!(split("No times here.").1, None);
    }
}
