use super::*;
use cast_platform::{MockPlatformBackend, OsProfile};
use std::fs;

fn provider(root: &Path, depth: usize) -> Box<dyn BuiltinPlugin> {
    let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    let prefs = &mut config
        .plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences;
    prefs.insert("roots".into(), format!("{0},{0}", root.display()));
    prefs.insert("max-depth".into(), depth.to_string());
    plugin(&config, Arc::new(MockPlatformBackend::default()))
}

#[test]
fn browses_worktrees_and_ranks_name_before_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for dir in [
        "team-tools/aaa",
        "Tools",
        ".hidden",
        "target/pkg",
        "deep/group/project",
        "Tools/nested",
    ] {
        fs::create_dir_all(root.join(dir).join(".git")).unwrap();
    }
    fs::create_dir(root.join("Tools-worktree")).unwrap();
    fs::write(
        root.join("Tools-worktree/.git"),
        "gitdir: ../Tools/.git/worktrees/other",
    )
    .unwrap();
    let p = provider(root, 2);
    assert!(p.search_on_empty());
    assert_eq!(p.root_items().len(), 1);
    assert_eq!(p.search("", 50, &|| false).unwrap().len(), 3);
    let rows = p.search("TOOLS", 2, &|| false).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title, "Tools");
    assert_eq!(rows[1].title, "Tools-worktree");
    assert_eq!(p.search("tools/aa", 1, &|| false).unwrap()[0].title, "aaa");
    assert!(p.search("bad\nquery", 10, &|| false).is_err());
    assert!(p.search("", 0, &|| false).unwrap().is_empty());
}

#[test]
fn stops_during_enumeration() {
    let tmp = tempfile::tempdir().unwrap();
    for n in 0..40 {
        fs::create_dir_all(tmp.path().join(n.to_string()).join(".git")).unwrap();
    }
    let calls = std::cell::Cell::new(0);
    let rows = provider(tmp.path(), 1)
        .search("", 50, &|| {
            calls.set(calls.get() + 1);
            calls.get() >= 12
        })
        .unwrap();
    assert_eq!(calls.get(), 12);
    assert!(rows.is_empty());
}

#[test]
fn validates_targets_again_at_activation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("projects");
    let project = root.join("My repo; $test");
    let other = tmp.path().join("outside");
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::create_dir_all(other.join(".git")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, root.join("link")).unwrap();
    let p = provider(&root, 1);
    let rows = p.search("", 10, &|| false).unwrap();
    assert_eq!(rows.len(), 1);
    let item = &rows[0];
    let open = |payload| p.execute(&item.stable_key, "open", payload, None);
    assert!(
        matches!(open(&item.payload), PluginActionOutcome::OpenTarget { target, .. } if target == item.payload["path"])
    );
    let forged = BTreeMap::from([(
        "path".into(),
        other.canonicalize().unwrap().display().to_string(),
    )]);
    assert!(matches!(open(&forged), PluginActionOutcome::Error(_)));
    fs::remove_dir(project.join(".git")).unwrap();
    assert!(matches!(open(&item.payload), PluginActionOutcome::Error(_)));
}

#[test]
fn launcher_keeps_paths_literal() {
    let p = Launchers {
        editor: "/opt/My Editor".into(),
        terminal: Some("kitty".into()),
    };
    let path = "/tmp/My repo; $(test)";
    let editor = p.launcher("editor", path);
    assert_eq!(editor.get_program(), "/opt/My Editor");
    assert_eq!(
        editor.get_args().collect::<Vec<_>>(),
        [std::ffi::OsStr::new(path)]
    );
    let terminal = p.launcher("terminal", path);
    assert_eq!(terminal.get_program(), "kitty");
    assert_eq!(terminal.get_current_dir(), Some(Path::new(path)));
    assert_eq!(terminal.get_args().len(), 0);
    #[cfg(target_os = "macos")]
    {
        let mac_default = Launchers {
            editor: "code".into(),
            terminal: None,
        }
        .launcher("terminal", path);
        assert_eq!(mac_default.get_program(), "/usr/bin/open");
        assert_eq!(
            mac_default.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("-a"),
                std::ffi::OsStr::new("Terminal"),
                std::ffi::OsStr::new("--"),
                std::ffi::OsStr::new(path),
            ]
        );
    }
}

#[test]
fn repository_metadata_is_local_and_commands_quote_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let git = tmp.path().join("it's mine/.git");
    fs::create_dir_all(&git).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/feature/one\n").unwrap();
    fs::write(
        git.join("config"),
        "[remote \"origin\"]\n url = git@example.org:org/repo.git",
    )
    .unwrap();
    let p = provider(tmp.path(), 1);
    let row = p.search("", 1, &|| false).unwrap().remove(0);
    let run = |id| p.execute(&row.stable_key, id, &row.payload, None);
    assert!(
        matches!(run("copy-branch"), PluginActionOutcome::CopyToClipboard { text, .. } if text == "feature/one")
    );
    assert!(
        matches!(run("open-origin"), PluginActionOutcome::OpenTarget { target, .. } if target == "https://example.org/org/repo")
    );
    let expected = if cfg!(windows) {
        "it''s mine"
    } else {
        "it'\\''s mine"
    };
    assert!(
        matches!(run("copy-status"), PluginActionOutcome::CopyToClipboard { text, .. }
        if text.ends_with(&format!("{expected}' status --short --branch")))
    );
    fs::remove_file(git.join("HEAD")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("config", git.join("HEAD")).unwrap();
    assert!(git_file(git.parent().unwrap(), "HEAD").is_none());
    for value in [
        "https://secret@example.org/a/b",
        "file:///tmp/a/b",
        "https://example.org/a/b?token=x",
    ] {
        assert!(origin_url(&format!("[remote \"origin\"]\nurl={value}")).is_none());
    }
}

#[test]
fn rejects_relative_and_backslash_programs_and_resolves_bare_names_from_path() {
    let tmp = tempfile::tempdir().unwrap();
    let bin_dir = tmp.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let tool = bin_dir.join(format!("my-editor{}", std::env::consts::EXE_SUFFIX));
    fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let safe_path =
        std::env::join_paths([Path::new("."), Path::new("relative"), bin_dir.as_path()]).unwrap();

    for bad in [
        "",
        ".",
        "..",
        r".\evil.exe",
        r"sub\code.exe",
        "./evil",
        "sub/code",
    ] {
        let err = resolve_program(bad, &safe_path).unwrap_err();
        assert_eq!(err, "Use an executable name or absolute path");
        assert!(matches!(
            launch(Command::new(bad)),
            PluginActionOutcome::Error(_)
        ));
    }

    assert_eq!(resolve_program("my-editor", &safe_path).unwrap(), tool);
    assert!(resolve_program("nonexistent-launcher-xyz", &safe_path).is_err());
}
