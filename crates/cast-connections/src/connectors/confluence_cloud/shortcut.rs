//! Local bookmarks only. Never include this in the connected-account registry.
use crate::{Action, Display};
use std::num::NonZeroU64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Space<'a> {
    pub site: &'a str,
    pub key: &'a str,
}

pub struct Bookmark<'a> {
    pub space: Space<'a>,
    pub page_id: NonZeroU64,
    pub title: &'a str,
}

/// Match a local bookmark against an independently selected space. The browser
/// decides account and access on activation; a space key is not an access check.
pub fn shortcut(
    selected: Space<'_>,
    page: &Bookmark<'_>,
    query: &str,
) -> Option<(Display, Action)> {
    let Space { site, key } = selected;
    if page.space != selected
        || !(1..=63).contains(&site.len())
        || site.starts_with('-')
        || site.ends_with('-')
        || site.starts_with("xn--")
        || !site
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || !(1..=64).contains(&key.len())
        || !key.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }

    let title = page.title.trim();
    if title.is_empty()
        || page.title.len() > 512
        || page.title.chars().any(char::is_control)
        || !title.to_lowercase().contains(&query.trim().to_lowercase())
    {
        return None;
    }

    let host = format!("{site}.atlassian.net");
    Some((
        Display {
            title: format!("Confluence Cloud · Open in app · {title}"),
            detail: format!("{host} · {key} · Uses your browser account"),
        },
        Action::Open(format!(
            "https://{host}/wiki/spaces/{key}/pages/{}",
            page.page_id
        )),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEAM: Space<'static> = Space {
        site: "sample-one",
        key: "DOC2",
    };

    fn fixture(space: Space<'_>) -> Bookmark<'_> {
        Bookmark {
            space,
            page_id: NonZeroU64::new(12345).unwrap(),
            title: "Café launch #1?draft",
        }
    }

    #[test]
    fn filters_locally_and_opens_only_the_numeric_page_route() {
        let page = fixture(TEAM);
        let (row, action) = shortcut(TEAM, &page, " CAFÉ ").unwrap();
        assert!(row.title.contains("Open in app · Café launch #1?draft"));
        assert!(row.detail.starts_with("sample-one.atlassian.net · DOC2"));
        assert!(matches!(action, Action::Open(url)
            if url == "https://sample-one.atlassian.net/wiki/spaces/DOC2/pages/12345"));
        assert!(shortcut(TEAM, &page, "another page").is_none());
        assert!(shortcut(TEAM, &page, "").is_some());
    }

    #[test]
    fn matching_title_and_id_do_not_override_selection() {
        let other_site = Space {
            site: "sample-two",
            ..TEAM
        };
        let other_space = Space { key: "OPS", ..TEAM };
        for space in [other_site, other_space] {
            assert!(shortcut(TEAM, &fixture(space), "launch").is_none());
        }
    }

    #[test]
    fn rejects_hostile_bookmarks_even_when_selected() {
        for site in ["", "evil.example", "a@b", "a:443", "a/b", "-a", "xn--test"] {
            let space = Space { site, ..TEAM };
            assert!(shortcut(space, &fixture(space), "").is_none());
        }
        for key in ["", "..", "../login", "a%2fb", "a?next=x", "a#b"] {
            let space = Space { key, ..TEAM };
            assert!(shortcut(space, &fixture(space), "").is_none());
        }
        for title in ["  ", "a\nb", "\0"] {
            let page = Bookmark {
                title,
                ..fixture(TEAM)
            };
            assert!(shortcut(TEAM, &page, "").is_none());
        }
    }
}
