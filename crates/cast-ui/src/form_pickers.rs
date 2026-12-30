//! Pure local-timezone date and time helpers for native `Form` pickers.

use jiff::civil::Date;
use jiff::{Span, ToSpan, Zoned};

pub fn event_end(date: &str, time: &str, duration: &str) -> Option<String> {
    let date = parse_date_prefix(date)?;
    let (h, m) = parse_time(time)?;
    let start = date
        .at(h as i8, m as i8, 0, 0)
        .to_zoned(jiff::tz::TimeZone::system())
        .ok()?;
    let end = start
        .checked_add(duration.parse::<i64>().ok()?.minutes())
        .ok()?;
    let clock = format_time_12h_canonical(end.hour() as u8, end.minute() as u8);
    Some(if end.date() == date {
        format!("Ends {clock}")
    } else {
        format!("Ends {} at {clock}", end.strftime("%a, %b %d"))
    })
}

pub const ALL_DAY_VALUE: &str = "all-day";
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Current calendar date in the system's local timezone.
pub fn local_today() -> Date {
    Zoned::now().date()
}

/// Format a `jiff::civil::Date` as canonical `YYYY-MM-DD`.
pub fn format_date(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

/// Parse either exact `YYYY-MM-DD` or the leading 10-char `YYYY-MM-DD` prefix of an ISO-8601 string
/// (e.g. `"2026-12-28T15:41:28.000Z"`).
pub fn parse_date_prefix(val: &str) -> Option<Date> {
    let s = val.trim();
    let prefix = s.get(..10)?;
    if s.len() > 10 && !matches!(s.as_bytes()[10], b'T' | b't' | b' ') {
        return None;
    }
    let b = prefix.as_bytes();
    if b[4] != b'-'
        || b[7] != b'-'
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    prefix.parse::<Date>().ok()
}

/// Step a date string by `delta_days`, falling back to `local_today()` when empty or invalid.
/// Clamped to positive 4-digit years (`0001-01-01..=9999-12-31`) so formatting never emits negative years.
pub fn step_date(val: &str, delta_days: i64) -> String {
    let min_date = Date::new(1, 1, 1).expect("valid min date");
    let max_date = Date::new(9999, 12, 31).expect("valid max date");
    let base = parse_date_prefix(val)
        .unwrap_or_else(local_today)
        .clamp(min_date, max_date);
    let next = base
        .checked_add(Span::new().days(delta_days))
        .unwrap_or(base)
        .clamp(min_date, max_date);
    format_date(next)
}

/// Build a 7-column Sunday-first calendar grid for `(year, month)`.
/// Returns `(month_header, cells)` where leading padding cells are `None`.
pub fn month_grid(year: i16, month: i8) -> (String, Vec<Option<(Date, i8)>>) {
    let y = year.clamp(1900, 2100);
    let m = month.clamp(1, 12);
    let first = Date::new(y, m, 1).expect("clamped year/month is always valid");
    let header = format!("{} {}", MONTH_NAMES[(m - 1) as usize], y);
    let leading = first.weekday().to_sunday_zero_offset() as usize;
    let days = first.days_in_month();
    let mut cells = Vec::with_capacity(leading + days as usize);
    cells.resize(leading, None);
    for day in 1..=days {
        if let Ok(d) = Date::new(y, m, day) {
            cells.push(Some((d, day)));
        }
    }
    (header, cells)
}

/// Step `(year, month)` by `delta` months across year boundaries, clamped within `1900..=2100`.
pub fn step_month(year: i16, month: i8, delta: i8) -> (i16, i8) {
    let clamped_year = i32::from(year.clamp(1900, 2100));
    let clamped_month = i32::from(month.clamp(1, 12));
    let total = clamped_year * 12 + (clamped_month - 1) + i32::from(delta);
    let min_total = 1900 * 12;
    let max_total = 2100 * 12 + 11;
    let bounded = total.clamp(min_total, max_total);
    let next_year = (bounded / 12) as i16;
    let next_month = ((bounded % 12) + 1) as i8;
    (next_year, next_month)
}

/// Returns true when the time value represents an All Day event.
pub fn is_all_day(val: &str) -> bool {
    val.trim().eq_ignore_ascii_case(ALL_DAY_VALUE)
}

/// Format 24-hour `(hh, mm)` as canonical 12-hour `"h:mm AM"` / `"h:mm PM"`.
pub fn format_time_12h_canonical(hh: u8, mm: u8) -> String {
    let (h12, suffix) = match hh {
        0 => (12, "AM"),
        1..=11 => (hh, "AM"),
        12 => (12, "PM"),
        _ => (hh - 12, "PM"),
    };
    format!("{h12}:{mm:02} {suffix}")
}

/// Parse either 24-hour `HH:MM` or 12-hour `h:mm AM`/`PM` into 24-hour `(hh, mm)`.
pub fn parse_time(val: &str) -> Option<(u8, u8)> {
    let s = val.trim();
    if !s.is_ascii() {
        return None;
    }
    if s.len() == 5 {
        let b = s.as_bytes();
        if b[2] == b':'
            && b[0].is_ascii_digit()
            && b[1].is_ascii_digit()
            && b[3].is_ascii_digit()
            && b[4].is_ascii_digit()
        {
            let hh: u8 = s[0..2].parse().ok()?;
            let mm: u8 = s[3..5].parse().ok()?;
            if hh <= 23 && mm <= 59 {
                return Some((hh, mm));
            }
        }
        return None;
    }
    if (6..=8).contains(&s.len()) {
        let suffix = &s[s.len() - 2..];
        let is_pm = if suffix.eq_ignore_ascii_case("PM") {
            true
        } else if suffix.eq_ignore_ascii_case("AM") {
            false
        } else {
            return None;
        };
        let clock = s[..s.len() - 2].trim_end_matches(' ');
        let (h_str, m_str) = clock.split_once(':')?;
        if !(1..=2).contains(&h_str.len())
            || m_str.len() != 2
            || !h_str.bytes().all(|b| b.is_ascii_digit())
            || !m_str.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let h12: u8 = h_str.parse().ok()?;
        let mm: u8 = m_str.parse().ok()?;
        if !(1..=12).contains(&h12) || mm > 59 {
            return None;
        }
        let hh = match (h12, is_pm) {
            (12, false) => 0,
            (12, true) => 12,
            (h, false) => h,
            (h, true) => h + 12,
        };
        return Some((hh, mm));
    }
    None
}

/// Split a stored time value into `(clock_text, is_pm)` for display/editing in the 12-hour input.
/// For `"all-day"`, returns `("All Day", None)`.
pub fn split_time_display(val: &str) -> (String, Option<bool>) {
    let s = val.trim();
    if is_all_day(s) {
        return ("All Day".to_owned(), None);
    }
    if let Some((hh, mm)) = parse_time(s) {
        let (h12, is_pm) = match hh {
            0 => (12, false),
            1..=11 => (hh, false),
            12 => (12, true),
            _ => (hh - 12, true),
        };
        return (format!("{h12}:{mm:02}"), Some(is_pm));
    }
    if s.is_ascii() && s.len() >= 2 {
        let tail = &s[s.len() - 2..];
        if tail.eq_ignore_ascii_case("AM") {
            return (s[..s.len() - 2].trim_end().to_owned(), Some(false));
        }
        if tail.eq_ignore_ascii_case("PM") {
            return (s[..s.len() - 2].trim_end().to_owned(), Some(true));
        }
    }
    (s.to_owned(), None)
}

/// Apply an edit to the clock portion (`h:mm`) while preserving the active AM/PM suffix.
pub fn apply_time_edit(current_val: &str, new_clock: &str) -> String {
    let trimmed = new_clock.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let (_, active_pm) = split_time_display(current_val);
    let suffix = match active_pm {
        Some(true) => " PM",
        Some(false) => " AM",
        None => " AM",
    };
    format!("{trimmed}{suffix}")
}

/// Toggle or set AM/PM on a time value. Falls back to `9:00 AM` / `12:00 PM` if empty or All Day.
pub fn set_meridiem(val: &str, pm: bool) -> String {
    if let Some((hh, mm)) = parse_time(val) {
        let next_hh = match (pm, hh) {
            (false, 12..=23) => hh - 12,
            (true, 0..=11) => hh + 12,
            _ => hh,
        };
        return format_time_12h_canonical(next_hh, mm);
    }
    let (clock, _) = split_time_display(val);
    if !clock.is_empty() && !is_all_day(val) {
        return format!("{clock} {}", if pm { "PM" } else { "AM" });
    }
    if pm {
        "12:00 PM".to_owned()
    } else {
        "9:00 AM".to_owned()
    }
}

/// Step a time string by `delta_mins` (wrapping modulo 1440) in 12-hour format, falling back to `9:00 AM`.
pub fn step_time(val: &str, delta_mins: i32) -> String {
    let (hh, mm) = parse_time(val).unwrap_or((9, 0));
    let total = i32::from(hh) * 60 + i32::from(mm);
    let wrapped = (total + delta_mins).rem_euclid(1440);
    format_time_12h_canonical((wrapped / 60) as u8, (wrapped % 60) as u8)
}

/// Delete one word backwards from a form text buffer (trailing non-alnum then alnum chars).
pub fn pop_word(s: &mut String) {
    while s.chars().last().is_some_and(|c| !c.is_alphanumeric()) {
        s.pop();
    }
    while s.chars().last().is_some_and(char::is_alphanumeric) {
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_end_distinguishes_midnight_and_all_day() {
        assert_eq!(
            event_end("2026-12-29", "11:30 PM", "60").as_deref(),
            Some("Ends Wed, Dec 30 at 12:30 AM")
        );
        assert_eq!(event_end("2026-12-29", ALL_DAY_VALUE, "60"), None);
    }

    #[test]
    fn parse_date_prefix_handles_exact_iso_and_invalid() {
        assert_eq!(
            parse_date_prefix("2026-12-28"),
            Some(Date::new(2026, 12, 28).unwrap())
        );
        assert_eq!(
            parse_date_prefix("2026-12-28T15:41:28.000Z"),
            Some(Date::new(2026, 12, 28).unwrap())
        );
        assert_eq!(
            parse_date_prefix("  2024-02-29 08:00:00 "),
            Some(Date::new(2024, 2, 29).unwrap())
        );
        assert_eq!(parse_date_prefix("2026-02-29"), None);
        assert_eq!(parse_date_prefix("2026-13-01"), None);
        assert_eq!(parse_date_prefix("2026-12-28abc"), None);
        assert_eq!(parse_date_prefix("not-a-date"), None);
        assert_eq!(parse_date_prefix(""), None);
    }

    #[test]
    fn step_date_handles_leap_year_and_empty_fallback() {
        assert_eq!(step_date("2024-02-28", 1), "2024-02-29");
        assert_eq!(step_date("2024-02-29", 1), "2024-03-01");
        assert_eq!(step_date("2025-02-28", 1), "2025-03-01");
        assert_eq!(step_date("2026-01-01", -1), "2025-12-31");
        assert_eq!(step_date("2026-12-28T15:41:28.000Z", 7), "2027-01-04");

        let today = local_today();
        assert_eq!(step_date("", 0), format_date(today));
        assert_eq!(step_date("invalid", 0), format_date(today));
    }

    #[test]
    fn month_grid_and_step_month() {
        // December 2026 starts on Tuesday (Sunday-zero offset = 2) and has 31 days.
        let (header, cells) = month_grid(2026, 12);
        assert_eq!(header, "December 2026");
        assert_eq!(cells.len(), 2 + 31);
        assert_eq!(cells[0], None);
        assert_eq!(cells[1], None);
        assert_eq!(cells[2], Some((Date::new(2026, 12, 1).unwrap(), 1)));
        assert_eq!(cells[32], Some((Date::new(2026, 12, 31).unwrap(), 31)));

        assert_eq!(step_month(2026, 12, 1), (2027, 1));
        assert_eq!(step_month(2026, 1, -1), (2025, 12));
        assert_eq!(step_month(1900, 1, -1), (1900, 1));
        assert_eq!(step_month(2100, 12, 1), (2100, 12));
    }

    #[test]
    fn step_time_wraps_midnight_and_falls_back() {
        assert_eq!(step_time("12:00 AM", -15), "11:45 PM");
        assert_eq!(step_time("11:45 PM", 15), "12:00 AM");
        assert_eq!(step_time("11:45 AM", 15), "12:00 PM");
        assert_eq!(step_time("09:30", 60), "10:30 AM");
        assert_eq!(step_time("", 0), "9:00 AM");
        assert_eq!(step_time("all-day", 15), "9:15 AM");
    }

    #[test]
    fn meridiem_split_and_edit_helpers() {
        assert_eq!(parse_time("9:30 AM"), Some((9, 30)));
        assert_eq!(parse_time("12:00 AM"), Some((0, 0)));
        assert_eq!(parse_time("12:00 PM"), Some((12, 0)));
        assert_eq!(parse_time("2:45 PM"), Some((14, 45)));
        assert_eq!(parse_time("14:45"), Some((14, 45)));
        assert_eq!(parse_time("13:00 PM"), None);
        assert_eq!(parse_time("0:30 AM"), None);
        assert_eq!(parse_time("all-day"), None);

        assert_eq!(split_time_display("14:30"), ("2:30".into(), Some(true)));
        assert_eq!(split_time_display("9:3 AM"), ("9:3".into(), Some(false)));
        assert_eq!(split_time_display("all-day"), ("All Day".into(), None));

        assert_eq!(apply_time_edit("9:30 PM", "9:3"), "9:3 PM");
        assert_eq!(apply_time_edit("all-day", "2"), "2 AM");
        assert_eq!(apply_time_edit("9:30 AM", ""), "");

        assert_eq!(set_meridiem("9:30 AM", true), "9:30 PM");
        assert_eq!(set_meridiem("2:15 PM", false), "2:15 AM");
        assert_eq!(set_meridiem("all-day", true), "12:00 PM");
        assert_eq!(set_meridiem("all-day", false), "9:00 AM");
    }

    #[test]
    fn pop_word_removes_trailing_punctuation_then_word() {
        let mut s = "hello world   ".to_owned();
        pop_word(&mut s);
        assert_eq!(s, "hello ");
        pop_word(&mut s);
        assert_eq!(s, "");
    }

    #[test]
    fn step_date_and_step_month_clamp_year_bounds_safely() {
        assert_eq!(step_date("0000-01-01", -1), "0001-01-01");
        assert_eq!(step_date("0001-01-01", -1), "0001-01-01");
        assert_eq!(step_date("9999-12-31", 1), "9999-12-31");
        assert_eq!(step_month(2150, 6, -1), (2100, 5));
        assert_eq!(step_month(1850, 6, 1), (1900, 7));
    }
}
