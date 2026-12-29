//! Browser handoff only; never register this as a connected account.
use crate::{Action, Display};

/// Supply the exact DNS name from a current, independently approved selection.
/// Never source it from a launcher query, remote record or link.
pub fn shortcut(approved_host: &str) -> Option<(Display, Action)> {
    // Only canonical DNS names on HTTPS port 443, installed at the site root.
    // Reject URL syntax and alternate spellings rather than normalizing them.
    if approved_host.len() > 253
        || !approved_host.contains('.')
        || approved_host.split('.').any(|label| {
            !(1..=63).contains(&label.len())
                || label.starts_with('-')
                || label.ends_with('-')
                || label.starts_with("xn--")
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return None;
    }
    let target = format!("https://{approved_host}/index.php/apps/files/");
    // Browsers can interpret even short or hexadecimal names as IP addresses.
    let url = url::Url::parse(&target).ok()?;
    if url.domain() != Some(approved_host) {
        return None;
    }
    Some((
        Display {
            title: "Nextcloud Files · Open in app".into(),
            detail: format!("{approved_host} · Search files using your browser account"),
        },
        Action::Open(target),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_is_bound_to_the_selected_site() {
        for host in ["team-a.example.org", "team-b.example.org"] {
            let (row, action) = shortcut(host).unwrap();
            assert!(row.title.contains("Open in app"));
            assert!(row.detail.starts_with(host));
            let Action::Open(target) = action else {
                panic!("expected Files handoff");
            };
            assert_eq!(target, format!("https://{host}/index.php/apps/files/"));
        }
    }

    #[test]
    fn rejects_urls_ambiguous_hosts_and_injected_destinations() {
        for host in [
            "",
            "localhost",
            "127.0.0.1",
            "0x7f.1",
            "cloud.example.org.",
            "cloud..example.org",
            "xn--bcher-kva.example.org",
            "https://cloud.example.org",
            "cloud.example.org:8443",
            "cloud.example.org@other.example.org",
            "cloud.example.org/login?redirect_url=https://other.example.org",
            "cloud.example.org#fragment",
            "cloud.example.org\\other",
            "cloud.example.org%2fadmin",
            "cloud.example.org\n",
        ] {
            assert!(shortcut(host).is_none(), "{host:?}");
        }
    }
}
