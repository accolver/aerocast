//! Five-field Unix cron; a restricted day-of-month and weekday are alternatives.
const MONTHS: &[&str] = &[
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
const DAYS: &[&str] = &[
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

struct Field {
    min: u8,
    max: u8,
    names: &'static [&'static str],
    unit: &'static str,
}

impl Field {
    fn number(&self, s: &str) -> Option<u8> {
        let n = if s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse().ok()?
        } else {
            self.min
                + self
                    .names
                    .iter()
                    .position(|name| name[..3].eq_ignore_ascii_case(s))? as u8
        };
        (self.min..=self.max).contains(&n).then_some(n)
    }

    fn label(&self, n: u8) -> String {
        self.names
            .get(usize::from(n - self.min))
            .map_or_else(|| n.to_string(), |name| name.to_string())
    }

    fn part(&self, token: &str) -> Option<String> {
        let max_step = if self.max == 7 {
            7
        } else {
            self.max - self.min + 1
        };
        let (range, step) = match token.split_once('/') {
            Some((range, n)) => {
                if !n.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let step = n.parse::<u8>().ok()?;
                if step == 0 || step > max_step {
                    return None;
                }
                (range, Some(step))
            }
            None => (token, None),
        };
        let interval = match step {
            None | Some(1) => format!("every {}", self.unit),
            Some(n) => format!("every {n} {}s", self.unit),
        };
        if range == "*" {
            return Some(interval);
        }
        if let Some((start, end)) = range.split_once('-') {
            let start = self.number(start)?;
            let mut end = self.number(end)?;
            if self.max == 7 && start > 0 && end == 0 {
                end = 7;
            }
            if start > end {
                return None;
            }
            let range = format!("{} through {}", self.label(start), self.label(end));
            return Some(if step.is_some() {
                format!("{interval} from {range}")
            } else {
                range
            });
        }
        let start = self.number(range)?;
        if step.is_some() {
            let end = if self.max == 7 && start == 0 {
                6
            } else {
                self.max
            };
            return Some(format!(
                "{interval} from {} through {}",
                self.label(start),
                self.label(end)
            ));
        }
        Some(self.label(start))
    }

    fn describe(&self, value: &str) -> Option<String> {
        Some(
            value
                .split(',')
                .map(|s| self.part(s))
                .collect::<Option<Vec<_>>>()?
                .join(", "),
        )
    }
}

pub(super) fn explain(input: &str) -> Option<String> {
    if input.len() > 256 {
        return None;
    }
    let fields = input.split_whitespace().collect::<Vec<_>>();
    let &[minute, hour, date, month, day] = fields.as_slice() else {
        return None;
    };
    let minutes = Field {
        min: 0,
        max: 59,
        names: &[],
        unit: "minute",
    };
    let hours = Field {
        min: 0,
        max: 23,
        names: &[],
        unit: "hour",
    };
    let dates = Field {
        min: 1,
        max: 31,
        names: &[],
        unit: "day",
    };
    let months = Field {
        min: 1,
        max: 12,
        names: MONTHS,
        unit: "month",
    };
    let days = Field {
        min: 0,
        max: 7,
        names: DAYS,
        unit: "day",
    };
    let mut text = match (minutes.number(minute), hours.number(hour)) {
        (Some(m), Some(h)) => format!("At {h:02}:{m:02}"),
        (Some(m), None) if hour == "*" => format!("At minute {m} of every hour"),
        _ if (minute.starts_with('*') || minute.contains('/')) && !minute.contains(',') => {
            let mut interval = minutes.describe(minute)?;
            interval[..1].make_ascii_uppercase();
            if hour != "*" {
                let h = hours.describe(hour)?;
                if h.starts_with("every ") {
                    interval.push_str(&format!(", {h}"));
                } else {
                    interval.push_str(&format!(" during hours {h}"));
                }
            }
            interval
        }
        _ => format!(
            "Minutes: {}; hours: {}",
            minutes.describe(minute)?,
            hours.describe(hour)?
        ),
    };
    if date != "*" {
        text.push_str(&format!(" on day-of-month {}", dates.describe(date)?));
    }
    if day != "*" {
        text.push_str(if date == "*" {
            " on "
        } else if date.starts_with('*') || day.starts_with('*') {
            " and "
        } else {
            " or "
        });
        text.push_str(&days.describe(day)?);
    }
    if month != "*" {
        text.push_str(&format!(" in {}", months.describe(month)?));
    }
    Some(text)
}
