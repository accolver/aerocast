use super::*;

#[test]
fn selected_project_opens_only_its_dashboard() {
    for (name, expected) in [
        (
            "alpha-1",
            "https://app.netlify.com/projects/alpha-1/deploys",
        ),
        ("beta", "https://app.netlify.com/projects/beta/deploys"),
    ] {
        let (row, action) = shortcut(ProjectName::try_from(name).unwrap());
        assert!(row.title.contains(name));
        assert!(row.detail.contains("Open in app"));
        assert!(matches!(action, Action::Open(url) if url == expected));
    }
}

#[test]
fn rejects_empty_malformed_and_hostile_bookmarks() {
    for name in [
        "",
        "-start",
        "end-",
        "site\n",
        "site\u{202e}",
        "site.netlify.app",
        "https://evil.invalid",
        "../login",
        "site%2f..%2flogin",
        "site\\redirect",
        "site?next=//evil.invalid",
        "site#fragment",
    ] {
        assert!(matches!(ProjectName::try_from(name), Err(Error::Invalid)));
    }
    assert!(ProjectName::try_from("a".repeat(63).as_str()).is_ok());
    assert!(ProjectName::try_from("a".repeat(64).as_str()).is_err());
}
