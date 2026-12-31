//! Form validation, selection and private field lifecycle.
use super::*;

pub(super) fn zeroize_form_frame(frame: &mut ViewFrame) {
    if let FrameKind::Form {
        title,
        fields,
        validation_errors,
        ..
    } = &mut frame.kind
    {
        title.zeroize();
        for field in fields {
            field.value.zeroize();
        }
        for err in validation_errors.values_mut() {
            err.zeroize();
        }
        validation_errors.clear();
    }
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn is_valid_calendar_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let Ok(year) = s[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = s[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = s[8..10].parse::<u32>() else {
        return false;
    };
    (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
}

fn is_valid_hh_mm(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 5
        || b[2] != b':'
        || !b[0].is_ascii_digit()
        || !b[1].is_ascii_digit()
        || !b[3].is_ascii_digit()
        || !b[4].is_ascii_digit()
    {
        return false;
    }
    let hour = (b[0] - b'0') * 10 + (b[1] - b'0');
    let minute = (b[3] - b'0') * 10 + (b[4] - b'0');
    hour <= 23 && minute <= 59
}

fn is_valid_12h_time(s: &str) -> bool {
    let s = s.trim();
    if !s.is_ascii() || s.len() < 6 || s.len() > 8 {
        return false;
    }
    let suffix = &s[s.len() - 2..];
    if !suffix.eq_ignore_ascii_case("AM") && !suffix.eq_ignore_ascii_case("PM") {
        return false;
    }
    let clock = s[..s.len() - 2].trim_end_matches(' ');
    let Some((h_str, m_str)) = clock.split_once(':') else {
        return false;
    };
    if !(1..=2).contains(&h_str.len())
        || m_str.len() != 2
        || !h_str.bytes().all(|b| b.is_ascii_digit())
        || !m_str.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let Ok(hour) = h_str.parse::<u8>() else {
        return false;
    };
    let Ok(minute) = m_str.parse::<u8>() else {
        return false;
    };
    (1..=12).contains(&hour) && minute <= 59
}

fn is_valid_iso_datetime_suffix(rest: &str) -> bool {
    if rest.is_empty() {
        return true;
    }
    let mut s = rest;
    if let Some(after_colon) = s.strip_prefix(':') {
        let b = after_colon.as_bytes();
        if b.len() < 2 || !b[0].is_ascii_digit() || !b[1].is_ascii_digit() {
            return false;
        }
        let sec = (b[0] - b'0') * 10 + (b[1] - b'0');
        if sec > 60 {
            return false;
        }
        s = &after_colon[2..];
        if let Some(after_dot) = s.strip_prefix('.') {
            let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 || digits > 9 {
                return false;
            }
            s = &after_dot[digits..];
        }
    }
    if s.is_empty() || s == "Z" || s == "z" {
        return true;
    }
    if let Some(offset) = s.strip_prefix('+').or_else(|| s.strip_prefix('-')) {
        return is_valid_hh_mm(offset);
    }
    false
}

// Reflected Gray code changes one tag per press and reaches every subset.
// The last singleton wraps to the empty set without a separate cursor.
pub(super) fn cycle_tags(selected: &mut Vec<String>, options: &[(String, String)]) {
    let next = if selected.len() % 2 == 0 {
        0
    } else {
        options
            .iter()
            .position(|(v, _)| selected.contains(v))
            .map_or(0, |i| (i + 1).min(options.len() - 1))
    };
    let tag = &options[next].0;
    if selected.contains(tag) {
        selected.retain(|v| v != tag);
    } else {
        selected.push(tag.clone());
    }
}

pub(super) fn validate_form_field(field: &FormField) -> Option<String> {
    if field.required {
        let missing = match field.kind {
            FormFieldKind::Checkbox => !field.value.eq_ignore_ascii_case("true"),
            FormFieldKind::TagPicker { .. } => {
                field.value.split(',').map(str::trim).all(str::is_empty)
            }
            _ => field.value.trim().is_empty(),
        };
        if missing {
            return Some("This field is required".into());
        }
    }
    if field.value.trim().is_empty() {
        return None;
    }
    match &field.kind {
        FormFieldKind::Checkbox => None,
        FormFieldKind::DatePicker => {
            if field.value.len() > 64 || field.value.chars().any(char::is_control) {
                return Some("Enter a valid date (YYYY-MM-DD)".into());
            }
            let v = field.value.trim();
            let valid_date = is_valid_calendar_date(v);
            let valid_iso_datetime = v.len() >= 16
                && v.len() <= 64
                && v.is_ascii()
                && is_valid_calendar_date(&v[0..10])
                && matches!(v.as_bytes()[10], b'T' | b't')
                && is_valid_hh_mm(&v[11..16])
                && is_valid_iso_datetime_suffix(&v[16..]);
            if valid_date || valid_iso_datetime {
                None
            } else {
                Some("Enter a valid date (YYYY-MM-DD)".into())
            }
        }
        FormFieldKind::TimePicker => {
            if field.value.len() > 16 || field.value.chars().any(char::is_control) {
                return Some("Enter a valid time (e.g. 9:30 AM) or All Day".into());
            }
            let v = field.value.trim();
            if v.eq_ignore_ascii_case("all-day") || is_valid_hh_mm(v) || is_valid_12h_time(v) {
                None
            } else {
                Some("Enter a valid time (e.g. 9:30 AM) or All Day".into())
            }
        }
        FormFieldKind::Dropdown { options } => {
            if field.value.len() > 4096 || field.value.chars().any(char::is_control) {
                return Some("Select a valid option".into());
            }
            let trimmed = field.value.trim();
            if !options.is_empty() && !options.iter().any(|(v, _)| v == trimmed) {
                Some("Select a valid option".into())
            } else {
                None
            }
        }
        FormFieldKind::TagPicker { options } => {
            if field.value.len() > 4096 || field.value.chars().any(char::is_control) {
                return Some("Select valid options".into());
            }
            if !options.is_empty() {
                for token in field
                    .value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !options.iter().any(|(v, _)| v.as_str() == token) {
                        return Some("Select valid options".into());
                    }
                }
            }
            None
        }
        FormFieldKind::Text | FormFieldKind::Password => {
            if field.value.len() > 4096 {
                Some("Value is too long (max 4096 bytes)".into())
            } else if field.value.chars().any(char::is_control) {
                Some("Value contains invalid control characters".into())
            } else {
                None
            }
        }
        FormFieldKind::TextArea => {
            if field.value.len() > 16384 {
                Some("Value is too long (max 16384 bytes)".into())
            } else if field
                .value
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            {
                Some("Value contains invalid control characters".into())
            } else {
                None
            }
        }
    }
}
