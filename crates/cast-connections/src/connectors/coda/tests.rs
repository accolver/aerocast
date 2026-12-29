use super::*;

#[test]
fn selected_bookmarks_keep_their_own_document_and_page() {
    for (target, expected) in [
        (
            Target::Document {
                doc_id: "Project-A",
            },
            "https://docs.superhuman.com/d/_dProject-A",
        ),
        (
            Target::Page {
                doc_id: "Project_B",
                segment: "Team-Plan_su123",
            },
            "https://docs.superhuman.com/d/_dProject_B/Team-Plan_su123",
        ),
    ] {
        let (row, action) = shortcut(target, "  Plan 📅  ").unwrap();
        assert_eq!(row.title, "Plan 📅");
        assert!(row.detail.contains("Open in app"));
        assert!(matches!(action, Action::Open(url) if url == expected));
    }
}

#[test]
fn rejects_untrusted_paths_and_non_page_targets() {
    for value in [
        "",
        "..",
        "https://evil.invalid",
        "../login_sx",
        "a%2fb_sx",
        "a\\b_sx",
        "a?next=evil_sx",
        "a#b_sx",
        "a\n_sx",
        &"a".repeat(257),
    ] {
        assert!(shortcut(Target::Document { doc_id: value }, "Doc").is_err());
        assert!(page(value).is_err());
    }
    for value in ["login", "canvas-123", "grid-123", "Plan_s"] {
        assert!(page(value).is_err());
    }
}

fn page(segment: &str) -> Result<(Display, Action)> {
    shortcut(
        Target::Page {
            doc_id: "DocA",
            segment,
        },
        "Page",
    )
}

#[test]
fn rejects_empty_or_misleading_titles() {
    for title in ["", "   ", "A\nB", "\u{202e}fake", &"x".repeat(257)] {
        assert!(shortcut(Target::Document { doc_id: "DocA" }, title).is_err());
    }
}
