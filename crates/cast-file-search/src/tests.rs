use super::*;

#[cfg(unix)]
#[test]
fn audit_find_keeps_complete_matches_after_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("/usr/bin/find");
    cmd.arg(dir.path())
        .arg(dir.path().join("missing"))
        .arg("-print0");
    assert_eq!(
        run(cmd, 10, &|| false).unwrap(),
        [dir.path().to_str().unwrap()]
    );
}
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

#[test]
fn stalled_reap_does_not_block_search_and_finishes_after_return() {
    let (release, wait) = tokio::sync::oneshot::channel();
    let (done, reaped) = std::sync::mpsc::channel();
    let (returned, ready) = std::sync::mpsc::channel();
    let job = std::thread::spawn(move || {
        runtime().unwrap().block_on(async {
            reap(async move {
                let _ = wait.await;
                done.send(()).unwrap();
            })
            .await;
        });
        returned.send(()).unwrap();
    });
    let result = ready.recv_timeout(Duration::from_secs(1));
    release.send(()).unwrap();
    job.join().unwrap();
    result.expect("cleanup blocked the search worker");
    reaped.recv_timeout(Duration::from_secs(1)).unwrap();
}

#[cfg(unix)]
#[test]
fn rejected_paths_do_not_consume_the_row_budget() {
    let mut cmd = Command::new("/usr/bin/printf");
    let mut output: String = (0..50).map(|i| format!("/tmp/\u{202e}{i}\\0")).collect();
    output.push_str("/tmp/real\\0");
    cmd.arg(output);
    assert_eq!(run(cmd, 50, &|| false).unwrap(), ["/tmp/real"]);
}

#[cfg(target_os = "linux")]
#[test]
fn scoped_search_filters_before_limit_and_respects_hidden_for_browsing() {
    let root = tempfile::tempdir().unwrap();
    let docs = root.path().join("Docs");
    let other = root.path().join("Other");
    std::fs::create_dir(&docs).unwrap();
    std::fs::create_dir(&other).unwrap();
    for name in ["needle.tmp", ".needle", "needle.txt"] {
        std::fs::write(docs.join(name), "").unwrap();
    }
    std::fs::write(other.join("needle.txt"), "").unwrap();
    let mut options = FileSearchOptions {
        scopes: vec![docs.clone()],
        ignores: vec!["*.tmp".into()],
        show_hidden: false,
        search_contents: false,
    };
    let search = |query, options: &FileSearchOptions| {
        linux_with_options(query, root.path(), 10, &|| false, options).unwrap()
    };
    assert_eq!(
        search("needle", &options),
        [docs.join("needle.txt").to_str().unwrap()]
    );
    assert!(search("~/Other/", &options).is_empty());
    assert!(search("~/Docs/../Other/", &options).is_empty());
    assert_eq!(search("~/Docs/", &options).len(), 1);
    options.show_hidden = true;
    assert_eq!(search("~/Docs/", &options).len(), 2);
    assert_eq!(search("needle", &options).len(), 2);
    options.ignores.push("needle.txt".into());
    assert_eq!(
        linux_with_options("needle", root.path(), 1, &|| false, &options).unwrap(),
        [docs.join(".needle").to_str().unwrap()]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn follow_home_link_but_not_descendant_links() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let actual = root.path().join("actual");
    let external = root.path().join("external");
    std::fs::create_dir(&actual).unwrap();
    std::fs::create_dir(&external).unwrap();
    symlink(&actual, &home).unwrap();
    symlink(&external, actual.join("outside")).unwrap();
    std::fs::write(actual.join("needle"), "").unwrap();
    std::fs::write(external.join("needle"), "").unwrap();
    assert_eq!(
        run(
            find(
                "needle",
                &FileSearchOptions {
                    scopes: vec![home.clone()],
                    ..Default::default()
                }
            ),
            10,
            &|| false
        )
        .unwrap(),
        [home.join("needle").to_str().unwrap()]
    );
}

#[test]
fn fd_uses_literal_full_paths_after_option_terminator() {
    let q = "-e $(touch pwn) ' []*.pdf";
    let cmd = fd(
        "fdfind",
        q,
        &FileSearchOptions {
            scopes: vec!["/home/a user".into()],
            ..Default::default()
        },
    );
    let args: Vec<_> = cmd
        .as_std()
        .get_args()
        .map(|a| a.to_str().unwrap())
        .collect();
    assert!(args.contains(&"--fixed-strings"));
    assert!(args.contains(&"--full-path"));
    assert!(args.contains(&"--print0"));
    assert!(args.ends_with(&["--", q, "/home/a user"]));
}

#[test]
fn spotlight_predicate_cannot_be_terminated_by_user_text() {
    let cmd = spotlight(r#"a" || * = ? \test"#);
    let args: Vec<_> = cmd
        .as_std()
        .get_args()
        .map(|a| a.to_str().unwrap())
        .collect();
    assert_eq!(
        args,
        ["-0", r#"kMDItemFSName == "*a\" || \* = \? \\test*"cd"#]
    );
}

#[test]
fn spotlight_contents_share_one_scoped_literal_query() {
    let cmd = spotlight_in(r#"a"*?"#, Some(Path::new("/Users/a user")), true);
    let args: Vec<_> = cmd.as_std().get_args().collect();
    assert_eq!(
        args,
        [
            "-onlyin",
            "/Users/a user",
            "-0",
            r#"kMDItemFSName == "*a\"\*\?*"cd || kMDItemTextContent == "*a\"\*\?*"cd"#,
        ]
    );
    assert_eq!(
        rank_search_paths(
            vec!["/Docs/a.txt".into(), "/Docs/my-note.txt".into()],
            "note",
            None,
            1,
        ),
        ["/Docs/my-note.txt"]
    );
}

#[cfg(unix)]
#[test]
fn bounded_exact_paths_only() {
    let mut cmd = Command::new("/usr/bin/printf");
    cmd.arg(r"relative\0https://a\0/tmp/bad\nfile\0/tmp/bad \0/tmp/\377\0/tmp/one\0/tmp/one\0/tmp/二\0/tmp/three\0");
    assert_eq!(run(cmd, 2, &|| false).unwrap(), ["/tmp/one", "/tmp/二"]);
}

#[cfg(unix)]
#[test]
fn truncated_output_nonzero_exit_and_oversize_are_errors() {
    for (program, args) in [
        ("/usr/bin/printf", vec!["/tmp/truncated"]),
        ("/usr/bin/false", vec![]),
        ("/usr/bin/printf", vec!["%1000000s", "x"]),
    ] {
        let mut cmd = Command::new(program);
        cmd.args(args);
        assert!(run(cmd, 5, &|| false).is_err());
    }
}

#[cfg(unix)]
#[test]
fn cancellation_interrupts_silent_child() {
    let start = Instant::now();
    let mut cmd = Command::new("/bin/sleep");
    cmd.arg("20");
    assert!(run(cmd, 5, &|| start.elapsed() > Duration::from_millis(50)).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[cfg(unix)]
#[test]
fn silent_process_hits_deadline_without_cancellation() {
    let start = Instant::now();
    let mut cmd = Command::new("/bin/sleep");
    cmd.arg("20");
    assert!(run(cmd, 5, &|| false).is_err());
    assert!((Duration::from_secs(5)..Duration::from_secs(10)).contains(&start.elapsed()));
}

#[test]
fn blank_invalid_or_cancelled_queries_never_spawn() {
    for q in ["", "   ", "\0", "line\nbreak", &"x".repeat(1025)] {
        assert!(linux(q, "/missing".as_ref(), 5, &|| false).is_err());
    }
    assert!(linux("name", "/missing".as_ref(), 0, &|| false).is_err());
    assert!(linux("name", "/missing".as_ref(), 5, &|| true).is_err());
}

#[test]
#[cfg(target_os = "linux")]
fn real_linux_search_matches_directory_and_literal_filename() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("A folder");
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("-[a]*.pdf");
    std::fs::write(&file, "").unwrap();
    std::fs::write(dir.join("ab.pdf"), "").unwrap();
    for query in ["-[a]*", "folder/-[a]"] {
        assert_eq!(
            linux(query, home.path(), 5, &|| false).unwrap(),
            [file.to_str().unwrap()]
        );
    }
}

#[cfg(unix)]
#[test]
fn path_filter_runs_before_limit_and_rejects_unrelated_directories() {
    let mut cmd = Command::new("/usr/bin/printf");
    cmd.arg(r"/x/a.pdf\0/tmp/Work/A.pdf\0");
    assert_eq!(
        collect(cmd, 1, &|| false, Some("work/a")).unwrap(),
        ["/tmp/Work/A.pdf"]
    );
}

#[cfg(unix)]
#[test]
fn spawned_command_is_not_required_to_finish_after_the_limit() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", r"printf '/tmp/one\0'; exec /bin/sleep 20"]);
    let start = Instant::now();
    assert_eq!(run(cmd, 1, &|| false).unwrap(), ["/tmp/one"]);
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn browse_path_expands_tilde_lists_exact_dir_and_handles_dotfiles() {
    let home = tempfile::tempdir().unwrap();
    let downloads = home.path().join("Downloads");
    let docs = home.path().join("Documents");
    std::fs::create_dir(&downloads).unwrap();
    std::fs::create_dir(&docs).unwrap();
    std::fs::write(home.path().join("down_notes.txt"), "").unwrap();
    std::fs::write(downloads.join("report.pdf"), "").unwrap();
    std::fs::write(downloads.join(".hidden"), "").unwrap();
    std::fs::create_dir(downloads.join("Archive")).unwrap();

    // Prefix filter puts matching directories before files
    let prefix = browse_path("~/Down", Some(home.path()), 10, &|| false).unwrap();
    assert_eq!(
        prefix,
        vec![
            downloads.to_str().unwrap().to_string(),
            home.path()
                .join("down_notes.txt")
                .to_str()
                .unwrap()
                .to_string(),
        ]
    );

    // Exact directory (without trailing slash) immediately lists contents (dirs first, skipping dotfiles)
    let contents = browse_path("~/Downloads", Some(home.path()), 10, &|| false).unwrap();
    assert_eq!(
        contents,
        vec![
            downloads.join("Archive").to_str().unwrap().to_string(),
            downloads.join("report.pdf").to_str().unwrap().to_string(),
        ]
    );

    // Trailing `/.` lists dotfiles with clean paths (no `/./`)
    let hidden = browse_path("~/Downloads/.", Some(home.path()), 10, &|| false).unwrap();
    assert_eq!(
        hidden,
        vec![downloads.join(".hidden").to_str().unwrap().to_string()]
    );

    // `~foo` is NOT a tilde path query
    assert!(!is_path_query("~foo"));
    assert!(is_path_query("~"));
    assert!(is_path_query("~/Downloads"));
    assert!(is_path_query("/tmp"));
}

#[test]
fn partial_folder_names_beat_files_inside_a_custom_search_scope() {
    let home = tempfile::tempdir().unwrap();
    let scope = home.path().join("work");
    let folder = scope.join("client/Proposals");
    std::fs::create_dir_all(&folder).unwrap();
    let file = scope.join("prop");
    std::fs::write(&file, "").unwrap();
    let options = FileSearchOptions {
        scopes: vec![scope],
        ..Default::default()
    };
    let results = rank_name_matches(
        vec![file.display().to_string(), folder.display().to_string()],
        "prop",
        Some(home.path()),
        1,
        &|| false,
        &options,
    )
    .unwrap();
    assert_eq!(results, [folder.to_str().unwrap()]);
}

#[test]
fn home_folder_survives_a_full_native_result_set() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let docs = home.join("Documents");
    std::fs::create_dir(&docs).unwrap();
    let mut options = FileSearchOptions {
        scopes: vec![home.into()],
        ..Default::default()
    };
    let search = |query, paths, limit, options: &FileSearchOptions| {
        rank_name_matches(paths, query, Some(home), limit, &|| false, options).unwrap()
    };
    let deep = home
        .join("dev/node_modules/Documents")
        .display()
        .to_string();
    let file = home.join("doc.txt").display().to_string();
    let folder = docs.display().to_string();
    assert_eq!(
        search("documents", vec![deep], 1, &options),
        [folder.clone()]
    );
    assert_eq!(
        search("doc", vec![file.clone(), folder.clone()], 3, &options),
        [folder, file]
    );
    options.ignores.push("Documents".into());
    assert!(search("documents", vec![], 1, &options).is_empty());
}

#[test]
fn rank_search_paths_prioritizes_user_files_over_library_and_system() {
    let absolute = |path: &str| {
        if cfg!(windows) {
            format!("C:{path}")
        } else {
            path.to_owned()
        }
    };
    let root = absolute("/Users/alice");
    let home = Path::new(&root);
    let ranked = rank_search_paths(
        vec![
            absolute("/System/Library/Speech/voice.plist"),
            absolute("/Library/Audio/voice.aiff"),
            absolute("/Users/alice/Library/Caches/voice.db"),
            absolute("/Users/alice/dev/app/target/debug/voice.d"),
            absolute("/Users/alice/dev/nullclaw/src/voice.zig"),
        ],
        "voice",
        Some(home),
        5,
    );
    assert_eq!(
        ranked,
        vec![
            absolute("/Users/alice/dev/nullclaw/src/voice.zig"),
            absolute("/Users/alice/dev/app/target/debug/voice.d"),
            absolute("/Users/alice/Library/Caches/voice.db"),
            absolute("/Library/Audio/voice.aiff"),
            absolute("/System/Library/Speech/voice.plist"),
        ]
    );

    // Spotlight `-onlyin` scope placement and limit truncation + name_rank ordering
    let scoped_cmd = spotlight_in("voice", Some(home), false);
    let args: Vec<_> = scoped_cmd
        .as_std()
        .get_args()
        .map(|a| a.to_str().unwrap())
        .collect();
    assert_eq!(
        args,
        [
            "-onlyin",
            root.as_str(),
            "-0",
            r#"kMDItemFSName == "*voice*"cd"#
        ]
    );

    let name_ordered = rank_search_paths(
        vec![
            absolute("/Users/alice/my_voice_note.txt"),
            absolute("/Users/alice/voice_memo.txt"),
            absolute("/Users/alice/voice"),
        ],
        "voice",
        Some(home),
        2,
    );
    assert_eq!(
        name_ordered,
        vec![absolute("/Users/alice/voice"), absolute("/Users/alice/voice_memo.txt")]
    );
}
