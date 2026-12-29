//! Local calendar shortcut, not a Webex account connector.

/// An active, timed occurrence from an already selected calendar.
pub struct Occurrence<'a> {
    pub account: &'a str,
    pub start_unix: i64,
    pub meeting_url: &'a str,
}

/// Keep the destination private until explicit activation.
pub struct OpenInWebex<'a> {
    pub start_unix: i64,
    destination: &'a str,
}

impl<'a> OpenInWebex<'a> {
    pub const LABEL: &'static str = "Open in Webex";

    pub fn destination(&self) -> &'a str {
        self.destination
    }
}

/// `site` is an independently trusted exact hostname, never taken from the invitation.
pub fn next_meeting<'a>(
    account: &str,
    site: &str,
    now: i64,
    events: &[Occurrence<'a>],
) -> Option<OpenInWebex<'a>> {
    if account.trim().is_empty() || !valid_label(site.strip_suffix(".webex.com")?) {
        return None;
    }
    let event = events
        .iter()
        .filter(|event| event.account == account)
        .filter(|event| (now..now.saturating_add(7 * 86_400)).contains(&event.start_unix))
        .filter(|event| valid_link(site, event.meeting_url))
        .min_by_key(|event| event.start_unix)?;
    Some(OpenInWebex {
        start_unix: event.start_unix,
        destination: event.meeting_url,
    })
}

fn valid_label(value: &str) -> bool {
    (1..=63).contains(&value.len())
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

// Match the entire raw link. No URL normalization, decoding or redirect parameters.
fn valid_link(site: &str, link: &str) -> bool {
    let Some(path) = link
        .strip_prefix("https://")
        .and_then(|rest| rest.strip_prefix(site))
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return false;
    };
    if let Some(room) = path.strip_prefix("meet/") {
        return (1..=128).contains(&room.len())
            && room.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            });
    }
    let Some((site_path, id)) = path.split_once("/j.php?MTID=") else {
        return false;
    };
    let id = id.strip_prefix('m').unwrap_or(id);
    let key = match id.split_once("_I_") {
        Some((key, occurrence)) => {
            if !(1..=20).contains(&occurrence.len())
                || !occurrence.bytes().all(|b| b.is_ascii_digit())
            {
                return false;
            }
            key
        }
        None => id,
    };
    valid_label(site_path) && key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
