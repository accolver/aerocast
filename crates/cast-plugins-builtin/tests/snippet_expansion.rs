use cast_plugins_builtin::snippets::expand;

#[test]
fn snippets_reject_cursor_splitting_a_grapheme_after_substitution() {
    let now = "2025-01-01T00:00:00".parse().unwrap();
    for (body, clip) in [
        ("e{cursor}{clipboard}", "\u{301}x"),
        ("{clipboard}{cursor}🚀!", "👩\u{200d}"),
        ("{clipboard}{cursor}\n", "\r"),
        ("🇱{cursor}{clipboard}", "🇹"),
    ] {
        assert!(expand(body, Some(clip), now).is_err(), "{body}");
    }
    assert_eq!(
        expand("e{clipboard}{cursor}x", Some("\u{301}"), now)
            .unwrap()
            .cursor_left,
        1
    );
}

#[test]
fn snippets_expand_once_with_one_local_timestamp_and_literal_clipboard() {
    let now = "2024-02-29T03:04:05".parse().unwrap();
    let result = expand(
        "{date} {time}\n{clipboard}/{clipboard}{cursor}👩‍🚀e\u{301}!",
        Some("{cursor}{date}💖"),
        now,
    )
    .unwrap();
    assert_eq!(
        result.text,
        "2024-02-29 03:04:05\n{cursor}{date}💖/{cursor}{date}💖👩‍🚀e\u{301}!"
    );
    assert_eq!(result.cursor_left, 3);
}

#[test]
fn snippets_preserve_unknown_tokens_unmatched_braces_and_whitespace() {
    let now = "2025-01-01T00:00:00".parse().unwrap();
    for literal in ["  {unknown} } {", "{}", "λ\n\n", "{Clipboard}", "a\tb"] {
        let result = expand(literal, None, now).unwrap();
        assert_eq!(result.text, literal);
        assert_eq!(result.cursor_left, 0);
    }
    assert_eq!(expand("x{cursor}", None, now).unwrap().text, "x");
    assert_eq!(expand("{cursor}{time}", None, now).unwrap().cursor_left, 8);
}

#[test]
fn snippets_fail_closed_on_unavailable_or_oversized_clipboard_and_bad_cursor() {
    let now = "2025-01-01T00:00:00".parse().unwrap();
    for bad in ["", "{cursor}", "{cursor}x{cursor}", "a\0b", "a{clipboard}"] {
        assert!(expand(bad, None, now).is_err());
    }
    let clip = "x".repeat(524_288);
    assert!(expand("{clipboard}{clipboard}", Some(&clip), now).is_ok());
    assert!(expand("x{clipboard}{clipboard}", Some(&clip), now).is_err());
    assert!(expand("x{clipboard}", Some("a\0b"), now).is_err());
}
