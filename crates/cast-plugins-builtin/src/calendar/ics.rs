use super::{TimeZone, Timestamp, ToSpan, Url, meeting, safe_https_url};
use jiff::{
    Span, Zoned,
    civil::{Date, DateTime, Time},
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WebCalendarKind {
    Google,
    Outlook,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OpenApp {
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    AppleCalendar,
    Web {
        app_name: String,
        url: Option<String>,
        kind: Option<WebCalendarKind>,
    },
}

impl OpenApp {
    pub(super) fn app_name(&self) -> &str {
        match self {
            Self::AppleCalendar => "Apple Calendar",
            Self::Web { app_name, .. } => app_name.as_str(),
        }
    }

    pub(super) fn resolve_url(&self, start: &Zoned) -> Option<String> {
        match self {
            Self::AppleCalendar => None,
            Self::Web { url, kind, .. } => {
                if let Some(url) = url {
                    return Some(url.clone());
                }
                match kind {
                    Some(WebCalendarKind::Google) => {
                        let day = start.date();
                        Some(format!(
                            "https://calendar.google.com/calendar/r/day/{}/{}/{}",
                            day.year(),
                            day.month(),
                            day.day()
                        ))
                    }
                    Some(WebCalendarKind::Outlook) => {
                        Some("https://outlook.office365.com/calendar/view/day".into())
                    }
                    None => None,
                }
            }
        }
    }
}

pub(super) struct Event {
    pub title: String,
    pub location: String,
    pub description: String,
    pub link: Option<Url>,
    pub web_link: Option<Url>,
    pub uid: Option<String>,
    pub calendar_name: Option<String>,
    pub open_app: Option<OpenApp>,
    pub all_day: bool,
    start: Zoned,
    duration: Span,
    rule: Option<Rule>,
    excluded: BTreeSet<Timestamp>,
    extra: BTreeSet<Timestamp>,
}

struct Field<'a> {
    name: &'a str,
    params: &'a str,
    value: &'a str,
}

fn split_params(params: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (i, c) in params.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&params[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < params.len() {
        out.push(&params[start..]);
    }
    out
}

fn windows_tz(name: &str) -> Option<&'static str> {
    Some(match name {
        "UTC" | "Coordinated Universal Time" | "Etc/UTC" => "UTC",
        "Dateline Standard Time" => "Etc/GMT+12",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "Alaskan Standard Time" => "America/Anchorage",
        "Pacific Standard Time" => "America/Los_Angeles",
        "US Mountain Standard Time" => "America/Phoenix",
        "Mountain Standard Time" => "America/Denver",
        "Central Standard Time" => "America/Chicago",
        "Central America Standard Time" => "America/Guatemala",
        "Eastern Standard Time" => "America/New_York",
        "US Eastern Standard Time" => "America/Indiana/Indianapolis",
        "Atlantic Standard Time" => "America/Halifax",
        "Newfoundland Standard Time" => "America/St_Johns",
        "SA Eastern Standard Time" => "America/Cayenne",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "Argentina Standard Time" => "America/Argentina/Buenos_Aires",
        "GMT Standard Time" => "Europe/London",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "GTB Standard Time" => "Europe/Bucharest",
        "FLE Standard Time" => "Europe/Kiev",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "Israel Standard Time" => "Asia/Jerusalem",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Russian Standard Time" => "Europe/Moscow",
        "Turkey Standard Time" => "Europe/Istanbul",
        "Arabian Standard Time" => "Asia/Dubai",
        "Arab Standard Time" => "Asia/Riyadh",
        "India Standard Time" => "Asia/Kolkata",
        "SE Asia Standard Time" => "Asia/Bangkok",
        "Singapore Standard Time" => "Asia/Singapore",
        "China Standard Time" => "Asia/Shanghai",
        "Taipei Standard Time" => "Asia/Taipei",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Korea Standard Time" => "Asia/Seoul",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "AUS Central Standard Time" => "Australia/Darwin",
        "W. Australia Standard Time" => "Australia/Perth",
        "New Zealand Standard Time" => "Pacific/Auckland",
        _ => return None,
    })
}

fn resolve_tz(raw: &str) -> Option<TimeZone> {
    let trimmed = raw.trim_matches('"').trim();
    if let Some(iana) = windows_tz(trimmed)
        && let Ok(tz) = TimeZone::get(iana)
    {
        return Some(tz);
    }
    if let Ok(tz) = TimeZone::get(trimmed) {
        return Some(tz);
    }
    if let Some(mut rest) = trimmed.strip_prefix('/') {
        loop {
            if let Ok(tz) = TimeZone::get(rest) {
                return Some(tz);
            }
            if let Some(iana) = windows_tz(rest)
                && let Ok(tz) = TimeZone::get(iana)
            {
                return Some(tz);
            }
            let Some((_, next)) = rest.split_once('/') else {
                break;
            };
            rest = next;
        }
    }
    None
}

impl<'a> Field<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        // Quoted parameters can contain colons (e.g. ALTREP).
        let mut quoted = false;
        let i = line.find(|c| {
            if c == '"' {
                quoted = !quoted;
            }
            c == ':' && !quoted
        })?;
        let (name, params) = line[..i].split_once(';').unwrap_or((&line[..i], ""));
        Some(Self {
            name,
            params,
            value: &line[i + 1..],
        })
    }

    fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    fn zone(&self, default: &TimeZone) -> Option<TimeZone> {
        for (key, value) in split_params(self.params)
            .into_iter()
            .filter_map(|p| p.split_once('='))
        {
            if key.eq_ignore_ascii_case("TZID") {
                return resolve_tz(value);
            }
        }
        Some(default.clone())
    }
}

fn date(value: &str, zone: &TimeZone) -> Option<Zoned> {
    let (value, zone) = if let Some(v) = value.strip_suffix('Z') {
        (v, TimeZone::UTC)
    } else {
        (value, zone.clone())
    };
    let dt = match value.len() {
        8 => Date::strptime("%Y%m%d", value).ok()?.at(0, 0, 0, 0),
        15 => DateTime::strptime("%Y%m%dT%H%M%S", value).ok()?,
        _ => return None,
    };
    dt.to_zoned(zone).ok()
}

fn until_date(value: &str, zone: &TimeZone) -> Option<Zoned> {
    let (value, zone) = if let Some(v) = value.strip_suffix('Z') {
        (v, TimeZone::UTC)
    } else {
        (value, zone.clone())
    };
    let dt = match value.len() {
        8 => Date::strptime("%Y%m%d", value).ok()?.at(23, 59, 59, 0),
        15 => DateTime::strptime("%Y%m%dT%H%M%S", value).ok()?,
        _ => return None,
    };
    dt.to_zoned(zone).ok()
}

fn text(s: &str) -> String {
    let mut escaped = false;
    s.chars()
        .filter_map(|c| {
            if escaped {
                escaped = false;
                if matches!(c, 'n' | 'N') {
                    return Some(' ');
                }
            } else if c == '\\' {
                escaped = true;
                return None;
            }
            (!c.is_control()).then_some(c)
        })
        .collect()
}

pub(super) fn parse(
    source: &str,
    local: &TimeZone,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Event>, String> {
    let mut events = Vec::new();
    let mut replacements: BTreeMap<&str, BTreeSet<Timestamp>> = BTreeMap::new();
    let mut lines = Vec::<String>::new();
    // Unfold before interpreting values or splitting parameters.
    for line in source.trim_start_matches('\u{feff}').lines() {
        if cancelled() {
            return Ok(vec![]);
        }
        if let Some(rest) = line.strip_prefix([' ', '\t'])
            && let Some(last) = lines.last_mut()
        {
            last.push_str(rest);
        } else {
            if lines.len() >= 200_000 {
                return Err("Too many calendar properties".into());
            }
            lines.push(line.to_owned());
        }
    }
    let mut fields = Vec::new();
    let mut depth = 0;
    let mut calendar = false;
    let mut cancellation = false;
    for line in &lines {
        if cancelled() {
            return Ok(vec![]);
        }
        let Some(field) = Field::parse(line) else {
            continue;
        };
        if field.is("BEGIN") {
            if field.value.eq_ignore_ascii_case("VCALENDAR") {
                calendar = true;
                cancellation = false;
            }
            if depth > 0 || field.value.eq_ignore_ascii_case("VEVENT") {
                depth += 1;
            }
        } else if depth == 0 && field.is("METHOD") {
            cancellation = field.value.trim().eq_ignore_ascii_case("CANCEL");
        } else if field.is("END") && depth > 0 {
            depth -= 1;
            if depth == 0 {
                if field.value.eq_ignore_ascii_case("VEVENT") {
                    let get = |key: &str| fields.iter().find(|p: &&Field<'_>| p.is(key));
                    let uid = get("UID").map(|p| p.value);
                    let replacement = get("RECURRENCE-ID");
                    if let (Some(uid), Some(id)) = (uid, replacement)
                        && let Some(zone) = id.zone(local)
                        && let Some(original) = date(id.value, &zone)
                    {
                        replacements
                            .entry(uid)
                            .or_default()
                            .insert(original.timestamp());
                    }
                    if !cancellation
                        && !get("STATUS")
                            .is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED"))
                        && let Some(event) = Event::from_fields(&fields, local)
                    {
                        events.push((uid.filter(|_| replacement.is_none()), event));
                    }
                }
                fields.clear();
            }
        } else if depth == 1 {
            fields.push(field);
        }
    }
    if !calendar {
        return Err("Expected an iCalendar (.ics) file".into());
    }
    Ok(events
        .into_iter()
        .map(|(uid, mut event)| {
            if let Some(exceptions) = uid.and_then(|id| replacements.remove(id)) {
                event.excluded.extend(exceptions);
            }
            event
        })
        .collect())
}

impl Event {
    fn from_fields(fields: &[Field<'_>], local: &TimeZone) -> Option<Self> {
        let get = |key: &str| fields.iter().find(|p| p.is(key));
        let first = get("DTSTART")?;
        let all_day = first.value.len() == 8;
        let start = date(first.value, &first.zone(local)?)?;
        let zone = start.time_zone();
        let duration = if let Some(end) = get("DTEND") {
            let end = date(end.value, &end.zone(local)?)?;
            if all_day {
                let days = end.date().duration_since(start.date()).as_secs() / 86400;
                if days < 0 {
                    return None;
                }
                days.max(1).days()
            } else {
                end.duration_since(&start).as_secs().seconds()
            }
        } else if let Some(d) = get("DURATION") {
            d.value.parse::<Span>().ok()?
        } else if all_day {
            1.day()
        } else {
            Span::new()
        };
        if duration.is_negative() {
            return None;
        }
        let mut excluded = BTreeSet::new();
        let mut extra = BTreeSet::new();
        for p in fields {
            let dates = if p.is("EXDATE") {
                &mut excluded
            } else if p.is("RDATE") {
                &mut extra
            } else {
                continue;
            };
            let Some(tz) = p.zone(zone) else {
                continue;
            };
            for v in p.value.split(',') {
                if let Some(parsed) = date(v.trim(), &tz) {
                    dates.insert(parsed.timestamp());
                }
            }
        }
        let title = get("SUMMARY")
            .map(|p| text(p.value).chars().take(512).collect::<String>())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Untitled event".into());
        let location = get("LOCATION")
            .map(|p| text(p.value).chars().take(4096).collect::<String>())
            .unwrap_or_default();
        let description = get("DESCRIPTION")
            .map(|p| text(p.value))
            .unwrap_or_default();
        let link = ["CONFERENCE", "X-GOOGLE-CONFERENCE", "URL"]
            .iter()
            .filter_map(|k| get(k))
            .find_map(|p| meeting(&text(p.value)))
            .or_else(|| {
                [location.as_str(), description.as_str()]
                    .into_iter()
                    .flat_map(str::split_whitespace)
                    .find_map(|s| {
                        meeting(s.trim_matches(['<', '>', '(', ')', '[', ']', ',', '.', '"']))
                    })
            });
        let web_link = get("URL")
            .and_then(|p| safe_https_url(&text(p.value)))
            .filter(|u| link.as_ref() != Some(u))
            .or_else(|| {
                [location.as_str(), description.as_str()]
                    .into_iter()
                    .flat_map(str::split_whitespace)
                    .find_map(|s| {
                        safe_https_url(
                            s.trim_matches(['<', '>', '(', ')', '[', ']', ',', '.', '"']),
                        )
                        .filter(|u| link.as_ref() != Some(u))
                    })
            });
        let uid = get("UID")
            .map(|p| text(p.value).trim().chars().take(512).collect::<String>())
            .filter(|s| !s.is_empty());
        let rule = get("RRULE").and_then(|p| Rule::parse(p.value, zone));
        Some(Self {
            title,
            location,
            description,
            link,
            web_link,
            uid,
            calendar_name: None,
            open_app: None,
            all_day,
            start,
            duration,
            rule,
            excluded,
            extra,
        })
    }

    pub(super) fn from_external(
        title: String,
        location: String,
        description: String,
        all_day: bool,
        start: Zoned,
        end: Zoned,
    ) -> Option<Self> {
        let duration = if all_day {
            let days = (end.date().duration_since(start.date()).as_secs() / 86400).max(1);
            days.days()
        } else {
            let secs = end.duration_since(&start).as_secs();
            if secs < 0 {
                return None;
            }
            secs.seconds()
        };
        let clean = |s: &str, max: usize| -> String {
            cast_core::sanitize_bidi_and_controls(s)
                .chars()
                .take(max)
                .collect()
        };
        let title = clean(&title, 512);
        let title = if title.trim().is_empty() {
            "Untitled event".into()
        } else {
            title
        };
        let link = [location.as_str(), description.as_str()]
            .into_iter()
            .flat_map(|s| {
                s.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
            })
            .find_map(|s| {
                meeting(
                    &s.trim_matches(['(', ')', '[', ']', ',', '.'])
                        .replace("&amp;", "&"),
                )
            });
        let web_link = [location.as_str(), description.as_str()]
            .into_iter()
            .flat_map(|s| {
                s.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
            })
            .find_map(|s| {
                safe_https_url(
                    &s.trim_matches(['(', ')', '[', ']', ',', '.'])
                        .replace("&amp;", "&"),
                )
                .filter(|u| link.as_ref() != Some(u))
            });
        let location = clean(&location, 4096);
        let description = clean(&description, 16384);
        Some(Self {
            title,
            location,
            description,
            link,
            web_link,
            uid: None,
            calendar_name: None,
            open_app: None,
            all_day,
            start,
            duration,
            rule: None,
            excluded: BTreeSet::new(),
            extra: BTreeSet::new(),
        })
    }

    pub(super) fn visit(
        &self,
        now: Timestamp,
        until: Timestamp,
        cancelled: &dyn Fn() -> bool,
        budget: &mut usize,
        mut emit: impl FnMut(Timestamp, Timestamp),
    ) -> Result<(), String> {
        let zone = self.start.time_zone();
        let mut show = |start: &Zoned| {
            let t = start.timestamp();
            if t < until
                && !self.excluded.contains(&t)
                && let Ok(end) = start.checked_add(self.duration)
                && (t >= now || end.timestamp() > now)
            {
                emit(t, end.timestamp());
            }
        };
        for &t in self.extra.range(..until) {
            if cancelled() {
                return Ok(());
            }
            show(&t.to_zoned(zone.clone()));
        }
        if !self.extra.contains(&self.start.timestamp()) {
            show(&self.start);
        }
        let Some(rule) = &self.rule else {
            return Ok(());
        };
        let first = self.start.date();
        let mut day = first;
        // Unbounded series may have started decades ago. Seek near the window
        // in civil time, preserving the local hour across offset transitions.
        if rule.count.is_none()
            && let Ok(lower) = now.to_zoned(zone.clone()).checked_sub(self.duration)
            && let Ok(previous) = lower.date().yesterday()
        {
            day = day.max(previous);
        }
        let last = until.min(rule.until).to_zoned(zone.clone()).date();
        let mut count = 1;
        while day < last && rule.count.is_none_or(|n| count < n) {
            if cancelled() {
                return Ok(());
            }
            *budget = budget
                .checked_sub(1)
                .ok_or("Too many calendar recurrences")?;
            let Ok(next) = day.tomorrow() else { break };
            day = next;
            if !rule.matches(first, day) {
                continue;
            }
            let Ok(start) = DateTime::from_parts(day, self.start.time()).to_zoned(zone.clone())
            else {
                continue;
            };
            if start.timestamp() > rule.until {
                break;
            }
            count += 1;
            if !self.extra.contains(&start.timestamp()) {
                show(&start);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ByDay {
    ordinal: Option<i8>,
    weekday: i8,
}

struct Rule {
    frequency: String,
    interval: i64,
    count: Option<u32>,
    until: Timestamp,
    byday: Vec<ByDay>,
    bymonth: Vec<i8>,
    bymonthday: Vec<i8>,
    week_start: i8,
}

fn weekday(day: &str) -> Option<i8> {
    ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
        .iter()
        .position(|&v| v == day)
        .map(|i| i as i8)
}

fn parse_byday(token: &str) -> Option<ByDay> {
    let token = token.trim();
    if !token.is_ascii() || token.len() < 2 {
        return None;
    }
    let (prefix, wd) = token.split_at(token.len() - 2);
    let weekday = weekday(wd)?;
    let ordinal = if prefix.is_empty() {
        None
    } else {
        let n = prefix.parse::<i8>().ok()?;
        if n == 0 || !(-53..=53).contains(&n) {
            return None;
        }
        Some(n)
    };
    Some(ByDay { ordinal, weekday })
}

impl Rule {
    fn parse(s: &str, zone: &TimeZone) -> Option<Self> {
        let mut rule = Self {
            frequency: String::new(),
            interval: 1,
            count: None,
            until: Timestamp::MAX,
            byday: vec![],
            bymonth: vec![],
            bymonthday: vec![],
            week_start: 0,
        };
        for pair in s.to_ascii_uppercase().split(';') {
            let (key, v) = pair.split_once('=')?;
            match key {
                "FREQ" => rule.frequency = v.into(),
                "INTERVAL" => rule.interval = v.parse().ok()?,
                "COUNT" => rule.count = Some(v.parse().ok()?),
                "UNTIL" => rule.until = until_date(v, zone)?.timestamp(),
                "WKST" => rule.week_start = weekday(v)?,
                "BYDAY" => {
                    if v.len() > 256 {
                        return None;
                    }
                    rule.byday = v.split(',').map(parse_byday).collect::<Option<_>>()?;
                    if rule.byday.is_empty() {
                        return None;
                    }
                }
                "BYMONTH" => {
                    rule.bymonth = v
                        .split(',')
                        .map(|part| {
                            let m = part.parse::<i8>().ok()?;
                            (1..=12).contains(&m).then_some(m)
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if rule.bymonth.is_empty() || rule.bymonth.len() > 12 {
                        return None;
                    }
                }
                "BYMONTHDAY" => {
                    rule.bymonthday = v
                        .split(',')
                        .map(|part| {
                            let d = part.parse::<i8>().ok()?;
                            (d != 0 && (-31..=31).contains(&d)).then_some(d)
                        })
                        .collect::<Option<Vec<_>>>()?;
                    if rule.bymonthday.is_empty() || rule.bymonthday.len() > 31 {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        if rule.interval < 1 || rule.count == Some(0) {
            return None;
        }
        match rule.frequency.as_str() {
            "DAILY" | "WEEKLY" => {
                if rule.byday.iter().any(|b| b.ordinal.is_some()) {
                    return None;
                }
                Some(rule)
            }
            "MONTHLY" | "YEARLY" => Some(rule),
            _ => None,
        }
    }

    fn matches_byday(&self, day: Date) -> bool {
        let wd = day.weekday().to_monday_zero_offset();
        let monthly_scope = self.frequency == "MONTHLY" || !self.bymonth.is_empty();
        self.byday.iter().any(|b| {
            if b.weekday != wd {
                return false;
            }
            let Some(ord) = b.ordinal else {
                return true;
            };
            if monthly_scope {
                if ord > 0 {
                    ((day.day() - 1) / 7) + 1 == ord
                } else {
                    -(((day.days_in_month() - day.day()) / 7) + 1) == ord
                }
            } else if ord > 0 {
                ((day.day_of_year() - 1) / 7) + 1 == i16::from(ord)
            } else {
                -(((day.days_in_year() - day.day_of_year()) / 7) + 1) == i16::from(ord)
            }
        })
    }

    fn matches_monthday(&self, day: Date) -> bool {
        let dim = day.days_in_month();
        self.bymonthday.iter().any(|&d| {
            if d > 0 {
                day.day() == d
            } else {
                day.day() == dim + 1 + d
            }
        })
    }

    fn matches(&self, first: Date, day: Date) -> bool {
        if !self.bymonth.is_empty() && !self.bymonth.contains(&day.month()) {
            return false;
        }
        if !self.bymonthday.is_empty() && !self.matches_monthday(day) {
            return false;
        }
        if !self.byday.is_empty() && !self.matches_byday(day) {
            return false;
        }
        let days = day.duration_since(first).as_secs() / 86400;
        let years = i64::from(day.year()) - i64::from(first.year());
        match self.frequency.as_str() {
            "DAILY" => days % self.interval == 0,
            "WEEKLY" => {
                let offset =
                    (first.weekday().to_monday_zero_offset() - self.week_start).rem_euclid(7);
                (days + i64::from(offset)) / 7 % self.interval == 0
                    && (!self.byday.is_empty()
                        || !self.bymonthday.is_empty()
                        || day.weekday() == first.weekday())
            }
            "MONTHLY" => {
                let months = years * 12 + i64::from(day.month() - first.month());
                if months % self.interval != 0 {
                    return false;
                }
                if self.bymonthday.is_empty() && self.byday.is_empty() {
                    day.day() == first.day()
                } else {
                    true
                }
            }
            "YEARLY" => {
                if years % self.interval != 0 {
                    return false;
                }
                let month_ok = !self.bymonth.is_empty()
                    || (!self.byday.is_empty() && self.bymonthday.is_empty())
                    || day.month() == first.month();
                let day_ok = !self.bymonthday.is_empty()
                    || !self.byday.is_empty()
                    || day.day() == first.day();
                month_ok && day_ok
            }
            _ => false,
        }
    }
}

pub(super) struct NewEvent<'a> {
    pub title: &'a str,
    pub date: Date,
    pub time: Option<Time>,
    pub duration_mins: i64,
    pub attendees: &'a [&'a str],
    pub location: &'a str,
    pub notes: &'a str,
}

fn escape_ics_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\\n");
            }
            '\n' => out.push_str("\\n"),
            c if c.is_control()
                || matches!(
                    c,
                    '\u{061c}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{feff}'
                ) => {}
            c => out.push(c),
        }
    }
    out
}

pub(super) fn fold_ics_line(line: &str) -> String {
    if line.len() <= 75 {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len() + (line.len() / 70) * 3);
    let mut limit = 75usize;
    let mut chunk_bytes = 0usize;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if chunk_bytes + len > limit {
            out.push_str("\r\n ");
            limit = 74;
            chunk_bytes = 0;
        }
        out.push(ch);
        chunk_bytes += len;
    }
    out
}

fn random_uid() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("Cannot generate event UID: {e}"))?;
    let mut uid = String::with_capacity(32 + "@aerocast.local".len());
    for b in bytes {
        let _ = write!(&mut uid, "{b:02x}");
    }
    uid.push_str("@aerocast.local");
    Ok(uid)
}

pub(super) fn format_vevent(event: &NewEvent<'_>, stamp: Timestamp) -> Result<String, String> {
    let uid = random_uid()?;
    let dtstamp = stamp
        .to_zoned(TimeZone::UTC)
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let (dtstart_line, dtend_line) = if let Some(time) = event.time {
        let start = DateTime::from_parts(event.date, time);
        let end = start
            .checked_add(event.duration_mins.minutes())
            .map_err(|_| "Invalid event date or duration".to_string())?;
        (
            format!("DTSTART:{}", start.strftime("%Y%m%dT%H%M%S")),
            format!("DTEND:{}", end.strftime("%Y%m%dT%H%M%S")),
        )
    } else {
        let next_day = event
            .date
            .checked_add(1.day())
            .map_err(|_| "Invalid event date".to_string())?;
        (
            format!("DTSTART;VALUE=DATE:{}", event.date.strftime("%Y%m%d")),
            format!("DTEND;VALUE=DATE:{}", next_day.strftime("%Y%m%d")),
        )
    };

    let mut lines = vec![
        "BEGIN:VEVENT".to_string(),
        format!("UID:{uid}"),
        format!("DTSTAMP:{dtstamp}"),
        dtstart_line,
        dtend_line,
        format!("SUMMARY:{}", escape_ics_text(event.title.trim())),
    ];
    for email in event.attendees {
        lines.push(format!("ATTENDEE:mailto:{email}"));
    }
    let location = event.location.trim();
    if !location.is_empty() {
        lines.push(format!("LOCATION:{}", escape_ics_text(location)));
    }
    let notes = event.notes.trim();
    if !notes.is_empty() {
        lines.push(format!("DESCRIPTION:{}", escape_ics_text(notes)));
    }
    lines.push("END:VEVENT".to_string());

    let mut out = String::new();
    for line in lines {
        out.push_str(&fold_ics_line(&line));
        out.push_str("\r\n");
    }
    Ok(out)
}

pub(super) fn append_vevent(existing: Option<&str>, vevent: &str) -> Result<String, String> {
    match existing {
        None => Ok(format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//AeroCast//Calendar//EN\r\n{vevent}END:VCALENDAR\r\n"
        )),
        Some(raw) => {
            let trimmed = raw.trim_end();
            if trimmed.is_empty() {
                return Ok(format!(
                    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//AeroCast//Calendar//EN\r\n{vevent}END:VCALENDAR\r\n"
                ));
            }
            let lower = raw.to_ascii_lowercase();
            let pos = lower
                .rfind("end:vcalendar")
                .ok_or_else(|| "Target calendar file is missing END:VCALENDAR".to_string())?;
            let prefix = &raw[..pos];
            let suffix = &raw[pos..];
            let needs_newline = !prefix.is_empty() && !prefix.ends_with('\n');
            let mut out = String::with_capacity(raw.len() + vevent.len() + 4);
            out.push_str(prefix);
            if needs_newline {
                out.push_str("\r\n");
            }
            out.push_str(vevent);
            out.push_str(suffix);
            if !out.ends_with('\n') {
                out.push_str("\r\n");
            }
            Ok(out)
        }
    }
}
