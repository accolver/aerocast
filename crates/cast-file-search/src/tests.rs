use super::*;
use std::time::{Duration, Instant};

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
        run(find("needle", &home), 10, &|| false).unwrap(),
        [home.join("needle").to_str().unwrap()]
    );
}

#[test]
fn fd_uses_literal_full_paths_after_option_terminator() {
    let q = "-e $(touch pwn) ' []*.pdf";
    let cmd = fd("fdfind", q, "/home/a user".as_ref());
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
fn bounded_exact_paths_only() {
    let mut cmd = Command::new("/usr/bin/printf");
    cmd.arg(r"relative\0https://a\0/tmp/bad\nfile\0/tmp/bad \0/tmp/\377\0/tmp/one\0/tmp/one\0/tmp/二\0/tmp/three\0");
    assert_eq!(run(cmd, 2, &|| false).unwrap(), ["/tmp/one", "/tmp/二"]);
}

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

#[test]
fn cancellation_interrupts_silent_child() {
    let start = Instant::now();
    let mut cmd = Command::new("/bin/sleep");
    cmd.arg("20");
    assert!(run(cmd, 5, &|| start.elapsed() > Duration::from_millis(50)).is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
}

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

#[test]
fn path_filter_runs_before_limit_and_rejects_unrelated_directories() {
    let mut cmd = Command::new("/usr/bin/printf");
    cmd.arg(r"/x/a.pdf\0/tmp/Work/A.pdf\0");
    assert_eq!(
        collect(cmd, 1, &|| false, Some("work/a")).unwrap(),
        ["/tmp/Work/A.pdf"]
    );
}

#[test]
fn spawned_command_is_not_required_to_finish_after_the_limit() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", r"printf '/tmp/one\0'; exec /bin/sleep 20"]);
    let start = Instant::now();
    assert_eq!(run(cmd, 1, &|| false).unwrap(), ["/tmp/one"]);
    assert!(start.elapsed() < Duration::from_secs(2));
}
