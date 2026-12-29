use super::*;

#[test]
fn same_local_title_preserves_each_board_destination() {
    for id in ["AbC_123-xyQ=", "xyz9876543A="] {
        let (row, action) = shortcut("  Sprint 4 📝  ", id).unwrap();
        assert_eq!(row.title, "Sprint 4 📝");
        assert_eq!(row.detail, "Miro board · Open in app · Local shortcut");
        let Action::Open(url) = action else {
            panic!("expected a board link");
        };
        assert_eq!(url, format!("https://miro.com/app/board/{id}/"));
    }
}

#[test]
fn rejects_urls_invitation_parameters_and_malformed_ids() {
    for id in [
        "",
        "https://miro.com/app/board/AbC_123-xyQ=/",
        "https://miro.com.evil.invalid/app/board/AbC_123-xyQ=/",
        "AbC_123-xyQ=/?share_link_id=123",
        "AbC_123-xyQ",
        "AbC_123-xy==",
        "AbC_123-xyQQ=",
        "../_123-xyQ=",
        "%2F_123-xyQ=",
        "AbC?123-xyQ=",
        "AbC#123-xyQ=",
        "AbC\\123-xyQ=",
    ] {
        assert!(matches!(shortcut("Retro", id), Err(Error::Invalid)));
    }
}

#[test]
fn rejects_ambiguous_or_oversized_labels() {
    for title in ["", "   ", "Q1\nQ2", "Q1\u{202e}Q2", &"x".repeat(257)] {
        assert!(matches!(
            shortcut(title, "AbC_123-xyQ="),
            Err(Error::Invalid)
        ));
    }
}
