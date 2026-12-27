use cast_script::*;

#[test]
fn typed_argv_rejects_spoofing_and_keeps_optional_slot() {
    let meta = parse_script_header(
        r#"# @raycast.schemaVersion 1
# @raycast.title Test
# @raycast.mode silent
# @raycast.argument2 {"type":"dropdown","data":[{"title":"A","value":"ü /?"}],"percentEncoded":true}
# @raycast.argument1 {"type":"text","optional":true}
# @raycast.argument3 {"type":"password"}"#,
    )
    .unwrap();
    let args = |values: &[&str]| {
        meta.argv(
            &values
                .iter()
                .map(|s| SecretString::new((*s).into()))
                .collect::<Vec<_>>(),
        )
    };
    let argv = args(&["", "ü /?", "secret"]).unwrap();
    assert_eq!(
        argv.iter().map(SecretString::expose).collect::<Vec<_>>(),
        ["", "%C3%BC%20%2F%3F", "secret"]
    );
    assert!(!format!("{argv:?}").contains("secret"));
    for values in [
        vec!["", "A", "secret"],
        vec!["", "ü /?", ""],
        vec!["", "ü /?"],
        vec!["", "ü /?", "s\0"],
        vec!["", "ü /?", "secret", "extra"],
    ] {
        assert!(args(&values).is_err());
    }
}

#[test]
fn windows_policy() {
    for ext in ["js", "ts", "py", "ps1", "PS1", "sh"] {
        assert!(windows_interpreter(ext, "#!/usr/bin/env bash", false).is_some());
    }
    for sh in [
        "#!/bin/evil",
        "#!//host/share/bash",
        "#!/usr/bin/env -S bash",
        "#!/bin/bash -c",
    ] {
        assert!(windows_interpreter("sh", sh, false).is_none());
    }
    for ext in ["bat", "cmd"] {
        assert!(windows_interpreter(ext, "", false).is_none());
        assert!(windows_interpreter(ext, "", true).is_some());
    }
    for c in "\r\n\0\"()&|<>^%!".chars() {
        assert!(!safe_batch_value(&format!("a{c}b")));
    }
}
