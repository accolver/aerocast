use cast_script::*;

#[test]
fn heredoc_is_not_a_header_and_inline_never_takes_input() {
    let tags = "# @raycast.schemaVersion 1\n# @raycast.title A\n# @raycast.mode inline\n";
    assert!(parse_script_header(&format!("#!/bin/sh\ncat <<EOF\n{tags}EOF")).is_err());
    assert!(
        parse_script_header(&format!(
            "{tags}# @raycast.argument1 {{\"type\":\"password\"}}"
        ))
        .is_err()
    );
}

fn parse(extra: &str) -> Result<ScriptMetadata, ScriptParseError> {
    parse_script_header(&format!(
        "# @raycast.schemaVersion 1\n# @raycast.title A\n# @raycast.mode compact\n# @raycast.{extra}"
    ))
}

#[test]
fn reject_ambiguous_or_malformed_metadata() {
    for bad in [
        "argument1 null",
        "argument1 {}",
        "argument1 {\"type\":\"secret\"}",
        "argument1 {\"type\":\"dropdown\"}",
        "argument1 {\"type\":\"dropdown\",\"data\":[]}",
        "argument1 {\"type\":\"password\",\"optional\":\"false\"}",
        "argument2 {\"type\":\"text\"}",
        "argument4 {\"type\":\"text\"}",
        "needsConfirmation yes",
        "needsConfirmation",
        "schemaVersion 2",
        "title duplicate",
        "refreshTime 10s",
        "argument1 {\"type\":\"text\"}\n# @raycast.argument1 {\"type\":\"password\"}",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn refresh_is_checked_and_unicode_safe() {
    for (time, secs) in [
        ("10s", 10),
        ("3m", 180),
        ("1h", 3600),
        ("2d", 172800),
        ("9s", 0),
        ("1🕑", 0),
        ("18446744073709551615d", 0),
    ] {
        let result = parse_script_header(&format!(
            "// @raycast.schemaVersion 1\n// @raycast.title A\n// @raycast.mode inline\n// @raycast.refreshTime {time}"
        ));
        assert_eq!(
            result.ok().and_then(|m| m.refresh_time_secs),
            (secs > 0).then_some(secs)
        );
    }
}

#[test]
fn metadata_survives_discovery() {
    for prefix in ["#", "//", "::", "REM ", "rem "] {
        let source = [
            "schemaVersion 1",
            "title A",
            "mode silent",
            "author Jane",
            "authorURL https://example.org",
            "icon ☀",
            "iconDark ☾",
            "currentDirectoryPath ~/work",
            "packageName Tools",
            "description test",
        ]
        .map(|s| format!("{prefix} @raycast.{s}"))
        .join("\r\n");
        let val = serde_json::to_value(parse_script_header(&source).unwrap()).unwrap();
        for (k, v) in [
            ("author", "Jane"),
            ("author_url", "https://example.org"),
            ("icon", "☀"),
            ("icon_dark", "☾"),
            ("current_directory_path", "~/work"),
            ("package_name", "Tools"),
            ("description", "test"),
        ] {
            assert_eq!(val[k], v);
        }
    }
}
