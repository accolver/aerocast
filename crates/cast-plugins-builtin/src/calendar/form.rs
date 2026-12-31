//! Shared event draft validation and web calendar export.
use super::*;

pub struct ValidatedEventForm<'a> {
    pub title: &'a str,
    pub date: Date,
    pub time: Option<Time>,
    pub duration_mins: i64,
    pub location: &'a str,
    pub notes: &'a str,
    pub attendees: Vec<&'a str>,
}

impl ValidatedEventForm<'_> {
    pub fn start(&self, zone: TimeZone) -> Result<Option<Timestamp>, String> {
        self.time
            .map(|time| {
                jiff::civil::DateTime::from_parts(self.date, time)
                    .to_zoned(zone)
                    .map(|z| z.timestamp())
                    .map_err(|e| e.to_string())
            })
            .transpose()
    }
}

pub(super) fn google_event_url(
    form: &ValidatedEventForm<'_>,
    zone: TimeZone,
) -> Result<String, String> {
    let dates = if let Some(start) = form.start(zone)? {
        let end = start
            .checked_add(form.duration_mins.minutes())
            .map_err(|e| e.to_string())?;
        let utc = |t: Timestamp| {
            t.to_zoned(TimeZone::UTC)
                .strftime("%Y%m%dT%H%M%SZ")
                .to_string()
        };
        format!("{}/{}", utc(start), utc(end))
    } else {
        let end = form.date.checked_add(1.day()).map_err(|e| e.to_string())?;
        format!(
            "{}/{}",
            form.date.strftime("%Y%m%d"),
            end.strftime("%Y%m%d")
        )
    };
    let mut url = Url::parse("https://calendar.google.com/calendar/r/eventedit")
        .map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("action", "TEMPLATE")
        .append_pair("text", form.title)
        .append_pair("dates", &dates)
        .append_pair("location", form.location)
        .append_pair("details", form.notes);
    if !form.attendees.is_empty() {
        url.query_pairs_mut()
            .append_pair("add", &form.attendees.join(","));
    }
    Ok(url.into())
}

pub(super) fn parse_event_time_field(raw: &str) -> Result<Option<Time>, ()> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("all-day") || s.eq_ignore_ascii_case("all day") {
        return Ok(None);
    }
    if !s.is_ascii() {
        return Err(());
    }
    if s.len() == 5
        && let Some(t) = Time::strptime("%H:%M", s)
            .ok()
            .filter(|t| t.strftime("%H:%M").to_string() == s)
    {
        return Ok(Some(t));
    }
    if (6..=8).contains(&s.len()) {
        let suffix = &s[s.len() - 2..];
        let is_pm = if suffix.eq_ignore_ascii_case("PM") {
            true
        } else if suffix.eq_ignore_ascii_case("AM") {
            false
        } else {
            return Err(());
        };
        let clock = s[..s.len() - 2].trim_end_matches(' ');
        let Some((h_str, m_str)) = clock.split_once(':') else {
            return Err(());
        };
        if !(1..=2).contains(&h_str.len())
            || m_str.len() != 2
            || !h_str.bytes().all(|b| b.is_ascii_digit())
            || !m_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(());
        }
        let h12: i8 = h_str.parse().map_err(|_| ())?;
        let mm: i8 = m_str.parse().map_err(|_| ())?;
        if !(1..=12).contains(&h12) || !(0..=59).contains(&mm) {
            return Err(());
        }
        let h24 = match (h12, is_pm) {
            (12, false) => 0,
            (12, true) => 12,
            (h, false) => h,
            (h, true) => h + 12,
        };
        return Time::new(h24, mm, 0, 0).map(Some).map_err(|_| ());
    }
    Err(())
}

pub fn validate_event_form(
    values: &BTreeMap<String, String>,
) -> Result<ValidatedEventForm<'_>, BTreeMap<String, String>> {
    let mut errors = BTreeMap::new();

    let title = values.get("title").map(String::as_str).unwrap_or("").trim();
    if title.is_empty() || title.chars().count() > 512 || title.chars().any(char::is_control) {
        errors.insert(
            "title".into(),
            "Enter an event title (1–512 characters, no control characters)".into(),
        );
    }

    let date_str = values.get("date").map(String::as_str).unwrap_or("").trim();
    let parsed_date = if date_str.len() == 10 && date_str.is_ascii() {
        Date::strptime("%Y-%m-%d", date_str)
            .ok()
            .filter(|d| d.strftime("%Y-%m-%d").to_string() == date_str)
    } else {
        None
    };
    if parsed_date.is_none() {
        errors.insert("date".into(), "Date must use YYYY-MM-DD format".into());
    }

    let time_str = values.get("time").map(String::as_str).unwrap_or("").trim();
    let parsed_time = match parse_event_time_field(time_str) {
        Ok(opt_time) => Some(opt_time),
        Err(()) => {
            errors.insert(
                "time".into(),
                "Enter a valid time (e.g. 9:30 AM) or All Day".into(),
            );
            None
        }
    };
    let is_all_day = matches!(parsed_time, Some(None));

    let duration_str = values
        .get("duration")
        .map(String::as_str)
        .unwrap_or("30")
        .trim();
    let parsed_duration = if is_all_day {
        Some(0)
    } else {
        match duration_str.parse::<i64>() {
            Ok(mins) if (1..=1440).contains(&mins) => Some(mins),
            Ok(_) => {
                errors.insert(
                    "duration".into(),
                    "Duration must be between 1 and 1440 minutes".into(),
                );
                None
            }
            Err(_) => {
                errors.insert(
                    "duration".into(),
                    "Duration must be a number of minutes (15, 30, 45, 60, 90, 120)".into(),
                );
                None
            }
        }
    };

    let location = values
        .get("location")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    if location.chars().count() > 4096 || location.chars().any(char::is_control) {
        errors.insert(
            "location".into(),
            "Location is too long or contains control characters".into(),
        );
    }

    let notes = values.get("notes").map(String::as_str).unwrap_or("");
    if notes.chars().count() > 16384
        || notes
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        errors.insert(
            "notes".into(),
            "Notes are too long or contain invalid control characters".into(),
        );
    }

    let mut attendees = Vec::new();
    for email in values
        .get("attendees")
        .into_iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let valid = email.len() <= 254
            && email.split_once('@').is_some_and(|(local, domain)| {
                !local.is_empty()
                    && local.len() <= 64
                    && !local.starts_with('.')
                    && !local.ends_with('.')
                    && !local.contains("..")
                    && local
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                    && domain.contains('.')
                    && domain.split('.').all(|part| {
                        !part.is_empty()
                            && !part.starts_with('-')
                            && !part.ends_with('-')
                            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
            });
        if !valid || attendees.len() >= 100 {
            errors.insert(
                "attendees".into(),
                "Enter up to 100 valid email addresses, separated by commas".into(),
            );
            break;
        }
        if !attendees
            .iter()
            .any(|other: &&str| other.eq_ignore_ascii_case(email))
        {
            attendees.push(email);
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(ValidatedEventForm {
        title,
        date: parsed_date.expect("validated date"),
        time: parsed_time.expect("validated time"),
        duration_mins: parsed_duration.expect("validated duration"),
        attendees,
        location,
        notes,
    })
}
