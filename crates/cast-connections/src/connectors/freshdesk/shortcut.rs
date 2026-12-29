//! Local agent-ticket handoff, outside the connected-account registry.
use crate::{Action, Display};
use std::num::NonZeroU64;

/// `site` comes from a separate tenant selection, never from the ticket input.
/// Only dispatch the returned action on explicit activation.
pub fn shortcut(site: &str, ticket: &str) -> Option<(Display, Action)> {
    if !(1..=63).contains(&site.len())
        || site.starts_with('-')
        || site.ends_with('-')
        || site.starts_with("xn--")
        || !site
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }

    let digits = ticket.strip_prefix('#').unwrap_or(ticket);
    if !(1..=20).contains(&digits.len())
        || digits.starts_with('0')
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let id = digits.parse::<NonZeroU64>().ok()?;
    let host = format!("{site}.freshdesk.com");
    Some((
        Display {
            title: format!("Freshdesk · Open in app · Ticket #{id}"),
            detail: format!("{host} · Uses your browser account"),
        },
        Action::Open(format!("https://{host}/a/tickets/{id}")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_opens_only_on_the_selected_site() {
        for (site, input, expected) in [
            (
                "desk-one",
                "#42",
                "https://desk-one.freshdesk.com/a/tickets/42",
            ),
            ("desk2", "42", "https://desk2.freshdesk.com/a/tickets/42"),
        ] {
            let (row, action) = shortcut(site, input).unwrap();
            assert_eq!(row.title, "Freshdesk · Open in app · Ticket #42");
            assert!(row.detail.starts_with(&format!("{site}.freshdesk.com · ")));
            assert!(matches!(action, Action::Open(url) if url == expected));
        }
    }

    #[test]
    fn rejects_untrusted_hosts_and_non_ticket_paths() {
        for site in [
            "",
            "-desk",
            "desk-",
            "xn--desk",
            "desk.example",
            "https://desk",
            "desk@evil",
            "desk:443",
            "desk/redirect",
            "desk%2eother",
            "dеsk",
            &"a".repeat(64),
        ] {
            assert!(shortcut(site, "42").is_none());
        }
        for input in [
            "",
            "#",
            "##42",
            "0",
            "042",
            "+42",
            "-42",
            "４２",
            "42\n",
            "42?next=x",
            "42#x",
            "../login",
            "42%2fedit",
            "18446744073709551616",
            "https://desk2.freshdesk.com/a/tickets/42",
        ] {
            assert!(shortcut("desk-one", input).is_none());
        }
    }
}
