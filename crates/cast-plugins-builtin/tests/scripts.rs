#![cfg(unix)]
use cast_config::AeroCastConfig;
use cast_platform::{MockPlatformBackend, OsProfile};
use cast_plugin_api::{BuiltinPlugin, PluginActionOutcome};
use cast_plugins_builtin::default_builtin_plugins;
use cast_script::SecretString;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    sync::Arc,
};

fn plugin(root: &std::path::Path) -> Box<dyn BuiltinPlugin> {
    let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    config.scripts.directories = vec![root.display().to_string()];
    default_builtin_plugins(Arc::new(MockPlatformBackend::default()), config)
        .into_iter()
        .find(|p| p.manifest().id.as_str() == "builtin.scripts")
        .unwrap()
}
fn fixture(path: &std::path::Path, body: &str) {
    fs::write(path,format!("#!/bin/sh\n# @raycast.schemaVersion 1\n# @raycast.title Test\n# @raycast.mode compact\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
#[test]
fn discovery_rejects_symlinks_and_non_executables() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("test");
    fixture(&p, "exit 0");
    symlink(&p, dir.path().join("alias")).unwrap();
    let provider = plugin(dir.path());
    assert_eq!(provider.root_items().len(), 1);
    fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(provider.root_items().is_empty());
}
#[test]
fn forged_payload_and_replaced_script_never_execute() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("test");
    fixture(&p, "exit 0");
    let provider = plugin(dir.path());
    let mut item = provider.root_items().pop().unwrap();
    fixture(&p, "touch ran");
    assert!(matches!(
        provider.execute(&item.stable_key, "run", &item.payload, None),
        PluginActionOutcome::Error(_)
    ));
    assert!(!dir.path().join("ran").exists());
    item.payload.insert("path".into(), "/bin/true".into());
    assert!(matches!(
        provider.execute(&item.stable_key, "run", &item.payload, None),
        PluginActionOutcome::Error(_)
    ));
}
#[test]
fn search_text_is_not_an_argument() {
    let dir = tempfile::tempdir().unwrap();
    fixture(
        &dir.path().join("test"),
        "echo \"$#:$AEROCAST_SCRIPT:$AEROCAST_SCRIPT_TITLE\"",
    );
    let provider = plugin(dir.path());
    let item = provider.root_items().pop().unwrap();
    let PluginActionOutcome::Done {
        toast: Some(text), ..
    } = provider.execute(&item.stable_key, "run", &item.payload, Some("Test"))
    else {
        panic!()
    };
    assert_eq!(text, "0:1:Test");
}

#[test]
fn real_dispatch_keeps_metacharacters_literal_and_honors_cwd() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("work area")).unwrap();
    fixture(
        &dir.path().join("has spaces"),
        r#"# @raycast.currentDirectoryPath work area
# @raycast.argument1 {"type":"text"}
test -z "${LD_LIBRARY_PATH+x}" || exit 2
printf "%s" "$1" >literal
echo first; echo last; echo"#,
    );
    let item = plugin(dir.path()).root_items().pop().unwrap();
    let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos).scripts;
    cfg.directories = vec![dir.path().display().to_string()];
    let value = "\"hello\";$(touch injected) | &\n* ? ~";
    let outcome = cast_plugins_builtin::scripts::run(
        &cfg,
        &item.stable_key,
        &item.payload,
        &[SecretString::new(value.into())],
        &|| false,
        &|_, _| {},
    );
    assert!(matches!(outcome,PluginActionOutcome::Done{toast:Some(t),..} if t=="last"));
    assert_eq!(
        fs::read_to_string(dir.path().join("work area/literal")).unwrap(),
        value
    );
    assert!(!dir.path().join("work area/injected").exists());
}

#[test]
fn password_output_never_surfaces_on_failure_or_progress() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("test");
    for mode in ["fullOutput", "silent", "compact"] {
        fs::write(&p,format!("#!/bin/sh\n# @raycast.schemaVersion 1\n# @raycast.title Password\n# @raycast.mode {mode}\n# @raycast.argument1 {{\"type\":\"password\"}}\necho \"$1\"; echo \"$1\" >&2; exit 7\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        let item = plugin(dir.path()).root_items().pop().unwrap();
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos).scripts;
        cfg.directories = vec![dir.path().display().to_string()];
        let outcome = cast_plugins_builtin::scripts::run(
            &cfg,
            &item.stable_key,
            &item.payload,
            &[SecretString::new("hunter2".into())],
            &|| false,
            &|_, _| panic!("secret output streamed"),
        );
        assert!(!format!("{outcome:?}").contains("hunter2"));
        assert!(format!("{outcome:?}").contains('7'));
    }
}

#[test]
fn direct_provider_cannot_bypass_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    fixture(
        &dir.path().join("test"),
        "# @raycast.needsConfirmation true\ntouch bypassed",
    );
    let provider = plugin(dir.path());
    let item = provider.root_items().pop().unwrap();
    assert!(matches!(
        provider.execute(&item.stable_key, "run", &item.payload, None),
        PluginActionOutcome::Error(_)
    ));
    assert!(!dir.path().join("bypassed").exists());
}
