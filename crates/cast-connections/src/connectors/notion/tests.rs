use super::*;

const PAGE: &str = "000000000000400080000000000000AB";
const DATABASE: &str = "123456789abc4def8123456789abcdef";

#[test]
fn same_label_keeps_distinct_saved_targets() {
    for (kind, id, object) in [
        (Kind::Page, PAGE, "page"),
        (Kind::Database, DATABASE, "database"),
    ] {
        let (row, action) = shortcut(kind, "  Roadmap 📚  ", id).unwrap();
        assert_eq!(row.title, "Roadmap 📚");
        assert!(row.detail.contains(object));
        assert!(row.detail.contains("Open in app"));
        let expected = format!("https://www.notion.so/{}", id.to_ascii_lowercase());
        assert!(matches!(action, Action::Open(url) if url == expected));
    }
}

#[test]
fn rejects_links_and_malformed_ids() {
    for id in [
        "",
        "00000000000000000000000000000000",
        "0000000000004000800000000000000g",
        "+0000000000040008000000000000001",
        "https://www.notion.so.evil.test/login",
        "https://www.notion.so/reset",
        "123456789abc4def8123456789abcdef?next=https://evil.test",
        "123456789abc4def8123456789abcdef/../login",
    ] {
        assert!(matches!(
            shortcut(Kind::Page, "Plan", id),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn rejects_empty_oversized_and_misleading_labels() {
    for title in [" ", "Plan\nOpen", "Plan\u{202e}txt", &"a".repeat(257)] {
        assert!(shortcut(Kind::Database, title, DATABASE).is_err());
    }
}
