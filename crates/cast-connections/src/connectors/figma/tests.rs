use super::*;

#[test]
fn bookmarks_keep_file_kind_and_case_without_sending_local_labels() {
    for (file, kind, url) in [
        (
            File::Design("ExampleDesignKey01"),
            "Figma Design",
            "https://www.figma.com/design/ExampleDesignKey01",
        ),
        (
            File::FigJam("ExampleBoardKey02"),
            "FigJam",
            "https://www.figma.com/board/ExampleBoardKey02",
        ),
    ] {
        let (row, action) = shortcut(file, "  Private sketch  ").unwrap();
        assert_eq!(row.title, "Private sketch");
        assert!(row.detail.contains(kind));
        assert!(matches!(action, Action::Open(link) if link == url));
    }
}

#[test]
fn rejects_links_path_injection_and_share_parameters() {
    for key in [
        "",
        "https://www.figma.com.evil.invalid/design/Abc",
        "../login",
        "Abc%2Fredirect",
        "Abc\\other",
        "Abc?t=private",
        "Abc#fragment",
        &"A".repeat(129),
    ] {
        assert!(matches!(
            shortcut(File::Design(key), "File"),
            Err(Error::Invalid)
        ));
    }
}

#[test]
fn rejects_blank_oversized_and_misleading_labels() {
    for label in [" ", "A\nB", "\u{202e}fake", &"A".repeat(257)] {
        assert!(matches!(
            shortcut(File::FigJam("Board01"), label),
            Err(Error::Invalid)
        ));
    }
}
