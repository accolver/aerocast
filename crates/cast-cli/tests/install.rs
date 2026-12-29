use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn plugins(home: &Path) -> PathBuf {
    home.join(".config/aerocast/plugins")
}

fn package(path: &Path, id: &str, data: &str) {
    fs::create_dir_all(path.join("src")).unwrap();
    fs::write(path.join("plugin.toml"), format!(
        "id='{id}'\nname='Demo'\nversion='1.0.0'\nruntime='node-compat'\n[[commands]]\nid='main'\ntitle='Demo'\nmode='no-view'\n"
    )).unwrap();
    fs::write(path.join("src/main.js"), data).unwrap();
}

fn run(home: &Path, action: &str, source: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aerocast"))
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("AEROCAST_SOCKET", home.join("absent.sock"))
        .args(["plugin", action])
        .arg(source)
        .output()
        .unwrap()
}

#[test]
fn foreign_targets_survive_install_and_dev() {
    for action in ["install", "dev"] {
        for kind in ["file", "unmanaged", "ext.other", "demo"] {
            let tmp = tempfile::tempdir().unwrap();
            let home = tmp.path();
            let src = home.join("source");
            let target = plugins(home).join("demo");
            package(&src, "ext.demo", "new");
            fs::create_dir_all(plugins(home)).unwrap();
            let marker = match kind {
                "file" => target.clone(),
                "unmanaged" => {
                    fs::create_dir(&target).unwrap();
                    target.join("notes")
                }
                id => {
                    package(&target, id, "original");
                    target.join("src/main.js")
                }
            };
            fs::write(&marker, "original").unwrap();
            assert!(
                !run(home, action, &src).status.success(),
                "{action} replaced {kind}"
            );
            assert_eq!(fs::read_to_string(marker).unwrap(), "original");
        }
    }
}

#[test]
fn dev_never_replaces_its_own_source_or_parent() {
    for suffix in ["", "subdir"] {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let target = plugins(home).join("demo");
        package(&target, "ext.demo", "original");
        let source = target.join(suffix);
        package(&source, "ext.demo", "source");
        assert!(!run(home, "dev", &source).status.success());
        assert_eq!(
            fs::read_to_string(source.join("src/main.js")).unwrap(),
            "source"
        );
    }
}

#[cfg(unix)]
#[test]
fn symlink_targets_and_linked_manifests_are_not_upgrades() {
    use std::os::unix::fs::symlink;
    for action in ["install", "dev"] {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let target = plugins(home).join("demo");
        let source = home.join("src");
        package(&source, "ext.demo", "source");
        fs::create_dir_all(plugins(home)).unwrap();
        symlink(&source, &target).unwrap();
        assert!(!run(home, action, &source).status.success());
        assert!(target.is_symlink());
        fs::remove_file(&target).unwrap();
        fs::create_dir(&target).unwrap();
        symlink(source.join("plugin.toml"), target.join("plugin.toml")).unwrap();
        assert!(!run(home, action, &source).status.success());
        assert!(target.join("plugin.toml").is_symlink());
    }
}

#[test]
fn dev_snapshot_is_discoverable_and_refreshable() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let src = home.join("src");
    for version in ["first", "second"] {
        package(&src, "ext.demo", version);
        let out = run(home, "dev", &src);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let found = cast_ext_host::discover_extensions(
            &[plugins(home)],
            cast_platform::OsProfile::current_default(),
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.id.as_str(), "ext.demo");
        let entry = found[0].resolve_command_entrypoint("main").unwrap();
        assert_eq!(fs::read_to_string(entry).unwrap(), version);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn fresh_dev_clears_stale_data_but_upgrades_preserve_it() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let src = home.join("src");
    let db = cast_storage::Store::open(&home.join("data/aerocast/store.db")).unwrap();
    for (i, action) in ["dev", "install", "dev"].into_iter().enumerate() {
        db.upsert_ext_grant("ext.demo", &[7; 32], 1).unwrap();
        db.ext_storage_set("ext.demo", "saved", "value", false, 1)
            .unwrap();
        package(&src, "ext.demo", action);
        let out = run(home, action, &src);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            db.load_ext_grants().unwrap().contains_key("ext.demo"),
            i > 0
        );
        assert_eq!(
            db.ext_storage_get("ext.demo", "saved").unwrap().is_some(),
            i > 0
        );
    }
}
