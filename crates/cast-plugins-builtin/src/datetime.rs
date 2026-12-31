//! Offline calendar and world-clock answers. Only the caller supplies the instant.
use super::*;
use cast_calc::CalcResult;
use jiff::civil::{Date, Time, Weekday};
use jiff::tz::{Offset, TimeZone};
use jiff::{Span, Timestamp, Zoned};
use std::sync::LazyLock;

const ID: &str = "builtin.datetime";

struct DateTimePlugin(Option<TimeZone>);

pub(super) fn plugin(
    _config: &AeroCastConfig,
    _backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    // Load the platform's IANA data outside the keystroke path.
    LazyLock::force(&ZONES);
    Box::new(DateTimePlugin(None))
}

impl BuiltinPlugin for DateTimePlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Date & Time",
            "Calendar arithmetic, Unix timestamps and world clocks",
            vec![CommandContribution {
                id: "inline".into(),
                title: "Date & Time Calculator".into(),
                subtitle: None,
                mode: CommandMode::InlineProvider,
                keywords: vec!["date".into(), "time".into(), "timezone".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        )
    }

    fn inline_query(&self, query: &str, wall_now: SimWallTime) -> Option<InlineProviderResult> {
        let now = Timestamp::from_second(wall_now.epoch_secs()).ok()?;
        let local = self.0.clone().unwrap_or_else(TimeZone::system);
        let result = evaluate(query, now, &local)?;
        let mut answer = inline_answer(ID, result);
        let value = answer.copy_value.clone();
        match answer.item.accessories[0].text.as_str() {
            "Date" => {
                if let Ok(date) = value.parse::<Date>() {
                    alternate_value(&mut answer, "copy-long-date", "Copy Long Date", &date.strftime("%B %-d, %Y").to_string());
                    alternate_value(&mut answer, "copy-weekday", "Copy Weekday", &date.strftime("%A").to_string());
                }
            }
            "Time" => {
                if let Some((date, rest)) = value.split_once(' ')
                    && let Some((time, offset)) = rest.split_once(' ')
                {
                    alternate_value(&mut answer, "copy-date", "Copy Date", date);
                    alternate_value(&mut answer, "copy-time", "Copy Time", time);
                    alternate_value(&mut answer, "copy-iso8601", "Copy ISO 8601", &format!("{date}T{time}{offset}"));
                }
            }
            "Unix time" => {
                if let Ok(seconds) = value.parse::<i64>() {
                    alternate_value(&mut answer, "copy-unix-ms", "Copy Unix Milliseconds", &(seconds * 1000).to_string());
                } else if let Ok(timestamp) = value.parse::<Timestamp>() {
                    alternate_value(&mut answer, "copy-unix-seconds", "Copy Unix Seconds", &timestamp.as_second().to_string());
                }
            }
            _ => {}
        }
        Some(answer)
    }
}

static ZONES: LazyLock<BTreeMap<String, TimeZone>> = LazyLock::new(|| {
    let mut zones = BTreeMap::new();
    for (name, aliases) in [
        (
            "America/New_York",
            "ny|nyc|et|eastern|boston|miami|washington dc",
        ),
        ("America/Chicago", "ct|central|dallas"),
        ("America/Denver", "mt|mountain"),
        (
            "America/Los_Angeles",
            "la|pt|pacific|sf|san francisco|seattle",
        ),
        ("America/Phoenix", "arizona"),
        ("America/Toronto", "montreal"),
        ("America/Vancouver", ""),
        ("America/Mexico_City", ""),
        ("America/Sao_Paulo", "são paulo"),
        ("Pacific/Honolulu", "hawaii"),
        ("Europe/London", "uk"),
        ("Europe/Dublin", ""),
        ("Europe/Paris", ""),
        ("Europe/Berlin", ""),
        ("Europe/Amsterdam", ""),
        ("Europe/Madrid", ""),
        ("Europe/Rome", ""),
        ("Europe/Zurich", ""),
        ("Europe/Stockholm", ""),
        ("Europe/Warsaw", ""),
        ("Europe/Kyiv", "kiev"),
        ("Europe/Istanbul", ""),
        ("Europe/Moscow", ""),
        ("Africa/Cairo", ""),
        ("Africa/Johannesburg", "cape town"),
        ("Africa/Nairobi", ""),
        ("Africa/Lagos", ""),
        ("Asia/Dubai", ""),
        (
            "Asia/Kolkata",
            "india|mumbai|delhi|new delhi|bangalore|bengaluru",
        ),
        ("Asia/Kathmandu", ""),
        ("Asia/Bangkok", ""),
        ("Asia/Singapore", "sg"),
        ("Asia/Shanghai", "beijing|china"),
        ("Asia/Hong_Kong", "hk"),
        ("Asia/Taipei", ""),
        ("Asia/Tokyo", "japan"),
        ("Asia/Seoul", ""),
        ("Asia/Manila", ""),
        ("Australia/Sydney", ""),
        ("Australia/Melbourne", ""),
        ("Australia/Brisbane", ""),
        ("Australia/Perth", ""),
        ("Pacific/Auckland", "nz|new zealand"),
    ] {
        if let Ok(zone) = TimeZone::get(name) {
            let key = name.to_ascii_lowercase();
            let city = key.rsplit('/').next().unwrap_or(name).replace('_', " ");
            zones.insert(city, zone.clone());
            zones.insert(key, zone.clone());
            for alias in aliases.split('|').filter(|s| !s.is_empty()) {
                zones.insert(alias.into(), zone.clone());
            }
        }
    }
    zones
});

fn zone(name: &str, local: &TimeZone) -> Option<TimeZone> {
    if let Some(offset) = name
        .strip_prefix("utc")
        .or_else(|| name.strip_prefix("gmt"))
        && offset.starts_with(['+', '-'])
    {
        let unsigned = &offset[1..];
        let (hour, minute) = unsigned.split_once(':').unwrap_or((unsigned, "00"));
        if hour.len() > 2
            || minute.len() != 2
            || !hour
                .bytes()
                .chain(minute.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let hour = hour.parse::<i32>().ok()?;
        let minute = minute.parse::<i32>().ok()?;
        if hour > 23 || minute > 59 {
            return None;
        }
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        return Some(TimeZone::fixed(
            Offset::from_seconds(sign * (hour * 3600 + minute * 60)).ok()?,
        ));
    }
    let minutes = match name {
        "local" | "here" => return Some(local.clone()),
        "utc" | "gmt" | "z" => return Some(TimeZone::UTC),
        "pst" => -480,
        "pdt" | "mst" => -420,
        "mdt" | "cst" => -360,
        "cdt" | "est" => -300,
        "edt" => -240,
        "bst" | "cet" => 60,
        "cest" | "eet" => 120,
        "eest" => 180,
        "ist" => 330,
        "sgt" | "hkt" => 480,
        "jst" | "kst" => 540,
        "aest" => 600,
        "aedt" => 660,
        _ => return ZONES.get(name).cloned(),
    };
    Some(TimeZone::fixed(Offset::from_seconds(minutes * 60).ok()?))
}

fn date(s: &str, today: Date) -> Option<Date> {
    date_in_direction(s, today, 1)
}

fn date_in_direction(s: &str, today: Date, direction: i32) -> Option<Date> {
    match s {
        "today" | "now" => return Some(today),
        "tomorrow" => return today.tomorrow().ok(),
        "yesterday" => return today.yesterday().ok(),
        "christmas" | "christmas day" | "new year" | "new year's day" | "halloween" => {
            let (month, day) = match s {
                "halloween" => (10, 31),
                "christmas" | "christmas day" => (12, 25),
                _ => (1, 1),
            };
            let this_year = Date::new(today.year(), month, day).ok()?;
            return if (direction > 0 && this_year < today) || (direction < 0 && this_year > today) {
                Date::new(today.year() + direction as i16, month, day).ok()
            } else {
                Some(this_year)
            };
        }
        _ if s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' => {
            return s.parse().ok();
        }
        _ => {}
    }
    let (modifier, name) = s.split_once(' ').unwrap_or(("", s));
    let weekday = match name {
        "monday" | "mon" => Weekday::Monday,
        "tuesday" | "tue" => Weekday::Tuesday,
        "wednesday" | "wed" => Weekday::Wednesday,
        "thursday" | "thu" => Weekday::Thursday,
        "friday" | "fri" => Weekday::Friday,
        "saturday" | "sat" => Weekday::Saturday,
        "sunday" | "sun" => Weekday::Sunday,
        _ => return None,
    };
    match modifier {
        "" | "this" if today.weekday() == weekday => Some(today),
        "" => today.nth_weekday(direction, weekday).ok(),
        "this" | "next" => today.nth_weekday(1, weekday).ok(),
        "last" => today.nth_weekday(-1, weekday).ok(),
        _ => None,
    }
}

fn clock(s: &str) -> Option<Time> {
    let (text, meridiem) = match s {
        "noon" => return Time::new(12, 0, 0, 0).ok(),
        "midnight" => return Some(Time::MIN),
        _ if s.ends_with("am") || s.ends_with("pm") => {
            (s[..s.len() - 2].trim_end(), Some(s.ends_with("pm")))
        }
        _ if s.contains(':') => (s, None),
        _ => return None,
    };
    let mut parts = text.split(':');
    let hour = parts.next()?;
    if hour.len() > 2 || !hour.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut hour: i8 = hour.parse().ok()?;
    if let Some(pm) = meridiem {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if pm { 12 } else { 0 };
    }
    let mut component = || {
        let digits = parts.next().unwrap_or("00");
        (digits.len() == 2 && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse::<i8>().ok())?
    };
    let time = Time::new(hour, component()?, component()?, 0).ok()?;
    parts.next().is_none().then_some(time)
}

// The date of an unqualified clock belongs to its source zone, even when
// the local date or the destination date is different.
fn source(s: &str, now: Timestamp, local: &TimeZone) -> Option<Zoned> {
    if matches!(s, "now" | "time" | "time now") {
        return Some(now.to_zoned(local.clone()));
    }
    let (mut text, mut tz) = (s, local.clone());
    for (index, _) in s.match_indices(' ') {
        if let Some(found) = zone(&s[index + 1..], local) {
            text = &s[..index];
            tz = found;
            break;
        }
    }
    let today = tz.to_datetime(now).date();
    let (day, time) = if let Some(time) = clock(text) {
        (today, time)
    } else {
        text.match_indices(' ')
            .find_map(|(i, _)| Some((date(&text[..i], today)?, clock(&text[i + 1..])?)))?
    };
    tz.to_ambiguous_zoned(day.to_datetime(time))
        .unambiguous()
        .ok()
}

// Calendar spans preserve wall time; clock spans count elapsed time.
fn duration(s: &str, sign: i64) -> Option<(Span, bool)> {
    let end = s.find(|c: char| !c.is_ascii_digit())?;
    let n = s[..end].parse::<i64>().ok()?.checked_mul(sign)?;
    let span = Span::new();
    Some(match s[end..].trim_start() {
        "year" | "years" | "y" => (span.try_years(n).ok()?, true),
        "month" | "months" | "mo" => (span.try_months(n).ok()?, true),
        "week" | "weeks" | "w" => (span.try_weeks(n).ok()?, true),
        "day" | "days" | "d" => (span.try_days(n).ok()?, true),
        "hour" | "hours" | "hr" | "hrs" | "h" => (span.try_hours(n).ok()?, false),
        "minute" | "minutes" | "min" | "mins" | "m" => (span.try_minutes(n).ok()?, false),
        "second" | "seconds" | "sec" | "secs" | "s" => (span.try_seconds(n).ok()?, false),
        _ => return None,
    })
}

fn shift(s: &str) -> Option<(&str, Span, bool)> {
    let (base, delta, sign) = if let Some((delta, base)) = s.split_once(" from ") {
        (base, delta, 1)
    } else if let Some(delta) = s.strip_suffix(" ago") {
        ("now", delta, -1)
    } else if let Some(delta) = s.strip_prefix("in ") {
        ("now", delta, 1)
    } else {
        let index = s.rfind(['+', '-'])?;
        let (base, delta) = s.split_at(index);
        (
            base.trim_end(),
            delta[1..].trim_start(),
            if delta.starts_with('-') { -1 } else { 1 },
        )
    };
    let (span, calendar) = duration(delta, sign)?;
    Some((base, span, calendar))
}

fn evaluate(query: &str, now: Timestamp, local: &TimeZone) -> Option<CalcResult> {
    if query.len() > 256 {
        return None;
    }
    let normalized = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let s = normalized.as_str();
    let answer = |category: &str, formatted: String, copy_value: String| CalcResult {
        expression: query.trim().into(),
        category: category.into(),
        formatted,
        copy_value,
    };
    let calendar = |d: Date| answer("Date", d.strftime("%A, %F").to_string(), d.to_string());
    let instant = |z: Zoned| {
        let text = z.strftime("%F %T %:z").to_string();
        answer("Time", text.clone(), text)
    };
    let today = local.to_datetime(now).date();
    if let Some(epoch) = s.strip_suffix(" to date") {
        let value = epoch.parse::<i64>().ok()?;
        let timestamp = if epoch.trim_start_matches('-').len() == 13 {
            Timestamp::from_millisecond(value).ok()?
        } else {
            Timestamp::from_second(value).ok()?
        };
        let text = timestamp.to_string();
        return Some(answer("Unix time", text.clone(), text));
    }
    if let Some(base) = s
        .strip_suffix(" to unix")
        .or_else(|| s.strip_suffix(" to timestamp"))
    {
        let timestamp = match date(base, today) {
            Some(d) if base != "now" => d.to_zoned(local.clone()).ok()?.timestamp(),
            _ => source(base, now, local)?.timestamp(),
        };
        let text = timestamp.as_second().to_string();
        return Some(answer("Unix time", text.clone(), text));
    }
    let days = |a: Date, b: Date| {
        let n = a.until(b).ok()?.get_days();
        let unit = if n.abs() == 1 { "day" } else { "days" };
        Some(answer("Duration", format!("{n} {unit}"), n.to_string()))
    };
    if let Some(end) = s
        .strip_prefix("days until ")
        .or_else(|| s.strip_prefix("days till "))
    {
        return days(today, date(end, today)?);
    }
    if let Some(start) = s.strip_prefix("days since ") {
        return days(date_in_direction(start, today, -1)?, today);
    }
    if let Some(pair) = s.strip_prefix("days between ") {
        let (a, b) = pair.split_once(" and ")?;
        return days(date(a, today)?, date(b, today)?);
    }
    if let Some((base, span, is_calendar)) = shift(s) {
        if is_calendar && let Some(d) = date(base, today) {
            return Some(calendar(d.checked_add(span).ok()?));
        }
        let start = if base != "now"
            && let Some(d) = date(base, today)
        {
            d.to_zoned(local.clone()).ok()?
        } else {
            source(base, now, local)?
        };
        return Some(instant(start.checked_add(span).ok()?));
    }
    if let Some((base, target)) = s.split_once(" in ").or_else(|| s.split_once(" to ")) {
        let target = zone(target, local)?;
        return Some(instant(
            source(base, now, local)?.timestamp().to_zoned(target),
        ));
    }
    if s != "now"
        && !matches!(s, "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun")
        && let Some(d) = date(s, today)
    {
        return Some(calendar(d));
    }
    if s == "time" {
        return None;
    }
    Some(instant(source(s, now, local)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(query: &str, instant: &str) -> CalcResult {
        evaluate(query, instant.parse().unwrap(), &TimeZone::UTC)
            .unwrap_or_else(|| panic!("no answer for {query}"))
    }

    #[test]
    fn inline_uses_injected_clock() {
        let plugin = DateTimePlugin(Some(TimeZone::UTC));
        let result = plugin
            .inline_query("now", SimWallTime(1_700_000_000))
            .unwrap();
        assert_eq!(result.plugin_id, PluginId::new(ID));
        assert_eq!(result.copy_value, "2023-11-14 22:13:20 +00:00");
        assert_eq!(result.action_values["copy-iso8601"], "2023-11-14T22:13:20+00:00");
        let date = plugin.inline_query("today", SimWallTime(1_700_000_000)).unwrap();
        assert_eq!(date.action_values["copy-weekday"], "Tuesday");
        assert!(date.item.actions.iter().any(|a| a.id.0 == "copy-formatted"));
        assert!(plugin.inline_query("now", SimWallTime(i64::MAX)).is_none());
    }

    #[test]
    fn source_date_and_dst_are_zone_specific() {
        // US daylight saving has begun but the UK is still on GMT.
        let now = "2024-03-18T01:00:00Z";
        assert_eq!(
            at("5pm NYC in London", now).formatted,
            "2024-03-17 21:00:00 +00:00"
        );
        assert_eq!(
            at("5 pm New York to Europe/London", now),
            CalcResult {
                expression: "5 pm New York to Europe/London".into(),
                ..at("5pm NYC in London", now)
            }
        );
        assert_eq!(
            at("time in Tokyo", now).formatted,
            "2024-03-18 10:00:00 +09:00"
        );
        assert_eq!(
            at("3pm EST to PST", now).formatted,
            "2024-03-17 12:00:00 -08:00"
        );
        assert_eq!(
            at("now in UTC+05:30", now).formatted,
            "2024-03-18 06:30:00 +05:30"
        );
    }

    #[test]
    fn calendar_and_elapsed_time() {
        let now = "2024-01-01T23:50:00Z";
        for (query, expected) in [
            ("days until Christmas", "359"),
            ("days since Christmas", "7"),
            ("days between 2024-02-28 and 2024-03-01", "2"),
            ("90 days from today", "2024-03-31"),
            ("now + 45 days", "2024-02-15"),
            ("2024-01-31 + 1 month", "2024-02-29"),
            ("next Monday", "2024-01-08"),
            ("last friday", "2023-12-29"),
            ("days until Monday", "0"),
            ("in 20 minutes", "2024-01-02 00:10:00 +00:00"),
            ("11:30pm + 2h", "2024-01-02 01:30:00 +00:00"),
            ("12am-30m", "2023-12-31 23:30:00 +00:00"),
            (
                "2024-03-10 1:30am NYC + 1 hour",
                "2024-03-10 03:30:00 -04:00",
            ),
            ("1700000000 to date", "2023-11-14T22:13:20Z"),
            ("1700000000000 to date", "2023-11-14T22:13:20Z"),
            ("1970-01-01 to unix", "0"),
        ] {
            assert_eq!(at(query, now).copy_value, expected, "{query}");
        }
    }

    #[test]
    fn rejects_bad_inputs_and_ambiguous_local_times() {
        for query in [
            "2024-03-10 2:30am NYC in London",
            "2024-11-03 1:30am NYC in London",
            "days until 2023-02-29",
            "25:00 UTC in Tokyo",
            "13pm to London",
            "now + 9223372036854775807 days",
            "time in unknown",
            "time in ../etc/passwd",
            "東京 🕛",
            "1 + 2",
            "42",
            "5 m to ft",
            "now please",
        ] {
            assert!(
                evaluate(query, Timestamp::UNIX_EPOCH, &TimeZone::UTC).is_none(),
                "{query}"
            );
        }
    }

    #[test]
    fn multi_word_date_time_unicode_cities_and_no_greedy_bare_tokens() {
        let now = "2024-03-18T01:00:00Z";
        assert_eq!(
            at("next monday 5pm in London", now).formatted,
            "2024-03-25 17:00:00 +00:00"
        );
        assert_eq!(
            at("christmas day 9am", now).formatted,
            "2024-12-25 09:00:00 +00:00"
        );
        assert_eq!(
            at("time in SÃO PAULO", now).formatted,
            "2024-03-17 22:00:00 -03:00"
        );
        assert_eq!(at("time now", now).formatted, "2024-03-18 01:00:00 +00:00");
        assert_eq!(at("next mon", now).copy_value, "2024-03-25");
        assert_eq!(at("monday", now).copy_value, "2024-03-18");
        for greedy in ["time", "mon", "tue", "wed", "thu", "fri", "sat", "sun"] {
            assert!(
                evaluate(greedy, now.parse().unwrap(), &TimeZone::UTC).is_none(),
                "{greedy}"
            );
        }
    }
}
