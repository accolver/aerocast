use super::*;

#[test]
fn only_the_saved_target_enters_the_url() {
    for (target, expected) in [
        (
            Target::Folder("9123456789"),
            "https://app.box.com/folder/9123456789",
        ),
        (
            Target::File("9123456789"),
            "https://app.box.com/file/9123456789",
        ),
    ] {
        let (row, action) = shortcut(target, "  Q1 / Q2 #draft  ").unwrap();
        assert_eq!(row.title, "Q1 / Q2 #draft");
        assert!(row.detail.contains("Open in Box"));
        assert!(row.detail.contains("Local"));
        assert!(matches!(action, Action::Open(url) if url == expected));
    }
}

#[test]
fn rejects_root_links_and_noncanonical_ids() {
    for id in [
        "",
        "0",
        "01",
        "+1",
        "１",
        "1\n",
        "123456789012345678901",
        "https://app.box.com/folder/1",
        "1/../2",
        "1%2F2",
        "1?next=evil",
        "1#2",
    ] {
        for target in [Target::Folder(id), Target::File(id)] {
            assert!(matches!(shortcut(target, "Reports"), Err(Error::Invalid)));
        }
    }
}

#[test]
fn rejects_missing_or_misleading_labels() {
    for label in ["  ", "A\nB", "A\u{202e}B", "A\u{2066}B", &"x".repeat(257)] {
        assert!(matches!(
            shortcut(Target::Folder("42"), label),
            Err(Error::Invalid)
        ));
    }
}
