//! Local browser handoff, outside the connected-account registry.
use crate::{Action, Display};

/// `site` is the independently selected site slug, never part of the query.
/// Only hand the action to the browser on explicit activation.
pub fn shortcut(site: &str, key: &str) -> Option<(Display, Action)> {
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

    // Accept a conservative subset of Jira keys. Never resolve a URL or
    // forward arbitrary search terms, even if they contain a valid key.
    let (project, number) = key.split_once('-')?;
    if !(2..=10).contains(&project.len())
        || !project.as_bytes()[0].is_ascii_alphabetic()
        || !project.bytes().all(|b| b.is_ascii_alphanumeric())
        || !(1..=19).contains(&number.len())
        || number.starts_with('0')
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }

    let key = key.to_ascii_uppercase();
    let host = format!("{site}.atlassian.net");
    Some((
        Display {
            title: format!("Jira Cloud · Open in app · {key}"),
            detail: format!("{host} · Uses your browser account"),
        },
        Action::Open(format!("https://{host}/browse/{key}")),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_key_stays_on_the_selected_site() {
        for (site, expected) in [
            (
                "sample-one",
                "https://sample-one.atlassian.net/browse/AB2-42",
            ),
            (
                "sample-two",
                "https://sample-two.atlassian.net/browse/AB2-42",
            ),
        ] {
            let (row, action) = shortcut(site, "ab2-42").unwrap();
            assert_eq!(row.title, "Jira Cloud · Open in app · AB2-42");
            assert!(row.detail.starts_with(&format!("{site}.atlassian.net ")));
            assert!(matches!(action, Action::Open(url) if url == expected));
        }
    }

    #[test]
    fn rejects_host_overrides_and_invalid_labels() {
        for site in [
            "",
            "-bad",
            "bad-",
            "xn--abc",
            "a.b",
            "a:443",
            "a@b",
            "a/b",
            "a\\b",
            "a?b",
            "a#b",
            "a%2eb",
            "аbc",
            "https://example.org",
        ] {
            assert!(shortcut(site, "AB-1").is_none());
        }
        assert!(shortcut(&"a".repeat(64), "AB-1").is_none());
    }

    #[test]
    fn rejects_partial_keys_searches_and_path_injection() {
        for key in [
            "",
            "AB",
            "-1",
            "AB-",
            "1B-2",
            "AB-0",
            "AB-01",
            "AB--1",
            "AB-1\n",
            "find AB-1",
            "AB-1/../../login",
            "AB-1%2f",
            "AB-1?next=x",
            "AB-1#x",
            "AB-１",
            "https://other.atlassian.net/browse/AB-1",
        ] {
            assert!(shortcut("sample-one", key).is_none());
        }
    }
}
