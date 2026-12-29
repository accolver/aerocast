//! Open a numbered ticket in the selected Zendesk workspace.
use crate::*;
use std::num::NonZeroU64;

/// Supply the saved workspace subdomain separately from the ticket field.
pub fn shortcut(subdomain: &str, ticket: &str) -> Result<(Display, Action)> {
    if !(1..=63).contains(&subdomain.len())
        || subdomain.starts_with('-')
        || subdomain.ends_with('-')
        || !subdomain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(Error::Invalid);
    }
    let tenant = subdomain.to_ascii_lowercase();
    if tenant.starts_with("xn--") {
        return Err(Error::Invalid);
    }

    let digits = ticket.strip_prefix('#').unwrap_or(ticket);
    if digits.len() > 20 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Invalid);
    }
    let id = digits.parse::<NonZeroU64>().map_err(|_| Error::Invalid)?;
    let host = format!("{tenant}.zendesk.com");
    Ok((
        Display {
            title: format!("Zendesk ticket #{id}"),
            detail: format!("Open in app · {host} · Browser account"),
        },
        Action::Open(format!("https://{host}/agent/tickets/{id}")),
    ))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
